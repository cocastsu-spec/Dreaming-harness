use super::*;
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(20);
const CLOSE_GRACE: Duration = Duration::from_millis(100);

/// The single owner of an anonymous native PTY and its direct child.
/// Do not run a competing SIGCHLD reaper. Cleanup covers the original
/// process group, not arbitrary detached descendants or other groups.
pub struct PtyProcess {
    master: Option<File>,
    child: Option<Child>,
    group: libc::pid_t,
    exit: Option<PtyExit>,
    eof: bool,
}

impl PtyProcess {
    /// Direct argv, never an implicit shell. Only a trusted native host selects
    /// program, cwd and environment; absolute paths alone are not authorization.
    pub fn spawn(
        program: &Path,
        args: &[OsString],
        cwd: &Path,
        size: PtySize,
        env: &[(OsString, OsString)],
    ) -> io::Result<Self> {
        if !cwd.is_absolute() {
            return Err(invalid("absolute working directory required"));
        }
        Self::spawn_inner(program, args, Some(cwd), None, size, env)
    }

    pub(super) fn spawn_at(
        program: &Path,
        args: &[OsString],
        cwd: BorrowedFd<'_>,
        size: PtySize,
    ) -> io::Result<Self> {
        Self::spawn_inner(
            program,
            args,
            None,
            Some(cwd.try_clone_to_owned()?),
            size,
            &[],
        )
    }

