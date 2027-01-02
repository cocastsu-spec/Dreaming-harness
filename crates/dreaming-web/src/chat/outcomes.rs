//! A completed conversation turn is not proof that its commands succeeded.
//! Only display the provider adapter's numbered Result headers for the last
//! direct turn. No guessing from shell output, the assistant, or older turns.
use super::*;
pub(crate) mod awaiting;
#[cfg(any(target_arch = "wasm32", test))]
mod evidence;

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
    unknown: usize,
    // One position from the existing bounded scan, not a second index.
    pub(crate) latest_result: Option<usize>,
    // Newest result first. Store only positions from the validated turn
    // (at most 1024); ordinary success-only reports allocate nothing.
    pub(crate) failures: Vec<usize>,
}

impl Thread {
    pub(crate) const LATEST_RESULT_CAPTION: &'static str = "Show latest result";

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
        self.commands_with(None)
    }

    // The ordinary control render retains only failure positions and the
    // newest complete target, as before. Collect additional Rc witnesses
    // only after an explicit result-reading action.
    fn commands_with(
        &self,
        mut complete: Option<&mut Vec<(usize, usize, Rc<String>)>>,
    ) -> Option<Report> {
        if !self.settled_workspace() {
            return None;
        }
        let mut seen = [0u64; 16];
        let mut result = Report::default();
        // Native sends append exactly one user message at the start of
        // each turn. Without a boundary don't present incomplete counts.
        for (index, message) in self.messages.iter().enumerate().rev().take(2048) {
            if message.role == "user" {
                return (result.succeeded + result.failures.len() + result.unknown > 0)
                    .then_some(result);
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
            let newest = result.succeeded == 0 && result.unknown == 0 && result.failures.is_empty();
            if newest || complete.is_some() {
                // Complete means the retained record passed the existing
                // byte/truncation check, not that the command succeeded.
                let raw = message.text.as_str();
                let retained = raw.len() <= 32_768 + "Result\n".len()
                    && !raw.ends_with("\n[truncated]");
                if newest {
                    // Never substitute an older record for the newest.
                    result.latest_result = retained.then_some(index);
                }
                if retained {
                    if let Some(rows) = complete.as_deref_mut() {
                        rows.push((index, id, Rc::clone(&message.text)));
                    }
                }
            }
            match outcome {
                Outcome::Succeeded => result.succeeded += 1,
                Outcome::Failed => result.failures.push(index),
                Outcome::Unknown => result.unknown += 1,
            }
        }
        None
    }
    // Only the accepted same-turn, suffix-only readback needs this extra
    // comparison. An unchanged ordinary render retains the old bounded scan.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn latest_result_changed(&self, previous: &Self) -> bool {
        if self.id != previous.id || self.turn_id != previous.turn_id {
            return false;
        }
        fn witness(t: &Thread) -> Option<(usize, &Rc<String>)> {
            if t.approval.is_some() {
                return None;
            }
            let index = t.commands()?.latest_result?;
            Some((index, &t.messages.get(index)?.text))
        }
        match (witness(previous), witness(self)) {
            (None, None) => false,
            (Some((a, old)), Some((b, new))) => a != b || !Rc::ptr_eq(old, new),
            _ => true,
        }
    }

    // The normal report and a narrowly reconciled readback use identical
    // markup. The inert marker retains the scope needed for a later
    // complete correction; it is not an alternative receipt selector.
    pub(crate) fn latest_result_opener(&self, report: Option<&Report>) -> Html {
        html! {
            @if self.approval.is_none() {
                @if report.is_some_and(|r| r.latest_result.is_some()) {
                    button #chat-command-result type="button" data-action="chat.command-result"
                        data-id=(self.turn_id) data-result-thread=(self.id)
                        aria-controls="feed" { (Self::LATEST_RESULT_CAPTION) }
                } @else {
                    span #chat-command-result-unavailable data-id=(self.turn_id)
                        data-result-thread=(self.id) {
                        "Latest result could not be confirmed as complete. The latest-result link is unavailable."
                    }
                }
            }
        }
    }

    /// One transient browse set for the exact last ordinary settled turn.
    /// Retain pointers, not another copy of command output. The newest
    /// result must itself be complete: the existing latest-link exclusion
    /// must never become an implicit fallback to an older record.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn complete_results(&self) -> Option<(Vec<(usize, usize, Rc<String>)>, usize)> {
        if self.id.is_empty() || self.approval.is_some() {
            return None;
        }
        let mut rows = Vec::new();
        let report = self.commands_with(Some(&mut rows))?;
        if rows.first().map(|row| row.0) != Some(report.latest_result?) {
            return None;
        }
        let omitted = (report.succeeded + report.failures.len() + report.unknown)
            .checked_sub(rows.len())?;
        Some((rows, omitted))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn complete_results_match(
        &self,
        thread: &str,
        turn: &str,
        rows: &[(usize, usize, Rc<String>)],
        omitted: usize,
    ) -> bool {
        self.id == thread && self.turn_id == turn
            && self.complete_results().is_some_and(|(now, skipped)| {
                skipped == omitted && now.len() == rows.len()
                    && now.iter().zip(rows).all(|(a,b)| {
                        a.0 == b.0 && a.1 == b.1 && Rc::ptr_eq(&a.2,&b.2)
                    })
            })
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn complete_result_controls(
        &self,
        offset: usize,
        rows: &[(usize, usize, Rc<String>)],
        omitted: usize,
    ) -> Option<Html> {
        let (_, command, _) = rows.get(offset)?;
        if rows.len() == 1 && omitted == 0 {
            return None;
        }
        Some(html! {
            div #command-result-nav role="group" aria-label="Browse retained complete results" {
                span role="status" {
                    "Complete result " (rows.len()-offset) " of " (rows.len())
                    " · command #" (command)
                }
                " "
                button #command-result-previous type="button" aria-label="Previous complete result"
                    data-action="chat.previous-result" data-id=(self.turn_id)
                    disabled[offset+1==rows.len()] { "Previous" }
                " "
                button #command-result-next type="button" aria-label="Next complete result"
                    data-action="chat.next-result" data-id=(self.turn_id) disabled[offset==0] { "Next" }
                @if omitted != 0 {
                    small { " · " (omitted) " incomplete result record(s) excluded from browsing; see the transcript." }
                }
            }
        })
    }

    /// Build the reading controls for one explicit jump, never for live
    /// updates. Offsets count actual failures only, not raw tool events.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn failure_review(&self, offset: usize) -> Option<Html> {
        if self.approval.is_some() {
            return None;
        }
        let positions = self.commands()?.failures;
        let target = *positions.get(offset)?;
        let total = positions.len();
        Some(html! {
            @if total>1 {
                div #failure-nav role="group" aria-label="Reported failures in this turn" {
                    span role="status" { "Failure " (total-offset) " of " (total) }
                    button type="button" aria-label="Previous failure" data-action="chat.previous-failure"
                        data-id=(self.turn_id) disabled[offset+1==total] { "Previous" }
                    button type="button" aria-label="Next failure" data-action="chat.next-failure"
                        data-id=(self.turn_id) disabled[offset==0] { "Next" }
                }
            }
            @if let Some(origin)=self.failure_origin(target) { (origin) }
        })
    }

    /// A receipt can be separated from its command by many other messages.
    /// Never use "nearest command": numbers are local to a single turn, and
    /// a completion can be observed without a corresponding start.
    #[cfg(any(target_arch = "wasm32", test))]
    fn failure_command(&self, index: usize) -> Option<(usize, &str)> {
        if self.approval.is_some() {
            return None;
        }
        let result = self.messages.get(index)?.text.strip_prefix("Result\n")?;
        let (id, Outcome::Failed) = parse(result)? else {
            return None;
        };
        let mut command = None;
        for (i, m) in self.messages.iter().enumerate().rev().take(2048) {
            if m.role == "user" {
                break;
            }
            if m.role != "tool" {
                continue;
            }
            let Some(raw) = m.text.strip_prefix("Command\n") else {
                continue;
            };
            // Check only the bounded header of other starts. A malformed
            // identifier cannot disambiguate which item the result belongs to.
            let (label, _) = raw[..raw.floor_char_boundary(20)].split_once(" · ")?;
            let n: usize = number(label.strip_prefix('#')?)?;
            if !(1..=1024).contains(&n) {
                return None;
            }
            if id != n {
                continue;
            }
            if command.is_some() || i >= index || raw.len() > 1024 {
                return None;
            }
            let (_, body) = raw.split_once(" · ")?;
            let (value, cwd) = body.split_once("\ncwd: ")?;
            if value.trim().is_empty()
                || value.len() > 512
                || value.chars().any(char::is_control)
                || cwd.trim().is_empty()
                || cwd.chars().any(char::is_control)
            {
                return None;
            }
            command = Some(value);
        }
        Some((id, command?))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn failure_origin(&self, index: usize) -> Option<Html> {
        let (id, command) = self.failure_command(index)?;
        let text = approval::visible(command);
        Some(html! {
            div #failure-origin {
                strong { "Reported command #" (id) }
                samp tabindex="0" dir="ltr" { (text) }
            }
        })
    }
}

