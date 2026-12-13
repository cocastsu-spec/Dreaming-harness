//! Local advisory attachment on the authenticated workspace's primary chat.
//! The surrounding Store owns workspace CAS, command replay and project identity.
//! No provider, telemetry, delivery or Mission scope is implied by an attachment.
use dreaming_slp::ProfileService;
use dreaming_store::Error;
use dreaming_supervisor::{ChatKey, Command as Action, Context, ProfilePin, Registry, Scope};
use dreaming_ui_contract::Command;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const PRIMARY: &str = "primary";

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Advisor {
    registry: Registry,
}

fn authorized(context: &Context) -> Scope<'_> {
    Scope {
        context,
        thread_id: PRIMARY,
    }
}

fn pin(profiles: &ProfileService, id: &str, revision: u64) -> Option<ProfilePin> {
    let p = profiles.pin_supervisor(id, revision).ok()?;
    Some(ProfilePin {
        profile_id: p.profile_id,
        profile_version: p.profile_version,
        manifest_digest: p.manifest_digest,
    })
}

fn reject(e: dreaming_supervisor::Error) -> Error {
    use dreaming_supervisor::Error::{Conflict, StaleGeneration};
    match e {
        Conflict | StaleGeneration => Error::Conflict,
        _ => Error::Rejected("Supervisor action unavailable for this chat or profile"),
    }
}

impl Advisor {
    fn context(&self, owner: &str, project: &str, profiles: &ProfileService) -> Context {
        let key = ChatKey {
            owner_id: owner.to_string(),
            project_id: project.to_string(),
            thread_id: PRIMARY.to_string(),
        };
        // Private metadata lookup only; never return this internal projection to clients.
        let prior = self.registry.panel(&key);
        let approved_profile = prior.as_ref().and_then(|p| {
            pin(profiles, &p.profile.profile_id, p.profile.profile_version)
                .filter(|current| current == &p.profile)
        });
        Context {
            owner_id: key.owner_id,
            project_id: key.project_id,
            request_id: String::new(),
            generation: prior.map_or(0, |p| p.generation),
            // Control commands never create a timestamped observation or message.
            at_ms: 0,
            approved_profile,
            grant_ceiling: Vec::new(),
        }
    }

    pub(crate) fn workspace(
        &self,
        owner: &str,
        project: &str,
        profiles: &ProfileService,
    ) -> Result<Value, Error> {
        let ctx = self.context(owner, project, profiles);
        let mut value = serde_json::to_value(
            self.registry
                .workspace(authorized(&ctx), None, 25)
                .map_err(reject)?,
        )?;
        let available: Vec<_> = profiles
            .rows()
            .into_iter()
            .filter(|row| row.role == "supervisor" && pin(profiles, &row.id, row.version).is_some())
            .map(|row| row.id)
            .collect();
        value["profileAvailable"] = json!(if ctx.generation == 0 {
            !available.is_empty()
        } else {
            ctx.approved_profile.is_some()
        });
        value["availableProfileIds"] = json!(available);
        value["localOnly"] = json!(true);
        Ok(value)
    }

    pub(crate) fn execute(
        &mut self,
        owner: &str,
        project: &str,
        profiles: &ProfileService,
        cmd: &Command,
    ) -> Result<(), Error> {
        if cmd.project_id != project || cmd.mission_id.is_some() || cmd.expected_revision.is_none()
        {
            return Err(Error::Conflict);
        }
        let action: Action =
            serde_json::from_value(json!({"action":cmd.action, "payload":cmd.payload}))
                .map_err(|_| Error::Rejected("invalid Supervisor request"))?;
        let mut ctx = self.context(owner, project, profiles);
        if cmd.generation != Some(ctx.generation) {
            return Err(Error::Conflict);
        }
        match &action {
            Action::Attach { profile_id, .. } if ctx.generation == 0 => {
                ctx.approved_profile = profiles
                    .rows()
                    .into_iter()
                    .find(|row| &row.id == profile_id)
                    .and_then(|row| pin(profiles, &row.id, row.version));
            }
            Action::Enable { .. } | Action::Disable { .. } => {}
            _ => {
                return Err(Error::Rejected(
                    "local attachment only; no provider connected",
                ))
            }
        }
        ctx.request_id.clone_from(&cmd.request_id);
        self.registry
            .execute(authorized(&ctx), action)
            .map_err(reject)
    }

