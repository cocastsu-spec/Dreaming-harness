//! Private, same-process build-output cache for one host-approved synthetic
//! preview. It is not a build service, execution policy, test-result cache,
//! shared CAS, package cache, or source of authority. There is no child-facing
//! protocol: callers cannot choose storage paths, output names, or commands.

use serde::{de, Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{fmt, num::NonZeroU64, time::Duration};

pub const MAX_ASSET_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ENTRY_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 16;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TTL: Duration = Duration::from_secs(600);
const DOMAIN: &[u8] = b"dreaming.static-preview-cache.fixture.v1\0";

/// SHA-256 of actual bytes, represented as exactly 64 lowercase hex digits.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Digest([u8; 32]);

impl Digest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for Digest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Hex;
        fn nibble(x: u8) -> Option<u8> {
            match x {
                b'0'..=b'9' => Some(x - b'0'),
                b'a'..=b'f' => Some(x - b'a' + 10),
                _ => None,
            }
        }
        impl de::Visitor<'_> for Hex {
            type Value = Digest;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a lowercase SHA-256 digest")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Digest, E> {
                if text.len() != 64 {
                    return Err(E::invalid_length(text.len(), &self));
                }
                let mut digest = [0; 32];
                for (pair, byte) in text.as_bytes().as_chunks::<2>().0.iter().zip(&mut digest) {
                    let a = nibble(pair[0]).ok_or_else(|| E::custom("invalid digest"))?;
                    let b = nibble(pair[1]).ok_or_else(|| E::custom("invalid digest"))?;
                    *byte = a * 16 + b;
                }
                Ok(Digest(digest))
            }
        }
        deserializer.deserialize_str(Hex)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetKind {
    Index,
    Script,
    Style,
}

impl AssetKind {
    pub const ALL: [Self; 3] = [Self::Index, Self::Script, Self::Style];

    pub const fn route(self) -> &'static str {
        match self {
            Self::Index => "/",
            Self::Script => "/app.js",
            Self::Style => "/app.css",
        }
    }

    const fn ordinal(self) -> usize {
        match self {
            Self::Index => 0,
            Self::Script => 1,
            Self::Style => 2,
        }
    }
}

/// These values are supplied independently by the trusted fixture owner,
/// not read out of the candidate's output manifest.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OutputPins {
    pub index: Digest,
    pub script: Digest,
    pub style: Digest,
}

impl OutputPins {
    pub const fn get(self, item: AssetKind) -> Digest {
        match item {
            AssetKind::Index => self.index,
            AssetKind::Script => self.script,
            AssetKind::Style => self.style,
        }
    }
}

/// Only immutable, normalized bytes from the three expected fixture routes.
/// No executable, file name, archive member, or diagnostic can be returned.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Assets([Vec<u8>; 3]);

impl Assets {
    pub fn new(index: Vec<u8>, script: Vec<u8>, style: Vec<u8>) -> Result<Self, Error> {
        Self::from_array([index, script, style])
    }

    fn from_array(values: [Vec<u8>; 3]) -> Result<Self, Error> {
        if values
            .iter()
            .any(|bytes| bytes.is_empty() || bytes.len() > MAX_ASSET_BYTES)
            || values.iter().map(Vec::len).sum::<usize>() > MAX_ENTRY_BYTES
        {
            return Err(Error::Limit);
        }
        Ok(Self(values))
    }

    pub fn get(&self, item: AssetKind) -> &[u8] {
        &self.0[item.ordinal()]
    }

    pub fn pins(&self) -> OutputPins {
        OutputPins {
            index: Digest::of(self.get(AssetKind::Index)),
            script: Digest::of(self.get(AssetKind::Script)),
            style: Digest::of(self.get(AssetKind::Style)),
        }
    }

    fn sizes(&self) -> [usize; 3] {
        self.0.each_ref().map(Vec::len)
    }
}

/// Host-created closed recipe. Do not construct this from request fields. If
/// the owner cannot attest the complete deterministic recipe, build uncached.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FixtureRecipe {
    pub approved_fixture_source_sha256: Digest,
    pub recipe_sha256: Digest,
    pub producer_sha256: Digest,
    pub toolchain_sha256: Digest,
    pub platform_sha256: Digest,
    pub environment_sha256: Digest,
    pub expected: OutputPins,
}

impl FixtureRecipe {
    pub fn key(&self) -> Digest {
        let mut hash = Sha256::new();
        hash.update(DOMAIN);
        for (tag, value) in [
            ("source", self.approved_fixture_source_sha256),
            ("recipe", self.recipe_sha256),
            ("producer", self.producer_sha256),
            ("toolchain", self.toolchain_sha256),
            ("platform", self.platform_sha256),
            ("environment", self.environment_sha256),
        ] {
            key_item(&mut hash, tag, value);
        }
        // Lexical order of these three fixed routes is /, /app.css, /app.js.
        for item in [AssetKind::Index, AssetKind::Style, AssetKind::Script] {
            key_item(&mut hash, item.route(), self.expected.get(item));
        }
        Digest(hash.finalize().into())
    }
}

fn key_item(hash: &mut Sha256, tag: &str, digest: Digest) {
    hash.update((tag.len() as u32).to_be_bytes());
    hash.update(tag.as_bytes());
    hash.update(32u32.to_be_bytes());
    hash.update(digest.0);
}

/// The scope anchor is in-process only: it is intentionally non-serializable.
pub struct PreparedFixture {
    key: Digest,
    pins: OutputPins,
    anchor: std::sync::Arc<()>,
    epoch: NonZeroU64,
}

impl PreparedFixture {
    pub const fn key(&self) -> Digest {
        self.key
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub entries: usize,
    pub bytes: usize,
    pub ttl: Duration,
    pub operation_budget: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: MAX_ENTRIES,
            bytes: MAX_CACHE_BYTES,
            ttl: MAX_TTL,
            operation_budget: Duration::from_secs(2),
        }
    }
}

impl Limits {
    fn validate(self) -> Result<Self, Error> {
        if self.entries == 0
            || self.entries > MAX_ENTRIES
            || self.bytes == 0
            || self.bytes > MAX_CACHE_BYTES
            || self.ttl.is_zero()
            || self.ttl > MAX_TTL
            || self.operation_budget.is_zero()
            || self.operation_budget > Duration::from_secs(2)
        {
            return Err(Error::Limit);
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unsupported,
    InvalidOwnerDirectory,
    Limit,
    Io,
    ScopeRevoked,
    BindingMismatch,
    OutputMismatch,
    Deadline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Miss {
    Absent,
    Expired,
    Corrupt,
    ScopeRevoked,
    BindingMismatch,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Lookup {
    Hit(Assets),
    Miss(Miss),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Store {
    Published,
    VerifiedExisting,
    Expired,
    Corrupt,
    AtCapacity,
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::OwnerCache;

#[cfg(not(target_os = "linux"))]
pub struct OwnerCache;

#[cfg(not(target_os = "linux"))]
impl OwnerCache {
    pub fn create(_: &std::path::Path, _: NonZeroU64) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn with_limits(_: &std::path::Path, _: NonZeroU64, _: Limits) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn prepare(&self, _: FixtureRecipe) -> Result<PreparedFixture, Error> {
        Err(Error::Unsupported)
    }

    pub fn lookup(&self, _: &PreparedFixture) -> Lookup {
        Lookup::Miss(Miss::Unavailable)
    }

    pub fn store(&self, _: &PreparedFixture, _: &Assets) -> Result<Store, Error> {
        Err(Error::Unsupported)
    }

    pub fn revoke(&self) {}
}
