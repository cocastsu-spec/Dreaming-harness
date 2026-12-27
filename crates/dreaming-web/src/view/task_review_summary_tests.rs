use super::panel_content;
use crate::{Panel, Session};
use dreaming_ui_contract::{MissionRow, ReviewRow, TaskRow, Workspace};

#[test]
fn inspector_reports_lead_acceptance_only_for_a_clean_accepted_pass() {
    let task = TaskRow {
        id: "task-with-review-history".into(),
        title: "Check formatting".into(),
        reviews: vec![
            ReviewRow {
                reviewer: "reviewer-accepted".into(),
                round: 1,
                decision: "pass".into(),
                accepted: true,
                ..Default::default()
            },
            ReviewRow {
                reviewer: "reviewer-only".into(),
                round: 2,
                decision: "pass".into(),
                ..Default::default()
            },
            ReviewRow {
                reviewer: "reviewer-with-reason".into(),
                round: 3,
                decision: "pass".into(),
                accepted: true,
                reason: Some("quota".into()),
                ..Default::default()
            },
            ReviewRow {
                reviewer: "reviewer-with-finding".into(),
                round: 4,
                decision: "pass".into(),
                accepted: true,
                finding: Some("Needs changes".into()),
                ..Default::default()
            },
            ReviewRow {
                reviewer: "reviewer-with-changes".into(),
                round: 5,
                decision: "request_changes".into(),
                accepted: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let workspace = Workspace {
        missions: vec![MissionRow {
            id: "mission-with-review-history".into(),
            tasks: vec![task],
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut session = Session::default();
    session.panel = Panel::Tasks;
    assert!(session.receive(workspace));

    let html = panel_content(&session, session.data.as_ref().unwrap()).into_string();
    let article = html
        .split("<article>")
        .skip(1)
        .filter_map(|part| part.split_once("</article>").map(|(row, _)| row))
        .find(|row| row.contains("task-with-review-history"))
        .expect("selected task's compact article");
    let summaries: Vec<_> = article
        .split("<small>")
        .skip(1)
        .map(|part| part.split_once("</small>").unwrap().0)
        .collect();
    assert_eq!(
        summaries.as_slice(),
        &[
            "reviewer-accepted · round 1 · pass · Lead accepted",
            "reviewer-only · round 2 · pass · Reviewer passed · no Lead acceptance confirmed",
            "reviewer-with-reason · round 3 · pass · Reviewer passed · no Lead acceptance confirmed",
            "reviewer-with-finding · round 4 · pass · Reviewer passed · no Lead acceptance confirmed",
            "reviewer-with-changes · round 5 · request_changes",
        ]
    );
    assert_eq!(article.matches("Lead accepted").count(), 1);
    assert!(!article.contains("data-action"));
}
