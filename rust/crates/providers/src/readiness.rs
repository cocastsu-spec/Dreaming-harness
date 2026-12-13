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
    executable: PathBuf,
    binding: Binding,
    model: String,
    writer: Box<dyn NativeWriter>,
    uncertain: bool,
}

impl Slot {
    fn ready(&self) -> bool {
        !self.uncertain
            && self.writer.connected().is_some_and(|c| {
                c.binding == &self.binding
                    && c.model == self.model
                    && c.executable == self.executable
            })
    }
}

fn executable_file(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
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
                    detected[i] = executable_file(
                        &dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
                    );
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
            if slot.ready() {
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
            || !executable_file(approved.executable)
            || !approved.binding.valid()
            || !valid(approved.model)
            || approved.model.trim() != approved.model
            || approved.model.starts_with('-')
            || ["default", "unavailable"]
                .iter()
                .any(|name| approved.model.eq_ignore_ascii_case(name))
        {
            return Err(Error::Invalid);
        }
        if self.slots.iter().any(|s| &s.binding == approved.binding) {
            return Err(Error::DuplicateConflict);
        }
        let slot = Slot {
            executable: approved.executable.into(),
            binding: approved.binding.clone(),
            model: approved.model.into(),
            writer,
            uncertain: false,
        };
        if !slot.ready() {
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
        if !slot.ready() {
            return Err(Error::Denied);
        }
        let outcome = turn.handoff(session, current, current_epoch, &mut slot.writer);
        if outcome == Err(Error::Unknown) {
            slot.uncertain = true;
        }
        outcome
    }
}
