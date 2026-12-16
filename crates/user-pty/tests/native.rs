#![cfg(target_os = "linux")]

use dreaming_user_pty::{InputEnd, PtyExit, PtyProcess, PtyRead, PtySize};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    process,
    time::{Duration, Instant},
};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(3)
}

fn open(mode: &str) -> PtyProcess {
    let app = std::env::current_exe().expect("absolute synthetic fixture path");
    let cwd = std::env::current_dir().expect("test directory");
    let args: Vec<_> = ["--ignored", "--exact", "fixture_entry_child", "--nocapture"]
        .into_iter()
        .map(OsString::from)
        .collect();
    let env = [("DREAMING_PTY_FIXTURE".into(), mode.into())];
    PtyProcess::spawn(&app, &args, &cwd, PtySize::default(), &env)
        .expect("native Linux controlling PTY")
}

fn within(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn receive(p: &mut PtyProcess, text: &[u8]) -> Vec<u8> {
    let due = deadline();
    let mut data = Vec::new();
    while !within(&data, text) {
        match p.read_chunk(1024, due).expect("PTY kernel read") {
            PtyRead::Bytes(bytes) => data.extend(bytes),
            other => panic!("expected local fixture marker, got {other:?}"),
        }
        assert!(data.len() <= 16 * 1024);
    }
    data
}

#[test]
fn native_input_size_delivery_and_trailing_exit() {
    let mut p = open("roundtrip");
    let initial = receive(&mut p, b"TTY:24x80");
    assert!(within(&initial, b"TTY:24x80"));
    let old = PtySize { rows: 24, cols: 80 };
    assert_eq!(p.size().expect("initial size"), old);
    assert!(p.resize(PtySize { rows: 0, cols: 2 }).is_err());
    assert_eq!(p.size().unwrap(), old);
    let input = p
        .write_input(
            b"fixture-token\n",
            Instant::now() - Duration::from_millis(1),
        )
        .unwrap();
    assert_eq!((input.accepted, input.end), (0, InputEnd::Timeout));
    let updated = PtySize {
        rows: 39,
        cols: 103,
    };
    assert_eq!(p.resize(updated).expect("observed resize"), updated);
    receive(&mut p, b"WINCH:39x103");
    let input = p.write_input(b"fixture-token\n", deadline()).unwrap();
    assert_eq!((input.accepted, input.end), (14, InputEnd::Complete));
    let result = p.drain_until_exit(4096, deadline()).unwrap();
    assert!(within(&result.output, b"OBSERVED_TYPED_BYTES"));
    assert!(within(&result.output, b"TRAILING_STDERR"));
    assert_eq!(result.discarded, 0);
    assert!(result.eof);
    assert_eq!(
        result.exit,
        Some(PtyExit {
            code: Some(7),
            signal: None
        })
    );
}

#[test]
fn native_quiet_deadline_and_cancel_close_admission() {
    let mut p = open("cancel");
    receive(&mut p, b"CANCEL_READY");
    assert_eq!(
        p.read_chunk(128, Instant::now() + Duration::from_millis(30))
            .unwrap(),
        PtyRead::TimedOut
    );
    let pid = p.pid().unwrap();
    let exited = p
        .cancel(deadline())
        .unwrap()
        .expect("reaped child after cancel");
    assert!(exited.signal.is_some());
    assert_eq!(p.pid(), None);
    assert_eq!(
        p.write_input(b"after-close", deadline()).unwrap().end,
        InputEnd::Closed
    );
    // SAFETY: test verifies absence of the exact direct child just reaped.
    let result = unsafe { libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) };
    assert_eq!(result, -1);
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[test]
fn native_overflow_is_explicit_not_a_successful_full_transcript() {
    let mut p = open("flood");
    receive(&mut p, b"FLOOD_READY");
    p.write_input(b"begin\n", deadline()).unwrap();
    let report = p.drain_until_exit(128, deadline()).unwrap();
    assert_eq!(report.output.len(), 128);
    assert!(report.discarded >= 16_384 - 128);
    assert!(report.eof);
    assert_eq!(report.exit.unwrap().code, Some(0));
}

#[test]
#[ignore = "spawned by the native tests only"]
fn fixture_entry_child() {
    let Ok(mode) = std::env::var("DREAMING_PTY_FIXTURE") else {
        return;
    };
    // SAFETY: only constant stdio descriptors are inspected.
    unsafe {
        assert!((0..=2).all(|fd| libc::isatty(fd) == 1));
        assert_eq!(libc::tcgetpgrp(0), libc::getpgrp());
    }
    if mode == "cancel" {
        println!("CANCEL_READY");
        io::stdout().flush().unwrap();
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    if mode == "flood" {
        println!("FLOOD_READY");
        io::stdout().flush().unwrap();
        let mut read = String::new();
        io::stdin().read_line(&mut read).unwrap();
        assert_eq!(read, "begin\n");
        io::stdout().write_all(&[b'x'; 16384]).unwrap();
        io::stdout().flush().unwrap();
        process::exit(0);
    }
    assert_eq!(mode, "roundtrip");
    // The harness has threads. Install a restricted signal handler that only
    // sets an atomic, so signal delivery to any fixture thread is safe.
    static RESIZED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    extern "C" fn winch(_: libc::c_int) {
        RESIZED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // SAFETY: one test process installs a signal handler with C ABI.
    assert_ne!(
        unsafe { libc::signal(libc::SIGWINCH, winch as *const () as libc::sighandler_t) },
        libc::SIG_ERR
    );
    fn size() -> (u16, u16) {
        let mut size = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: native PTY stdio and exact ABI output struct.
        assert_eq!(unsafe { libc::ioctl(0, libc::TIOCGWINSZ, &mut size) }, 0);
        (size.ws_row, size.ws_col)
    }
    let (r, c) = size();
    println!("TTY:{r}x{c}");
    io::stdout().flush().unwrap();
    let due = deadline();
    while !RESIZED.load(std::sync::atomic::Ordering::Relaxed) {
        assert!(Instant::now() < due, "missing SIGWINCH");
        std::thread::sleep(Duration::from_millis(3));
    }
    let (r, c) = size();
    println!("WINCH:{r}x{c}");
    io::stdout().flush().unwrap();
    let mut input = [0; 14];
    io::stdin().read_exact(&mut input).unwrap();
    assert_eq!(&input, b"fixture-token\n");
    println!("OBSERVED_TYPED_BYTES");
    eprintln!("TRAILING_STDERR");
    io::stdout().flush().unwrap();
    io::stderr().flush().unwrap();
    process::exit(7);
}
