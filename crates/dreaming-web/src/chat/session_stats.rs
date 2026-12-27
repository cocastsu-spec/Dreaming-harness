//! Counts of loaded transcript rows, not provider messages or tool executions.
use super::super::Message;

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) user_messages: usize,
    pub(super) assistant_entries: usize,
    pub(super) tool_activity_rows: usize,
}

pub(super) fn count(messages: &[Message]) -> Counts {
    let mut counts = Counts::default();
    for message in messages {
        match message.role.as_str() {
            "user" => counts.user_messages += 1,
            "assistant" => counts.assistant_entries += 1,
            "tool" => counts.tool_activity_rows += 1,
            _ => {}
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_rows_by_role_only() {
        assert_eq!(count(&[]), Counts::default());
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role":"user","text":"assistant"},
            {"role":"assistant","text":"tool tool"},
            {"role":"assistant","text":""},
            {"role":"tool","text":"Command\nexample"},
            {"role":"tool","text":"Result\nexample"},
            {"role":"tool","text":"Diff\nexample"},
            {"role":"context","text":"user"},
            {"role":"system","text":"assistant"},
            {"role":"peer","text":"tool"},
            {"role":"unknown","text":"user"},
            {"role":"Assistant","text":"not the rendered role"}
        ]))
        .unwrap();
        assert_eq!(
            count(&rows),
            Counts {
                user_messages: 1,
                assistant_entries: 2,
                tool_activity_rows: 3,
            }
        );
    }
}
