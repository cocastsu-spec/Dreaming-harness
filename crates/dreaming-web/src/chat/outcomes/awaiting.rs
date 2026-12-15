//! Local links into a live turn, not a process monitor. A command start with
//! no matching result in this readback is the only fact we can report.
use super::*;

const VISIBLE: usize = 8;

struct Link {
    number: usize,
    row: usize,
}

fn unresolved(t: &Thread) -> Option<Vec<Link>> {
    let start = t
        .messages
        .iter()
        .enumerate()
        .rev()
        .take(2048)
        .find(|(_, m)| m.role == "user")?
        .0;
    let mut starts = Vec::new();
    for (index, m) in t.messages.iter().enumerate().skip(start + 1) {
        if m.role != "tool" {
            continue;
        }
        if let Some(raw) = m.text.strip_prefix("Command\n") {
            if raw.len() > 1024 || starts.len() >= 1024 {
                return None;
            }
            let (key, body) = raw.strip_prefix('#')?.split_once(" · ")?;
            let id: usize = number(key)?;
            let (command, cwd) = body.split_once("\ncwd: ")?;
            if id != starts.len() + 1
                || command.len() > 512
                || [command, cwd]
                    .iter()
                    .any(|s| s.trim().is_empty() || s.chars().any(char::is_control))
            {
                return None;
            }
            starts.push(Some(Link {
                number: id,
                row: index,
            }));
        } else if let Some(raw) = m.text.strip_prefix("Result\n") {
            let (id, _) = parse(raw)?;
            // Completion-only, duplicate and out-of-order receipts can’t
            // identify a unique live list. Leave only the raw activity.
            starts.get_mut(id - 1)?.take()?;
        } else if matches!(m.text.as_str(), "Command" | "Result") {
            return None;
        }
    }
    Some(starts.into_iter().flatten().collect())
}

fn eligible<'a>(chat: &'a Chat, w: &Workspace) -> Option<&'a Thread> {
    let t = chat.thread()?;
    (chat.open
        && chat.edits_available()
        && !w.project_id.is_empty()
        && chat.snapshot.as_ref()?.project_id == w.project_id
        && !t.id.is_empty()
        && !t.turn_id.is_empty()
        && t.mode == "workspace-write"
        && t.status == "running"
        && !t.stopping
        && t.approval.is_none())
    .then_some(t)
}

fn pending<'a>(chat: &'a Chat, w: &Workspace) -> Option<(&'a Thread, Vec<Link>)> {
    if chat.pending || chat.error.is_some() {
        return None;
    }
    let t = eligible(chat, w)?;
    let links = unresolved(t)?;
    (!links.is_empty()).then_some((t, links))
}

fn key(t: &Thread, link: &Link) -> String {
    format!("{}:{}:{}:{}", t.id, t.turn_id, link.number, link.row)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn resolve(chat: &Chat, w: &Workspace, id: &str) -> Option<(usize, usize)> {
    let (t, links) = pending(chat, w)?;
    let link = links.iter().take(VISIBLE).find(|link| key(t, link) == id)?;
    Some((link.row, t.messages.len()))
}

pub(crate) fn content(chat: &Chat, w: &Workspace) -> Html {
    html! {
        @if let Some((t,links))=pending(chat,w) {
            span { "Waiting for a reported result" }
            @for link in links.iter().take(VISIBLE) {
                button type="button" data-action="chat.awaiting" data-id=(key(t,link))
                    aria-label=(format!("Show command #{}", link.number)) aria-controls="feed" {
                    "#" (link.number)
                }
            }
            @if links.len()>VISIBLE { span { "+" (links.len()-VISIBLE) " more" } }
        }
    }
}

pub(crate) fn view(chat: &Chat, w: &Workspace) -> Html {
    html! {
        @if eligible(chat,w).is_some() {
            div #awaiting-commands { (content(chat,w)) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "Command\n#1 · check totals β\ncwd: .";
    const B: &str = "Command\n#2 · check labels\ncwd: .";
    const DONE: &str = "Result\n#2 · completed · exit 0 · 32 ms\ncwd: .";
    fn fixture(rows: &[&str]) -> (Chat, Workspace) {
        let mut chat = Chat {
            open: true,
            selected: Some("t".into()),
            ..Chat::default()
        };
        let mut s: Snapshot = serde_json::from_value(json!({
            "projectId":"p","workspaceWriteAvailable":true,
            "providers":[{"provider":"codex","available":true,"detail":"local"}],
            "threads":[{"id":"t","turnId":"now","title":"source","stopping":false,
            "provider":"codex","status":"running","messages":[],"mode":"workspace-write"}]
        }))
        .unwrap();
        s.local = true;
        s.threads[0].messages = rows
            .iter()
            .map(|r| Message {
                role: if *r == "request" { "user" } else { "tool" }.into(),
                text: r.to_string().into(),
            })
            .collect();
        chat.snapshot = Some(s);
        (
            chat,
            Workspace {
                project_id: "p".into(),
                ..Default::default()
            },
        )
    }
    #[test]
    fn live_interleaved_retire_only_the_result_and_drop_stale_link() {
        let (mut c, w) = fixture(&[
            A,
            "request",
            A,
            B,
            "Output\nResult\n#1 · completed · exit 0 · 2 ms\ncwd: .",
        ]);
        assert_eq!(resolve(&c, &w, "t:now:1:2"), Some((2, 5)));
        assert_eq!(resolve(&c, &w, "t:now:2:3"), Some((3, 5)));
        assert!(!view(&c, &w).into_string().contains("totals"));
        c.snapshot.as_mut().unwrap().threads[0]
            .messages
            .push(Message {
                role: "tool".into(),
                text: DONE.to_owned().into(),
            });
        assert_eq!(resolve(&c, &w, "t:now:2:3"), None);
        assert_eq!(resolve(&c, &w, "t:now:1:2"), Some((2, 6)));
        c.snapshot.as_mut().unwrap().threads[0].turn_id = "later".into();
        assert_eq!(resolve(&c, &w, "t:now:1:2"), None);
    }
    #[test]
    fn ambiguous_receipts_never_offer_a_guess() {
        for rows in [
            &[A, B][..],
            &["request", A, A],
            &["request", B],
            &["request", A, DONE, B],
            &["request", A, B, DONE, DONE],
            &["request", A, "Command\n#02 · value\ncwd: ."],
            &["request", A, "Result\n#1 · unknown"],
            &["request", A, "Command\n#2 · value\ncwd: "],
            &["request", A, "request"],
        ] {
            let (c, w) = fixture(rows);
            assert!(pending(&c, &w).is_none());
        }
    }
    #[test]
    fn never_offer_an_old_or_unavailable_scope() {
        for i in 0..12 {
            let (mut c, mut w) = fixture(&["request", A]);
            let s = c.snapshot.as_mut().unwrap();
            let t = &mut s.threads[0];
            match i {
                0 => s.local = false,
                1 => s.workspace_write_available = false,
                2 => w.project_id = "other".into(),
                3 => t.mode = "read-only".into(),
                4 => t.status = "completed".into(),
                5 => t.stopping = true,
                6 => t.cockpit_pin = Some(json!({})),
                7 => t.supervisor_for = Some("x".into()),
                8 => c.error = Some("stale".into()),
                9 => c.pending = true,
                10 => t.status = "approval".into(),
                _ => s.providers[0].available = false,
            }
            assert!(pending(&c, &w).is_none());
        }
    }
}
