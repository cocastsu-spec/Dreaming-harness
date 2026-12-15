//! A temporary, provider-reported checklist. Status only: never instructions,
//! host progress, confirmation, a navigation target, or an approval.
use super::*;

pub(crate) struct Display {
    pub(crate) label: String,
    pub(crate) steps: Html,
}

fn live(chat: &Chat, w: &Workspace) -> Option<&'static str> {
    let t = chat.thread()?;
    (chat.open
        && matches!(t.mode.as_str(), "read-only" | "workspace-write")
        && chat.snapshot.as_ref()?.project_id == w.project_id
        && t.provider == "codex"
        && t.cockpit_pin.is_none()
        && t.supervisor_for.is_none()
        && !t.turn_id.is_empty()
        && t.status == "running"
        && !t.stopping
        && t.approval.is_none())
    .then_some("Codex")
}

pub(crate) fn display(chat: &Chat, w: &Workspace) -> Option<Display> {
    if chat.error.is_some() {
        return None;
    }
    let source = live(chat, w)?;
    let t = chat.thread()?;
    let report = t.reported_plan.as_ref()?;
    if report["turnId"] != t.turn_id {
        return None;
    }
    let rows = report["steps"]
        .as_array()
        .filter(|v| (1..=20).contains(&v.len()))?;
    let mut complete = 0;
    let mut shown = Vec::with_capacity(rows.len());
    for row in rows {
        let step = row["step"].as_str()?.trim();
        if step.is_empty() || step.len() > 512 {
            return None;
        }
        let state = match row["status"].as_str()? {
            "pending" => "Pending",
            "inProgress" => "In progress",
            "completed" => {
                complete += 1;
                "Done"
            }
            _ => return None,
        };
        shown.push((state, approval::visible(step)));
    }
    Some(Display {
        label: format!("{source} plan · {complete} of {} reported done", rows.len()),
        steps: html! {
            @for (state,text) in shown {
                li { span { (state) } bdi { (text) } }
            }
        },
    })
}

/// A report about the current request, never a retry button or delivery promise.
pub(crate) fn retry(chat: &Chat, w: &Workspace) -> Option<&'static str> {
    live(chat, w)?;
    let t = chat.thread()?;
    (t.retry_reported
        && !chat.pending
        && chat.error.is_none()
        && chat.provider()?.available
        && (t.mode == "read-only" || chat.edits_available()))
    .then_some("Codex says it will retry.")
}

pub(super) fn view(chat: &Chat, w: &Workspace) -> Html {
    if live(chat, w).is_none() {
        return html! {};
    }
    let info = display(chat, w);
    html! {
        small #reported-retry role="status" { (retry(chat, w).unwrap_or_default()) }
        details #reported-plan .identities hidden[info.is_none()] {
            summary #reported-plan-label aria-live="polite" {
                @if let Some(report)=&info { (report.label) }
            }
            ol #reported-plan-steps {
                @if let Some(report)=info { (report.steps) }
            }
            small { "Live updates from Codex, not verified results or requests for approval." }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_notice_requires_current_direct_available_turn() {
        for i in 0..12 {
            let (mut c, mut w) = active();
            let s = c.snapshot.as_mut().unwrap();
            s.providers.push(Provider {
                provider: "codex".into(),
                available: true,
                detail: "local".into(),
            });
            let t = &mut s.threads[0];
            t.retry_reported = true;
            match i {
                0 => {}
                1 => t.status = "completed".into(),
                2 => t.stopping = true,
                3 => t.status = "approval".into(),
                4 => t.cockpit_pin = Some(json!({})),
                5 => t.supervisor_for = Some("other".into()),
                6 => w.project_id = "another".into(),
                7 => s.providers[0].available = false,
                8 => c.pending = true,
                9 => c.error = Some("stale".into()),
                10 => t.mode = "workspace-write".into(),
                _ => t.retry_reported = false,
            }
            assert_eq!(retry(&c, &w).is_some(), i == 0);
        }
    }

    fn active() -> (Chat, Workspace) {
        let c = Chat {
            open: true,
            selected: Some("thread".into()),
            snapshot: Some(
                serde_json::from_value(json!({
                    "projectId":"p","providers":[],"threads":[{"id":"thread","turnId":"new",
                        "provider":"codex","mode":"read-only","status":"running","title":"example","stopping":false,
                        "messages":[],"reportedPlan":{"turnId":"new","steps":[
                            {"status":"completed","step":"<b>Review β</b>"},
                            {"status":"inProgress","step":"Check totals","extra":"PRIVATE"}
                        ]}}]
                }))
                .unwrap(),
            ),
            ..Default::default()
        };
        (
            c,
            Workspace {
                project_id: "p".into(),
                ..Default::default()
            },
        )
    }

    #[test]
    fn plain_live_steps_are_separate_from_commands_and_stop() {
        let (c, w) = active();
        let text = view(&c, &w).into_string();
        assert!(
            text.contains("1 of 2 reported done") && text.contains("&lt;b&gt;Review β&lt;/b&gt;")
        );
        assert!(!text.contains("PRIVATE") && !text.contains("data-action"));
        assert!(controls(&c, &w).into_string().contains("chat.interrupt"));
    }

    #[test]
    fn suppress_wrong_turn_or_non_live_data() {
        let (mut c, w) = active();
        for change in [
            (|t: &mut Thread| t.turn_id = "old".into()) as fn(&mut Thread),
            |t| t.stopping = true,
            |t| t.mode = "unknown".into(),
            |t| t.provider = "claude".into(),
            |t| t.status = "interrupted".into(),
            |t| t.status = "completed".into(),
            |t| t.cockpit_pin = Some(json!({})),
            |t| t.supervisor_for = Some("x".into()),
            |t| {
                t.approval = Some(Approval {
                    id: "a".into(),
                    description: "not a plan".into(),
                })
            },
            |t| t.reported_plan.as_mut().unwrap()["steps"][1]["status"] = json!("guess"),
        ] {
            change(&mut c.snapshot.as_mut().unwrap().threads[0]);
            assert!(display(&c, &w).is_none());
            c = active().0;
        }
        assert!(display(&c, &Workspace::default()).is_none());
        c.error = Some("uncertain".into());
        assert!(display(&c, &w).is_none());
    }
}
