//! A completed conversation turn is not proof that its commands succeeded.
//! Only display the provider adapter's numbered Result headers for the last
//! direct turn. No guessing from shell output, the assistant, or older turns.
use super::*;

#[derive(Debug, PartialEq)]
enum Outcome {
    Succeeded,
    Failed,
    Unknown,
}

fn number<T: std::str::FromStr + ToString>(s: &str) -> Option<T> {
    let value: T = s.parse().ok()?;
    (value.to_string() == s).then_some(value)
}

// The command adapter issues 1..=1024 once per turn. See
// providers/src/process/codex/workspace.rs:Commands::item. A future format
// is still available in the transcript, but does not produce a summary.
fn parse(body: &str) -> Option<(usize, Outcome)> {
    let (header, _) = body[..body.floor_char_boundary(128)].split_once("\ncwd: ")?;
    if header.contains('\n') {
        return None;
    }
    let mut fields = header.split(" · ");
    let id: usize = number(fields.next()?.strip_prefix('#')?)?;
    if !(1..=1024).contains(&id) {
        return None;
    }
    let status = fields.next()?;
    let exit: Option<i32> = match fields.next()?.strip_prefix("exit ")? {
        "unknown" => None,
        code => Some(number(code)?),
    };
    let duration = fields.next()?;
    if fields.next().is_some()
        || (duration != "duration unknown" && number::<i64>(duration.strip_suffix(" ms")?)? < 0)
    {
        return None;
    }
    let kind = match (status, exit) {
        ("completed", Some(0)) => Outcome::Succeeded,
        ("failed", Some(0)) => Outcome::Unknown,
        ("failed", _) => Outcome::Failed,
        ("completed" | "unknown" | "declined" | "inProgress", _) => Outcome::Unknown,
        _ => return None,
    };
    Some((id, kind))
}

#[derive(Default)]
pub(crate) struct Report {
    succeeded: usize,
    failed: usize,
    unknown: usize,
    pub(crate) last_failure: Option<usize>,
}

impl Thread {
    pub(super) fn settled_workspace(&self) -> bool {
        self.provider == "codex"
            && self.mode == "workspace-write"
            && self.supervisor_for.is_none()
            && self.cockpit_pin.is_none()
            && !self.stopping
            && !self.turn_id.is_empty()
            && matches!(self.status.as_str(), "completed" | "failed" | "interrupted")
    }

    pub(crate) fn commands(&self) -> Option<Report> {
        if !self.settled_workspace() {
            return None;
        }
        let mut seen = [0u64; 16];
        let mut result = Report::default();
        // Native sends append exactly one user message at the start of
        // each turn. Without a boundary don't present incomplete counts.
        for (index, message) in self.messages.iter().enumerate().rev().take(2048) {
            if message.role == "user" {
                return (result.succeeded + result.failed + result.unknown > 0).then_some(result);
            }
            if message.role != "tool" {
                continue;
            }
            let Some(body) = message.text.strip_prefix("Result\n") else {
                continue;
            };
            let (id, outcome) = parse(body)?;
            let slot = &mut seen[(id - 1) / 64];
            let bit = 1u64 << ((id - 1) % 64);
            if *slot & bit != 0 {
                return None;
            }
            *slot |= bit;
            match outcome {
                Outcome::Succeeded => result.succeeded += 1,
                Outcome::Failed => {
                    result.failed += 1;
                    result.last_failure.get_or_insert(index);
                }
                Outcome::Unknown => result.unknown += 1,
            }
        }
        None
    }
}

