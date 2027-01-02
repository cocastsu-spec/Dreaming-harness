//! #54 P1: Linux x86_64 qualification of the existing user-PTY crate.
//! The typed fixture holder is test-only; this adds no product route, shell,
//! wire action, Store, renderer, provider, remote authority or Windows backend.
//! L6-012/013 observations support the 011/014 fixture, not product effect claims.
//! Design comparison only, no copied source: T3 Code MIT
//! 64fe9a63cd58b36bf61ef950796c1a2f7fcfcbff paths
//! apps/server/src/terminal/{Manager,NodePtyAdapter}.ts.

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use dreaming_user_pty::{InputEnd, InputReceipt, PtyExit, PtyProcess, PtyRead, PtySize};
use std::{
    ffi::OsString,
    fs::{self, DirBuilder},
    io::{self, Read, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_PROOF: usize = 8192;
const MAX_INPUT: usize = 32;
const WAIT: Duration = Duration::from_secs(4);
const INPUT: &[u8] = b"platform54-fixture\n";
const START: PtySize = PtySize { rows: 24, cols: 80 };
const RESIZED: PtySize = PtySize {
    rows: 39,
    cols: 103,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Surface {
    DesktopFixture,
    PairedBrowser,
    Browser,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Window(u64);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct TerminalId(u64);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Epoch(u64);

#[derive(Clone)]
struct Holder {
    surface: Surface,
    window: Window,
    terminal: TerminalId,
    epoch: Epoch,
    // An actual same-process fixture capability, never deserialized.
    nonce: Arc<()>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Denial {
    Surface,
    Window,
    Terminal,
    StaleHolder,
    WrongSelection,
    Revoked,
    AlreadyOpened,
    Closed,
    InvalidInput,
    InvalidSize,
}

#[derive(Debug)]
enum Error {
    Denied(Denial),
    Os(io::Error),
    ProofMissing,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied(code) => write!(f, "fixture authority denied: {code:?}"),
            Self::Os(error) => write!(f, "fixture PTY operation failed: {error}"),
            Self::ProofMissing => {
                f.write_str("bounded fixture output missing, ended, or truncated")
            }
        }
    }
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Os(error)
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Roundtrip,
    Idle,
}

struct Directory(PathBuf);
impl Directory {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..16 {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("dreaming-p54-pty-{}-{n}", std::process::id()));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return path.canonicalize().map(Self),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no fresh fixture directory",
        ))
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        // Only the empty scratch directory created above; never recursive.
        let _ = fs::remove_dir(&self.0);
    }
}

fn identify(expected: &Holder, presented: &Holder) -> Result<(), Error> {
    let denial = if presented.surface != Surface::DesktopFixture {
        Denial::Surface
    } else if presented.window != expected.window {
        Denial::Window
    } else if presented.terminal != expected.terminal {
        Denial::Terminal
    } else if presented.epoch != expected.epoch || !Arc::ptr_eq(&expected.nonce, &presented.nonce) {
        Denial::StaleHolder
    } else {
        return Ok(());
    };
    Err(Error::Denied(denial))
}