    /// Call in the same transaction as profile edits/archive. No automatic repin.
    pub(crate) fn narrow(
        &mut self,
        owner: &str,
        project: &str,
        profiles: &ProfileService,
    ) -> Result<(), Error> {
        let ctx = self.context(owner, project, profiles);
        if ctx.generation != 0 {
            self.registry.narrow(authorized(&ctx)).map_err(reject)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_slp::{LOCAL_PLANNING, LOCAL_SUPERVISOR};

    fn command(action: &str, generation: u64) -> Command {
        let mut payload = json!({"threadId":PRIMARY});
        if action == "supervisor.attach" {
            payload["profileId"] = json!(LOCAL_SUPERVISOR);
        }
        Command {
            request_id: format!("{action}:{generation}"),
            action: action.into(),
            project_id: "p".into(),
            mission_id: None,
            generation: Some(generation),
            expected_revision: Some(1),
            payload,
        }
    }

    #[test]
    fn ordinary_attachment_roundtrips_without_grant_or_provider() {
        let profiles = ProfileService::default();
        let mut a = Advisor::default();
        let before = a.workspace("o", "p", &profiles).unwrap();
        assert_eq!(before["attached"], false);
        assert_eq!(before["availableProfileIds"], json!([LOCAL_SUPERVISOR]));
        a.execute("o", "p", &profiles, &command("supervisor.attach", 0))
            .unwrap();
        let pane = a.workspace("o", "p", &profiles).unwrap();
        assert_eq!(pane["localOnly"], true);
        assert_eq!(pane["profile"]["profileVersion"], 1);
        assert_eq!(pane["enabled"], true);
        for key in ["ceiling", "grants", "observations", "history"] {
            assert_eq!(pane[key], json!([]));
        }
        a.execute("o", "p", &profiles, &command("supervisor.disable", 1))
            .unwrap();
        let mut a: Advisor = serde_json::from_value(serde_json::to_value(a).unwrap()).unwrap();
        assert_eq!(a.workspace("o", "p", &profiles).unwrap()["enabled"], false);
        assert!(a
            .execute("o", "p", &profiles, &command("supervisor.enable", 1))
            .is_err());
        a.execute("o", "p", &profiles, &command("supervisor.enable", 2))
            .unwrap();
        let after = a.workspace("o", "p", &profiles).unwrap();
        assert_eq!(after["generation"], 3);
        assert_eq!(after["conversationId"], pane["conversationId"]);
        for (owner, project) in [("other", "p"), ("o", "other")] {
            assert_eq!(
                a.workspace(owner, project, &profiles).unwrap()["attached"],
                false
            );
        }
    }

    #[test]
    fn no_scope_expansion_or_fake_dispatch() {
        let profiles = ProfileService::default();
        let mut a = Advisor::default();
        let attach = command("supervisor.attach", 0);
        let mut bad = attach.clone();
        bad.payload["profileId"] = json!(LOCAL_PLANNING);
        assert!(a.execute("o", "p", &profiles, &bad).is_err());
        let mut bad = attach.clone();
        bad.payload["threadId"] = json!("other");
        assert!(a.execute("o", "p", &profiles, &bad).is_err());
        let mut bad = attach.clone();
        bad.mission_id = Some("m".into());
        assert!(a.execute("o", "p", &profiles, &bad).is_err());
        let mut bad = attach.clone();
        bad.payload["grants"] = json!([]);
        assert!(a.execute("o", "p", &profiles, &bad).is_err());
        a.execute("o", "p", &profiles, &attach).unwrap();
        let snapshot = serde_json::to_value(&a).unwrap();
        let mut question = command("supervisor.ask", 1);
        question.payload["text"] = json!("No queue without a provider");
        assert!(a.execute("o", "p", &profiles, &question).is_err());
        assert_eq!(serde_json::to_value(&a).unwrap(), snapshot);
    }

    #[test]
    fn revoked_profile_fences_active_attachment_and_preserves_identity() {
        let mut profiles = ProfileService::default();
        let mut a = Advisor::default();
        a.execute("o", "p", &profiles, &command("supervisor.attach", 0))
            .unwrap();
        let prior = a.workspace("o", "p", &profiles).unwrap();
        profiles
            .apply(
                "profile.archive",
                json!({"id":LOCAL_SUPERVISOR,"profileVersion":1}),
            )
            .unwrap();
        a.narrow("o", "p", &profiles).unwrap();
        a.narrow("o", "p", &profiles).unwrap();
        let after = a.workspace("o", "p", &profiles).unwrap();
        assert_eq!(after["enabled"], false);
        assert_eq!(after["profileAvailable"], false);
        assert_eq!(after["conversationId"], prior["conversationId"]);
        assert_eq!(after["generation"], 2);
        assert!(a
            .execute("o", "p", &profiles, &command("supervisor.enable", 2))
            .is_err());
    }
}
