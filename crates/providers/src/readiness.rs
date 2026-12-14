//! Availability projection for the single runtime owner. Finding a client on
//! PATH never authorizes it. Only the owner can attach an existing, approved
//! writer. No process control, credentials, login probes or browser input here.
use crate::{
    valid, Binding, PreparedTurn, Provider, ProviderError as Error, ProviderSession, SendPermit,
};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    NotDetected,
    NotApproved,
    Disconnected,
    Ready,
}

impl Readiness {
    fn label(self) -> &'static str {
        match self {
            Self::NotDetected => "UNAVAILABLE (CLI not detected)",
            Self::NotApproved => "UNAVAILABLE (no approved connection)",
            Self::Disconnected => "UNAVAILABLE (connection lost)",
            Self::Ready => "READY (transport only)",
        }
    }
}

/// Redacted transport-only snapshot. No variant is a dispatch permit or a
/// statement about project isolation, token lifetime, quota or skill delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportCheck {
    UnsupportedRuntime,
    InvalidSelection,
    NotDetected,
    NotApproved,
    BindingMismatch,
    ExecutableUnavailable,
    Disconnected,
    Uncertain,
    Ready,
}
impl TransportCheck {
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedRuntime => "unsupported_runtime",
            Self::InvalidSelection => "invalid_selection",
            Self::NotDetected => "not_detected",
            Self::NotApproved => "not_approved",
            Self::BindingMismatch => "binding_mismatch",
            Self::ExecutableUnavailable => "executable_unavailable",
            Self::Disconnected => "disconnected",
            Self::Uncertain => "uncertain",
            Self::Ready => "ready",
        }
    }
    pub fn ready(&self) -> bool {
        *self == Self::Ready
    }
}

fn supported_model(model: &str) -> bool {
    valid(model)
        && model.trim() == model
        && !model.starts_with('-')
        && !["default", "unavailable"]
            .iter()
            .any(|name| model.eq_ignore_ascii_case(name))
}

/// A borrowed, host-observed identity. Never construct from messages, PATH or
/// configuration text supplied by a browser or peer.
pub struct Connection<'a> {
    pub executable: &'a Path,
    pub binding: &'a Binding,
    pub model: &'a str,
}

/// The runtime retains the sole lifecycle owner. The writer sends directly
/// with bounded I/O and reports None on expiry, revocation or lost connection.
/// connected() is a nonblocking read of verified handshake state, not a probe.
pub trait NativeWriter: Write + Send {
    fn connected(&self) -> Option<Connection<'_>>;
}

struct Slot {
    stamp: ExecutableStamp,
    executable: PathBuf,
    binding: Binding,
    model: String,
    writer: Box<dyn NativeWriter>,
    uncertain: bool,
}

impl Slot {
    fn check(&self) -> TransportCheck {
        if self.uncertain {
            return TransportCheck::Uncertain;
        }
        let Some(c) = self.writer.connected() else {
            return TransportCheck::Disconnected;
        };
        if c.binding != &self.binding
            || c.model != self.model
            || c.executable.as_os_str() != self.executable.as_os_str()
        {
            return TransportCheck::BindingMismatch;
        }
        if executable(&self.executable).as_ref() != Some(&self.stamp) {
            return TransportCheck::ExecutableUnavailable;
        }
        TransportCheck::Ready
    }
}

// Cheap drift check for a host-approved local executable, not a substitute
// for host attestation, a file lease, or verification of the running image.
#[derive(PartialEq, Eq)]
pub(crate) struct ExecutableStamp {
    len: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
    #[cfg(windows)]
    created: u64,
}

pub(crate) fn executable(path: &Path) -> Option<ExecutableStamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(windows)]
    use std::os::windows::fs::MetadataExt;
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return None;
        }
    }
    let meta = path.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    let permitted = meta.mode() & 0o111 != 0;
    #[cfg(windows)]
    let permitted = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("exe"));
    #[cfg(not(any(unix, windows)))]
    let permitted = false;
    if !permitted {
        return None;
    }
    Some(ExecutableStamp {
        len: meta.len(),
        modified: meta.modified().ok()?,
        #[cfg(unix)]
        identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        #[cfg(windows)]
        created: meta.creation_time(),
    })
}

/// Ephemeral connections never survive restart. Startup hints only look
/// for native binaries; shell shims are not native executable bindings.
pub struct NativeClients {
    detected: [bool; 2],
    slots: Vec<Slot>,
}
impl Default for NativeClients {
    fn default() -> Self {
        let path = std::env::var_os("PATH").unwrap_or_default();
        Self::from_paths(std::env::split_paths(&path))
    }
}

