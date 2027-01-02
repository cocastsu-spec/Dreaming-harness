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

// The existing native plan admission limits are 32 tasks and 128 bytes
// per task ID. Bound only this new navigation affordance, never historical
// prerequisite labels (including unknown or legacy readbacks).
const MAX_TASKS: usize = 32;
const MAX_ID_BYTES: usize = 128;

pub(crate) fn navigation_mission(s: &Session) -> Option<&MissionRow> {
    let workspace = s.data.as_ref()?;
    let mission = s.mission()?;
    let mut ids = BTreeSet::new();
    (s.paired && s.ready && !s.drafting && !s.chat.open
        && !s.start_stale && s.pending_revision.is_none() && s.notice.is_none()
        && !workspace.project_id.trim().is_empty() && !mission.id.trim().is_empty()
        && workspace.missions.iter().filter(|row| row.id == mission.id).count() == 1
        && mission.status == "running" && mission.tasks.len() <= MAX_TASKS
        && mission.tasks.iter().all(|task| {
            !task.id.trim().is_empty() && task.id.len() <= MAX_ID_BYTES
                && !task.id.chars().any(char::is_control) && ids.insert(task.id.as_str())
        })).then_some(mission)
}

pub(crate) fn destinations(mission: &MissionRow, source: usize) -> Vec<usize> {
    let Some(task) = mission.tasks.get(source) else { return Vec::new(); };
    let waiting = &task.waiting_on_prerequisites;
    if mission.status != "running" || task.status != "pending"
        || mission.tasks.len() > MAX_TASKS || waiting.len() > MAX_TASKS
    {
        return Vec::new();
    }
    waiting.iter().filter_map(|id| {
        if id.len() > MAX_ID_BYTES || id == &task.id
            || waiting.iter().filter(|other| *other == id).count() != 1
        {
            return None;
        }
        let index = mission.tasks.iter().position(|target| {
            &target.id == id && (target.status != "accepted" || target.candidate.is_none())
        })?;
        Some(index)
    }).collect()
}

