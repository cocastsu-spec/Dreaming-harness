//! Cache a fingerprint only for large, settled bodies. Serialize and persist
//! exactly the original string. Large rollback clones share their immutable
//! body allocation until append; the cache remains private to each Text.
//! Deserialization always owns a fresh body. No mutable string reference escapes.
use super::Message;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{mem, ops::Deref, sync::{Arc, OnceLock}};

const LARGE_BODY_BYTES: usize = 4096;

#[derive(Clone)]
enum Body {
    Small(String),
    Shared(Arc<String>),
}

#[derive(Clone)]
pub(super) struct Text {
    body: Body,
    digest: OnceLock<Box<str>>,
}

// The persisted and public message is still precisely one string, not a
// tagged representation or a reference to another conversation.
impl Serialize for Text {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

impl From<String> for Text {
    fn from(body: String) -> Self {
        Self {
            body: if body.len() < LARGE_BODY_BYTES {
                Body::Small(body)
            } else {
                Body::Shared(Arc::new(body))
            },
            digest: OnceLock::new(),
        }
    }
}

impl Deref for Text {
    type Target = String;

    fn deref(&self) -> &String {
        match &self.body {
            Body::Small(body) => body,
            Body::Shared(body) => body.as_ref(),
        }
    }
}

impl Text {
    pub(super) fn push_str(&mut self, chunk: &str) {
        self.digest.take();
        // Preserve the old invalidation even for an empty append, but do
        // not detach an otherwise immutable large body in that case.
        if chunk.is_empty() {
            return;
        }
        match &mut self.body {
            Body::Small(body) => {
                body.push_str(chunk);
                if body.len() >= LARGE_BODY_BYTES {
                    self.body = Body::Shared(Arc::new(mem::take(body)));
                }
            }
            Body::Shared(body) => Arc::make_mut(body).push_str(chunk),
        }
    }

