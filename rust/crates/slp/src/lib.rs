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