pub(super) fn navigation_controls(mission: &MissionRow, source: usize) -> Html {
    html! {
        @for target in destinations(mission, source) {
            button type="button" data-prerequisite-target=(target) disabled {
                span.context-note {
                    "Go to prerequisite task: " bdi dir="auto" { (mission.tasks[target].id) }
                }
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
    fn prerequisite_navigation_requires_exact_current_bounded_relation() {
        let mut s = Session::default();
        assert!(s.receive(workspace()));
        let current = navigation_mission(&s).unwrap();
        assert_eq!(destinations(current, 2), vec![0, 1]);
        assert!(destinations(current, 0).is_empty());
        assert!(destinations(current, 99).is_empty());
        let tasks = &mut s.data.as_mut().unwrap().missions[0].tasks;
        tasks[0].status = "accepted".into();
        assert_eq!(destinations(navigation_mission(&s).unwrap(), 2), vec![0, 1]);
        s.data.as_mut().unwrap().missions[0].tasks[0].candidate = Some("reported".into());
        assert_eq!(destinations(navigation_mission(&s).unwrap(), 2), vec![1]);
        let tasks = &mut s.data.as_mut().unwrap().missions[0].tasks;
        tasks[2].waiting_on_prerequisites.push("a".into());
        assert!(destinations(navigation_mission(&s).unwrap(), 2).is_empty());
        s.data.as_mut().unwrap().missions[0].tasks[2].waiting_on_prerequisites = vec!["a".into(); 33];
        assert!(destinations(navigation_mission(&s).unwrap(), 2).is_empty());
        for bad in ["a".to_owned(), " ".into(), "x".repeat(129), "bad\nID".into()] {
            s.data.as_mut().unwrap().missions[0].tasks[0].id = bad;
            assert!(navigation_mission(&s).is_none());
        }
        assert!(s.receive(workspace()));
        let duplicate = s.data.as_ref().unwrap().missions[0].clone();
        s.data.as_mut().unwrap().missions.push(duplicate);
        assert!(navigation_mission(&s).is_none());
        assert!(s.receive(workspace()));
        for i in 4..32 {
            s.data.as_mut().unwrap().missions[0].tasks.push(TaskRow {
                id: format!("extra-{i}"), ..Default::default()
            });
        }
        s.data.as_mut().unwrap().missions[0].tasks[0].id = "β".repeat(64);
        assert!(navigation_mission(&s).is_some());
        s.data.as_mut().unwrap().missions[0].tasks.push(TaskRow {
            id: "extra-32".into(), ..Default::default()
        });
        assert!(navigation_mission(&s).is_none());
        assert!(s.receive(workspace()));
        assert!(s.hint("fixture-project", "13", "13"));
        assert!(navigation_mission(&s).is_none());
    }

    #[test]
    fn prerequisite_navigation_controls_only_main_current_task_list() {
        let mut s = Session::default();
        assert!(s.receive(workspace()));
        check_label(&s);
        let w = s.data.as_ref().unwrap();
        let main = super::super::track(&s).into_string();
        assert_eq!(main.matches("data-prerequisite-target=").count(), 2);
        assert!(main.contains(r#"data-prerequisite-target="0" disabled"#));
        assert!(main.contains(r#"data-prerequisite-target="1" disabled"#));
        assert!(main.contains(r#"Go to prerequisite task: <bdi dir="auto">z/&lt;β&gt;&amp;</bdi>"#));
        assert!(!super::super::panel_content(&s, w).into_string().contains("data-prerequisite-target"));
        assert!(s.hint("fixture-project", "13", "13"));
        check_label(&s);
        let stale = super::super::track(&s).into_string();
        assert!(!stale.contains("data-prerequisite-target"));
        assert!(!stale.contains("mission-prerequisite-tasks"));
    }

    #[test]
    fn prerequisite_navigation_source_retires_old_mount_at_native_boundaries() {
        // Source wiring only; real native preflight/cancel and browser
        // focus/scroll require the actual supported application venue.
        let browser = include_str!("../browser.rs");
        let rebind = include_str!("../browser/rebind.rs");
        let leaf = include_str!("../browser/task_prerequisites.rs");
        let draw = browser.split_once("fn draw() {").unwrap().1
            .split_once("fn draw_retaining_conversation()").unwrap().0;
        assert!(draw.find("root.set_inner_html").unwrap() < draw.find("task_prerequisites::mount();").unwrap());
        assert_eq!(browser.matches("task_prerequisites::mount();").count(), 2);
        assert!(browser.contains("} else {\n        task_review_setup_mount();\n        task_prerequisites::mount();"));
        let sync = browser.split_once("fn mission_approval_sync()").unwrap().1
            .split_once("fn mission_approval_click(").unwrap().0;
        assert!(sync.find("task_prerequisites::sync();").unwrap() < sync.find("MissionApprovalNavNodes::current()").unwrap());
        let click = browser.split_once("on(\"click\",").unwrap().1;
        assert!(click.find("task_prerequisites::click(&ev, &target)").unwrap() < click.find("target.closest(\"button[data-action]\")").unwrap());
        assert_eq!(rebind.matches("task_prerequisites::retire();").count(), 2);
        let prepare = rebind.split_once("fn prepare()").unwrap().1.split_once("fn release()").unwrap().0;
        assert!(prepare.contains("let _ = root.set_attribute(\"inert\", \"\");\n            task_prerequisites::retire();"));
        let switching = rebind.split_once("fn before_switch()").unwrap().1.split_once("fn cancel_switch()").unwrap().0;
        assert!(switching.contains("task_review_setup_retire();\n        task_prerequisites::retire();"));
        for cancel in [
            rebind.split_once("fn release()").unwrap().1.split_once("fn committed()").unwrap().0,
            rebind.split_once("fn cancel_switch()").unwrap().1,
        ] {
            assert!(!cancel.contains("task_prerequisites::mount(") && !cancel.contains("task_prerequisites::sync("));
        }
        assert!(leaf.contains("if let Some(mount) = MOUNT.take() {\n        mount.disabled(true);"));
        let own = leaf.split_once("pub(super) fn sync()").unwrap().1.split_once("fn visible(").unwrap().0;
        assert!(own.contains("Some(false) => retire()") && !own.contains("MOUNT.replace("));
        assert!(leaf.contains("Mount::current(s).as_ref() == Some(self)"));
        assert!(leaf.contains("opts.set_prevent_scroll(true)") && !leaf.contains("scroll_into_view"));
        assert!(!leaf.contains("fetch(") && !leaf.contains("request(") && !leaf.contains("action("));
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