impl Report {
    pub(super) fn view(&self, thread: &Thread) -> Html {
        html! {
            div #command-report role="group" aria-label="Reported commands in this turn" {
                span { "Reported commands" }
                @if self.succeeded != 0 { span { (self.succeeded) " succeeded" } }
                @if !self.failures.is_empty() { span.failure { (self.failures.len()) " failed" } }
                @if self.unknown != 0 { span { (self.unknown) " uncertain" } }
                (thread.latest_result_opener(Some(self)))
                @if !self.failures.is_empty() {
                    button #chat-failure type="button" data-action="chat.failure" data-id=(thread.turn_id) { "Show last failure" }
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
    fn explicit_failure_origin_uses_only_the_matching_preceding_tool() {
        let mut t = thread();
        let start = |role: &str, body: &str| Message {
            role: role.into(),
            text: format!("Command\n{body}").into(),
        };
        t.messages.insert(
            3,
            start(
                "tool",
                "#8 · cargo test -- '<mark>β</mark>\u{202e}'\ncwd: .",
            ),
        );
        t.messages
            .insert(4, start("assistant", "#8 · spoofed\ncwd: ."));
        t.messages
            .insert(5, start("tool", "#100 · unrelated\ncwd: ."));
        t.messages.insert(0, start("tool", "#8 · old turn\ncwd: ."));
        let display = t
            .failure_origin(t.commands().unwrap().failures[0])
            .unwrap()
            .into_string();
        assert!(display.contains("Reported command #8") && display.contains("cargo test"));
        assert!(display.contains("&lt;mark&gt;β") && display.contains("\\u{202e}"));
        for wrong in [
            "<mark>",
            "spoofed",
            "unrelated",
            "old turn",
            "<button",
            "data-action",
            "\u{202e}",
        ] {
            assert!(!display.contains(wrong), "{wrong}");
        }
        t.messages.push(start("tool", "#8 · duplicate\ncwd: ."));
        assert!(t
            .failure_origin(t.commands().unwrap().failures[0])
            .is_none());
        t.messages.remove(4);
        assert!(
            t.failure_origin(t.commands().unwrap().failures[0])
                .is_none(),
            "a start after a result"
        );
        t.messages.pop();
        assert!(
            t.failure_origin(t.commands().unwrap().failures[0])
                .is_none(),
            "missing in this turn"
        );
    }

    #[test]
    fn untrustworthy_command_starts_do_not_produce_an_excerpt() {
        for invalid in [
            "#8 · \ncwd: .",
            "#08 · bad\ncwd: .",
            "#8 · cut",
            "#8 · cat\ncwd: .\n[truncated]",
            "#8 · hidden\nmore\ncwd: .",
            "unknown · abc\ncwd: .",
            "#8 · text\ncwd: ",
            &format!("#8 · {}\ncwd: .", "β".repeat(257)),
        ] {
            let mut t = thread();
            t.messages.insert(
                3,
                Message {
                    role: "tool".into(),
                    text: format!("Command\n{invalid}").into(),
                },
            );
            assert!(t
                .failure_origin(t.commands().unwrap().failures[0])
                .is_none());
            assert_eq!(t.commands().unwrap().failures.len(), 2);
        }
    }
    #[test]
    fn move_only_between_verified_failures_in_terminal_receipt_order() {
        let mut t = thread();
        t.messages.insert(
            3,
            Message {
                role: "tool".into(),
                text: "Command\n#1 · first change\ncwd: .".to_owned().into(),
            },
        );
        t.messages.insert(
            3,
            Message {
                role: "tool".into(),
                text: "Command\n#8 · next change\ncwd: .".to_owned().into(),
            },
        );
        let r = t.commands().unwrap();
        assert_eq!(r.failures, [11, 9]);
        let first = t.failure_review(1).unwrap().into_string();
        let last = t.failure_review(0).unwrap().into_string();
        assert!(first.contains("Failure 1 of 2") && first.contains("first change"));
        assert!(last.contains("Failure 2 of 2") && last.contains("next change"));
        assert!(!first.contains("next change") && !last.contains("first change"));
        for offset in [2, usize::MAX] {
            assert!(t.failure_review(offset).is_none());
        }
        t.messages.push(Message {
            role: "tool".into(),
            text: result("#1 · failed · exit 1 · 10 ms").into(),
        });
        assert!(
            t.failure_review(1).is_none(),
            "ambiguous number invalidates the set"
        );
        t.messages.pop();
        t.messages.push(Message {
            role: "user".into(),
            text: "new".to_owned().into(),
        });
        assert!(
            t.failure_review(0).is_none(),
            "no jump across a user boundary"
        );
    }

    #[test]
    fn newest_actual_result_is_a_local_target_even_if_no_failure() {
        let mut t = thread();
        let r = t.commands().unwrap();
        assert_eq!(r.latest_result, Some(10));
        assert!(r.view(&t).into_string().contains("Show latest result"));
        t.messages = vec![
            Message {
                role: "user".into(),
                text: "new turn".to_owned().into(),
            },
            Message {
                role: "tool".into(),
                text: result("#1 · completed · exit 0 · 1 ms").into(),
            },
            Message {
                role: "assistant".into(),
                text: result("#2 · failed · exit 1 · 2 ms").into(),
            },
        ];
        let r = t.commands().unwrap();
        assert_eq!(r.latest_result, Some(1));
        assert!(r.failures.is_empty());
        assert!(!r.view(&t).into_string().contains("Show last failure"));
        t.messages.push(Message {
            role: "tool".into(),
            text: result("#2 · unknown · exit unknown · duration unknown").into(),
        });
        assert_eq!(t.commands().unwrap().latest_result, Some(3));
        t.messages.last_mut().unwrap().text = format!(
            "{}\n[truncated]",
            result("#2 · unknown · exit unknown · duration unknown"),
        )
        .into();
        let r = t.commands().unwrap();
        assert!(r.latest_result.is_none());
        assert!(!r.view(&t).into_string().contains("Show latest result"));
        t.messages.last_mut().unwrap().text = result("#1 · failed · exit 1 · 10 ms").into();
        assert!(t.commands().is_none(), "duplicate number fails closed");
    }

    #[test]
    fn latest_result_link_explains_incomplete_receipt_without_falling_back() {
        let mut t = thread();
        let complete = result("#1024 · completed · exit 0 · 4 ms");
        let notice = "Latest result could not be confirmed as complete.";
        let original = t.commands().unwrap();
        assert_eq!(original.latest_result, Some(10));
        let html = original.view(&t).into_string();
        assert!(html.contains("Show latest result"));
        assert!(!html.contains(notice));

        for raw in [
            format!("{complete}\n[truncated]"),
            format!("{complete}\n{}", "x".repeat(32_769)),
        ] {
            // An older complete result is still present in this turn.
            t.messages.last_mut().unwrap().text = raw.into();
            let report = t.commands().unwrap();
            assert!(report.latest_result.is_none());
            assert_eq!(
                (report.succeeded, &report.failures, report.unknown),
                (original.succeeded, &original.failures, original.unknown)
            );
            let html = report.view(&t).into_string();
            assert!(html.contains(notice));
            assert!(html.contains("The latest-result link is unavailable."));
            assert!(!html.contains("Show latest result"));
            assert!(!html.contains("chat.command-result"));
            assert!(html.contains("Show last failure"));

            t.approval = Some(Approval {
                id: "pending".into(),
                description: "fixture".into(),
            });
            let gated = report.view(&t).into_string();
            assert!(!gated.contains(notice));
            assert!(!gated.contains("chat.command-result"));
            t.approval = None;
        }

        t.messages.last_mut().unwrap().text = complete.into();
        t.approval = Some(Approval {
            id: "pending".into(),
            description: "fixture".into(),
        });
        let report = t.commands().unwrap();
        assert_eq!(report.latest_result, Some(10));
        let gated = report.view(&t).into_string();
        assert!(!gated.contains(notice));
        assert!(!gated.contains("chat.command-result"));
    }

    #[test]
    fn browse_complete_results_keeps_actual_last_turn_order_and_borrowed_receipts() {
        let t = thread();
        let (rows, omitted) = t.complete_results().unwrap();
        assert_eq!(omitted, 0);
        assert_eq!(rows.iter().map(|r| (r.0,r.1)).collect::<Vec<_>>(),
            [(10,1024),(9,8),(8,4),(7,1),(6,10)]);
        for (index,_,raw) in &rows {
            assert!(Rc::ptr_eq(raw,&t.messages[*index].text));
        }
        let first=t.complete_result_controls(0,&rows,omitted).unwrap().into_string();
        assert!(first.contains("Complete result 5 of 5 · command #1024"));
        assert!(first.contains("Next complete result") && first.contains("disabled"));
        let uncertain=t.complete_result_controls(2,&rows,omitted).unwrap().into_string();
        assert!(uncertain.contains("Complete result 3 of 5 · command #4"));
        let oldest=t.complete_result_controls(4,&rows,omitted).unwrap().into_string();
        assert!(oldest.contains("Complete result 1 of 5 · command #10"));
        for html in [first,uncertain,oldest] {
            assert!(!html.contains("Response body") && !html.contains("cwd:"));
        }
        assert!(t.complete_result_controls(rows.len(),&rows,omitted).is_none());
        assert!(t.complete_result_controls(usize::MAX,&rows,omitted).is_none());
        assert_eq!(t.commands().unwrap().latest_result,Some(10));
    }

    #[test]
    fn browse_complete_results_excludes_older_incomplete_without_newest_fallback() {
        let mut t=thread();
        let original=t.commands().unwrap();
        t.messages[7].text=format!("{}\n[truncated]",t.messages[7].text).into();
        t.messages[8].text=format!("{}\n{}",t.messages[8].text,"x".repeat(32_769)).into();
        let (rows, omitted)=t.complete_results().unwrap();
        assert_eq!(omitted,2);
        assert_eq!(rows.iter().map(|r|r.1).collect::<Vec<_>>(),[1024,8,10]);
        let html=t.complete_result_controls(1,&rows,omitted).unwrap().into_string();
        assert!(html.contains("Complete result 2 of 3 · command #8"));
        assert!(html.contains("2 incomplete result record(s) excluded from browsing"));
        let observed=t.commands().unwrap();
        assert_eq!((observed.succeeded,observed.failures,observed.unknown),
            (original.succeeded,original.failures,original.unknown));
        t.messages[10].text=format!("{}\n[truncated]",t.messages[10].text).into();
        assert!(t.complete_results().is_none());
        assert!(t.commands().unwrap().latest_result.is_none());
        assert!(t.commands().unwrap().view(&t).into_string()
            .contains("The latest-result link is unavailable."));
    }

    #[test]
    fn browse_complete_result_witness_rejects_stale_context_and_duplicate_receipt() {
        let mut t=thread();
        let (rows,omitted)=t.complete_results().unwrap();
        assert!(t.complete_results_match("a","two",&rows,omitted));
        assert!(!t.complete_results_match("other","two",&rows,omitted));
        assert!(!t.complete_results_match("a","old-turn",&rows,omitted));
        t.id="other".into();
        assert!(!t.complete_results_match("a","two",&rows,omitted));
        t.id="a".into();
        t.turn_id="new-turn".into();
        assert!(!t.complete_results_match("a","two",&rows,omitted));
        t.turn_id="two".into();
        // An equal-looking replacement is not the original local witness.
        t.messages[8].text=t.messages[8].text.as_str().to_owned().into();
        assert!(!t.complete_results_match("a","two",&rows,omitted));
        let (fresh,omitted)=t.complete_results().unwrap();
        assert!(t.complete_results_match("a","two",&fresh,omitted));
        t.messages.push(t.messages[8].clone());
        assert!(t.complete_results().is_none());
        assert!(!t.complete_results_match("a","two",&fresh,omitted));
        t.messages.pop();
        t.approval=Some(Approval{id:"pending".into(),description:"fixture".into()});
        assert!(t.complete_results().is_none());
    }

    #[test]
    fn browse_complete_result_readback_reconciles_same_roles_without_fallback() {
        let before = thread();
        let mut now = thread();
        now.messages = before.messages.clone();
        assert!(!now.latest_result_changed(&before));
        let opener = |t: &Thread| t.latest_result_opener(t.commands().as_ref()).into_string();
        let available = opener(&before);
        assert!(available.contains("id=\"chat-command-result\""));
        assert!(available.contains("data-action=\"chat.command-result\""));
        let (old_rows, omitted) = before.complete_results().unwrap();

        for corrected in [
            format!("{}\n[truncated]", before.messages[10].text),
            format!("{}\n{}", before.messages[10].text, "x".repeat(32_769)),
            result("#10 · completed · exit 0 · 4 ms"),
            "Result\nmalformed header\ncwd: .".to_owned(),
        ] {
            now.messages[10].text = corrected.into();
            assert!(now.messages.iter().map(|m| &m.role)
                .eq(before.messages.iter().map(|m| &m.role)));
            assert!(now.latest_result_changed(&before));
            assert!(now.complete_results().is_none());
            assert!(!now.complete_results_match("a", "two", &old_rows, omitted));
            let unavailable = opener(&now);
            assert!(unavailable.contains("id=\"chat-command-result-unavailable\""));
            assert!(unavailable.contains("data-id=\"two\""));
            assert!(unavailable.contains("data-result-thread=\"a\""));
            assert!(unavailable.contains("The latest-result link is unavailable."));
            assert!(!unavailable.contains("data-action=") && !unavailable.contains("<button"));
            assert!(before.latest_result_changed(&now));
            assert_eq!(opener(&before), available);
        }
        now.messages[10].text = result("#1024 · completed · exit 0 · 5 ms").into();
        assert!(now.latest_result_changed(&before));
        assert!(!now.complete_results_match("a", "two", &old_rows, omitted));
        assert_eq!(now.commands().unwrap().latest_result, Some(10));
        assert_eq!(opener(&now), available);
        assert_eq!(now.commands().unwrap().failures, before.commands().unwrap().failures);
        now.turn_id = "other".into();
        assert!(!now.latest_result_changed(&before));
        now.turn_id = before.turn_id.clone();
        now.id = "foreign".into();
        assert!(!now.latest_result_changed(&before));
    }

    #[test]
    fn scope_and_boundary_prevent_stale_or_forged_outcomes() {
        let mut t = thread();
        let r = t.commands().unwrap();
        assert_eq!(
            (
                r.succeeded,
                r.failures.len(),
                r.unknown,
                r.failures.first().copied()
            ),
            (2, 2, 1, Some(9))
        );
        let ui = r.view(&t).into_string();
        assert!(ui.contains("Show latest result"));
        assert!(!ui.contains("Response body"));
        assert!(ui
            .split(|c: char| !c.is_ascii_alphanumeric())
            .all(|word| !matches!(word, "passed" | "test")));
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
