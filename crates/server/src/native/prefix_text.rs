//! Cache a fingerprint only for large, settled bodies. Serialize and persist
//! exactly the original string. Cloning or deserializing never shares the
//! cached identity of another body. No mutable string reference escapes.
use super::Message;
use serde::{Deserialize, Serialize, Serializer};
use std::{ops::Deref, sync::OnceLock};

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Text {
    body: String,
    #[serde(skip)]
    digest: OnceLock<Box<str>>,
}

impl From<String> for Text {
    fn from(body: String) -> Self {
        Self {
            body,
            digest: OnceLock::new(),
        }
    }
}

impl Deref for Text {
    type Target = String;

    fn deref(&self) -> &String {
        &self.body
    }
}

impl Text {
    pub(super) fn push_str(&mut self, chunk: &str) {
        self.digest.take();
        self.body.push_str(chunk);
    }

    // Include the tag so a short literal equal to the digest string can
    // never be mistaken for the corresponding long message.
    fn identity(&self) -> (bool, &str) {
        if self.body.len() < 4096 {
            return (false, &self.body);
        }
        (
            true,
            self.digest
                .get_or_init(|| dreaming_slp::sha256(self.body.as_bytes()).into_boxed_str()),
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
}
