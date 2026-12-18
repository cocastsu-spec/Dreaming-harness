//! A local directory, not a second transcript. Number each kind separately;
//! no provider output, paths, private messages, or draft excerpts in options.
use super::*;

pub(super) fn control(t: &Thread) -> Html {
    let mut counts = [0; 3];
    let destinations = t.messages.iter().enumerate().filter_map(|(i, m)| {
        let (kind, label) = match m.role.as_str() {
            "user" => (0, "Request"),
            "assistant" => (1, "Answer"),
            "tool" => (2, "Tool"),
            _ => return None,
        };
        counts[kind] += 1;
        Some((i, label, counts[kind]))
    });
    html! {
        @if !t.messages.is_empty() {
            div.turn-nav role="group" aria-label="Conversation navigation" {
                select #thread-jump aria-label="Jump in chat" data-turn=(t.turn_id) {
                    option value="latest" { "Latest message" }
                    option value="oldest" { "Start of transcript" }
                    @for (index, label, number) in destinations {
                        option value=(index) { (label) " " (number) }
                    }
                }
                button #thread-go type="button" data-action="chat.jump" data-id=(t.id)
                    aria-controls="feed" title="Jump to the selected message" { "Jump" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinals_preserve_actual_row_positions_without_copying_text() {
        let t: Thread = serde_json::from_value(json!({
            "id":"thread", "turnId":"turn", "provider":"codex", "title":"topic",
            "status":"completed", "stopping":false,
            "messages":(["user","tool","system","peer","tool","assistant","context","user"]
                .map(|role|json!({"role":role, "text":"private marker"})))
        }))
        .unwrap();
        let markup = control(&t).into_string();
        assert!(!markup.contains("private marker"));
        assert_eq!(markup.matches("<option").count(), 7);
        assert!(markup.contains(r#"<option value="oldest">Start of transcript</option>"#));
        for (i, label) in [
            (0, "Request 1"),
            (1, "Tool 1"),
            (4, "Tool 2"),
            (5, "Answer 1"),
            (7, "Request 2"),
        ] {
            assert!(markup.contains(&format!("<option value=\"{i}\">{label}</option>")));
        }
    }
}
