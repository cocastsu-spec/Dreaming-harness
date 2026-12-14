//! Keep the immediately preceding default setting only inside the worker.
//! It must never be used to choose a model or added to a provider prompt.
use super::{Provider, Thread};
use dreaming_providers::process::codex_model_label;

pub(super) enum Reports {
    Relay,
    Direct(Option<Previous>),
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
