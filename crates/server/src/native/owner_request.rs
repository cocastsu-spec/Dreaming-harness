//! Positive, non-authoritative projection for recovering the last literal
//! owner request into a new unsent draft. The historical display role "user"
//! alone is not provenance: ordinary Relay persists a synthetic user wrapper.
//! Unknown or legacy evidence leaves history intact and offers no shortcut.
use super::*;
use dreaming_ui_contract::fork_draft::{digest_text, MAX_PROVENANCE_RECEIPTS, MAX_PROVENANCE_ROWS};
use std::collections::HashMap;

const MAX_WORKSPACE_ROWS: usize = 65_536;
const MAX_BODY: usize = 64 * 1024;

fn terminal(thread: &Thread) -> bool {
    matches!(thread.status.as_str(), "failed" | "interrupted")
        && !thread.id.is_empty()
        && !thread.turn_id.is_empty()
        && !thread.archived
        && !thread.stopping
        && thread.approval.is_none()
        && thread.supervisor_for.is_none()
}

/// A single bounded pass over existing persisted receipts and selections, then
/// only failed/interrupted non-Relay candidates. Do not attach proof from
/// another thread or infer authorship from prompt wording. This does not
/// change permissions or provide a durable new provenance record.
pub(super) fn draft_indices(history: &History) -> HashMap<&str, u32> {
    let mut proven = HashMap::new();
    if history.threads.len() > MAX_PROVENANCE_RECEIPTS
        || history.selections.len() > MAX_PROVENANCE_RECEIPTS
        || history.receipts.len() > MAX_PROVENANCE_RECEIPTS
        || !history.threads.iter().any(terminal)
    {
        return proven;
    }
    let Some(excluded) = history.relay.owner_draft_exclusions(MAX_PROVENANCE_RECEIPTS) else {
        return proven;
    };
    let mut threads = HashMap::new();
    let mut turns = HashMap::new();
    for thread in &history.threads {
        *threads.entry(thread.id.as_str()).or_insert(0_usize) += 1;
        *turns.entry(thread.turn_id.as_str()).or_insert(0_usize) += 1;
    }

    let mut witnessed: HashMap<&str, Option<usize>> = HashMap::new();
    for (request, id) in &history.selections {
        let count = witnessed.entry(id.as_str()).or_insert(Some(0));
        if request.trim().is_empty()
            || request.len() > 128
            || request.chars().any(char::is_control)
            || !history.receipts.get(request).is_some_and(|digest| digest_text(digest))
        {
            *count = None;
        } else if let Some(n) = count {
            *n += 1;
        }
    }

    let mut scanned = 0_usize;
    for thread in history.threads.iter().filter(|thread| terminal(thread)) {
        if excluded.contains(thread.id.as_str())
            || history.active.contains_key(&thread.turn_id)
            || threads.get(thread.id.as_str()) != Some(&1)
            || turns.get(thread.turn_id.as_str()) != Some(&1)
            || thread.messages.len() > MAX_PROVENANCE_ROWS
        {
            continue;
        }
        let Some(Some(expected)) = witnessed.get(thread.id.as_str()) else {
            continue;
        };
        scanned += thread.messages.len();
        if scanned > MAX_WORKSPACE_ROWS {
            // A partial scan must not arbitrarily privilege whichever chat
            // happened to be earlier in a large readback.
            proven.clear();
            return proven;
        }
        let mut users = 0_usize;
        let mut last = None;
        let mut valid = true;
        for (index, message) in thread.messages.iter().enumerate() {
            match message.role.as_str() {
                "user" => {
                    users += 1;
                    last = Some(index);
                }
                "assistant" | "tool" | "context" | "system" => {}
                _ => {
                    // A legacy unrecorded peer row or unsupported origin
                    // prevents a positive owner-source witness.
                    valid = false;
                    break;
                }
            }
        }
        if !valid || users != *expected {
            continue;
        }
        if let Some(index) = last {
            let text = &thread.messages[index].text;
            if !text.trim().is_empty() && text.len() <= MAX_BODY && !text.contains('\0') {
                // index is bounded by MAX_PROVENANCE_ROWS above.
                proven.insert(thread.id.as_str(), index as u32);
            }
        }
    }
    proven
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, provider: &str, status: &str) -> Value {
        json!({"id":id,"provider":provider,"title":"Fixture","turnId":format!("turn-{id}"),
            "status":status,"stopping":false,"messages":[
                {"role":"user","text":"first literal request"},
                {"role":"assistant","text":"Earlier answer"},
                {"role":"user","text":"last literal β 字"},
                {"role":"context","text":"Kept local context"},
                {"role":"system","text":"Failure"}]})
    }

    fn seed(rows: Vec<Value>) -> Value {
        let mut receipts = serde_json::Map::new();
        let mut selections = serde_json::Map::new();
        for row in &rows {
            let id = row["id"].as_str().unwrap();
            for n in 0..2 {
                let key = format!("request-{id}-{n}");
                receipts.insert(key.clone(), json!(dreaming_slp::sha256(key.as_bytes())));
                selections.insert(key, json!(id));
            }
        }
        json!({"threads":rows,"receipts":receipts,"selections":selections})
    }

    #[test]
    fn terminal_owner_source_is_exact_and_prefix_readback_has_no_durable_side_effect() {
        let plain = row("codex", "codex", "failed");
        let claude = row("claude", "claude", "interrupted");
        let mut write = row("write", "codex", "failed");
        write["mode"] = json!("workspace-write");
        let mut cockpit = row("cockpit", "codex", "failed");
        cockpit["cockpitPin"] = json!({"instanceId":"fixture","execution":"native_codex",
            "requested":"fixture-model","effective":"fixture-model","reasoning":null,"observedAt":1});
        let digest = dreaming_slp::sha256(b"fixture");
        let mut profile = row("profile", "codex", "failed");
        profile["profile"] = json!({"id":"p","version":1,"name":"Fixture",
            "manifestDigest":digest,"contextDigest":digest,"injection":dreaming_slp::Injection::System,
            "requested":[],"effective":[],"loadedSkills":0,"omittedOptional":0,"sent":true});
        let mut rows = vec![plain, claude, write, cockpit, profile, row("running", "codex", "completed")];
        let mut supervisor = row("supervisor", "codex", "failed");
        supervisor["supervisorFor"] = json!("other");
        rows.push(supervisor);

        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let mut service = Service::open(&tmp.path().join("data"), &project).unwrap();
        service.store.chat_write(&seed(rows)).unwrap();
        let stored_before: Value = service.store.chat_read().unwrap();
        let chat = Chat::new(&service).unwrap();
        let history = chat.state.lock().unwrap();
        let before = serde_json::to_value(&*history).unwrap();
        let full = chat.snapshot(&history);
        let first = chat.snapshot_with_prefix(&history, Some(("v1", 0)));
        let key = first["messagePrefix"]["id"].as_str().unwrap();
        let reused = chat.snapshot_with_prefix(&history, Some((key, 0)));
        assert_eq!(reused["messagePrefix"]["reused"], true);
        for (index, (a, b)) in full["threads"].as_array().unwrap().iter()
            .zip(reused["threads"].as_array().unwrap()).enumerate()
        {
            let wanted = (index < 5).then_some(json!(2));
            assert_eq!(a.get("ownerRequestDraftV1"), wanted.as_ref());
            assert_eq!(b.get("ownerRequestDraftV1"), wanted.as_ref());
        }
        // Removing one explicit receipt can retire the proof without changing
        // the settled message prefix or touching the original history.
        let mut changed = history.clone();
        changed.receipts.remove("request-codex-1");
        let corrected = chat.snapshot_with_prefix(&changed, Some((key, 0)));
        assert_eq!(corrected["messagePrefix"]["reused"], true);
        assert!(corrected["threads"][0].get("ownerRequestDraftV1").is_none());
        assert_eq!(serde_json::to_value(&*history).unwrap(), before);
        assert!(!before.to_string().contains("ownerRequestDraftV1"));
        let stored_after: Value = service.store.chat_read().unwrap();
        assert_eq!(stored_after, stored_before);
    }

    #[test]
    fn historical_relay_and_legacy_or_ambiguous_rows_never_make_owner_drafts() {
        // Both sides of an already finished exchange are excluded even when
        // the user-shaped row count happens to agree. No mailbox route or
        // active turn is needed to retain this historical veto.
        let rows = vec![row("sender", "codex", "failed"), row("receiver", "claude", "failed"),
            row("valid", "codex", "failed"), row("legacy", "claude", "failed"),
            row("peer", "codex", "failed"), row("invalid", "codex", "failed")];
        let mut h: History = serde_json::from_value(seed(rows)).unwrap();
        h.selections.remove("request-legacy-1");
        h.receipts.insert("request-invalid-1".into(), "not-a-receipt".into());
        h.threads[0].messages[2].text = "Compose a concise question for selected peer…".to_owned().into();
        h.threads[4].message("peer", "not the owner's failed request".into());
        let mut wire = serde_json::to_value(h).unwrap();
        wire["relay"]["exchanges"] = json!([{"sender":"sender","recipient":"receiver",
            "generation":1,"turn":null,"offset":3,"route":null,"seq":null,"delivery":null,"done":true}]);
        let mut h: History = serde_json::from_value(wire).unwrap();
        assert_eq!(draft_indices(&h), HashMap::from([("valid",2_u32)]));
        let mut duplicate = h.threads[2].clone();
        h.threads.push(duplicate.clone());
        assert!(draft_indices(&h).is_empty());
        h.threads.pop();
        duplicate.id = "another".into();
        h.threads.push(duplicate); // duplicate turn even without duplicate thread
        assert!(draft_indices(&h).is_empty());
        h.threads.pop();
        h.threads[2].messages.push(Message{at_ms:1,role:"future".into(),text:"unknown role".to_owned().into()});
        assert!(draft_indices(&h).is_empty());
    }
    #[test]
    fn workspace_provenance_budget_withholds_all_partial_positive_results() {
        let rows=(0..17).map(|i| row(&format!("terminal-{i}"),"codex","failed")).collect();
        let mut h: History=serde_json::from_value(seed(rows)).unwrap();
        for thread in &mut h.threads {
            thread.messages.resize_with(MAX_PROVENANCE_ROWS,|| Message {
                at_ms: 1, role:"system".into(), text:"fixture context".to_owned().into(),
            });
        }
        assert!(draft_indices(&h).is_empty(),"must not leak a traversal-order subset");
        h.threads.pop();
        assert_eq!(draft_indices(&h).len(),16);
        h.threads[0].messages.push(Message{at_ms:1,role:"system".into(),text:"over".to_owned().into()});
        assert_eq!(draft_indices(&h).len(),15);
    }

}
