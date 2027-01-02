//! Private, local-only host state. An actual native adapter must authorize
//! the human action and hold the project lease; this module is not an IPC
//! boundary and confers no execution grant. No production adapter is wired.
use super::{InputReceipt, PtyExit, PtyProcess, PtyRead, PtySize};
use dreaming_slp::checkout::{LocalWorktreeSelection, ReadError};
use std::{
    ffi::OsString,
    io::{self, ErrorKind},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_SESSIONS: usize = 4;
const IO_BUDGET: Duration = Duration::from_millis(100);
const EXIT_BUDGET: Duration = Duration::from_millis(250);

/// Opaque, in-process and not serializable. Never use this as a grant.
#[derive(Clone)]
pub struct TerminalSessionId(Arc<()>);

impl TerminalSessionId {
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CloseSummary {
    pub closed: usize,
    pub confirmed_exits: usize,
}

/// Move-only native preview. It pins the chosen checkout before the owner
/// confirms but cannot start a process or survive a window rebind.
pub struct PreparedTerminal {
    scope: Arc<()>,
    worktree: String,
    selection: LocalWorktreeSelection,
}

struct Session {
    id: TerminalSessionId,
    worktree: String,
    selection: LocalWorktreeSelection,
    process: PtyProcess,
}

/// Owned by exactly one trusted native window; not shareable with a webview
/// or worker. Only its explicit owner action calls start. Switch never starts.
/// There is no background monitor: the host must call revoke/rebind on
/// authority/window changes. Cleanup is limited to each child's original
/// process group; do not use for shells or programs that launch detached jobs.
pub struct OwnerTerminals {
    git: PathBuf,
    project: PathBuf,
    program: PathBuf,
    args: Vec<OsString>,
    sessions: Vec<Session>,
    active: Option<TerminalSessionId>,
    scope: Arc<()>,
    revoked: bool,
}

impl OwnerTerminals {
    /// All inputs come from trusted host configuration, not a request. The
    /// fixed program/argv is selected once, never from a worktree or webview.
    /// Construction does not execute anything.
    pub fn new(
        git: PathBuf,
        project: PathBuf,
        program: PathBuf,
        args: Vec<OsString>,
    ) -> io::Result<Self> {
        if !git.is_absolute()
            || !project.is_absolute()
            || !program.is_absolute()
            || program.canonicalize().as_deref().ok() != Some(program.as_path())
            || program.starts_with(&project)
            || !program.is_file()
        {
            return Err(failure(ErrorKind::InvalidInput));
        }
        Ok(Self {
            git,
            project,
            program,
            args,
            sessions: Vec::new(),
            active: None,
            scope: Arc::new(()),
            revoked: false,
        })
    }

    /// Read and pin a Git checkout for the local owner. No launch. Starting
    /// another selection makes any earlier, unconfirmed choice inadmissible.
    pub fn preview_worktree(&mut self, worktree: &str) -> io::Result<PreparedTerminal> {
        if self.revoked {
            return Err(failure(ErrorKind::PermissionDenied));
        }
        self.scope = Arc::new(());
        let selection = LocalWorktreeSelection::capture(&self.git, &self.project, worktree)
            .map_err(scope_error)?;
        Ok(PreparedTerminal {
            scope: self.scope.clone(),
            worktree: worktree.into(),
            selection,
        })
    }

    /// Called only after the native host verifies an explicit local human
    /// gesture and its current authority. Sole entry point that creates a PTY.
    pub fn start_from_native_action(
        &mut self,
        prepared: PreparedTerminal,
        size: PtySize,
    ) -> io::Result<TerminalSessionId> {
        if self.revoked
            || !Arc::ptr_eq(&self.scope, &prepared.scope)
            || self.program.starts_with(&self.project)
            || self.program.canonicalize().as_deref().ok() != Some(self.program.as_path())
        {
            return Err(failure(ErrorKind::PermissionDenied));
        }
        let PreparedTerminal {
            worktree,
            selection,
            ..
        } = prepared;
        if self.sessions.iter().any(|s| s.worktree == worktree) {
            return Err(failure(ErrorKind::AlreadyExists));
        }
        if self.sessions.len() == MAX_SESSIONS {
            return Err(failure(ErrorKind::WouldBlock));
        }
        let cwd = selection
            .current_directory(&self.git, &self.project)
            .map_err(scope_error)?;
        let process = PtyProcess::spawn_at(&self.program, &self.args, cwd, size)?;
        let id = TerminalSessionId(Arc::new(()));
        self.sessions.push(Session {
            id: id.clone(),
            worktree,
            selection,
            process,
        });
        self.active = Some(id.clone());
        Ok(id)
    }

    pub fn activate(&mut self, id: &TerminalSessionId) -> io::Result<()> {
        let i = self.index(id)?;
        self.check_registration(i)?;
        self.active = Some(id.clone());
        Ok(())
    }

    /// Exact active ID is required for I/O so delayed native input cannot
    /// attach to another worktree on switch; a foreign ID never closes a PTY.
    pub fn input(
        &mut self,
        id: &TerminalSessionId,
        bytes: &[u8],
        deadline: Instant,
    ) -> io::Result<InputReceipt> {
        self.active_process(id)?.write_input(bytes, limit(deadline))
    }

    pub fn read(
        &mut self,
        id: &TerminalSessionId,
        max: usize,
        deadline: Instant,
    ) -> io::Result<PtyRead> {
        self.active_process(id)?.read_chunk(max, limit(deadline))
    }

    pub fn resize(&mut self, id: &TerminalSessionId, size: PtySize) -> io::Result<PtySize> {
        self.active_process(id)?.resize(size)
    }

    pub fn close(&mut self, id: &TerminalSessionId) -> io::Result<Option<PtyExit>> {
        let i = self.index(id)?;
        self.close_index(i)
    }

    /// Flush all sessions even for a same-path rebind. Old handles are dead;
    /// the next project may spawn only on a separate explicit human action.
    pub fn rebind(&mut self, project: PathBuf) -> CloseSummary {
        let closed = self.close_all();
        self.scope = Arc::new(());
        self.project = project;
        closed
    }

    /// Permanent revocation of this window owner; later rebind cannot reopen.
    pub fn revoke(&mut self) -> CloseSummary {
        self.revoked = true;
        self.close_all()
    }

    fn index(&self, id: &TerminalSessionId) -> io::Result<usize> {
        self.sessions
            .iter()
            .position(|s| s.id.same(id))
            .ok_or_else(|| failure(ErrorKind::PermissionDenied))
    }

    fn check_registration(&mut self, i: usize) -> io::Result<()> {
        // Favor live correctness until a platform-native grant/revocation
        // notification contract exists. This is not latency-qualified.
        if let Err(error) = self.sessions[i]
            .selection
            .current_directory(&self.git, &self.project)
        {
            let disposition = self.close_index(i);
            return Err(registration_close_error(error, disposition));
        }
        Ok(())
    }

    fn active_process(&mut self, id: &TerminalSessionId) -> io::Result<&mut PtyProcess> {
        if self.revoked || !self.active.as_ref().is_some_and(|active| active.same(id)) {
            return Err(failure(ErrorKind::PermissionDenied));
        }
        let i = self.index(id)?;
        self.check_registration(i)?;
        Ok(&mut self.sessions[i].process)
    }

    fn close_index(&mut self, i: usize) -> io::Result<Option<PtyExit>> {
        let mut session = self.sessions.swap_remove(i);
        if self.active.as_ref().is_some_and(|id| id.same(&session.id)) {
            self.active.take();
        }
        session.process.cancel(Instant::now() + EXIT_BUDGET)
    }

    fn close_all(&mut self) -> CloseSummary {
        let mut summary = CloseSummary {
            closed: self.sessions.len(),
            confirmed_exits: 0,
        };
        self.active.take();
        let deadline = Instant::now() + EXIT_BUDGET;
        for mut session in self.sessions.drain(..) {
            if matches!(session.process.cancel(deadline), Ok(Some(_))) {
                summary.confirmed_exits += 1;
            }
        }
        summary
    }
}

// Ordinary Drop of sessions invokes PtyProcess nonblocking cleanup, even
// when no explicit close arrives. It does not claim synchronous reaping.
fn limit(deadline: Instant) -> Instant {
    deadline.min(Instant::now() + IO_BUDGET)
}

fn failure(kind: ErrorKind) -> io::Error {
    io::Error::new(kind, "local terminal owner scope")
}

fn scope_error(error: ReadError) -> io::Error {
    failure(if error == ReadError::Unsupported {
        ErrorKind::Unsupported
    } else {
        ErrorKind::PermissionDenied
    })
}


// Only registration failure has implicitly retired a session. Preserve the
// scope error kind but do not discard the direct child's exit disposition.
fn registration_close_error(
    scope: ReadError,
    disposition: io::Result<Option<PtyExit>>,
) -> io::Error {
    let kind = scope_error(scope).kind();
    let text = match disposition {
        Ok(Some(_)) => "local terminal owner scope: registration check failed; session handle retired; direct child exit confirmed",
        Ok(None) => "local terminal owner scope: registration check failed; session handle retired; direct child exit not confirmed",
        Err(_) => "local terminal owner scope: registration check failed; session handle retired; cleanup could not be confirmed",
    };
    io::Error::new(kind, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_close_diagnostic_preserves_scope_kind_and_safe_disposition() {
        // Pure result classification. No OwnerTerminals/session/PTY/process.
        for unsupported in [false, true] {
            let scope = || {
                if unsupported { ReadError::Unsupported } else { ReadError::Scope }
            };
            let expected_kind = if unsupported {
                ErrorKind::Unsupported
            } else {
                ErrorKind::PermissionDenied
            };
            let ordinary = scope_error(scope());
            assert_eq!(ordinary.kind(), expected_kind);
            assert_eq!(ordinary.to_string(), "local terminal owner scope");
            for (disposition, expected) in [
                (
                    Ok(Some(PtyExit { code: Some(919), signal: None })),
                    "local terminal owner scope: registration check failed; session handle retired; direct child exit confirmed",
                ),
                (
                    Ok(None),
                    "local terminal owner scope: registration check failed; session handle retired; direct child exit not confirmed",
                ),
                (
                    Err(io::Error::new(ErrorKind::Other, "private-fixture-error:/private/path/ID")),
                    "local terminal owner scope: registration check failed; session handle retired; cleanup could not be confirmed",
                ),
            ] {
                let err = registration_close_error(scope(), disposition);
                assert_eq!(err.kind(), expected_kind);
                assert_eq!(err.to_string(), expected);
                assert!(!err.to_string().contains("private-fixture-error"));
                assert!(!err.to_string().contains("/private/path/ID"));
                assert!(!err.to_string().contains("919"));
            }
        }
    }
}