    fn spawn_inner(
        program: &Path,
        args: &[OsString],
        cwd_path: Option<&Path>,
        cwd_fd: Option<OwnedFd>,
        size: PtySize,
        env: &[(OsString, OsString)],
    ) -> io::Result<Self> {
        checked_size(size)?;
        if !program.is_absolute() {
            return Err(invalid("absolute program required"));
        }
        // SAFETY: these syscalls return new owned descriptors. Opening the
        // slave from the master avoids a path-based slave lookup.
        let (master, slave) = unsafe {
            let master = own(libc::posix_openpt(
                libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC,
            ))?;
            cvt(libc::grantpt(master.as_raw_fd()))?;
            cvt(libc::unlockpt(master.as_raw_fd()))?;
            let slave = own(libc::ioctl(
                master.as_raw_fd(),
                libc::TIOCGPTPEER,
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
            ))?;
            (master, slave)
        };
        set_size(&master, size)?;
        let mut command = Command::new(program);
        if let Some(path) = cwd_path {
            command.current_dir(path);
        }
        command
            .args(args)
            .env_clear()
            .env("TERM", "xterm-256color")
            .env("LANG", "C.UTF-8")
            .envs(env.iter().map(|(key, value)| (key, value)))
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // SAFETY: stdio is installed before this hook; it does only narrow
        // post-fork syscall setup. Do not call process_group before setsid.
        unsafe {
            command.pre_exec(move || {
                if let Some(fd) = cwd_fd.as_ref() {
                    cvt(libc::fchdir(fd.as_raw_fd()))?;
                }
                child_setup()
            });
        }
        let child = command.spawn()?;
        drop(command); // Command retained its slave descriptor setup.
        let group = child.id() as libc::pid_t;
        Ok(Self {
            master: Some(File::from(master)),
            child: Some(child),
            group,
            exit: None,
            eof: false,
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub fn size(&self) -> io::Result<PtySize> {
        let fd = self.master.as_ref().ok_or_else(closed)?.as_raw_fd();
        let mut size = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: size is a valid ABI-sized writable struct and fd is owned.
        cvt(unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut size) })?;
        Ok(PtySize {
            rows: size.ws_row,
            cols: size.ws_col,
        })
    }

    /// TIOCSWINSZ lets the kernel notify the foreground terminal group.
    pub fn resize(&mut self, size: PtySize) -> io::Result<PtySize> {
        checked_size(size)?;
        set_size(self.master.as_ref().ok_or_else(closed)?, size)?;
        self.size()
    }

    pub fn read_chunk(&mut self, max: usize, deadline: Instant) -> io::Result<PtyRead> {
        if !(1..=MAX_READ_BYTES).contains(&max) {
            return Err(invalid("invalid read size"));
        }
        if self.eof {
            return Ok(PtyRead::Eof);
        }
        let Some(master) = self.master.as_mut() else {
            // Local close is not an observed kernel EOF.
            return Err(closed());
        };
        let mut data = vec![0; max];
        while ready(master, libc::POLLIN, deadline)? {
            match master.read(&mut data) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(PtyRead::Eof);
                }
                Ok(n) => {
                    data.truncate(n);
                    return Ok(PtyRead::Bytes(data));
                }
                Err(e) if e.raw_os_error() == Some(libc::EIO) => {
                    // Linux master EIO is slave closure, not exit status.
                    self.eof = true;
                    return Ok(PtyRead::Eof);
                }
                Err(e) if retryable(&e) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(PtyRead::TimedOut)
    }

    /// A partial receipt is not replayable. Accepted bytes may have been used
    /// by the child even when a later write timed out.
    pub fn write_input(&mut self, bytes: &[u8], deadline: Instant) -> io::Result<InputReceipt> {
        if bytes.is_empty() || bytes.len() > MAX_INPUT_BYTES {
            return Err(invalid("invalid input size"));
        }
        let Some(master) = self.master.as_mut().filter(|_| !self.eof) else {
            return Ok(InputReceipt {
                accepted: 0,
                end: InputEnd::Closed,
            });
        };
        let finish = |accepted, end| Ok(InputReceipt { accepted, end });
        let mut accepted = 0;
        while accepted < bytes.len() {
            match ready(master, libc::POLLOUT, deadline) {
                Ok(false) => return finish(accepted, InputEnd::Timeout),
                Err(e) => return finish(accepted, InputEnd::Failure(e.raw_os_error())),
                Ok(true) => {}
            }
            match master.write(&bytes[accepted..]) {
                Ok(0) => return finish(accepted, InputEnd::Closed),
                Ok(n) => accepted += n,
                Err(e) if retryable(&e) => {}
                Err(e)
                    if e.raw_os_error() == Some(libc::EIO)
                        || e.kind() == io::ErrorKind::BrokenPipe =>
                {
                    return finish(accepted, InputEnd::Closed);
                }
                Err(e) => return finish(accepted, InputEnd::Failure(e.raw_os_error())),
            }
        }
        finish(accepted, InputEnd::Complete)
    }

    /// Drain until actual child status and either kernel EOF or an already
    /// closed local master, or the deadline. A locally closed master without
    /// observed EOF returns a partial receipt, even when exit is confirmed.
    /// Surplus data is counted precisely; a complete transcript still
    /// requires observed EOF, actual exit and zero discarded bytes.
    pub fn drain_until_exit(
        &mut self,
        retain: usize,
        deadline: Instant,
    ) -> io::Result<DrainReceipt> {
        if retain > MAX_RETAINED_BYTES {
            return Err(invalid("invalid output budget"));
        }
        let mut output = Vec::with_capacity(retain.min(MAX_READ_BYTES));
        let mut discarded = 0u64;
        loop {
            self.collect_exit()?;
            if drain_can_return(self.eof, self.master.is_none(), self.exit.is_some())
                || Instant::now() >= deadline
            {
                break;
            }
            let tick = (Instant::now() + TICK).min(deadline);
            if self.eof || self.master.is_none() {
                thread::sleep(tick.saturating_duration_since(Instant::now()));
                continue;
            }
            if let PtyRead::Bytes(bytes) = self.read_chunk(MAX_READ_BYTES, tick)? {
                let added = (retain - output.len()).min(bytes.len());
                output.extend_from_slice(&bytes[..added]);
                discarded = discarded.saturating_add((bytes.len() - added) as u64);
            }
        }
        Ok(DrainReceipt {
            output,
            discarded,
            eof: self.eof,
            exit: self.exit,
        })
    }

    /// Revoke input immediately, close the terminal, and request termination.
    /// Ok(None) means the deadline expired before reaping; do not claim exit.
    pub fn cancel(&mut self, deadline: Instant) -> io::Result<Option<PtyExit>> {
        self.master.take();
        self.signal_owned(libc::SIGTERM)?;
        let graceful = (Instant::now() + CLOSE_GRACE).min(deadline);
        self.wait_until(graceful)?;
        if self.child.is_some() {
            self.signal_owned(libc::SIGKILL)?;
            self.wait_until(deadline)?;
        }
        Ok(self.exit)
    }

    fn wait_until(&mut self, deadline: Instant) -> io::Result<()> {
        while self.child.is_some() {
            self.collect_exit()?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if self.child.is_none() || remaining.is_zero() {
                break;
            }
            thread::sleep(remaining.min(TICK));
        }
        Ok(())
    }

    fn signal_owned(&self, signal: libc::c_int) -> io::Result<()> {
        if let Some(child) = &self.child {
            // Verify the direct child still belongs to this waiter. Ownership
            // requires that no competing waiter can consume its exit status.
            let _ = waitable(child)?;
            // SAFETY: setsid assigned this positive unreaped child's id to its
            // original process group. Signal the group before reaping.
            let r = unsafe { libc::kill(-self.group, signal) };
            if r < 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::ESRCH) {
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    fn collect_exit(&mut self) -> io::Result<()> {
        if let Some(child) = &self.child {
            if !waitable(child)? {
                return Ok(());
            }
        } else {
            return Ok(());
        }
        // The exiting leader still anchors its original process group.
        self.signal_owned(libc::SIGKILL)?;
        if let Some(status) = self.child.as_mut().expect("owned child").try_wait()? {
            self.exit = Some(PtyExit {
                code: status.code(),
                signal: status.signal(),
            });
            self.child.take();
        }
        Ok(())
    }
}

impl Drop for PtyProcess {
    fn drop(&mut self) {
        self.master.take();
        let _ = self.signal_owned(libc::SIGKILL);
        if let Some(mut child) = self.child.take() {
            if !matches!(child.try_wait(), Ok(Some(_))) {
                // Do not block an API caller in Drop on an uninterruptible
                // kernel child. The private waiter consumes eventual status.
                let _ = thread::Builder::new()
                    .name("user-pty-reap".into())
                    .spawn(move || {
                        let _ = child.wait();
                    });
            }
        }
    }
}

fn waitable(child: &Child) -> io::Result<bool> {
    // SAFETY: siginfo is a valid writable ABI-sized object; it is initialized
    // to zero so an empty WNOHANG result is unambiguous.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                child.id(),
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        match cvt(r) {
            Ok(_) => return Ok(unsafe { info.si_pid() } != 0),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn child_setup() -> io::Result<()> {
    // SAFETY: after fork this function uses syscall-only setup; controlling
    // terminal is stdin, already attached to the private slave.
    unsafe {
        cvt(libc::setsid())?;
        cvt(libc::ioctl(0, libc::TIOCSCTTY, 0))?;
        let mut mask: libc::sigset_t = std::mem::zeroed();
        cvt(libc::sigemptyset(&mut mask))?;
        cvt(libc::sigprocmask(
            libc::SIG_SETMASK,
            &mask,
            std::ptr::null_mut(),
        ))?;
        for sig in [
            libc::SIGHUP,
            libc::SIGINT,
            libc::SIGTERM,
            libc::SIGPIPE,
            libc::SIGQUIT,
            libc::SIGTSTP,
            libc::SIGTTIN,
            libc::SIGTTOU,
        ] {
            if libc::signal(sig, libc::SIG_DFL) == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
        }
        // CLOEXEC rather than close preserves Rust's exec error pipe until exec.
        if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn ready(fd: &impl AsRawFd, events: libc::c_short, deadline: Instant) -> io::Result<bool> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let timeout = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        let mut p = libc::pollfd {
            fd: fd.as_raw_fd(),
            events,
            revents: 0,
        };
        // SAFETY: p is a valid one-element poll array for a live descriptor.
        let result = unsafe { libc::poll(&mut p, 1, timeout) };
        match cvt(result) {
            Ok(0) => {}
            Ok(_) if p.revents & libc::POLLNVAL != 0 => return Err(closed()),
            Ok(_) if p.revents & (events | libc::POLLHUP | libc::POLLERR) != 0 => {
                return Ok(Instant::now() < deadline);
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn checked_size(size: PtySize) -> io::Result<()> {
    if (1..=500).contains(&size.rows) && (1..=500).contains(&size.cols) {
        Ok(())
    } else {
        Err(invalid("invalid terminal size"))
    }
}

fn set_size(fd: &impl AsRawFd, size: PtySize) -> io::Result<()> {
    let raw = libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: raw is the initialized ABI-sized input struct for this ioctl.
    cvt(unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ, &raw) }).map(|_| ())
}

// Once exit is observed, no more data can arrive through an absent master.
// This is a return condition, not proof of transcript completeness.
fn drain_can_return(eof: bool, master_closed: bool, exit_observed: bool) -> bool {
    (eof || master_closed) && exit_observed
}

fn retryable(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    )
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "terminal is closed")
}
fn cvt(v: libc::c_int) -> io::Result<libc::c_int> {
    if v < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(v)
    }
}
unsafe fn own(v: libc::c_int) -> io::Result<OwnedFd> {
    cvt(v).map(|fd| {
        // SAFETY: caller supplies a successful newly-owned fd or negative failure.
        unsafe { OwnedFd::from_raw_fd(fd) }
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_master_without_observed_eof_is_not_kernel_eof() {
        // Pure modeled post-close state. No fd, child, process launch,
        // signaling, waiting for a child or host integration in this test.
        for observed_eof in [false, true] {
            let mut p = PtyProcess {
                master: None,
                child: None,
                group: 0,
                exit: None,
                eof: observed_eof,
            };
            let expired = Instant::now();
            for invalid_size in [0, MAX_READ_BYTES + 1] {
                assert_eq!(
                    p.read_chunk(invalid_size, expired).unwrap_err().kind(),
                    io::ErrorKind::InvalidInput
                );
            }
            if observed_eof {
                assert_eq!(p.read_chunk(1, expired).unwrap(), PtyRead::Eof);
            } else {
                assert_eq!(
                    p.read_chunk(1, expired).unwrap_err().kind(),
                    io::ErrorKind::BrokenPipe
                );
            }
            assert_eq!(p.eof, observed_eof);
            assert_eq!(
                p.write_input(b"x", expired).unwrap(),
                InputReceipt {
                    accepted: 0,
                    end: InputEnd::Closed,
                }
            );
            // Already expired, no child or master: no wait/IO, and no
            // fabricated EOF or exit in the existing drain receipt.
            let receipt = p.drain_until_exit(0, expired).unwrap();
            assert!(receipt.output.is_empty());
            assert_eq!(receipt.discarded, 0);
            assert_eq!(receipt.eof, observed_eof);
            assert_eq!(receipt.exit, None);
        }
    }

    #[test]
    fn drain_can_return_after_local_close_and_confirmed_exit_only() {
        // Explicit state table for the actual loop predicate. An open master
        // without EOF must still be drained; unknown exit must still wait
        // (subject to the existing deadline) even if output is unavailable.
        for (eof, closed, exit, expected) in [
            (false, false, false, false),
            (false, false, true, false),
            (false, true, false, false),
            (false, true, true, true),
            (true, false, false, false),
            (true, false, true, true),
            (true, true, false, false),
            (true, true, true, true),
        ] {
            assert_eq!(drain_can_return(eof, closed, exit), expected);
        }
    }

    #[test]
    fn drain_closed_master_receipt_keeps_actual_exit_and_eof_distinct() {
        let status = PtyExit { code: Some(7), signal: None };
        for eof in [false, true] {
            for exit in [None, Some(status)] {
                // Modeled private state, no actual fd/child or process work.
                let mut p = PtyProcess {
                    master: None,
                    child: None,
                    group: 0,
                    exit,
                    eof,
                };
                assert_eq!(
                    drain_can_return(p.eof, p.master.is_none(), p.exit.is_some()),
                    exit.is_some()
                );
                // Use an expired deadline to exercise receipt construction
                // without sleeps/time measurements, even for unknown exit.
                let receipt = p.drain_until_exit(0, Instant::now()).unwrap();
                assert!(receipt.output.is_empty());
                assert_eq!(receipt.discarded, 0);
                assert_eq!(receipt.eof, eof);
                assert_eq!(receipt.exit, exit);
                assert_eq!(p.eof, eof);
                assert_eq!(p.exit, exit);
            }
        }
    }

}
