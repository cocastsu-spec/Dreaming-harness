//! Read-only Codex may request one decision for an exact file proposal.
//! The request contains only an item ID, not a patch version. Never guess
//! which revision a changed, repeated, or late request refers to.
use super::{Approval, Emit, NativeEvent, Pipe, Result, INVALID};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(super) const LIMIT: usize = 32_768;
const BUDGET: usize = 256 * 1024;
const MAX_IDS: usize = 256;
pub(super) const DECLINED: &str =
    "Policy\nDeclined an expired, changed or incomplete file request. Ask for a fresh proposal.";

#[derive(Default)]
pub(super) struct Proposals {
    // Dropping a body leaves a tombstone until this turn ends. Once the
    // bounded table fills, unknown IDs stay ineligible rather than evicting
    // an old identity and possibly accepting a replay.
    seen: HashMap<String, Option<Box<[u8]>>>,
    bytes: usize,
}

fn known(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())))
}

// A present grantRoot requests ongoing write authority, not a decision for a
// single file proposal. Do not turn new request fields into implicit consent.
pub(super) fn one_request(p: &Value) -> bool {
    known(
        p,
        &[
            "itemId",
            "threadId",
            "turnId",
            "startedAtMs",
            "reason",
            "grantRoot",
        ],
    ) && p["grantRoot"].is_null()
        && (p["reason"].is_null() || p["reason"].is_string())
        && p.get("startedAtMs").is_none_or(Value::is_i64)
}

fn complete(row: &Value) -> bool {
    let kind = &row["kind"];
    known(row, &["kind", "path", "diff"])
        && row["path"].as_str().is_some_and(super::valid)
        && row["diff"].is_string()
        && match kind["type"].as_str() {
            Some("update") => {
                known(kind, &["type", "move_path"])
                    && (kind["move_path"].is_null()
                        || kind["move_path"].as_str().is_some_and(super::valid))
            }
            Some("add" | "delete") => known(kind, &["type"]),
            _ => false,
        }
}

fn proof(source: &Value, room: usize) -> Option<Box<[u8]>> {
    let rows = source.as_array()?;
    if rows.is_empty() || !rows.iter().all(complete) {
        return None;
    }
    // Serialize into bounded storage. Retain the entire proposal or none
    // of it. The display-only excerpt must never become proof for consent.
    let mut bytes = vec![0u8; room.min(LIMIT)];
    let mut out = std::io::Cursor::new(&mut bytes[..]);
    serde_json::to_writer(&mut out, source).ok()?;
    let size = out.position() as usize;
    bytes.truncate(size);
    Some(bytes.into_boxed_slice())
}

impl Proposals {
    pub(super) fn known(&self, id: &str) -> bool {
        self.seen.contains_key(id)
    }

    pub(super) fn observe(&mut self, id: &str, start: Option<&Value>) {
        if self.seen.contains_key(id) {
            self.remove(id);
            return;
        }
        if self.seen.len() == MAX_IDS {
            return;
        }
        let body = start
            .filter(|item| item["status"] == "inProgress")
            .and_then(|item| proof(&item["changes"], BUDGET - self.bytes));
        self.bytes += body.as_deref().map_or(0, <[u8]>::len);
        self.seen.insert(id.to_owned(), body);
    }

    fn remove(&mut self, id: &str) -> Option<Box<[u8]>> {
        let body = self.seen.get_mut(id)?.take()?;
        self.bytes -= body.len();
        Some(body)
    }

    pub(super) fn claim(&mut self, id: &str) -> Option<Value> {
        if !self.seen.contains_key(id) {
            self.observe(id, None);
            return None;
        }
        serde_json::from_slice(&self.remove(id)?).ok()
    }
}

pub(super) async fn invalidate(
    approval: &mut Option<Approval>,
    id: &str,
    pipe: &mut Pipe,
    emit: &mut Emit<'_>,
) -> Result<()> {
    if approval.as_ref().and_then(|a| a.file.as_deref()) == Some(id) {
        let old = approval.take().ok_or(INVALID)?;
        pipe.write(json!({"id":old.request,"result":{"decision":"decline"}}))
            .await?;
        emit(NativeEvent::ApprovalResolved(old.id))?;
        emit(NativeEvent::Tool(DECLINED.to_owned()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(size: usize) -> Value {
        json!({"status":"inProgress","changes":[{"path":"notes.md","kind":{"type":"add"},"diff":"x".repeat(size)}]})
    }
    #[test]
    fn expired_consumed_or_reused_ids_cannot_prove_a_new_revision() {
        let mut book = Proposals::default();
        let v = sample(1024);
        book.observe("valid", Some(&v));
        assert_eq!(book.claim("valid"), Some(v["changes"].clone()));
        assert_eq!(book.bytes, 0);
        book.observe("valid", Some(&v));
        assert!(book.claim("valid").is_none());
        assert!(book.claim("early").is_none());
        book.observe("early", Some(&v));
        assert!(book.claim("early").is_none());
        let mut malformed = sample(32);
        malformed["changes"][0]["kind"]["type"] = json!("unknown");
        book.observe("bad", Some(&malformed));
        assert!(book.claim("bad").is_none());
        for i in 0..MAX_IDS * 2 {
            let k = i.to_string();
            book.observe(&k, Some(&v));
            book.observe(&k, None);
            assert_eq!(book.bytes, 0);
        }
        assert_eq!(book.seen.len(), MAX_IDS);
        book.observe("overflow", Some(&v));
        assert!(book.claim("overflow").is_none());
    }
    #[test]
    fn never_turn_unknown_request_fields_or_persistent_grants_into_one_edit() {
        let v = json!({"itemId":"a","threadId":"t","turnId":"x","startedAtMs":1,"grantRoot":null});
        assert!(one_request(&v));
        for key in ["grantRoot", "changes", "other", "startedAtMs"] {
            let mut changed = v.clone();
            changed[key] = json!("unsupported");
            assert!(!one_request(&changed));
        }
        let mut value = sample(15);
        value["changes"][0]["kind"]["extra"] = json!("not disclosed");
        assert!(proof(&value["changes"], LIMIT).is_none());
    }
    #[test]
    fn limits_deny_instead_of_truncating_or_evicting_other_proposals() {
        let mut book = Proposals::default();
        book.observe("large", Some(&sample(LIMIT)));
        assert_eq!(book.bytes, 0);
        assert!(book.claim("large").is_none());
        let v = sample(31_000);
        for i in 0..16 {
            book.observe(&i.to_string(), Some(&v));
            assert!(book.bytes <= BUDGET);
        }
        assert!(book.claim("15").is_none());
        assert_eq!(book.claim("0"), Some(v["changes"].clone()));
        book.observe("fresh", Some(&v));
        assert_eq!(book.claim("fresh"), Some(v["changes"].clone()));
    }
}
