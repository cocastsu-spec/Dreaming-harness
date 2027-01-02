//! Local advisory attachments for the owner's primary chat and individual Missions.
//! The host authenticates the owner, resolves the Mission in this project, and
//! checks workspace CAS and replay. An attachment does not grant Mission access,
//! start or resume work, or imply delivery to a provider.
pub(crate) use crate::native::supervisor_routes as routes;
use dreaming_slp::{sha256, Mission, ProfileService, Status};
use dreaming_store::Error;
use dreaming_supervisor::{
    Activity, ChatKey, Command as Action, Context, Grant, Observation, ProfilePin, Registry, Scope,
    Target,
};
use dreaming_ui_contract::Command;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

const PRIMARY: &str = "primary";
const OBSERVE_MISSION: &str = "supervisor.observeMission";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Consent {
    thread_id: String,
    observe: bool,
}

// The only source here is the local SLP service, not an agent or its transcript.
// Never import a target, cursor, clock, actor or permission set from the request.
fn status_grant(mission: &Mission) -> Grant {
    Grant {
        target: Target {
            mission_id: Some(mission.id().into()),
            thread_id: thread(Some(mission)),
            agent_id: "slp.local".into(),
        },
        observe: true,
        send: false,
    }
}

fn state_label(state: Status) -> &'static str {
    match state {
        Status::Draft => "draft",
        Status::Planning => "planning",
        Status::Running => "running",
        Status::Integrating => "integrating",
        Status::Completed => "completed",
        Status::Stopping => "stopping",
        Status::Stopped => "stopped",
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Advisor {
    registry: Registry,
}

// Never use a client-supplied thread as authority. The owner and project are
// independent ChatKey fields. Keep the legacy primary key and exclude run state,
// title, profile and generation so a Stop cannot rekey or repin the attachment.
fn thread(mission: Option<&Mission>) -> String {
    match mission {
        None => PRIMARY.into(),
        Some(m) => format!("mission:{}", sha256(m.id().as_bytes())),
    }
}

fn authorized<'a>(context: &'a Context, thread_id: &'a str) -> Scope<'a> {
    Scope { context, thread_id }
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
    fn context(
        &self,
        owner: &str,
        project: &str,
        profiles: &ProfileService,
        thread_id: &str,
        mission: Option<&Mission>,
    ) -> Context {
        let key = ChatKey {
            owner_id: owner.to_string(),
            project_id: project.to_string(),
            thread_id: thread_id.to_string(),
        };
        // Private metadata lookup only; never return this internal projection to clients.
        let prior = self.registry.attachment_metadata(&key);
        let approved_profile = prior.as_ref().and_then(|p| {
            pin(profiles, &p.profile.profile_id, p.profile.profile_version)
                .filter(|current| current == p.profile)
        });
        // A matching active profile does not, on its own, grant observation.
        // Retain only an existing owner opt-in to this one canonical source.
        let grant_ceiling = mission
            .filter(|_| approved_profile.is_some())
            .map(status_grant)
            .filter(|grant| {
                prior
                    .as_ref()
                    .is_some_and(|p| p.grants == std::slice::from_ref(grant))
            })
            .into_iter()
            .collect();
        Context {
            owner_id: key.owner_id,
            project_id: key.project_id,
            request_id: String::new(),
            generation: prior.map_or(0, |p| p.generation),
            // No message dispatch. A granted lifecycle snapshot uses its own
            // observation clock in mission_changed, never this command context.
            at_ms: 0,
            approved_profile,
            grant_ceiling,
        }
    }

    // Only the eligible profile list is common to this immutable snapshot.
    // Resolve attachment identity, grants and observations per chat as before.
    pub(crate) fn projection<'a>(
        &'a self,
        owner: &'a str,
        project: &'a str,
        profiles: &'a ProfileService,
    ) -> impl Fn(Option<&Mission>) -> Result<Value, Error> + 'a {
        let available: Vec<_> = profiles
            .rows()
            .into_iter()
            .filter(|row| row.role == "supervisor" && pin(profiles, &row.id, row.version).is_some())
            .map(|row| row.id)
            .collect();
        move |mission| self.panel_view(owner, project, profiles, mission, &available)
    }

    /// Validate the same latest owner panel for an omitted Mission without
    /// copying its transcript or serializing a panel. No authorization or
    /// mutation is conferred by this presentation preflight.
    pub(crate) fn validate_mission_read(
        &self,
        owner: &str,
        project: &str,
        profiles: &ProfileService,
        mission: &Mission,
    ) -> Result<(), Error> {
        let thread_id = thread(Some(mission));
        let ctx = self.context(owner, project, profiles, &thread_id, Some(mission));
        self.registry.validate_latest_workspace(authorized(&ctx, &thread_id)).map_err(reject)
    }

    fn panel_view(
        &self,
        owner: &str,
        project: &str,
        profiles: &ProfileService,
        mission: Option<&Mission>,
        available: &[String],
    ) -> Result<Value, Error> {
        let thread_id = thread(mission);
        let ctx = self.context(owner, project, profiles, &thread_id, mission);
        let mut value = serde_json::to_value(
            self.registry
                .workspace(authorized(&ctx, &thread_id), None, 25)
                .map_err(reject)?,
        )?;
        if let Some(m) = mission {
            value["missionId"] = json!(m.id());
            value["canObserveMission"] = json!(ctx.approved_profile.is_some());
            value["observingMission"] = json!(!ctx.grant_ceiling.is_empty());
            // A source ID identifies a snapshot of one SLP revision. Present the
            // status on its own as well so clients need not parse opaque IDs.
            if let Some(rows) = value.get_mut("observations").and_then(Value::as_array_mut) {
                for row in rows {
                    if row["kind"] == "missionStatus" {
                        row["status"] =
                            json!(row["sourceId"].as_str().and_then(|s| s.rsplit('/').next()));
                    }
                }
            }
        }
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
        mission: Option<&Mission>,
        cmd: &Command,
    ) -> Result<(), Error> {
        if cmd.project_id != project
            || cmd.mission_id.as_deref() != mission.map(Mission::id)
            || cmd.expected_revision.is_none()
        {
            return Err(Error::Conflict);
        }
        let thread_id = thread(mission);
        let action: Action = if cmd.action == OBSERVE_MISSION {
            let m = mission.ok_or(Error::Rejected("Mission required"))?;
            let consent: Consent = serde_json::from_value(cmd.payload.clone())
                .map_err(|_| Error::Rejected("invalid Mission observation request"))?;
            Action::Configure {
                thread_id: consent.thread_id,
                grants: consent
                    .observe
                    .then(|| status_grant(m))
                    .into_iter()
                    .collect(),
                stall_ms: None,
            }
        } else {
            serde_json::from_value(json!({"action":cmd.action, "payload":cmd.payload}))
                .map_err(|_| Error::Rejected("invalid Supervisor request"))?
        };
        // Registry::execute also checks this match; reject mismatches before
        // reading the attachment or consulting the selected profile.
        if action.thread_id() != thread_id {
            return Err(reject(dreaming_supervisor::Error::Denied));
        }
        let mut ctx = self.context(owner, project, profiles, &thread_id, mission);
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
            Action::Configure { grants, .. } if cmd.action == OBSERVE_MISSION => {
                let key = ChatKey {
                    owner_id: owner.into(),
                    project_id: project.into(),
                    thread_id: thread_id.clone(),
                };
                let panel = self
                    .registry
                    .panel(&key)
                    .ok_or(Error::Rejected("attach Supervisor first"))?;
                if !panel.enabled && !grants.is_empty() {
                    return Err(Error::Rejected("enable Supervisor first"));
                }
                // Explicit owner action only. A disabled chat may still revoke.
                ctx.grant_ceiling.clone_from(grants);
            }
            _ => {
                return Err(Error::Rejected(
                    "local attachment only; no provider connected",
                ))
            }
        }
        ctx.request_id.clone_from(&cmd.request_id);
        self.registry
            .execute(authorized(&ctx, &thread_id), action)
            .map_err(reject)?;
        if let Some(m) =
            mission.filter(|_| matches!(cmd.action.as_str(), OBSERVE_MISSION | "supervisor.enable"))
        {
            self.mission_changed(owner, project, profiles, m);
        }
        Ok(())
    }

    /// Owner transaction only. Sample the final state at opt-in, resume or
    /// lifecycle commit, not intermediate transitions or invented provider activity.
    /// The clock is the observation time; the cursor is the saved Mission revision.
    /// Never let an unavailable observation prevent the operator from stopping work.
    pub(crate) fn mission_changed(
        &mut self,
        owner: &str,
        project: &str,
        profiles: &ProfileService,
        mission: &Mission,
    ) {
        let thread_id = thread(Some(mission));
        let ctx = self.context(owner, project, profiles, &thread_id, Some(mission));
        let Some(grant) = ctx.grant_ceiling.into_iter().next() else {
            return;
        };
        let key = ChatKey {
            owner_id: ctx.owner_id,
            project_id: ctx.project_id,
            thread_id,
        };
        let Ok(last) = self.registry.cursor(&key, ctx.generation, &grant.target) else {
            return;
        };
        let cursor = mission.revision();
        if cursor <= last {
            return;
        }
        let Some(at_ms) = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| u64::try_from(d.as_millis()).ok())
        else {
            return;
        };
        let source_id = format!(
            "slp/{}/{cursor}/{}",
            key.thread_id,
            state_label(mission.status())
        );
        let _ = self.registry.observe(
            &key,
            ctx.generation,
            Observation {
                target: grant.target,
                cursor,
                at_ms,
                source_id,
                kind: Activity::MissionStatus,
            },
        );
    }

    /// Reconcile primary and each Mission inside the profile mutation's transaction.
    /// The exact old pin stays on a disabled attachment; never repin on edit.
    pub(crate) fn narrow(
        &mut self,
        owner: &str,
        project: &str,
        profiles: &ProfileService,
        mission: Option<&Mission>,
    ) -> Result<(), Error> {
        let thread_id = thread(mission);
        let ctx = self.context(owner, project, profiles, &thread_id, mission);
        if ctx.generation != 0 {
            self.registry
                .narrow(authorized(&ctx, &thread_id))
                .map_err(reject)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_slp::{LOCAL_PLANNING, LOCAL_SUPERVISOR};

    impl Advisor {
        fn workspace(
            &self,
            owner: &str,
            project: &str,
            profiles: &ProfileService,
            mission: Option<&Mission>,
        ) -> Result<Value, Error> {
            self.projection(owner, project, profiles)(mission)
        }
    }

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
        let before = a.workspace("o", "p", &profiles, None).unwrap();
        assert_eq!(before["attached"], false);
        assert_eq!(before["availableProfileIds"], json!([LOCAL_SUPERVISOR]));
        a.execute("o", "p", &profiles, None, &command("supervisor.attach", 0))
            .unwrap();
        let pane = a.workspace("o", "p", &profiles, None).unwrap();
        assert_eq!(pane["localOnly"], true);
        assert_eq!(pane["profile"]["profileVersion"], 1);
        assert_eq!(pane["enabled"], true);
        for key in ["ceiling", "grants", "observations", "history"] {
            assert_eq!(pane[key], json!([]));
        }
        a.execute("o", "p", &profiles, None, &command("supervisor.disable", 1))
            .unwrap();
        let mut a: Advisor = serde_json::from_value(serde_json::to_value(a).unwrap()).unwrap();
        assert_eq!(
            a.workspace("o", "p", &profiles, None).unwrap()["enabled"],
            false
        );
        assert!(a
            .execute("o", "p", &profiles, None, &command("supervisor.enable", 1))
            .is_err());
        a.execute("o", "p", &profiles, None, &command("supervisor.enable", 2))
            .unwrap();
        let after = a.workspace("o", "p", &profiles, None).unwrap();
        assert_eq!(after["generation"], 3);
        assert_eq!(after["conversationId"], pane["conversationId"]);
        for (owner, project) in [("other", "p"), ("o", "other")] {
            assert_eq!(
                a.workspace(owner, project, &profiles, None).unwrap()["attached"],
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
        assert!(a.execute("o", "p", &profiles, None, &bad).is_err());
        let mut bad = attach.clone();
        bad.payload["threadId"] = json!("other");
        assert!(matches!(
            a.execute("o", "p", &profiles, None, &bad),
            Err(Error::Rejected(_))
        ));
        let mut bad = attach.clone();
        bad.mission_id = Some("m".into());
        assert!(a.execute("o", "p", &profiles, None, &bad).is_err());
        let mut bad = attach.clone();
        bad.payload["grants"] = json!([]);
        assert!(a.execute("o", "p", &profiles, None, &bad).is_err());
        a.execute("o", "p", &profiles, None, &attach).unwrap();
        let snapshot = serde_json::to_value(&a).unwrap();
        let mut question = command("supervisor.ask", 1);
        question.payload["text"] = json!("No queue without a provider");
        assert!(a.execute("o", "p", &profiles, None, &question).is_err());
        assert_eq!(serde_json::to_value(&a).unwrap(), snapshot);
    }

    #[test]
    fn revoked_profile_fences_active_attachment_and_preserves_identity() {
        let mut profiles = ProfileService::default();
        let mut a = Advisor::default();
        a.execute("o", "p", &profiles, None, &command("supervisor.attach", 0))
            .unwrap();
        let prior = a.workspace("o", "p", &profiles, None).unwrap();
        profiles
            .apply(
                "profile.archive",
                json!({"id":LOCAL_SUPERVISOR,"profileVersion":1}),
            )
            .unwrap();
        a.narrow("o", "p", &profiles, None).unwrap();
        a.narrow("o", "p", &profiles, None).unwrap();
        let after = a.workspace("o", "p", &profiles, None).unwrap();
        assert_eq!(after["enabled"], false);
        assert_eq!(after["profileAvailable"], false);
        assert_eq!(after["conversationId"], prior["conversationId"]);
        assert_eq!(after["generation"], 2);
        assert!(a
            .execute("o", "p", &profiles, None, &command("supervisor.enable", 2))
            .is_err());
    }

    fn mission(id: &str) -> Mission {
        let mut m =
            Mission::new(id.into(), "Same private objective".into(), "lead".into(), 1).unwrap();
        let manifest = ProfileService::default().pin(LOCAL_PLANNING, 1).unwrap();
        m.apply_as(
            dreaming_slp::Principal::Operator,
            0,
            dreaming_slp::Action::Start { manifest },
        )
        .unwrap();
        m
    }

    fn scoped(m: &Mission, op: &str, generation: u64) -> Command {
        let mut c = command(op, generation);
        c.request_id = format!("{}:{}", c.request_id, m.id());
        c.mission_id = Some(m.id().into());
        c.payload["threadId"] = json!(thread(Some(m)));
        c
    }

    #[test]
    fn independent_attachments_and_generations_survive_stop_and_restart() {
        use dreaming_slp::{Action as Run, Principal, Status};
        let p = ProfileService::default();
        let mut a = Advisor::default();
        let mut x = mission("task%3Aβ");
        let y = mission("task:β");
        let panel = |a: &Advisor, m: Option<&Mission>| a.workspace("o", "p", &p, m).unwrap();
        let before = serde_json::to_vec(&x).unwrap();
        a.execute("o", "p", &p, None, &command("supervisor.attach", 0))
            .unwrap();
        let primary = panel(&a, None);
        assert!(primary.get("missionId").is_none());
        assert_eq!(primary["threadId"], PRIMARY);
        for m in [&x, &y] {
            let detached = panel(&a, Some(m));
            assert_eq!(detached["missionId"], m.id());
            assert_eq!(detached["attached"], false);
            assert_ne!(detached["threadId"], PRIMARY);
            a.execute("o", "p", &p, Some(m), &scoped(m, "supervisor.attach", 0))
                .unwrap();
        }
        let first = panel(&a, Some(&x));
        let other = panel(&a, Some(&y));
        assert_ne!(first["conversationId"], primary["conversationId"]);
        assert_ne!(first["conversationId"], other["conversationId"]);
        assert_ne!(first["threadId"], other["threadId"]);
        for key in ["history", "observations", "grants", "ceiling"] {
            assert_eq!(first[key], json!([]));
        }
        let off = scoped(&x, "supervisor.disable", 1);
        a.execute("o", "p", &p, Some(&x), &off).unwrap();
        let disabled = panel(&a, Some(&x));
        assert_eq!(disabled["enabled"], false);
        assert_eq!(disabled["generation"], 2);
        assert_eq!(serde_json::to_vec(&x).unwrap(), before);
        let stale = scoped(&x, "supervisor.enable", 1);
        assert!(matches!(
            a.execute("o", "p", &p, Some(&x), &stale),
            Err(Error::Conflict)
        ));
        let pending = x.pending().values().cloned().collect();
        x.apply_as(Principal::Operator, x.revision(), Run::Stop)
            .unwrap();
        x.apply_as(
            Principal::Reconciler,
            x.revision(),
            Run::Quiesced {
                generation: x.generation(),
                stopped_intents: pending,
            },
        )
        .unwrap();
        assert_eq!(x.status(), Status::Stopped);
        let (mut a, x): (Advisor, Mission) =
            serde_json::from_slice(&serde_json::to_vec(&(a, x)).unwrap()).unwrap();
        assert_eq!(panel(&a, Some(&x)), disabled);
        let stopped = serde_json::to_vec(&x).unwrap();
        a.execute("o", "p", &p, Some(&x), &scoped(&x, "supervisor.enable", 2))
            .unwrap();
        let after = panel(&a, Some(&x));
        assert_eq!(after["conversationId"], first["conversationId"]);
        assert_eq!(after["generation"], 3);
        assert_eq!(serde_json::to_vec(&x).unwrap(), stopped);
        assert_eq!(panel(&a, None), primary);
        assert_eq!(panel(&a, Some(&y)), other);
    }

    #[test]
    fn stale_or_mismatched_mission_cannot_redirect_commands() {
        let p = ProfileService::default();
        let mut a = Advisor::default();
        let x = mission("x");
        let y = mission("y");
        let attach = scoped(&x, "supervisor.attach", 0);
        let before = serde_json::to_vec(&a).unwrap();
        assert!(a.execute("o", "p", &p, None, &attach).is_err());
        assert!(matches!(
            a.execute("o", "p", &p, Some(&y), &attach),
            Err(Error::Conflict)
        ));
        assert!(a
            .execute("o", "p", &p, Some(&x), &command("supervisor.attach", 0))
            .is_err());
        for thread_id in [PRIMARY.to_string(), thread(Some(&y)), x.id().to_string()] {
            let mut bad = attach.clone();
            bad.payload["threadId"] = json!(thread_id);
            assert!(matches!(
                a.execute("o", "p", &p, Some(&x), &bad),
                Err(Error::Rejected(_))
            ));
        }
        let mut bad = attach.clone();
        bad.payload["missionId"] = json!("x");
        assert!(matches!(
            a.execute("o", "p", &p, Some(&x), &bad),
            Err(Error::Rejected(_))
        ));
        assert_eq!(serde_json::to_vec(&a).unwrap(), before);
        a.execute("o", "p", &p, Some(&x), &attach).unwrap();
        let stored = serde_json::to_vec(&a).unwrap();
        let mut race = attach;
        race.request_id = "second".into();
        assert!(a.execute("o", "p", &p, Some(&x), &race).is_err());
        let mut ask = scoped(&x, "supervisor.ask", 1);
        ask.payload["text"] = json!("not an active channel");
        assert!(a.execute("o", "p", &p, Some(&x), &ask).is_err());
        assert!(a
            .execute(
                "other",
                "p",
                &p,
                Some(&x),
                &scoped(&x, "supervisor.disable", 1)
            )
            .is_err());
        assert_eq!(
            a.workspace("o", "q", &p, Some(&x)).unwrap()["attached"],
            false
        );
        assert_eq!(serde_json::to_vec(&a).unwrap(), stored);
    }

    #[test]
    fn narrowing_only_fences_chats_using_the_modified_pin() {
        let mut p = ProfileService::default();
        let mut a = Advisor::default();
        p.apply("profile.duplicate",json!({"id":LOCAL_SUPERVISOR,"profileVersion":1,"destination":"other","name":"Alternative"})).unwrap();
        let x = mission("x");
        let y = mission("y");
        let mut alt = scoped(&y, "supervisor.attach", 0);
        alt.payload["profileId"] = json!("other");
        a.execute("o", "p", &p, Some(&y), &alt).unwrap();
        a.execute("o", "p", &p, Some(&x), &scoped(&x, "supervisor.attach", 0))
            .unwrap();
        a.execute("o", "p", &p, None, &command("supervisor.attach", 0))
            .unwrap();
        let prior = a.workspace("o", "p", &p, Some(&x)).unwrap();
        let unaffected = a.workspace("o", "p", &p, Some(&y)).unwrap();
        let mut changes = p.detail(LOCAL_SUPERVISOR, 1).unwrap().clone();
        changes.system_prompt = "private edit".into();
        p.apply(
            "profile.edit",
            json!({"id":LOCAL_SUPERVISOR,"profileVersion":1,"name":"Edited","profile":changes}),
        )
        .unwrap();
        for m in [None, Some(&x), Some(&y)] {
            a.narrow("o", "p", &p, m).unwrap();
        }
        let after = a.workspace("o", "p", &p, Some(&x)).unwrap();
        assert_eq!(after["profile"], prior["profile"]);
        assert_eq!(after["conversationId"], prior["conversationId"]);
        assert_eq!(after["generation"], 2);
        assert_eq!(after["enabled"], false);
        assert_eq!(after["profileAvailable"], false);
        assert!(!after.to_string().contains("private"));
        assert_eq!(a.workspace("o", "p", &p, None).unwrap()["enabled"], false);
        assert_eq!(a.workspace("o", "p", &p, Some(&y)).unwrap(), unaffected);
        assert!(a
            .execute("o", "p", &p, Some(&x), &scoped(&x, "supervisor.enable", 2))
            .is_err());
    }

    fn observe_cmd(m: &Mission, generation: u64, allow: bool) -> Command {
        let mut c = scoped(m, OBSERVE_MISSION, generation);
        c.payload["observe"] = json!(allow);
        c
    }

    fn stopped(m: &mut Mission) {
        use dreaming_slp::{Action as Run, Principal};
        let pending = m.pending().values().cloned().collect();
        m.apply_as(Principal::Operator, m.revision(), Run::Stop)
            .unwrap();
        m.apply_as(
            Principal::Reconciler,
            m.revision(),
            Run::Quiesced {
                generation: m.generation(),
                stopped_intents: pending,
            },
        )
        .unwrap();
    }

    #[test]
    fn lifecycle_revisions_are_local_scoped_and_idempotent() {
        let p = ProfileService::default();
        let mut a = Advisor::default();
        let mut x = mission("scope%3Aβ");
        let y = mission("scope:β");
        let panel = |a: &Advisor, m: &Mission| a.workspace("o", "p", &p, Some(m)).unwrap();
        for m in [&x, &y] {
            a.execute("o", "p", &p, Some(m), &scoped(m, "supervisor.attach", 0))
                .unwrap();
            a.mission_changed("o", "p", &p, m);
            assert_eq!(panel(&a, m)["observations"], json!([]));
        }
        let other = panel(&a, &y);
        let grant = observe_cmd(&x, 1, true);
        a.execute("o", "p", &p, Some(&x), &grant).unwrap();
        let first = panel(&a, &x);
        assert_eq!(first["generation"], 2);
        assert_eq!(first["observingMission"], true);
        assert_eq!(first["grants"][0]["send"], false);
        assert_eq!(first["observations"][0]["kind"], "missionStatus");
        assert_eq!(first["observations"][0]["status"], "planning");
        assert_eq!(first["observations"][0]["cursor"], x.revision());
        assert_eq!(first["observations"][0]["target"]["missionId"], x.id());
        assert_eq!(first["observations"][0]["target"]["agentId"], "slp.local");
        assert_eq!(
            first["observations"][0]["target"]["threadId"],
            first["threadId"]
        );
        assert!(first["observations"][0]["atMs"].as_u64().unwrap() > 0);
        assert!(!first.to_string().contains("Same private objective"));
        a.mission_changed("o", "p", &p, &x);
        assert_eq!(panel(&a, &x), first);
        stopped(&mut x);
        a.mission_changed("other", "p", &p, &x);
        a.mission_changed("o", "elsewhere", &p, &x);
        assert_eq!(panel(&a, &x), first);
        a.mission_changed("o", "p", &p, &x);
        let mut a: Advisor = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        a.mission_changed("o", "p", &p, &x);
        let after = panel(&a, &x);
        assert_eq!(after["observations"].as_array().unwrap().len(), 2);
        assert_eq!(after["observations"][1]["status"], "stopped");
        assert_eq!(after["observations"][1]["cursor"], x.revision());
        assert_eq!(
            after["observations"][1]["sourceId"],
            format!("slp/{}/{}/stopped", thread(Some(&x)), x.revision())
        );
        assert_eq!(after["observations"][0], first["observations"][0]);
        assert_eq!(panel(&a, &y), other);
    }

    #[test]
    fn disabled_status_stays_frozen_then_catches_up_only_to_current_and_revokes() {
        let p = ProfileService::default();
        let mut a = Advisor::default();
        let mut m = mission("x");
        let panel = |a: &Advisor, m: &Mission| a.workspace("o", "p", &p, Some(m)).unwrap();
        for c in [
            scoped(&m, "supervisor.attach", 0),
            observe_cmd(&m, 1, true),
            scoped(&m, "supervisor.disable", 2),
        ] {
            a.execute("o", "p", &p, Some(&m), &c).unwrap();
        }
        let before = panel(&a, &m);
        assert_eq!(before["enabled"], false);
        stopped(&mut m);
        let mut a: Advisor = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        a.mission_changed("o", "p", &p, &m);
        assert_eq!(panel(&a, &m), before);
        assert!(a
            .execute("o", "p", &p, Some(&m), &observe_cmd(&m, 3, true))
            .is_err());
        a.execute("o", "p", &p, Some(&m), &scoped(&m, "supervisor.enable", 3))
            .unwrap();
        let active = panel(&a, &m);
        assert_eq!(active["conversationId"], before["conversationId"]);
        assert_eq!(active["observations"].as_array().unwrap().len(), 2);
        assert_eq!(active["observations"][1]["status"], "stopped");
        for c in [
            scoped(&m, "supervisor.disable", 4),
            observe_cmd(&m, 5, false),
            scoped(&m, "supervisor.enable", 6),
        ] {
            a.execute("o", "p", &p, Some(&m), &c).unwrap();
        }
        let revoked = panel(&a, &m);
        assert_eq!(revoked["observingMission"], false);
        for field in ["observations", "grants", "ceiling"] {
            assert_eq!(revoked[field], json!([]));
        }
        assert_eq!(revoked["enabled"], true);
    }

    #[test]
    fn context_metadata_matches_full_panel_before_and_after_profile_revocation() {
        let mut profiles = ProfileService::default();
        let mut a = Advisor::default();
        let m = mission("metadata");
        a.execute(
            "o",
            "p",
            &profiles,
            Some(&m),
            &scoped(&m, "supervisor.attach", 0),
        )
        .unwrap();
        a.execute("o", "p", &profiles, Some(&m), &observe_cmd(&m, 1, true))
            .unwrap();
        let thread_id = thread(Some(&m));
        let key = ChatKey {
            owner_id: "o".into(),
            project_id: "p".into(),
            thread_id: thread_id.clone(),
        };
        let panel = a.registry.panel(&key).unwrap();
        assert_eq!(panel.observations.len(), 1);
        let ctx = a.context("o", "p", &profiles, &thread_id, Some(&m));
        assert_eq!(ctx.generation, panel.generation);
        assert_eq!(ctx.approved_profile.as_ref(), Some(&panel.profile));
        assert_eq!(ctx.grant_ceiling, panel.grants);
        assert_eq!(ctx.owner_id, "o");
        assert_eq!(ctx.project_id, "p");
        assert_eq!(ctx.at_ms, 0);
        assert!(ctx.request_id.is_empty());
        for (owner, project) in [("other", "p"), ("o", "other")] {
            let absent = a.context(owner, project, &profiles, &thread_id, Some(&m));
            assert_eq!(absent.generation, 0);
            assert!(absent.approved_profile.is_none() && absent.grant_ceiling.is_empty());
        }

        profiles
            .apply(
                "profile.archive",
                json!({"id": LOCAL_SUPERVISOR, "profileVersion": 1}),
            )
            .unwrap();
        let revoked = a.context("o", "p", &profiles, &thread_id, Some(&m));
        assert_eq!(revoked.generation, panel.generation);
        assert!(revoked.approved_profile.is_none() && revoked.grant_ceiling.is_empty());
        a.narrow("o", "p", &profiles, Some(&m)).unwrap();
        let fenced = a.registry.panel(&key).unwrap();
        assert_eq!(fenced.profile, panel.profile);
        assert_eq!(fenced.generation, panel.generation + 1);
        assert!(!fenced.enabled && fenced.grants.is_empty() && fenced.observations.is_empty());
        let after = a.context("o", "p", &profiles, &thread_id, Some(&m));
        assert_eq!(after.generation, fenced.generation);
        assert!(after.approved_profile.is_none() && after.grant_ceiling.is_empty());
    }

    #[test]
    fn status_requires_owner_opt_in_and_current_pin_and_never_accepts_client_evidence() {
        let mut p = ProfileService::default();
        let mut a = Advisor::default();
        let m = mission("x");
        a.execute("o", "p", &p, Some(&m), &scoped(&m, "supervisor.attach", 0))
            .unwrap();
        a.execute("o", "p", &p, None, &command("supervisor.attach", 0))
            .unwrap();
        let before = serde_json::to_vec(&a).unwrap();
        let mut primary = command(OBSERVE_MISSION, 1);
        primary.payload["observe"] = json!(true);
        assert!(a.execute("o", "p", &p, None, &primary).is_err());
        for field in [
            "target",
            "cursor",
            "sourceId",
            "atMs",
            "status",
            "send",
            "grants",
            "agentId",
            "missionId",
        ] {
            let mut c = observe_cmd(&m, 1, true);
            c.payload[field] = json!("forged");
            assert!(a.execute("o", "p", &p, Some(&m), &c).is_err());
        }
        let mut forged = scoped(&m, "supervisor.configure", 1);
        forged.payload["grants"] = json!([status_grant(&m)]);
        assert!(a.execute("o", "p", &p, Some(&m), &forged).is_err());
        assert!(a
            .execute("o", "p", &p, Some(&m), &observe_cmd(&m, 0, true))
            .is_err());
        assert_eq!(serde_json::to_vec(&a).unwrap(), before);
        a.execute("o", "p", &p, Some(&m), &observe_cmd(&m, 1, true))
            .unwrap();
        p.apply(
            "profile.archive",
            json!({"id":LOCAL_SUPERVISOR,"profileVersion":1}),
        )
        .unwrap();
        a.narrow("o", "p", &p, Some(&m)).unwrap();
        let after = a.workspace("o", "p", &p, Some(&m)).unwrap();
        assert_eq!(after["profileAvailable"], false);
        assert_eq!(after["canObserveMission"], false);
        assert_eq!(after["observingMission"], false);
        assert_eq!(after["observations"], json!([]));
        assert!(a
            .execute("o", "p", &p, Some(&m), &observe_cmd(&m, 3, true))
            .is_err());
    }
}
