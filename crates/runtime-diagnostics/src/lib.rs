//! A bounded observer for structured Cargo stdout and trusted child exits.
//!
//! No command or file operation is initiated here. Only the local host can
//! issue the run binding, prove the source manifest, launch a registered
//! command and capture its wait status. Worker stdout is not authority.
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use std::{
    fmt,
    num::{NonZeroU32, NonZeroU64},
    path::Path,
};

mod cargo;
pub use cargo::{Collector, MAX_DIAGNOSTICS, MAX_LINE_BYTES, MAX_STREAM_BYTES};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BuildDigest([u8; 32]);

impl BuildDigest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }
}

impl fmt::Display for BuildDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for BuildDigest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// Host-issued opaque numeric identifiers. They are not a filesystem path,
/// authenticated session token, or authorization accepted from the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ScopeStamp {
    workspace: NonZeroU64,
    session: NonZeroU64,
    turn: NonZeroU64,
    grant_epoch: NonZeroU64,
}

impl ScopeStamp {
    pub fn new(
        workspace: NonZeroU64,
        session: NonZeroU64,
        turn: NonZeroU64,
        grant_epoch: NonZeroU64,
    ) -> Self {
        Self {
            workspace,
            session,
            turn,
            grant_epoch,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CargoCommand {
    Check,
    Build,
    /// Real test execution, not compilation-only.
    Test,
    TestBuild,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Command {
    Cargo { command: CargoCommand },
    RunArtifact { expected_artifact: BuildDigest },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct RunBinding {
    scope: ScopeStamp,
    run: NonZeroU64,
    command: Command,
    /// The host identifies exact source/build inputs independently of stdout.
    candidate: BuildDigest,
}

impl RunBinding {
    pub fn cargo(
        scope: ScopeStamp,
        run: NonZeroU64,
        command: CargoCommand,
        candidate: BuildDigest,
    ) -> Self {
        Self {
            scope,
            run,
            command: Command::Cargo { command },
            candidate,
        }
    }

    pub fn direct_runtime(
        scope: ScopeStamp,
        run: NonZeroU64,
        candidate: BuildDigest,
        expected_artifact: BuildDigest,
    ) -> Self {
        Self {
            scope,
            run,
            command: Command::RunArtifact { expected_artifact },
            candidate,
        }
    }
}

#[derive(Clone, Copy)]
pub struct SourceEntry<'a> {
    /// Exact UTF-8 spelling expected from the trusted build, relative to its
    /// approved project root. This value is never exported by the collector.
    pub relative_path: &'a str,
    pub file_id: NonZeroU32,
}

/// In-memory projection of the host's verified source inventory. This module
/// never statistics/opens/canonicalizes a path from Cargo. The host must resolve
/// file IDs separately under the approved root and verify the current revision
/// before using them for navigation or editing.
pub struct SourceManifest<'a> {
    manifest: &'a str,
    sources: &'a [SourceEntry<'a>],
}

fn approved_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path
            .bytes()
            .any(|b| b == b'\\' || b == b':' || b == b'%' || b.is_ascii_control())
        && !path.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".." && !p.starts_with('<'))
}

