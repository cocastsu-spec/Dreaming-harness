use super::panel_content;
use crate::{Panel, Session};
use dreaming_ui_contract::{MissionRow, TaskRow, Workspace};

fn task(id: &str) -> TaskRow {
    TaskRow {
        id: id.into(),
        title: "Check formatting".into(),
        owner: Some("Engineer A".into()),
        status: "pending".into(),
        ..Default::default()
    }
}

#[test]
fn inspector_distinguishes_same_title_tasks_only_in_the_selected_mission() {
    let workspace = Workspace {
        missions: vec![
            MissionRow {
                id: "mission-a".into(),
                tasks: vec![task("task-a1"), task("task-a2")],
                ..Default::default()
            },
            MissionRow {
                id: "mission-b".into(),
                tasks: vec![task("task-b1")],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut session = Session::default();
    session.panel = Panel::Tasks;
    assert!(session.receive(workspace));

    for (mission, expected, excluded) in [
        ("mission-a", &["task-a1", "task-a2"][..], &["task-b1"][..]),
        ("mission-b", &["task-b1"][..], &["task-a1", "task-a2"][..]),
    ] {
        session.selected = Some(mission.into());
        let html = panel_content(&session, session.data.as_ref().unwrap()).into_string();
        let rows: Vec<_> = html
            .split("<article>")
            .skip(1)
            .filter_map(|part| part.split_once("</article>").map(|(row, _)| row))
            .filter(|row| row.contains("Check formatting"))
            .collect();
        assert_eq!(rows.len(), expected.len());
        for (row, id) in rows.iter().zip(expected) {
            assert!(row.contains("Engineer A") && row.contains("pending"));
            assert!(row.contains("Task ID: ") && row.contains(&format!(">{id}<")));
            assert_eq!(row.matches("Task ID: ").count(), 1);
        }
        for &other in excluded {
            assert!(!html.contains(other));
        }
    }
}
