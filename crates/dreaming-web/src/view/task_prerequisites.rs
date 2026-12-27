//! Last-confirmed readback explanation of known outstanding prerequisites.
//! The same historical label is truthful after a revision hint, including
//! while the existing workspace status requests Refresh. Empty or absent
//! data never means the task is eligible to start.
use super::*;
use dreaming_ui_contract::TaskRow;
use std::collections::BTreeSet;

pub(super) fn visible(mission: &MissionRow) -> BTreeSet<&str> {
    if mission.status != "running"
        || !mission.tasks.iter().any(|task| {
            task.status == "pending" && !task.waiting_on_prerequisites.is_empty()
        })
    {
        return BTreeSet::new();
    }
    mission.tasks.iter().map(|task| task.id.as_str()).collect()
}

pub(super) fn row(task: &TaskRow, visible: &BTreeSet<&str>) -> Html {
    if task.status != "pending" {
        return html! {};
    }
    let mut known = task
        .waiting_on_prerequisites
        .iter()
        .filter(|id| id.as_str() != task.id.as_str() && visible.contains(&id.as_str()))
        .peekable();
    if known.peek().is_none() {
        return html! {};
    }
    html! {
        p.meta.task-prerequisites {
            "Last confirmed: waiting on prerequisite tasks: "
            @for (index, id) in known.enumerate() {
                @if index > 0 { ", " }
                bdi dir="auto" { (id) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> Workspace {
        Workspace {
            project_id: "fixture-project".into(),
            revision: 12,
            missions: vec![MissionRow {
                id: "mission".into(),
                objective: "Fixture".into(),
                status: "running".into(),
                tasks: vec![
                    TaskRow {
                        id: "z/<β>&".into(),
                        status: "reviewed".into(),
                        ..Default::default()
                    },
                    TaskRow {
                        id: "a".into(),
                        status: "running".into(),
                        ..Default::default()
                    },
                    TaskRow {
                        id: "dependent".into(),
                        status: "pending".into(),
                        waiting_on_prerequisites: vec![
                            "z/<β>&".into(),
                            "UNKNOWN_ID".into(),
                            "dependent".into(),
                            "a".into(),
                        ],
                        ..Default::default()
                    },
                    TaskRow {
                        id: "legacy-pending".into(),
                        status: "pending".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn check_label(s: &Session) {
        let w = s.data.as_ref().unwrap();
        let expected = concat!(
            "Last confirmed: waiting on prerequisite tasks: ",
            "<bdi dir=\"auto\">z/&lt;β&gt;&amp;</bdi>, <bdi dir=\"auto\">a</bdi>"
        );
        for rendered in [super::super::track(s), super::super::panel_content(s, w)] {
            let html = rendered.into_string();
            assert_eq!(html.matches("Last confirmed: waiting on prerequisite tasks:").count(), 1);
            assert!(html.contains(expected));
            assert!(!html.contains("UNKNOWN_ID"));
        }
    }

    #[test]
    fn mission_record_and_details_keep_last_confirmed_label_after_hint() {
        let mut s = Session::default();
        assert!(s.receive(workspace()));
        check_label(&s);
        assert!(s.hint("fixture-project", "13", "13"));
        assert!(s.start_stale);
        assert_eq!(s.pending_revision, Some(13));
        // A newly rendered stale snapshot has the same historical wording as
        // its previously mounted label. No live readiness claim is made.
        check_label(&s);
    }

    #[test]
    fn missing_and_nonrunning_projection_make_no_readiness_claim() {
        let mut s = Session::default();
        assert!(!super::super::track(&s).into_string().contains("task-prerequisites"));
        assert!(!super::super::panel_content(&s, &Workspace::default())
            .into_string()
            .contains("task-prerequisites"));
        assert!(s.receive(workspace()));
        let mission = s.mission().unwrap();
        let legacy = mission.tasks.last().unwrap();
        assert!(row(legacy, &visible(mission)).into_string().is_empty());
        s.data.as_mut().unwrap().missions[0].status = "stopped".into();
        assert!(!super::super::track(&s).into_string().contains("task-prerequisites"));
    }
}