impl<'a> SourceManifest<'a> {
    /// Pass the canonical manifest from the host, not paths suggested in a
    /// compiler message. Relative source entries are exact, unique keys.
    pub fn new(manifest: &'a Path, sources: &'a [SourceEntry<'a>]) -> Result<Self, Error> {
        let raw = manifest.to_str().ok_or(Error::SourceManifest)?;
        if !manifest.is_absolute()
            || raw.len() > 4096
            || raw.chars().any(char::is_control)
            || manifest.file_name().and_then(|s| s.to_str()) != Some("Cargo.toml")
            || manifest.components().any(|part| {
                matches!(
                    part,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
            || sources.len() > 256
        {
            return Err(Error::SourceManifest);
        }
        for (i, entry) in sources.iter().enumerate() {
            if !approved_relative(entry.relative_path)
                || sources[..i].iter().any(|old| {
                    old.relative_path == entry.relative_path || old.file_id == entry.file_id
                })
            {
                return Err(Error::SourceManifest);
            }
        }
        Ok(Self {
            manifest: raw,
            sources,
        })
    }

    fn file_id(&self, path: &str) -> Option<NonZeroU32> {
        if !approved_relative(path) {
            return None;
        }
        self.sources
            .iter()
            .find(|entry| entry.relative_path == path)
            .map(|entry| entry.file_id)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompilerCode(u16);

impl CompilerCode {
    pub fn number(self) -> u16 {
        self.0
    }

    fn parse(raw: &str) -> Option<Self> {
        let digits = raw.strip_prefix('E')?;
        if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok().map(Self)
    }
}

impl fmt::Display for CompilerCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "E{:04}", self.0)
    }
}

impl Serialize for CompilerCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct SourceSpan {
    pub file_id: NonZeroU32,
    pub line_start: NonZeroU32,
    pub column_start: NonZeroU32,
    pub line_end: NonZeroU32,
    pub column_end: NonZeroU32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: Option<CompilerCode>,
    pub location: Option<SourceSpan>,
}

/// Native status observed by the host's waiter, never a claim in stdout.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum WaitStatus {
    Exited(i32),
    Signaled(u32),
    TimedOut,
    Cancelled,
    Lost,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildOutcome {
    #[default]
    NotObserved,
    Passed,
    Failed,
    Inconsistent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Succeeded,
    CompileFailure,
    /// Cargo's child command failed after a successful compile. This alone
    /// cannot tell whether the test executable ran.
    PostBuildFailure,
    RuntimeSuccess,
    RuntimeFailure,
    Interrupted,
    Incomplete,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct StreamQuality {
    pub ignored_rows: u32,
    pub malformed_rows: u32,
    pub oversized_rows: u32,
    pub diagnostics_omitted: u32,
    pub stream_limited: bool,
    pub unterminated_record: bool,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct RunReceipt {
    pub schema_version: u8,
    pub binding: RunBinding,
    pub build: BuildOutcome,
    pub outcome: RunOutcome,
    pub status: WaitStatus,
    pub diagnostics: Vec<Diagnostic>,
    pub quality: StreamQuality,
}

impl RunReceipt {
    /// Receive the actual digest of the executable authenticated at launch,
    /// and its native wait status, from the trusted host. No stdout parser
    /// can construct the artifact observation.
    pub fn direct_runtime(
        binding: RunBinding,
        observed_artifact: BuildDigest,
        status: WaitStatus,
    ) -> Result<Self, Error> {
        let Command::RunArtifact { expected_artifact } = binding.command else {
            return Err(Error::Command);
        };
        if expected_artifact != observed_artifact {
            return Err(Error::Artifact);
        }
        let outcome = match status {
            WaitStatus::Exited(0) => RunOutcome::RuntimeSuccess,
            WaitStatus::Exited(_) | WaitStatus::Signaled(_) => RunOutcome::RuntimeFailure,
            WaitStatus::TimedOut | WaitStatus::Cancelled => RunOutcome::Interrupted,
            WaitStatus::Lost => RunOutcome::Incomplete,
        };
        Ok(Self {
            schema_version: 1,
            binding,
            build: BuildOutcome::NotObserved,
            outcome,
            status,
            diagnostics: Vec::new(),
            quality: StreamQuality::default(),
        })
    }

    /// Compare against the current expected binding supplied by the host
    /// before reusing a projected result or resolving any source ID.
    pub fn verify_binding(&self, expected: RunBinding) -> Result<(), Error> {
        if self.schema_version != 1 || self.binding != expected {
            return Err(Error::Binding);
        }
        Ok(())
    }

    pub fn digest(&self) -> Result<BuildDigest, Error> {
        let mut hash = Sha256::new();
        hash.update(b"dreaming.runtime.receipt.v1\0");
        hash.update(serde_json::to_vec(self).map_err(|_| Error::Encoding)?);
        Ok(BuildDigest(hash.finalize().into()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    SourceManifest,
    Binding,
    Command,
    Artifact,
    Encoding,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SourceManifest => "invalid source manifest",
            Self::Binding => "runtime receipt binding differs",
            Self::Command => "runtime observation uses the wrong command family",
            Self::Artifact => "observed executable does not match the host artifact pin",
            Self::Encoding => "receipt encoding failed",
        })
    }
}

impl std::error::Error for Error {}
