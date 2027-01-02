//! Bounded renderer selection advisory for a future trusted native menu.
//! Neither the selected state nor a clean read stamp supplies host authority.
//! No transcript copy, provider operation, route or file operation here.
use crate::Session;
use dreaming_ui_contract::fork_draft::{digest_text, MAX_PROVENANCE_ROWS};

const MAX_THREADS: usize = 256;
const MAX_POSITIVE_ROWS: usize = 512;
const MAX_POSITIVE_BYTES: usize = 64 * 1024;

pub(crate) fn hex_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn view_uuid(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => b == b'-',
        14 => b == b'4',
        19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
        _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
    })
}

// The stored nonsecret lifetime and exact current node marker must agree.
// Navigation clears stored; replacement/reload has no observed marker.
pub(crate) fn retained_view_uuid<'a>(stored: Option<&str>, observed: Option<&'a str>) -> Option<&'a str> {
    observed.filter(|uuid| Some(*uuid) == stored && view_uuid(uuid))
}

fn visible_text(s: &str) -> bool {
    !s.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' | '\u{feff}')
    })
}

pub(crate) struct Selection<'a> {
    project: &'a str,
    revision: u64,
    thread: &'a str,
    turn: &'a str,
    archive: u32,
    read_epoch: &'a str,
    raw: usize,
    positive: usize,
}

impl Selection<'_> {
    // Every number crosses the JS boundary as canonical decimal text.
    // read_epoch is the existing non-authoritative host read fence.
    pub(crate) fn advisory(&self, uuid: &str, pairing: u32, navigation: u32) -> Option<String> {
        if !view_uuid(uuid) { return None; }
        Some(serde_json::json!([
            "dreaming-chat-export-v1", uuid, pairing.to_string(), navigation.to_string(),
            self.project, self.revision.to_string(), self.thread, self.turn,
            self.archive.to_string(), self.read_epoch, self.raw.to_string(), self.positive.to_string()
        ]).to_string())
    }
}