struct Lease {
    holder: Holder,
    cwd: Directory,
    revoked: bool,
    attempted_opens: usize,
}
impl Lease {
    fn issue(window: Window, terminal: TerminalId, epoch: Epoch) -> io::Result<Self> {
        Ok(Self {
            holder: Holder {
                surface: Surface::DesktopFixture,
                window,
                terminal,
                epoch,
                nonce: Arc::new(()),
            },
            cwd: Directory::new()?,
            revoked: false,
            attempted_opens: 0,
        })
    }
    fn open(&mut self, presented: &Holder, selected: &Path, mode: Mode) -> Result<Terminal, Error> {
        identify(&self.holder, presented)?;
        if self.revoked {
            return Err(Error::Denied(Denial::Revoked));
        }
        if selected != self.cwd.0 {
            return Err(Error::Denied(Denial::WrongSelection));
        }
        if self.attempted_opens != 0 {
            return Err(Error::Denied(Denial::AlreadyOpened));
        }
        // Mark admission before OS work. Never replay a failed/uncertain open.
        self.attempted_opens += 1;
        let args =
            ["--ignored", "--exact", "fixture_entry_child", "--nocapture"].map(OsString::from);
        let env = [
            (
                "DREAMING_P54_FIXTURE".into(),
                OsString::from(match mode {
                    Mode::Roundtrip => "roundtrip",
                    Mode::Idle => "idle",
                }),
            ),
            (
                "DREAMING_P54_EXPECTED_CWD".into(),
                self.cwd.0.as_os_str().to_owned(),
            ),
        ];
        let pty = PtyProcess::spawn(&std::env::current_exe()?, &args, &self.cwd.0, START, &env)?;
        Ok(Terminal {
            holder: self.holder.clone(),
            pty,
            close: None,
            cancelled: false,
            cancellation_requests: 0,
            exited: false,
            output: Vec::new(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Close {
    Reaped(PtyExit),
    Unconfirmed,
}
struct Terminal {
    holder: Holder,
    pty: PtyProcess,
    close: Option<Close>,
    cancelled: bool,
    cancellation_requests: usize,
    exited: bool,
    output: Vec<u8>,
}
impl Terminal {
    fn operate(&self, who: &Holder) -> Result<(), Error> {
        identify(&self.holder, who)?;
        if self.cancelled || self.exited {
            return Err(Error::Denied(Denial::Closed));
        }
        Ok(())
    }
    fn input(&mut self, who: &Holder, bytes: &[u8], due: Instant) -> Result<InputReceipt, Error> {
        self.operate(who)?;
        if !(1..=MAX_INPUT).contains(&bytes.len()) {
            return Err(Error::Denied(Denial::InvalidInput));
        }
        // Preserve exact accepted-byte count; never retry an uncertain operation.
        Ok(self.pty.write_input(bytes, due)?)
    }
    fn resize(&mut self, who: &Holder, size: PtySize) -> Result<PtySize, Error> {
        self.operate(who)?;
        if !(1..=500).contains(&size.rows) || !(1..=500).contains(&size.cols) {
            return Err(Error::Denied(Denial::InvalidSize));
        }
        Ok(self.pty.resize(size)?)
    }
    fn await_marker(&mut self, marker: &[u8], due: Instant) -> Result<(), Error> {
        while !has(&self.output, marker) {
            match self.pty.read_chunk(512, due)? {
                PtyRead::Bytes(bytes) if bytes.len() <= MAX_PROOF - self.output.len() => {
                    self.output.extend_from_slice(&bytes);
                }
                _ => return Err(Error::ProofMissing),
            }
        }
        Ok(())
    }
    fn expect_natural_exit(&mut self, who: &Holder, due: Instant) -> Result<PtyExit, Error> {
        self.operate(who)?;
        let receipt = self
            .pty
            .drain_until_exit(MAX_PROOF - self.output.len(), due)?;
        self.output.extend_from_slice(&receipt.output);
        self.exited |= receipt.exit.is_some();
        match receipt.exit {
            Some(status) if receipt.eof && receipt.discarded == 0 => Ok(status),
            _ => Err(Error::ProofMissing),
        }
    }
    fn close(&mut self, who: &Holder, due: Instant) -> Result<Close, Error> {
        identify(&self.holder, who)?;
        if let Some(done) = self.close {
            return Ok(done);
        }
        // Holder is revoked before the actual cancellation. Record a soft
        // unconfirmed receipt first to prevent replay on error or timeout.
        self.cancelled = true;
        self.close = Some(Close::Unconfirmed);
        if Instant::now() >= due {
            return Ok(Close::Unconfirmed);
        }
        self.cancellation_requests += 1;
        let done = self
            .pty
            .cancel(due)?
            .map_or(Close::Unconfirmed, Close::Reaped);
        self.close = Some(done);
        Ok(done)
    }
}

fn has(whole: &[u8], fragment: &[u8]) -> bool {
    whole.windows(fragment.len()).any(|part| part == fragment)
}
fn assert_denied<T>(result: Result<T, Error>, expected: Denial) {
    assert!(matches!(result, Err(Error::Denied(actual)) if actual == expected));
}
fn due() -> Instant {
    Instant::now() + WAIT
}

#[test]
fn l6_011_admission_and_real_selected_child_with_holder_bound_input_and_resize() {
    let mut lease = Lease::issue(Window(1), TerminalId(7), Epoch(1)).unwrap();
    let cwd = lease.cwd.0.clone();
    let owner = lease.holder.clone();
    let mut foreign = owner.clone();
    for surface in [Surface::PairedBrowser, Surface::Browser] {
        foreign.surface = surface;
        assert_denied(lease.open(&foreign, &cwd, Mode::Roundtrip), Denial::Surface);
    }
    foreign = owner.clone();
    foreign.window = Window(2);
    assert_denied(lease.open(&foreign, &cwd, Mode::Roundtrip), Denial::Window);
    foreign.window = owner.window;
    foreign.terminal = TerminalId(8);
    assert_denied(
        lease.open(&foreign, &cwd, Mode::Roundtrip),
        Denial::Terminal,
    );
    assert_denied(
        lease.open(&owner, &cwd.join("other"), Mode::Roundtrip),
        Denial::WrongSelection,
    );
    lease.revoked = true;
    assert_denied(lease.open(&owner, &cwd, Mode::Roundtrip), Denial::Revoked);
    assert_eq!(lease.attempted_opens, 0, "rejection preceded child open");
    // A new authority, not re-enabling the revoked one.
    let mut current = Lease::issue(Window(1), TerminalId(7), Epoch(2)).unwrap();
    let cwd = current.cwd.0.clone();
    assert_denied(
        current.open(&owner, &cwd, Mode::Roundtrip),
        Denial::StaleHolder,
    );
    let valid = current.holder.clone();
    let mut terminal = current.open(&valid, &cwd, Mode::Roundtrip).unwrap();
    terminal
        .await_marker(b"CWD_TTY_FOREGROUND:24x80", due())
        .unwrap();
    assert_denied(
        current.open(&valid, &cwd, Mode::Roundtrip),
        Denial::AlreadyOpened,
    );
    assert_eq!(current.attempted_opens, 1);

    for (wrong, expected) in [
        (
            Holder {
                surface: Surface::PairedBrowser,
                ..valid.clone()
            },
            Denial::Surface,
        ),
        (
            Holder {
                surface: Surface::Browser,
                ..valid.clone()
            },
            Denial::Surface,
        ),
        (
            Holder {
                window: Window(2),
                ..valid.clone()
            },
            Denial::Window,
        ),
        (
            Holder {
                terminal: TerminalId(8),
                ..valid.clone()
            },
            Denial::Terminal,
        ),
        (owner, Denial::StaleHolder),
        (
            Holder {
                nonce: Arc::new(()),
                ..valid.clone()
            },
            Denial::StaleHolder,
        ),
    ] {
        assert_denied(terminal.input(&wrong, b"denied-marker\n", due()), expected);
        assert_denied(terminal.resize(&wrong, RESIZED), expected);
    }
    assert_denied(
        terminal.resize(&valid, PtySize { rows: 0, cols: 2 }),
        Denial::InvalidSize,
    );
    assert_eq!(terminal.pty.size().unwrap(), START);
    positive_roundtrip(&mut terminal, &valid);
    assert!(!has(&terminal.output, b"denied-marker"));
    assert_denied(terminal.input(&valid, INPUT, due()), Denial::Closed);
    assert_denied(terminal.resize(&valid, RESIZED), Denial::Closed);
}

fn positive_roundtrip(terminal: &mut Terminal, valid: &Holder) {
    assert_eq!(terminal.resize(valid, RESIZED).unwrap(), RESIZED);
    terminal.await_marker(b"WINCH:39x103", due()).unwrap();
    assert_eq!(
        terminal.input(valid, INPUT, Instant::now()).unwrap(),
        InputReceipt {
            accepted: 0,
            end: InputEnd::Timeout,
        }
    );
    assert_eq!(
        terminal.input(valid, INPUT, due()).unwrap(),
        InputReceipt {
            accepted: INPUT.len(),
            end: InputEnd::Complete,
        }
    );
    assert_eq!(
        terminal.expect_natural_exit(valid, due()).unwrap(),
        PtyExit {
            code: Some(7),
            signal: None
        }
    );
    assert!(has(&terminal.output, b"FIXTURE_INPUT_OBSERVED"));
    assert!(has(&terminal.output, b"FINAL_STDERR"));
}

#[test]
fn l6_014_close_reaps_exact_child_once_and_neighbor_still_roundtrips() {
    let mut lease = Lease::issue(Window(4), TerminalId(5), Epoch(6)).unwrap();
    let mut peer_lease = Lease::issue(Window(4), TerminalId(8), Epoch(6)).unwrap();
    let owner = lease.holder.clone();
    let peer_owner = peer_lease.holder.clone();
    let mut owned = lease
        .open(&owner, &lease.cwd.0.clone(), Mode::Idle)
        .unwrap();
    let mut peer = peer_lease
        .open(&peer_owner, &peer_lease.cwd.0.clone(), Mode::Roundtrip)
        .unwrap();
    owned
        .await_marker(b"CWD_TTY_FOREGROUND:24x80", due())
        .unwrap();
    peer.await_marker(b"CWD_TTY_FOREGROUND:24x80", due())
        .unwrap();
    let pid = owned.pty.pid().unwrap();
    let peer_pid = peer.pty.pid().unwrap();
    assert_ne!(pid, peer_pid);
    assert_denied(owned.close(&peer_owner, due()), Denial::Terminal);
    assert_denied(
        owned.close(
            &Holder {
                surface: Surface::PairedBrowser,
                ..owner.clone()
            },
            due(),
        ),
        Denial::Surface,
    );
    assert_denied(
        owned.close(
            &Holder {
                surface: Surface::Browser,
                ..owner.clone()
            },
            due(),
        ),
        Denial::Surface,
    );
    assert_denied(
        owned.close(
            &Holder {
                window: Window(9),
                ..owner.clone()
            },
            due(),
        ),
        Denial::Window,
    );
    assert_eq!(owned.cancellation_requests, 0);

    let receipt = owned.close(&owner, due()).unwrap();
    assert!(matches!(receipt, Close::Reaped(status) if status.signal.is_some()));
    assert_eq!(owned.pty.pid(), None);
    // SAFETY: observe the exact direct child already owned/reaped by this test.
    assert_eq!(
        unsafe { libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) },
        -1
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    assert_eq!(owned.close(&owner, due()).unwrap(), receipt);
    assert_eq!(owned.cancellation_requests, 1);
    assert_denied(owned.input(&owner, INPUT, due()), Denial::Closed);
    assert_denied(owned.resize(&owner, RESIZED), Denial::Closed);
    assert_eq!(peer.pty.pid(), Some(peer_pid));
    positive_roundtrip(&mut peer, &peer_owner);

    let mut replacement = Lease::issue(Window(4), TerminalId(5), Epoch(7)).unwrap();
    let new_owner = replacement.holder.clone();
    let mut next = replacement
        .open(&new_owner, &replacement.cwd.0.clone(), Mode::Idle)
        .unwrap();
    next.await_marker(b"CWD_TTY_FOREGROUND:24x80", due())
        .unwrap();
    assert_denied(next.close(&owner, due()), Denial::StaleHolder);
    let misbound = Holder {
        epoch: Epoch(7),
        ..owner
    };
    assert_denied(next.resize(&misbound, RESIZED), Denial::StaleHolder);
    assert_eq!(
        next.close(&new_owner, Instant::now()).unwrap(),
        Close::Unconfirmed
    );
    assert_eq!(next.close(&new_owner, due()).unwrap(), Close::Unconfirmed);
    assert_denied(next.input(&new_owner, INPUT, due()), Denial::Closed);
    assert_eq!(
        next.cancellation_requests, 0,
        "expired close never dispatched or replayed"
    );
    // Drop reaps the private fixture as cleanup, not evidence of an admitted close.
}

#[test]
#[ignore = "private test child, never invoked as a product command"]
fn fixture_entry_child() {
    let Ok(mode) = std::env::var("DREAMING_P54_FIXTURE") else {
        return;
    };
    let expected = PathBuf::from(std::env::var_os("DREAMING_P54_EXPECTED_CWD").unwrap());
    assert_eq!(
        std::env::current_dir().unwrap().canonicalize().unwrap(),
        expected
    );
    // SAFETY: consult only this fixture child's own stdio and foreground group.
    assert!(unsafe {
        (0..=2).all(|fd| libc::isatty(fd) == 1) && libc::tcgetpgrp(0) == libc::getpgrp()
    });
    static WINDOW_CHANGED: AtomicBool = AtomicBool::new(false);
    extern "C" fn winch(_: libc::c_int) {
        WINDOW_CHANGED.store(true, Ordering::Relaxed);
    }
    // SAFETY: handler stores only one lock-free x86_64 atomic.
    assert_ne!(
        unsafe { libc::signal(libc::SIGWINCH, winch as *const () as libc::sighandler_t) },
        libc::SIG_ERR
    );
    fn child_size() -> (u16, u16) {
        let mut s = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: sized mutable winsize for the actual controlling slave.
        assert_eq!(unsafe { libc::ioctl(0, libc::TIOCGWINSZ, &mut s) }, 0);
        (s.ws_row, s.ws_col)
    }
    let (rows, cols) = child_size();
    println!("CWD_TTY_FOREGROUND:{rows}x{cols}");
    io::stdout().flush().unwrap();
    if mode == "idle" {
        thread::sleep(Duration::from_secs(20));
        std::process::exit(99);
    }
    assert_eq!(mode, "roundtrip");
    let deadline = due();
    while !WINDOW_CHANGED.load(Ordering::Relaxed) {
        assert!(Instant::now() < deadline, "no native SIGWINCH");
        thread::sleep(Duration::from_millis(3));
    }
    let (rows, cols) = child_size();
    println!("WINCH:{rows}x{cols}");
    io::stdout().flush().unwrap();
    let mut bytes = [0; INPUT.len()];
    io::stdin().read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, INPUT);
    println!("FIXTURE_INPUT_OBSERVED");
    eprintln!("FINAL_STDERR");
    io::stdout().flush().unwrap();
    io::stderr().flush().unwrap();
    std::process::exit(7);
}