impl Report {
    pub(super) fn view(&self, thread: &Thread) -> Html {
        html! {
            div #command-report {
                span { "Reported commands" }
                @if self.succeeded != 0 { span { (self.succeeded) " succeeded" } }
                @if self.failed != 0 { span.failure { (self.failed) " failed" } }
                @if self.unknown != 0 { span { (self.unknown) " uncertain" } }
                @if self.last_failure.is_some() {
                    button #chat-failure type="button" data-action="chat.failure" data-id=(thread.id) { "Show last failure" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn result(header: &str) -> String {
        format!("Result\n{header}\ncwd: .\nResponse body may say failed or passed.")
    }
    fn thread() -> Thread {
        serde_json::from_value(json!({"provider":"codex","mode":"workspace-write",
            "id":"a","turnId":"two","title":"work","status":"completed","stopping":false,
            "messages":[
                {"role":"user","text":"first"},
                {"role":"tool","text":result("#1 · failed · exit 1 · 10 ms")},
                {"role":"user","text":"again"},
                {"role":"assistant","text":result("#5 · failed · exit 1 · 10 ms")},
                {"role":"peer","text":result("#7 · failed · exit 1 · 10 ms")},
                {"role":"tool","text":format!("Output\n{}", result("#9 · failed · exit 1 · 10 ms"))},
                {"role":"tool","text":result("#10 · completed · exit 0 · 0 ms")},
                {"role":"tool","text":result("#1 · failed · exit 1 · 10 ms")},
                {"role":"tool","text":result("#4 · completed · exit unknown · duration unknown")},
                {"role":"tool","text":result("#8 · failed · exit -9 · 10 ms")},
                {"role":"tool","text":result("#1024 · completed · exit 0 · 4 ms")}]})).unwrap()
    }
    #[test]
    fn scope_and_boundary_prevent_stale_or_forged_outcomes() {
        let mut t = thread();
        let r = t.commands().unwrap();
        assert_eq!(
            (r.succeeded, r.failed, r.unknown, r.last_failure),
            (2, 2, 1, Some(9))
        );
        let ui = r.view(&t).into_string();
        assert!(!ui.contains("passed") && !ui.contains("test"));
        t.messages.truncate(6);
        assert!(t.commands().is_none(), "do not borrow from previous user");
        let mut t = thread();
        t.messages.drain(..3);
        assert!(t.commands().is_none(), "no boundary");
        let mut t = thread();
        t.messages.resize(
            2051,
            Message {
                role: "assistant".into(),
                text: "...".to_string().into(),
            },
        );
        assert!(t.commands().is_none(), "partial window");
        for status in ["running", "approval", "new"] {
            let mut t = thread();
            t.status = status.into();
            assert!(t.commands().is_none());
        }
        let mut t = thread();
        t.mode = "read-only".into();
        assert!(t.commands().is_none());
        let mut t = thread();
        t.supervisor_for = Some("m".into());
        assert!(t.commands().is_none());
        let mut t = thread();
        t.cockpit_pin = Some(json!({}));
        assert!(t.commands().is_none());
    }
    #[test]
    fn refuse_partial_or_duplicate_headers_and_contradictory_success() {
        for bad in [
            "#00 · failed · exit 1 · 1 ms",
            "#1025 · failed · exit 1 · 1 ms",
            "unknown · failed · exit 1 · 1 ms",
            "#1 · completed · exit 0 · 1 ms",
            "#3 · failed · exit 1 · -2 ms",
            "#5 · fake · exit 1 · 3 ms",
            "#6 · completed · exit 0 · 1 ms\nother",
            "x · #9 · failed · exit 0 · 2 ms",
        ] {
            let mut t = thread();
            t.messages.push(Message {
                role: "tool".into(),
                text: result(bad).into(),
            });
            assert!(t.commands().is_none(), "{bad}");
        }
        for header in [
            "#1 · completed · exit 27 · 1 ms",
            "#1 · failed · exit 0 · 1 ms",
            "#1 · unknown · exit 0 · 1 ms",
            "#1 · declined · exit unknown · duration unknown",
        ] {
            assert_eq!(
                parse(&format!("{header}\ncwd: .\n")),
                Some((1, Outcome::Unknown))
            );
        }
    }
}