pub(crate) fn selected(s: &Session) -> Option<Selection<'_>> {
    let w = s.data.as_ref()?;
    let c = &s.chat;
    if !s.desktop || !s.paired || !s.ready || s.menu || s.nav || s.inspect
        || s.waiting_only || s.start_stale || s.pending_revision.is_some() || s.notice.is_some()
        || w.notice.is_some() || !c.open || c.archive_open || c.pending
        || c.error.is_some() || c.retry.is_some() || c.relay_retry.is_some()
        || c.local.pending.is_some() || !c.held.empty() || c.stop_uncertain()
        || c.pending_feedback().is_some() || c.route.is_some() || c.confirm_provider
        || c.profile.is_some() || !digest_text(&w.project_id)
    {
        return None;
    }
    let snapshot = c.snapshot.as_ref()?;
    let epoch = snapshot.fork_draft_epoch_v1.as_deref()?;
    if !snapshot.local || snapshot.project_id != w.project_id || !digest_text(epoch)
        || snapshot.threads.len() > MAX_THREADS
    {
        return None;
    }
    let thread = c.thread()?;
    if !hex_id(&thread.id) || !hex_id(&thread.turn_id)
        || snapshot.threads.iter().filter(|r| r.id == thread.id || r.turn_id == thread.turn_id).take(2).count() != 1
        || !matches!((thread.provider.as_str(), thread.mode.as_str()),
            ("codex", "read-only" | "workspace-write") | ("claude", "read-only"))
        || !matches!(thread.status.as_str(), "completed" | "failed" | "interrupted")
        || thread.profile.is_some() || thread.supervisor_for.is_some() || thread.cockpit_pin.is_some()
        || thread.archived || thread.archive_blocked || thread.stopping || thread.approval.is_some()
        || thread.reported_plan.is_some() || thread.retry_reported
        || thread.messages.len() > MAX_PROVENANCE_ROWS
    {
        return None;
    }
    let mut positive = 0usize;
    let mut bytes = 0usize;
    for row in &thread.messages {
        // Do not inspect or copy any excluded body; host provenance is
        // independently verified. Visible role shape alone is not ownership.
        if !matches!(row.role.as_str(), "user" | "assistant") { continue; }
        positive += 1;
        bytes = bytes.checked_add(row.text.len())?;
        if positive > MAX_POSITIVE_ROWS || bytes > MAX_POSITIVE_BYTES || !visible_text(&row.text) {
            return None;
        }
    }
    if positive == 0 { return None; }
    Some(Selection {
        project: &w.project_id, revision: w.revision, thread: &thread.id, turn: &thread.turn_id,
        archive: thread.archive_revision, read_epoch: epoch,
        raw: thread.messages.len(), positive,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Message, Snapshot};
    use serde_json::{json, Value};
    use std::rc::Rc;

    const UUID: &str = "03137a55-0d50-4b22-9a11-4ed710ab5bc9";
    fn fixture() -> Session {
        let project = format!("sha256:{}", "a".repeat(64));
        let id = "b".repeat(64);
        let turn = "c".repeat(64);
        let mut s = Session::default();
        s.desktop = true; s.paired = true; s.ready = true;
        s.data = Some(serde_json::from_value(json!({
            "projectId":project, "projectPath":"fixture", "revision":u64::MAX,
            "profiles":[], "missions":[], "capabilities":[]
        })).unwrap());
        let mut snapshot: Snapshot = serde_json::from_value(json!({
            "projectId": project, "forkDraftEpochV1": format!("sha256:{}", "d".repeat(64)),
            "providers":[], "threads":[{
                "id":id,"turnId":turn,"provider":"codex","mode":"read-only","title":"private title",
                "status":"completed","stopping":false,"messages":[
                    {"role":"user","text":"Tiếng Việt\r\n\u{1f916}"},
                    {"role":"tool","text":"PRIVATE HIDDEN BODY"},
                    {"role":"assistant","text":"  lời đáp  "}
                ]
            }]
        })).unwrap();
        snapshot.local = true;
        s.chat.open = true; s.chat.selected = Some(id); s.chat.snapshot = Some(snapshot);
        s
    }
    fn row(s: &mut Session) -> &mut crate::chat::Thread {
        &mut s.chat.snapshot.as_mut().unwrap().threads[0]
    }
    #[test]
    fn selected_advisory_is_metadata_only_with_exact_decimal_counts() {
        let mut s = fixture();
        s.chat.drafts.insert(s.chat.selected.clone(), "PRIVATE UNSENT DRAFT".into());
        let raw = selected(&s).unwrap().advisory(UUID, u32::MAX, 9).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v.as_array().unwrap().len(),12);
        assert_eq!(v[1],UUID); assert_eq!(v[2],u32::MAX.to_string()); assert_eq!(v[5],u64::MAX.to_string());
        assert_eq!(v[10],"3"); assert_eq!(v[11],"2");
        for omitted in ["PRIVATE", "Tiếng Việt", "lời đáp", "title", "fixture"] { assert!(!raw.contains(omitted)); }
        assert_eq!(s.chat.drafts.values().next().map(String::as_str),Some("PRIVATE UNSENT DRAFT"));
    }
    #[test]
    fn reject_nonlocal_unpaired_or_overlay_scope() {
        let alterations: &[fn(&mut Session)] = &[
            |s: &mut Session| s.desktop=false, |s| s.paired=false, |s| s.ready=false,
            |s| s.menu=true, |s| s.nav=true, |s| s.inspect=true, |s| s.waiting_only=true,
            |s| s.chat.open=false, |s| s.chat.archive_open=true, |s| s.start_stale=true,
            |s| s.pending_revision=Some(3), |s| s.notice=Some("x".into()),
            |s| s.data.as_mut().unwrap().notice=Some("x".into()),
            |s| s.chat.snapshot.as_mut().unwrap().local=false,
        ];
        for alter in alterations { let mut s=fixture(); alter(&mut s); assert!(selected(&s).is_none()); }
    }
    #[test]
    fn reject_pending_recovery_or_route() {
        let alterations: &[fn(&mut Session)] = &[
            |s: &mut Session| s.chat.pending=true, |s| s.chat.error=Some("x".into()),
            |s| s.chat.retry=Some(json!({})), |s| s.chat.relay_retry=Some(json!({})),
            |s| s.chat.local=crate::chat::Local::loading(1), |s| s.chat.route=Some("x".into()),
            |s| s.chat.confirm_provider=true, |s| s.chat.profile=Some(("x".into(), 1)),
        ];
        for alter in alterations { let mut s=fixture(); alter(&mut s); assert!(selected(&s).is_none()); }
    }
    #[test]
    fn reject_foreign_missing_or_ambiguous_selection_epoch() {
        let alterations: &[fn(&mut Session)] = &[
            |s: &mut Session| s.chat.selected=None,
            |s| s.chat.selected=Some("c".repeat(64)),
            |s| s.chat.snapshot.as_mut().unwrap().project_id=format!("sha256:{}", "e".repeat(64)),
            |s| s.chat.snapshot.as_mut().unwrap().fork_draft_epoch_v1=None,
            |s| s.chat.snapshot.as_mut().unwrap().fork_draft_epoch_v1=Some("invalid".into()),
            |s| row(s).turn_id="A".repeat(64),
        ];
        for alter in alterations { let mut s=fixture(); alter(&mut s); assert!(selected(&s).is_none()); }
        for keep_turn in [false,true] {
            let mut s=fixture();
            let original = row(&mut s);
            let extra = serde_json::from_value(json!({
                "id":if keep_turn {"f".repeat(64)} else {original.id.clone()},
                "turnId":if keep_turn {original.turn_id.clone()} else {"e".repeat(64)},
                "provider":"codex","title":"other","status":"completed","stopping":false,"messages":[]
            })).unwrap();
            s.chat.snapshot.as_mut().unwrap().threads.push(extra);
            assert!(selected(&s).is_none());
        }
    }
    #[test]
    fn reject_unsupported_active_or_role_bound_thread() {
        let alterations: &[fn(&mut Session)] = &[
            |s: &mut Session| row(s).provider="cockpit".into(), |s| row(s).mode="unknown".into(),
            |s| row(s).status="running".into(), |s| row(s).status="approval".into(),
            |s| row(s).profile=Some(json!({})), |s| row(s).supervisor_for=Some("parent".into()),
            |s| row(s).cockpit_pin=Some(json!({})), |s| row(s).archived=true,
            |s| row(s).archive_blocked=true, |s| row(s).stopping=true,
            |s| row(s).reported_plan=Some(json!({})), |s| row(s).retry_reported=true,
            |s| row(s).approval=Some(serde_json::from_value(json!({"id":"approval","description":"x"})).unwrap()),
        ];
        for alter in alterations { let mut s=fixture(); alter(&mut s); assert!(selected(&s).is_none()); }
        let mut s=fixture(); row(&mut s).provider="claude".into();
        assert!(selected(&s).is_some()); row(&mut s).mode="workspace-write".into();
        assert!(selected(&s).is_none());
    }
    fn message(role: &str, body: String) -> Message { Message { role:role.into(),text:Rc::new(body) } }
    #[test]
    fn positive_rows_only_and_bounded_projection() {
        let mut s=fixture();
        row(&mut s).messages = vec![message("tool", "\0\u{202e}".into())];
        assert!(selected(&s).is_none());
        row(&mut s).messages.push(message("assistant","x".repeat(MAX_POSITIVE_BYTES)));
        assert!(selected(&s).is_some());
        row(&mut s).messages.push(message("user","x".into())); assert!(selected(&s).is_none());
        for invalid in ["\0", "\u{202e}", "\u{feff}"] {
            row(&mut s).messages=vec![message("user",invalid.into())]; assert!(selected(&s).is_none());
        }
        row(&mut s).messages=vec![message("user","".into()); MAX_POSITIVE_ROWS];
        assert!(selected(&s).is_some());
        row(&mut s).messages.push(message("assistant","".into())); assert!(selected(&s).is_none());
        row(&mut s).messages=vec![message("tool","hidden".into()); MAX_PROVENANCE_ROWS];
        row(&mut s).messages.push(message("user","x".into())); assert!(selected(&s).is_none());
    }
    #[test]
    fn view_lifetime_accepts_retained_node_but_not_navigation_or_replacement() {
        const NEW: &str = "13137a55-0d50-4b22-9a11-4ed710ab5bc9";
        assert_eq!(retained_view_uuid(Some(UUID), Some(UUID)), Some(UUID));
        // Benign read on the retained node does not involve a new token.
        assert_eq!(retained_view_uuid(Some(UUID), Some(UUID)), Some(UUID));
        // A->B->A clears stored even if the old node and UUID survived.
        assert_eq!(retained_view_uuid(None, Some(UUID)), None);
        // Replaced node/reload has no current marker; old token cannot carry.
        assert_eq!(retained_view_uuid(Some(UUID), None), None);
        assert_eq!(retained_view_uuid(Some(UUID), Some(NEW)), None);
        assert_eq!(retained_view_uuid(None, None), None);
    }
    #[test]
    fn uuid_shape_is_canonical_v4_and_not_a_grant() {
        assert!(view_uuid(UUID));
        for invalid in ["", "03137a55-0d50-1b22-9a11-4ed710ab5bc9",
            "03137a55-0d50-4b22-7a11-4ed710ab5bc9","03137A55-0d50-4b22-9a11-4ed710ab5bc9"] {
            assert!(!view_uuid(invalid));
            assert!(selected(&fixture()).unwrap().advisory(invalid, 0, 0).is_none());
        }
    }
}
