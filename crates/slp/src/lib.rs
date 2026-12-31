//! Pure SLP decisions. Persist state and intents in one compare-and-swap transaction.
//! Only trusted adapters may supply actor, artifact and provider observations.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod launch;
mod service;
pub use launch::*;
pub use service::*;
mod mission;
mod profiles;
pub use mission::*;
pub use profiles::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Conflict,
    Denied,
    Unavailable,
    MissingSkill,
    MissingReceipt,
    Unsupported,
    Stale,
    Duplicate,
    Capacity,
    Dependency,
    Cycle,
    ReviewLimit,
    Outstanding,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
fn require(test: bool, error: Error) -> Result<(), Error> {
    if test {
        Ok(())
    } else {
        Err(error)
    }
}

fn text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 4096 && !s.contains('\0')
}
fn hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn digest(s: &str) -> bool {
    let raw = s.strip_prefix("sha256:").unwrap_or(s);
    raw.len() == 64 && hex(raw)
}
pub fn sha256(s: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(s))
}

// Hash the exact bytes produced by serde_json without retaining the entire
// encoded value. Preserve the same digest spelling as sha256 and return no
// digest if serialization does not complete successfully.
pub fn sha256_json<T: Serialize + ?Sized>(value: &T) -> Option<String> {
    struct HashWriter(Sha256);
    impl std::io::Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut writer = HashWriter(Sha256::new());
    serde_json::to_writer(&mut writer, value).ok()?;
    Some(format!("sha256:{:x}", writer.0.finalize()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManifestPin {
    pub profile_id: String,
    pub profile_version: u64,
    pub manifest_digest: String,
}
impl ManifestPin {
    fn valid(&self) -> bool {
        text(&self.profile_id) && self.profile_version > 0 && digest(&self.manifest_digest)
    }
}

pub mod checkout;

pub mod document;

#[cfg(test)]
mod json_digest_tests {
    use super::*;
    use serde::ser::SerializeSeq;

    #[test]
    fn streamed_json_digest_is_exactly_the_buffered_serde_bytes() {
        let value = serde_json::json!({
            "empty": [],
            "text": "β🦀\n\"\\\u{0000}\t",
            "short": "\"".repeat(4095),
            "long": "x".repeat(4096),
            "nested": {"some": true, "none": null, "number": 18446744073709551615_u64}
        });
        for body in [serde_json::Value::Null, value] {
            let bytes = serde_json::to_vec(&body).unwrap();
            assert_eq!(sha256_json(&body), Some(sha256(&bytes)));
        }
    }

    #[test]
    fn streamed_json_digest_never_returns_partial_hash_on_serialization_error() {
        struct PartialFailure;

        impl Serialize for PartialFailure {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut seq = serializer.serialize_seq(Some(2))?;
                seq.serialize_element("partial output")?;
                Err(serde::ser::Error::custom("fixture failure after writing"))
            }
        }

        assert!(serde_json::to_vec(&PartialFailure).is_err());
        assert_eq!(sha256_json(&PartialFailure), None);
    }
}
