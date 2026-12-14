//! Opt-in wire compaction, never authorization or a second history store.
//! Validate the exact stable prefix under the chat read lock. A cursor from
//! before a restart, a different view, or an altered prefix yields a full read.
use super::{prefix_text::Stable, History, Thread};
use axum::http::{HeaderMap, HeaderName};
use serde::Serialize;

pub(crate) const HEADER: HeaderName = HeaderName::from_static("x-dreaming-chat-prefix");

pub(crate) fn request(headers: &HeaderMap) -> Option<String> {
    let value = crate::unique(headers, HEADER)?;
    (value == "v1"
        || value.strip_prefix("sha256:").is_some_and(|digest| {
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
        }))
    .then(|| value.to_owned())
}

#[derive(Serialize)]
pub(super) struct Prefix {
    id: String,
    counts: Vec<usize>,
    reused: bool,
}

fn settled(t: &Thread) -> usize {
    let streaming =
        t.status == "running" && t.messages.last().is_some_and(|m| m.role == "assistant");
    t.messages.len() - usize::from(streaming)
}

impl Prefix {
    pub(super) fn for_view(scope: &str, project: &str, h: &History, prior: &str) -> Option<Self> {
        // Only the growing assistant tail is replaceable. Always send current
        // approvals, status, grants, provider availability, inbox and controls.
        let stable: Vec<_> = h
            .threads
            .iter()
            .map(|t| {
                (
                    &t.id,
                    &t.turn_id,
                    t.provider,
                    &t.supervisor_for,
                    Stable(&t.messages[..settled(t)]),
                )
            })
            .collect();
        let bytes = serde_json::to_vec(&("chat-prefix-v1", scope, project, stable)).ok()?;
        let id = dreaming_slp::sha256(&bytes);
        Some(Self {
            reused: prior == id,
            id,
            counts: h.threads.iter().map(settled).collect(),
        })
    }

    pub(super) fn skip(&self, index: usize) -> usize {
        if self.reused {
            self.counts[index]
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use serde_json::json;

    #[test]
    fn opt_in_requires_a_single_recognized_header() {
        let mut h = HeaderMap::new();
        assert_eq!(request(&h), None);
        h.insert(HEADER, HeaderValue::from_static("sha256:short"));
        assert_eq!(request(&h), None);
        h.insert(HEADER, HeaderValue::from_static("v1"));
        assert_eq!(request(&h).as_deref(), Some("v1"));
        h.append(HEADER, HeaderValue::from_static("v1"));
        assert_eq!(request(&h), None);
    }

    fn history() -> History {
        let first: Thread = serde_json::from_value(json!({
            "id":"t%3Aβ","provider":"codex","turnId":"t1","title":"example",
            "status":"running","stopping":false,"messages":[
                {"role":"user","text":"hello"},
                {"role":"assistant","text":"unfinished"}
            ]
        }))
        .unwrap();
        let mut other = first.clone();
        other.id = "other".into();
        other.status = "completed".into();
        History {
            threads: vec![first, other],
            ..History::default()
        }
    }

    #[test]
    fn only_matching_prefixes_may_omit_settled_history() {
        let mut h = history();
        let view =
            |h: &History, prior: &str| Prefix::for_view("host", "project", h, prior).unwrap();
        let initial = view(&h, "v1");
        assert_eq!((initial.skip(0), initial.skip(1)), (0, 0));
        let key = initial.id;
        h.threads[0].message("assistant", " 字".into());
        let next = view(&h, &key);
        assert_eq!((next.skip(0), next.skip(1)), (1, 2));
        assert_eq!(
            h.threads[0].messages[next.skip(0)].text.as_str(),
            "unfinished 字"
        );
        assert!(
            !Prefix::for_view("restart", "project", &h, &key)
                .unwrap()
                .reused
        );
        assert!(!Prefix::for_view("host", "other", &h, &key).unwrap().reused);
        for change in 0..6 {
            let mut altered = h.clone();
            match change {
                0 => altered.threads.swap(0, 1),
                1 => altered.threads[0].turn_id = "new".into(),
                2 => altered.threads[0].messages[0].text = "changed".to_owned().into(),
                3 => altered.threads[1].messages[1].text.push_str("!"),
                4 => altered.threads[0].status = "completed".into(),
                _ => altered.threads[0].message("tool", "output".into()),
            }
            assert!(!view(&altered, &key).reused, "change {change}");
        }
    }
    #[test]
    fn settled_large_text_and_tool_output_bind_every_byte_even_after_a_cache_hit() {
        let mut h = history();
        h.threads[1].message("tool", "a".repeat(1024 * 128));
        let view =
            |h: &History, prior: &str| Prefix::for_view("host", "project", h, prior).unwrap();
        let key = view(&h, "v1").id;
        assert!(view(&h, &key).reused);
        let mut updated = h.clone();
        updated.threads[1]
            .messages
            .last_mut()
            .unwrap()
            .text
            .push_str("2");
        assert!(!view(&updated, &key).reused);
        assert!(view(&h, &key).reused);
        let mut replaced = h.clone();
        replaced.threads[1].messages.last_mut().unwrap().text = "b".repeat(1024 * 128).into();
        assert!(!view(&replaced, &key).reused);
        assert!(view(&h, &key).reused);
    }
}
