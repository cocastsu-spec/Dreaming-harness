//! Opt-in wire compaction, never authorization or a second history store.
//! Validate the exact stable prefix under the chat read lock. A cursor from
//! before a restart, a different view, or an altered prefix yields a full read.
use super::{prefix_text::Stable, History, Thread};
use axum::http::{HeaderMap, HeaderName};
use serde::Serialize;

pub(crate) const HEADER: HeaderName = HeaderName::from_static("x-dreaming-chat-prefix");

fn digest(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

// An opt-in for *one* running tail, not an arbitrary omit count. Bound
// parsing and work per GET even if the renderer is old or malformed.
fn tail(value: &str) -> Option<(usize, &str)> {
    let (raw, key) = value.strip_prefix("v2:")?.split_once(':')?;
    let slot = raw.parse::<u16>().ok()?;
    (raw == slot.to_string() && digest(key)).then_some((usize::from(slot), key))
}

pub(crate) fn request(headers: &HeaderMap) -> Option<String> {
    let value = crate::unique(headers, HEADER)?;
    (value.len() <= 80 && (value == "v1" || digest(value) || tail(value).is_some()))
        .then(|| value.to_owned())
}

#[derive(Serialize)]
struct Advance {
    from: String,
    slot: usize,
}

#[derive(Serialize)]
pub(super) struct Prefix {
    id: String,
    counts: Vec<usize>,
    reused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    advance: Option<Advance>,
}

fn settled(t: &Thread) -> usize {
    let streaming =
        t.status == "running" && t.messages.last().is_some_and(|m| m.role == "assistant");
    t.messages.len() - usize::from(streaming)
}

// Both comparisons use the exact same view under a single history lock.
// The second comparison, if needed, drops *only* the final assistant reply
// of the requested thread. Its entire replacement travels on the wire.
fn fingerprint(scope: &str, project: &str, h: &History, counts: &[usize]) -> Option<String> {
    let stable: Vec<_> = h
        .threads
        .iter()
        .zip(counts)
        .map(|(t, &count)| {
            (
                &t.id,
                &t.turn_id,
                t.provider,
                &t.supervisor_for,
                Stable(&t.messages[..count]),
            )
        })
        .collect();
    let bytes = serde_json::to_vec(&("chat-prefix-v1", scope, project, stable)).ok()?;
    Some(dreaming_slp::sha256(&bytes))
}

impl Prefix {
    pub(super) fn for_view(scope: &str, project: &str, h: &History, prior: &str) -> Option<Self> {
        let mut counts: Vec<_> = h.threads.iter().map(settled).collect();
        let id = fingerprint(scope, project, h, &counts)?;
        let hint = tail(prior);
        let key = hint.map_or(prior, |(_, k)| k);
        let advance = hint.and_then(|(slot, from)| {
            let t = h.threads.get(slot)?;
            if from == id
                || t.status != "completed"
                || t.stopping
                || t.approval.is_some()
                || t.supervisor_for.is_some()
                || t.cockpit_pin.is_some()
                || !t.messages.last().is_some_and(|m| m.role == "assistant")
            {
                return None;
            }
            counts[slot] -= 1;
            let old = fingerprint(scope, project, h, &counts);
            counts[slot] += 1;
            (old.as_deref() == Some(from)).then(|| Advance {
                slot,
                from: from.to_owned(),
            })
        });
        Some(Self {
            reused: key == id || advance.is_some(),
            id,
            counts,
            advance,
        })
    }

    pub(super) fn skip(&self, index: usize) -> usize {
        if self.reused {
            self.counts[index] - usize::from(self.advance.as_ref().is_some_and(|a| a.slot == index))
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

    #[test]
    fn only_canonical_single_tail_hints_are_admitted() {
        let id = format!("sha256:{}", "a".repeat(64));
        for (slot, ok) in [
            ("0", true),
            ("65535", true),
            ("01", false),
            ("+3", false),
            ("65536", false),
            ("1:2", false),
            ("", false),
        ] {
            let mut headers = HeaderMap::new();
            let key = format!("v2:{slot}:{id}");
            headers.insert(HEADER, HeaderValue::from_str(&key).unwrap());
            assert_eq!(request(&headers).is_some(), ok, "{slot}");
            headers.append(HEADER, HeaderValue::from_str(&key).unwrap());
            assert!(request(&headers).is_none());
        }
    }

    #[test]
    fn completion_can_replace_its_own_tail_only_once_per_read() {
        let mut h = history();
        let view =
            |h: &History, prior: &str| Prefix::for_view("host", "project", h, prior).unwrap();
        let initial = view(&h, "v1");
        let hint = format!("v2:0:{}", initial.id);
        h.threads[0].message("assistant", "! 字".into());
        let running = view(&h, &hint);
        assert!(running.reused && running.advance.is_none());
        h.threads[0].status = "completed".into();
        let next = view(&h, &hint);
        assert_eq!((next.skip(0), next.skip(1)), (1, 2));
        assert_eq!(next.counts, [2, 2]);
        assert_eq!(next.advance.as_ref().unwrap().from, initial.id);
        assert_ne!(next.id, initial.id);
        assert!(!view(&h, &initial.id).reused); // older clients need a full read
        let settled = view(&h, &next.id);
        assert_eq!((settled.skip(0), settled.skip(1)), (2, 2));
        assert!(!view(&h, &format!("v2:1:{}", initial.id)).reused);
        assert!(!view(&h, &format!("v2:9:{}", initial.id)).reused);
        assert!(
            !Prefix::for_view("rotated", "project", &h, &hint)
                .unwrap()
                .reused
        );
        for n in 0..8 {
            let mut bad = h.clone();
            match n {
                0 => bad.threads[0].status = "interrupted".into(),
                1 => bad.threads[0].turn_id = "next".into(),
                2 => bad.threads[0].message("tool", "different".into()),
                3 => bad.threads[0].messages[0].text = "changed".to_owned().into(),
                4 => bad.threads[1].messages[1].text.push_str("other"),
                5 => bad.threads[0].stopping = true,
                6 => bad.threads.swap(0, 1),
                _ => bad.threads[0].messages[1].role = "tool".into(),
            }
            assert!(!view(&bad, &hint).reused, "change {n}");
        }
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
