//! Worker-scoped reports, never provider instructions.
//! It must never be used to choose a model or added to a provider prompt.
use super::{Provider, Thread};
use dreaming_providers::process::codex_model_label;

pub(super) enum Reports {
    Relay,
    Direct(Option<Previous>),
    OwnerDirect(std::sync::Arc<same_file::Handle>),
}

pub(super) struct Previous {
    thread: String,
    turn: String,
    session: String,
    model: String,
}

fn observed_default(t: &Thread) -> Option<(&str, &str)> {
    let model = t.start_model.as_deref()?;
    (t.model.is_none()
        && !t.turn_id.is_empty()
        && !t.stopping
        && t.provider == Provider::Codex
        && t.profile.is_none()
        && t.supervisor_for.is_none()
        && t.cockpit_pin.is_none()
        && codex_model_label(model))
    .then_some((t.session.as_deref()?, model))
}

impl Reports {
    pub(super) fn is_direct(&self) -> bool {
        !matches!(self, Self::Relay)
    }

    pub(super) fn valid_project(&self, chat: &super::Chat) -> bool {
        match self {
            #[cfg(feature = "desktop")]
            Self::OwnerDirect(root) => {
                crate::embedded::owner_rules::identity(&chat.cwd, root).is_ok()
            }
            // This variant is never constructed by a non-desktop ingress.
            #[cfg(not(feature = "desktop"))]
            Self::OwnerDirect(root) => {
                let _ = (chat, root);
                false
            }
            _ => true,
        }
    }

    pub(super) fn direct(t: &Thread) -> Self {
        Self::Direct(observed_default(t).filter(|_| t.status == "completed").map(
            |(session, model)| Previous {
                thread: t.id.clone(),
                turn: t.turn_id.clone(),
                session: session.to_owned(),
                model: model.to_owned(),
            },
        ))
    }

    /// Only after dispatch, on a completed or failed turn. A Stop
    /// request (even an acknowledged RPC) is not a terminal interruption.
    pub(super) fn stop_note(&self, t: &Thread, failure: Option<&str>) -> Option<&'static str> {
        if !t.stopping
            || !self.is_direct()
            || t.provider != Provider::Codex
            || t.supervisor_for.is_some()
            || t.cockpit_pin.is_some()
        {
            return None;
        }
        match failure {
            // A native timeout already says exactly this.
            Some(reason) if reason.starts_with("Native interrupt unconfirmed.") => None,
            Some(_) => Some("Stop was requested. Cancellation was not confirmed."),
            None => Some("Stop was requested, but Codex reported this turn completed. Cancellation was not confirmed."),
        }
    }

    // Called only upon successful terminal delivery. Unknown on either
    // side breaks the comparison; never search back for an older slug.
    pub(super) fn change(&self, t: &Thread) -> Option<String> {
        let Self::Direct(Some(old)) = self else {
            return None;
        };
        let (session, model) = observed_default(t)?;
        (t.id == old.thread && t.turn_id != old.turn && session == old.session && model != old.model).then(|| {
            format!(
                "CLI default selected. Codex reported {} at the previous turn start and {model} at this one. These settings do not confirm which model ran.",
                old.model
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn thread(model: &str) -> Thread {
        serde_json::from_value(json!({"id":"a","provider":"codex","title":"demo","turnId":"one",
          "status":"completed","messages":[],"session":"private","startModel":model,"stopping":false})).unwrap()
    }

    #[test]
    fn cancellation_notice_needs_a_requested_direct_codex_stop() {
        let mut t = thread("fixture");
        let reports = Reports::direct(&t);
        assert!(reports.stop_note(&t, None).is_none());
        t.stopping = true;
        assert!(reports.stop_note(&t, None).unwrap().contains("completed"));
        let failed = reports.stop_note(&t, Some("PRIVATE-FAILURE")).unwrap();
        assert!(!failed.contains("completed") && !failed.contains("PRIVATE"));
        assert!(reports
            .stop_note(
                &t,
                Some("Native interrupt unconfirmed. The local process was closed.")
            )
            .is_none());
        assert!(Reports::Relay.stop_note(&t, None).is_none());
        t.supervisor_for = Some("another".into());
        assert!(reports.stop_note(&t, None).is_none());
        t.supervisor_for = None;
        t.provider = Provider::Claude;
        assert!(reports.stop_note(&t, None).is_none());
    }

    #[test]
    fn compare_only_the_same_direct_default_continuation() {
        let prev = thread("fixture-a");
        let scope = Reports::direct(&prev);
        let mut current = thread("fixture-b");
        current.turn_id = "two".into();
        let note = scope.change(&current).unwrap();
        assert!(
            note.contains("fixture-a") && note.contains("fixture-b") && !note.contains("private")
        );
        assert!(scope.change(&thread("fixture-z")).is_none()); // duplicate turn
        let mut same = current.clone();
        same.start_model = prev.start_model.clone();
        assert!(scope.change(&same).is_none());
        assert!(Reports::Relay.change(&current).is_none());
        for alter in [
            (|t: &mut Thread| t.model = Some("pinned".into())) as fn(&mut Thread),
            |t| t.provider = Provider::Claude,
            |t| t.id = "elsewhere".into(),
            |t| t.session = Some("other".into()),
            |t| t.session = None,
            |t| t.stopping = true,
            |t| t.turn_id.clear(),
            |t| t.supervisor_for = Some("other".into()),
            |t| t.start_model = None,
            |t| t.start_model = Some("../PRIVATE".into()),
            |t| t.start_model = Some("unknown".into()),
        ] {
            let mut before = prev.clone();
            let mut after = current.clone();
            alter(&mut before);
            alter(&mut after);
            assert!(Reports::direct(&before).change(&current).is_none());
            assert!(scope.change(&after).is_none());
        }
        let mut failed = prev;
        failed.status = "failed".into();
        assert!(Reports::direct(&failed).change(&current).is_none());
    }
}