    // Include the tag so a short literal equal to the digest string can
    // never be mistaken for the corresponding long message.
    fn identity(&self) -> (bool, &str) {
        let body = self.deref();
        if body.len() < LARGE_BODY_BYTES {
            return (false, body.as_str());
        }
        (
            true,
            self.digest
                .get_or_init(|| dreaming_slp::sha256(body.as_bytes()).into_boxed_str()),
        )
    }
}

pub(super) struct Stable<'a>(pub(super) &'a [Message]);
impl Serialize for Stable<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|m| (m.at_ms, &m.role, m.text.identity())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_text_is_transparent_and_invalidated_only_on_the_mutated_copy() {
        let body = "🦀".repeat(2048);
        let original: Text = body.clone().into();
        assert!(original.digest.get().is_none());
        let (tag, fingerprint) = original.identity();
        assert!(tag);
        assert_eq!(fingerprint, dreaming_slp::sha256(body.as_bytes()));
        let literal: Text = fingerprint.to_owned().into();
        assert_ne!(literal.identity(), original.identity());
        let bytes = serde_json::to_vec(&original).unwrap();
        assert_eq!(bytes, serde_json::to_vec(&body).unwrap());
        let restored: Text = serde_json::from_slice(&bytes).unwrap();
        assert!(restored.digest.get().is_none());
        assert_eq!(restored.identity(), original.identity());
        let mut edited = original.clone();
        edited.push_str("!");
        assert!(edited.digest.get().is_none());
        assert_ne!(edited.identity(), original.identity());
        assert_eq!(original.identity().1, fingerprint);
    }


    // Compare serde's complete byte stream against a borrowed segmented
    // oracle. Do not allocate a second whole serialized History just to
    // compare it; this fixture measures exact body ownership, not RSS.
    fn exact_json<T: Serialize>(value: &T, expected: [&[u8]; 3]) {
        use std::io::{Error, ErrorKind, Write};
        struct Exact<'a> {
            parts: [&'a [u8]; 3],
            part: usize,
            offset: usize,
        }
        impl Write for Exact<'_> {
            fn write(&mut self, mut bytes: &[u8]) -> std::io::Result<usize> {
                let total = bytes.len();
                while !bytes.is_empty() {
                    while self.part < self.parts.len()
                        && self.offset == self.parts[self.part].len()
                    {
                        self.part += 1;
                        self.offset = 0;
                    }
                    let part = self.parts.get(self.part).ok_or_else(|| {
                        Error::new(ErrorKind::InvalidData, "extra serialized bytes")
                    })?;
                    let len = bytes.len().min(part.len() - self.offset);
                    if part[self.offset..self.offset + len] != bytes[..len] {
                        return Err(Error::new(ErrorKind::InvalidData, "different serialized bytes"));
                    }
                    self.offset += len;
                    bytes = &bytes[len..];
                }
                Ok(total)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let total = expected.iter().map(|p| p.len()).sum::<usize>();
        let mut out = Exact {
            parts: expected,
            part: 0,
            offset: 0,
        };
        serde_json::to_writer(&mut out, value).unwrap();
        let consumed = expected[..out.part].iter().map(|p| p.len()).sum::<usize>() + out.offset;
        assert_eq!(consumed, total, "missing serialized bytes");
    }

    #[test]
    fn actual_history_clone_has_zero_duplicate_large_body_bytes_and_detaches_one_mutation() {
        use super::super::History;
        use serde_json::json;
        use std::collections::BTreeSet;
        const THREADS: usize = 64;
        const ROWS: usize = 16;
        const BODY: usize = 64 * 1024;
        const PAYLOAD: usize = THREADS * ROWS * BODY;
        const MARKER: &str = "cow-00-15:";
        const APPEND: &str = "\n\"β🦀";

        // The real native History/Thread/Message representation, with the
        // same derived History::clone that production Relay uses before
        // persisting and committing a rollback candidate. No model/process.
        let mut h: History = serde_json::from_value(json!({
            "threads": (0..THREADS).map(|i| json!({
                "id": format!("fixture-{i}"),
                "provider": "codex",
                "title": "Fixture",
                "turnId": format!("turn-{i}"),
                "status": if i == 0 { "running" } else { "completed" },
                "messages": [],
                "stopping": false
            })).collect::<Vec<_>>(),
            "receipts": {}
        })).unwrap();
        for (ti, thread) in h.threads.iter_mut().enumerate() {
            for mi in 0..ROWS {
                let prefix = format!("cow-{ti:02}-{mi:02}:");
                let mut text = "x".repeat(BODY);
                text.replace_range(..prefix.len(), &prefix);
                assert_eq!(text.len(), BODY);
                thread.messages.push(Message {
                    at_ms: (ti * ROWS + mi + 1) as u64,
                    role: if mi % 2 == 0 { "user" } else { "assistant" }.into(),
                    text: text.into(),
                });
            }
        }

        let original_pointers: BTreeSet<_> = h.threads.iter()
            .flat_map(|t| t.messages.iter().map(|m| m.text.as_ptr()))
            .collect();
        assert_eq!(original_pointers.len(), THREADS * ROWS, "unrelated original bodies must not alias");
        let target = &h.threads[0].messages[ROWS - 1].text;
        let old_digest = target.identity().1.to_owned();
        assert_eq!(old_digest, dreaming_slp::sha256(target.as_bytes()));
        let stable_before = serde_json::to_vec(&Stable(&h.threads[0].messages)).unwrap();
        let raw = serde_json::to_vec(&h).unwrap();

        let mut next = h.clone();
        exact_json(&next, [&raw, &[], &[]]);
        let duplicate: usize = h.threads.iter().zip(&next.threads)
            .flat_map(|(a, b)| a.messages.iter().zip(&b.messages))
            .map(|(a, b)| {
                assert_eq!(a.text.len(), BODY);
                assert_eq!(b.text.as_str(), a.text.as_str());
                if a.text.as_ptr() == b.text.as_ptr() { 0 } else { b.text.len() }
            })
            .sum();
        eprintln!(
            "cow_history_fixture threads={THREADS} rows_per_thread={ROWS} body_bytes={BODY}              resident_payload_bytes={PAYLOAD} duplicate_large_body_bytes={duplicate}              serialized_bytes={} serialized_sha256={} text_inline_bytes={}",
            raw.len(), dreaming_slp::sha256(&raw), std::mem::size_of::<Text>(),
        );
        assert_eq!(duplicate, 0, "large payload bytes duplicated by real History::clone");

        // Use the actual native append path. Only one last assistant body
        // changes; every unrelated body remains shared and the original
        // remains byte-identical, including cached prefix identity.
        let marker = raw.windows(MARKER.len()).position(|w| w == MARKER.as_bytes()).unwrap();
        let insert_at = marker + BODY;
        assert_eq!(raw[marker - 1], b'"');
        assert_eq!(raw[insert_at], b'"');
        assert_eq!(&raw[marker..insert_at], h.threads[0].messages[ROWS - 1].text.as_bytes());
        next.threads[0].message("assistant", APPEND.into());
        assert_eq!(next.threads[0].messages.len(), ROWS);
        let mut detached = 0;
        for (ti, (a, b)) in h.threads.iter().zip(&next.threads).enumerate() {
            for (mi, (x, y)) in a.messages.iter().zip(&b.messages).enumerate() {
                if ti == 0 && mi == ROWS - 1 {
                    assert_ne!(x.text.as_ptr(), y.text.as_ptr());
                    assert_eq!(x.text.len(), BODY);
                    assert_eq!(y.text.strip_suffix(APPEND), Some(x.text.as_str()));
                    assert_eq!(y.text.identity().1, dreaming_slp::sha256(y.text.as_bytes()));
                    assert_ne!(y.text.identity().1, old_digest);
                    detached += 1;
                } else {
                    assert_eq!(x.text.as_ptr(), y.text.as_ptr());
                    assert_eq!(x.text.as_str(), y.text.as_str());
                }
            }
        }
        assert_eq!(detached, 1);
        assert_eq!(h.threads[0].messages[ROWS - 1].text.identity().1, old_digest);
        exact_json(&Stable(&h.threads[0].messages), [&stable_before, &[], &[]]);
        exact_json(&h, [&raw, &[], &[]]);
        let escaped = serde_json::to_vec(APPEND).unwrap();
        assert_eq!(escaped.first(), Some(&b'"'));
        assert_eq!(escaped.last(), Some(&b'"'));
        exact_json(&next, [&raw[..insert_at], &escaped[1..escaped.len() - 1], &raw[insert_at..]]);
        eprintln!("cow_history_fixture detached_bodies={detached} original_and_updated_json_exact=true");
    }


    #[test]
    fn cow_threshold_unicode_empty_append_independent_input_and_json_compatibility() {
        // Small text keeps its owned String, with no Arc allocation. UTF-8
        // byte length, not character count, selects the same 4096 threshold
        // used by the existing prefix digest.
        let mut raw = String::with_capacity(LARGE_BODY_BYTES + 16);
        raw.push_str(&"x".repeat(LARGE_BODY_BYTES - "β".len()));
        let pointer = raw.as_ptr();
        let mut small: Text = raw.into();
        assert!(matches!(&small.body, Body::Small(_)));
        assert_eq!(small.as_ptr(), pointer);
        assert_eq!(small.identity(), (false, small.as_str()));
        let small_clone = small.clone();
        assert_ne!(small_clone.as_ptr(), small.as_ptr());
        assert_eq!(small_clone.as_str(), small.as_str());

        // Sufficient reserved capacity makes promotion's no-body-copy
        // property observable separately from ordinary String growth.
        small.push_str("β");
        assert_eq!(small.len(), LARGE_BODY_BYTES);
        assert!(matches!(&small.body, Body::Shared(_)));
        assert_eq!(small.as_ptr(), pointer);
        assert_eq!(small_clone.len(), LARGE_BODY_BYTES - "β".len());
        let fingerprint = small.identity().1.to_owned();
        let independent: Text = small.as_str().to_owned().into();
        assert!(matches!(&independent.body, Body::Shared(_)));
        assert_eq!(independent.as_str(), small.as_str());
        assert_ne!(independent.as_ptr(), small.as_ptr(), "no global interning");

        let mut copy = small.clone();
        assert_eq!(small.as_ptr(), copy.as_ptr());
        assert_eq!(copy.digest.get().map(|d| d.as_ref()), Some(fingerprint.as_str()));
        copy.push_str("");
        assert!(copy.digest.get().is_none());
        assert_eq!(small.as_ptr(), copy.as_ptr(), "empty append must not detach");
        assert_eq!(small.identity().1, fingerprint);
        assert_eq!(copy.identity().1, fingerprint);
        copy.push_str("!");
        assert!(copy.digest.get().is_none());
        assert_ne!(small.as_ptr(), copy.as_ptr());
        assert_eq!(copy.strip_suffix("!"), Some(small.as_str()));
        assert_ne!(copy.identity().1, fingerprint);
        assert_eq!(small.identity().1, fingerprint);

        let mut raw = String::with_capacity(LARGE_BODY_BYTES + 16);
        raw.push_str(&"x".repeat(LARGE_BODY_BYTES));
        let pointer = raw.as_ptr();
        let mut unique: Text = raw.into();
        assert!(matches!(&unique.body, Body::Shared(_)));
        assert_eq!(unique.as_ptr(), pointer);
        unique.push_str("!");
        assert_eq!(unique.as_ptr(), pointer, "unique Arc must not duplicate its body");

        let escaped = format!("{}\n\r\t\0\"\\β🦀", "x".repeat(LARGE_BODY_BYTES));
        let text: Text = escaped.clone().into();
        let wire = serde_json::to_vec(&text).unwrap();
        assert_eq!(wire, serde_json::to_vec(&escaped).unwrap());
        assert_eq!(text.identity().1, dreaming_slp::sha256(escaped.as_bytes()));
        let restored: Text = serde_json::from_slice(&wire).unwrap();
        assert_eq!(restored.as_str(), escaped.as_str());
        assert_ne!(restored.as_ptr(), text.as_ptr());
        assert!(restored.digest.get().is_none());
        assert_eq!(serde_json::to_vec(&restored).unwrap(), wire);
        for invalid in ["null", "[]", "{}", "1", "true"] {
            assert_eq!(
                serde_json::from_str::<Text>(invalid).is_err(),
                serde_json::from_str::<String>(invalid).is_err(),
            );
        }
    }
}