impl NativeClients {
    fn from_paths(paths: impl Iterator<Item = PathBuf>) -> Self {
        let mut detected = [false; 2];
        for dir in paths.filter(|dir| dir.is_absolute()) {
            #[cfg(windows)]
            if dir.as_os_str().to_string_lossy().starts_with(r"\\") {
                continue;
            }
            for (i, name) in ["codex", "claude"].into_iter().enumerate() {
                if !detected[i] {
                    detected[i] =
                        executable(&dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
                            .is_some();
                }
            }
            if detected == [true, true] {
                break;
            }
        }
        Self {
            detected,
            slots: vec![],
        }
    }

    pub fn readiness(&self, provider: Provider) -> Readiness {
        let mut found = false;
        for slot in self.slots.iter().filter(|s| s.binding.provider == provider) {
            if slot.check().ready() {
                return Readiness::Ready;
            }
            found = true;
        }
        if found {
            Readiness::Disconnected
        } else if self.detected[match provider {
            Provider::Codex => 0,
            Provider::Claude => 1,
        }] {
            Readiness::NotApproved
        } else {
            Readiness::NotDetected
        }
    }

    /// A selected profile may refer to a different instance than the visible
    /// READY provider. Require a freshly authorized, exact host connection.
    /// The caller checks project, policy, isolation and expiry independently.
    /// No attach, network probe, provider creation, token or write is performed.
    pub fn preflight(
        &self,
        runtime: &str,
        instance: &str,
        model: &str,
        approved: Option<&Connection<'_>>,
    ) -> TransportCheck {
        let (provider, index) = match runtime {
            "codex" => (Provider::Codex, 0),
            "claude" => (Provider::Claude, 1),
            _ => return TransportCheck::UnsupportedRuntime,
        };
        if !valid(instance) || instance.trim() != instance || !supported_model(model) {
            return TransportCheck::InvalidSelection;
        }
        let Some(a) = approved else {
            return if self.detected[index]
                || self.slots.iter().any(|s| s.binding.provider == provider)
            {
                TransportCheck::NotApproved
            } else {
                TransportCheck::NotDetected
            };
        };
        if a.binding.provider != provider
            || a.binding.instance_id != instance
            || a.model != model
            || !a.binding.valid()
            || !crate::protocol::continuable(a.binding)
        {
            return TransportCheck::BindingMismatch;
        }
        let Some(slot) = self.slots.iter().find(|s| &s.binding == a.binding) else {
            return TransportCheck::Disconnected;
        };
        // Never touch a caller-selected file. Only re-stat the pinned slot path.
        if slot.model != model || slot.executable.as_os_str() != a.executable.as_os_str() {
            return TransportCheck::BindingMismatch;
        }
        slot.check()
    }

    /// This notice deliberately doesn't grant a start capability. Previously
    /// queued local plans remain non-executable even when a writer connects.
    pub fn planning_notice(&self) -> String {
        format!(
            "Local planning only. Codex: {}. Claude: {}. Plans never launch automatically.",
            self.readiness(Provider::Codex).label(),
            self.readiness(Provider::Claude).label()
        )
    }

    /// Host-only installation after validating the executable, authentication,
    /// protocol and model. The trusted expectation and observed connection must
    /// agree. No fallback from a missing approved path to a PATH candidate.
    pub fn attach(
        &mut self,
        approved: Connection<'_>,
        writer: Box<dyn NativeWriter>,
    ) -> Result<(), Error> {
        if !crate::protocol::continuable(approved.binding) {
            return Err(Error::Unsupported);
        }
        if !approved.executable.is_absolute()
            || !approved.binding.valid()
            || !supported_model(approved.model)
        {
            return Err(Error::Invalid);
        }
        if self.slots.iter().any(|s| &s.binding == approved.binding) {
            return Err(Error::DuplicateConflict);
        }
        let slot = Slot {
            stamp: executable(approved.executable).ok_or(Error::Invalid)?,
            executable: approved.executable.into(),
            binding: approved.binding.clone(),
            model: approved.model.into(),
            writer,
            uncertain: false,
        };
        if !slot.check().ready() {
            return Err(Error::Denied);
        }
        self.slots.push(slot);
        Ok(())
    }

    /// The owner reconciles existing claims before replacing a writer.
    pub fn detach(&mut self, binding: &Binding) {
        self.slots.retain(|s| &s.binding != binding);
    }

    /// Call from the existing durable dispatch callback, never a UI handler.
    /// The host has just rechecked the profile, grants, quota and claim.
    pub fn handoff(
        &mut self,
        turn: PreparedTurn,
        session: &mut ProviderSession,
        current: &SendPermit,
        current_epoch: u64,
    ) -> Result<(), Error> {
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.binding == current.binding && s.model == current.model)
            .ok_or(Error::Denied)?;
        if !slot.check().ready() {
            return Err(Error::Denied);
        }
        let outcome = turn.handoff(session, current, current_epoch, &mut slot.writer);
        if outcome == Err(Error::Unknown) {
            slot.uncertain = true;
        }
        outcome
    }
}
