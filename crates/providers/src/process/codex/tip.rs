//! A direct chat must resume the native turn the user actually saw,
//! not merely a session with *some* completed turn. A private history
//! observation, never a permission or a client-supplied credential.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const UNKNOWN: &str =
    "This chat’s previous Codex turn can’t be verified. Nothing was sent. Review the project, then choose Draft with Codex to start separately.";
pub(super) const CHANGED: &str =
    "Codex didn’t confirm the same last turn. Your follow-up was not sent. Review the project, then choose Draft with Codex to start separately.";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectTip([u8; 32]);

impl std::fmt::Debug for DirectTip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DirectTip(private)")
    }
}

impl DirectTip {
    pub fn observed(thread: &str, turn: &str) -> Option<Self> {
        if !valid(thread) || !valid(turn) {
            return None;
        }
        let mut hash = Sha256::new();
        hash.update(b"dreaming:direct-codex:tip:v1");
        for value in [thread, turn] {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
        Some(Self(hash.finalize().into()))
    }

    /// Check the latest observed pair before placing a prompt on
    /// stdin. This is not an atomic lock against independent CLI writers.
    pub(super) fn matches(self, thread: &Value) -> bool {
        let (Some(session), Some(turns)) = (thread["id"].as_str(), thread["turns"].as_array())
        else {
            return false;
        };
        let Some((last, older)) = turns.split_last() else {
            return false;
        };
        let Some(id) = last["id"].as_str() else {
            return false;
        };
        thread["status"]["type"] == "idle"
            && last["status"] == "completed"
            && last["items"].is_array()
            && last["error"].is_null()
            && last.get("threadId").is_none_or(|v| v == session)
            && !older.iter().any(|t| t["id"] == id)
            && Self::observed(session, id) == Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_requires_the_distinct_completed_tip_and_idle_native_session() {
        let proof = DirectTip::observed("ab", "c").unwrap();
        assert_ne!(Some(proof), DirectTip::observed("a", "bc"));
        assert!(DirectTip::observed("ab", "").is_none());
        assert_eq!(format!("{proof:?}"), "DirectTip(private)");
        assert_eq!(
            serde_json::from_str::<DirectTip>(&serde_json::to_string(&proof).unwrap()).unwrap(),
            proof
        );
        let thread = json!({"id":"ab","status":{"type":"idle"},"turns":[
            {"id":"prior","items":[],"status":"completed"},
            {"id":"c","items":[],"status":"completed"}]});
        assert!(proof.matches(&thread));
        for (path, replacement) in [
            ("/id", json!("other")),
            ("/status/type", json!("active")),
            ("/status/type", Value::Null),
            ("/turns", json!([])),
            ("/turns/0/id", json!("c")),
            ("/turns/1/id", json!("d")),
            ("/turns/1/status", json!("failed")),
            ("/turns/1/items", Value::Null),
        ] {
            let mut bad = thread.clone();
            *bad.pointer_mut(path).unwrap() = replacement;
            assert!(!proof.matches(&bad), "{path}");
        }
        let mut other = thread.clone();
        other["turns"][1]["threadId"] = json!("other");
        assert!(!proof.matches(&other));
        let mut error = thread;
        error["turns"][1]["error"] = json!({"message":"private"});
        assert!(!proof.matches(&error));
    }
}
