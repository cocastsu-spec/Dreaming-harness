//! Only reuse an in-memory, authenticated transcript from the same service.
//! The incoming snapshot still owns every mutable control and permission.
#[cfg(any(target_arch = "wasm32", test))]
use super::Snapshot;
use serde::Deserialize;

#[derive(Deserialize, PartialEq)]
pub(super) struct Prefix {
    id: String,
    counts: Vec<usize>,
    reused: bool,
}

#[cfg(any(target_arch = "wasm32", test))]
impl Prefix {
    fn valid(&self) -> bool {
        self.id.strip_prefix("sha256:").is_some_and(|digest| {
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
        })
    }
}

#[cfg(any(target_arch = "wasm32", test))]
impl Snapshot {
    pub(crate) fn prefix_key(&self) -> Option<&str> {
        self.message_prefix
            .as_ref()
            .filter(|p| !p.reused && p.valid())
            .map(|p| p.id.as_str())
    }

    /// On an invalid response retain the previous complete projection and
    /// request a full read on explicit Refresh. Never splice unrelated rows.
    pub(crate) fn restore_prefix(&mut self, prior: Option<&Self>) -> bool {
        let Some(prefix) = self.message_prefix.as_mut() else {
            return true;
        };
        if !prefix.valid() || prefix.counts.len() != self.threads.len() {
            return false;
        }
        if prefix.reused {
            let Some(old) = prior else { return false };
            if old.project_id != self.project_id
                || old.threads.len() != self.threads.len()
                || old.prefix_key() != Some(prefix.id.as_str())
                || old
                    .message_prefix
                    .as_ref()
                    .is_none_or(|p| p.counts != prefix.counts)
            {
                return false;
            }
            for ((thread, previous), &count) in self
                .threads
                .iter_mut()
                .zip(&old.threads)
                .zip(&prefix.counts)
            {
                if thread.id != previous.id
                    || thread.turn_id != previous.turn_id
                    || thread.provider != previous.provider
                    || thread.supervisor_for != previous.supervisor_for
                {
                    return false;
                }
                let Some(stable) = previous.messages.get(..count) else {
                    return false;
                };
                let mut messages = stable.to_vec();
                messages.append(&mut thread.messages);
                thread.messages = messages;
            }
            prefix.reused = false;
        }
        self.threads.iter().zip(&prefix.counts).all(|(t, &count)| {
            let tail =
                t.status == "running" && t.messages.last().is_some_and(|m| m.role == "assistant");
            count == t.messages.len() - usize::from(tail)
        })
    }

    pub(crate) fn forget_prefix(&mut self) {
        self.message_prefix = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame(reused: bool) -> Snapshot {
        let mut messages = vec![];
        if !reused {
            messages.push(json!({"role":"user","text":"Hello"}));
        }
        messages.push(json!({"role":"assistant","text":if reused {"Hello β"} else {"Hello"}}));
        serde_json::from_value(json!({
            "projectId":"p", "providers":[],
            "messagePrefix":{"id": format!("sha256:{}", "a".repeat(64)), "counts":[1],"reused":reused},
            "threads":[{"id":"t","provider":"codex","turnId":"turn","title":"Hello",
                "status":"running","stopping":reused,"messages":messages}]
        })).unwrap()
    }

    #[test]
    fn settled_transcript_reuse_never_restores_old_authority_or_old_tail() {
        let mut first = frame(false);
        first.workspace_write_available = true;
        assert!(first.restore_prefix(None));
        let mut next = frame(true);
        assert!(next.restore_prefix(Some(&first)));
        assert!(!next.workspace_write_available);
        assert!(next.threads[0].stopping);
        let messages = &next.threads[0].messages;
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text.as_str(), "Hello");
        assert_eq!(messages[1].text.as_str(), "Hello β");
        let mut again = frame(true);
        assert!(again.restore_prefix(Some(&next)));
        assert_eq!(again.threads[0].messages.len(), 2);
    }

    #[test]
    fn large_transcripts_share_only_the_admitted_prefix_and_release_with_the_view() {
        use std::rc::Rc;
        let mut old = frame(false);
        old.threads[0].messages[0].text = Rc::new("x".repeat(4 * 1024 * 1024));
        let stable = Rc::downgrade(&old.threads[0].messages[0].text);
        let changing = Rc::downgrade(&old.threads[0].messages[1].text);
        for _ in 0..64 {
            let mut next = frame(true);
            assert!(next.restore_prefix(Some(&old)));
            assert!(Rc::ptr_eq(
                &old.threads[0].messages[0].text,
                &next.threads[0].messages[0].text
            ));
            assert!(!Rc::ptr_eq(
                &old.threads[0].messages[1].text,
                &next.threads[0].messages[1].text
            ));
            old = next;
            assert_eq!(stable.strong_count(), 1);
            assert!(changing.upgrade().is_none());
        }
        drop(old);
        assert!(stable.upgrade().is_none());
        // A fresh full read may allocate identical text independently.
        let a = frame(false);
        let mut b = frame(false);
        assert!(a == b);
        b.threads[0].messages[0].role = "assistant".into();
        assert!(a != b);
    }

    #[test]
    fn missing_or_crossed_bases_are_never_spliced() {
        let mut old = frame(false);
        assert!(!frame(true).restore_prefix(None));
        for n in 0..7 {
            let mut data = frame(true);
            match n {
                0 => data.project_id.clear(),
                1 => data.threads[0].turn_id.clear(),
                2 => data.threads[0].messages.clear(),
                3 => data.message_prefix.as_mut().unwrap().counts[0] = usize::MAX,
                4 => data.message_prefix.as_mut().unwrap().id.clear(),
                5 => data.threads[0].provider = "claude".into(),
                _ => data.threads[0].messages.push(super::super::Message {
                    role: "tool".into(),
                    text: "foreign".to_owned().into(),
                }),
            }
            if n == 2 {
                // A running turn without an assistant tail is valid.
                assert!(data.restore_prefix(Some(&old)));
                continue;
            }
            assert!(!data.restore_prefix(Some(&old)), "case {n}");
        }
        old.forget_prefix();
        assert!(!frame(true).restore_prefix(Some(&old)));
    }
}
