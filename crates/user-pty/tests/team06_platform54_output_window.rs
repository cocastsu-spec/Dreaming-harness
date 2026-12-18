//! #54 P2, L6-016 / L6-074: Linux x86_64 test-only delivery/credit policy.
//! Two real PTYs emit fixed fixture bytes; consumer slots are local test objects.
//! No shell, product transport, live grants, snapshot/replay, GUI, Windows, or provider.
//! Reference only (MIT, no code copied): T3 Code 64fe9a63
//! apps/server/src/terminal/OutputProtocol.ts; Orca 9e391d93
//! src/main/ipc/pty/delivery/pty-window-holder.test.ts (stalled-slot isolation).
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use dreaming_user_pty::{InputEnd, InputReceipt, PtyProcess, PtyRead, PtySize};
use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{self, Read, Write},
    time::{Duration, Instant},
};

const READY: &[u8] = b"@P54/OUTPUT>";
const FIRST: &[u8] = b"slow:initial fixture record";
const SECOND: &[u8] = b"slow:continuation";
const PENDING: &[u8] = b"slow:still pending";
const FAST_START: &[u8] = b"fast:attached";
const FAST_PROGRESS: &[u8] = b"fast:progress after slow stall";
const HEADER_CHARGE: usize = 16;
const WINDOW: usize = FIRST.len() + SECOND.len() + 2 * HEADER_CHARGE;
const WAIT: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Binding {
    window: u8,
    terminal: u8,
    epoch: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Ack {
    binding: Binding,
    seq: u64,
}

#[derive(Debug, Eq, PartialEq)]
enum Delivery {
    Blocked,
    Retired,
    Output { ack: Ack, bytes: Vec<u8> },
}

struct Slot {
    binding: Binding,
    next_seq: u64,
    outstanding: VecDeque<(u64, usize)>,
    charged_bytes: usize,
    active: bool,
}

impl Slot {
    fn new(binding: Binding) -> Self {
        Self {
            binding,
            next_seq: 1,
            outstanding: VecDeque::new(),
            charged_bytes: 0,
            active: true,
        }
    }

    fn offer(&mut self, source: &mut PtyProcess, payload: usize) -> Delivery {
        if !self.active {
            return Delivery::Retired;
        }
        let Some(charge) = payload.checked_add(HEADER_CHARGE) else {
            return Delivery::Blocked;
        };
        // Reserve before reading from the kernel. A rejected offer cannot drain bytes.
        if payload == 0 || charge > WINDOW - self.charged_bytes {
            return Delivery::Blocked;
        }
        let seq = self.next_seq;
        self.next_seq = seq.checked_add(1).expect("fixture sequence exhausted");
        self.charged_bytes += charge;
        let until = Instant::now() + WAIT;
        let mut bytes = Vec::with_capacity(payload);
        while bytes.len() < payload {
            match source.read_chunk(payload - bytes.len(), until).unwrap() {
                PtyRead::Bytes(chunk) => bytes.extend_from_slice(&chunk),
                _ => panic!("fixture output ended before the requested record"),
            }
        }
        self.outstanding.push_back((seq, charge));
        Delivery::Output {
            ack: Ack {
                binding: self.binding,
                seq,
            },
            bytes,
        }
    }

    fn acknowledge(&mut self, ack: Ack) -> bool {
        if !self.active || ack.binding != self.binding {
            return false;
        }
        let Some(&(seq, charge)) = self.outstanding.front() else {
            return false;
        };
        if ack.seq != seq {
            return false;
        }
        self.outstanding.pop_front();
        self.charged_bytes -= charge;
        true
    }

    fn retire(&mut self) {
        self.active = false;
        self.outstanding.clear();
        self.charged_bytes = 0;
    }
}

fn expect_output(slot: &mut Slot, source: &mut PtyProcess, expected: &[u8]) -> Ack {
    let Delivery::Output { ack, bytes } = slot.offer(source, expected.len()) else {
        panic!("fixture output not admitted");
    };
    assert_eq!(bytes, expected);
    ack
}

fn open(mode: &str) -> PtyProcess {
    let args = [
        "--ignored",
        "--exact",
        "output_fixture_child",
        "--nocapture",
    ]
    .map(OsString::from);
    let env = [("DREAMING_P54_OUTPUT_FIXTURE".into(), OsString::from(mode))];
    let cwd = std::env::temp_dir().canonicalize().unwrap();
    let mut pty = PtyProcess::spawn(
        &std::env::current_exe().unwrap(),
        &args,
        &cwd,
        PtySize::default(),
        &env,
    )
    .unwrap();
    // Do not count the Rust test runner's prelude as terminal delivery.
    let until = Instant::now() + WAIT;
    let mut prefix = Vec::new();
    while !prefix.ends_with(READY) {
        assert!(prefix.len() < 512, "missing fixture startup marker");
        match pty.read_chunk(1, until).unwrap() {
            PtyRead::Bytes(chunk) => prefix.extend_from_slice(&chunk),
            _ => panic!("fixture startup did not reach the real PTY"),
        }
    }
    pty
}

fn advance(pty: &mut PtyProcess) {
    assert_eq!(
        pty.write_input(b"+", Instant::now() + WAIT).unwrap(),
        InputReceipt {
            accepted: 1,
            end: InputEnd::Complete,
        }
    );
}

fn expect_exit(pty: &mut PtyProcess) {
    let result = pty.drain_until_exit(0, Instant::now() + WAIT).unwrap();
    assert!(result.eof);
    assert_eq!(result.discarded, 0);
    assert_eq!(result.exit.unwrap().code, Some(0));
}

#[test]
fn l6_016_074_stalled_pty_window_preserves_independent_native_progress() {
    let mut slow = open("slow");
    let mut fast = open("fast");
    assert_ne!(slow.pid().unwrap(), fast.pid().unwrap());
    let slow_key = Binding {
        window: 1,
        terminal: 11,
        epoch: 2,
    };
    let fast_key = Binding {
        window: 2,
        terminal: 22,
        epoch: 1,
    };
    let mut slow_slot = Slot::new(slow_key);
    let mut fast_slot = Slot::new(fast_key);

    let first = expect_output(&mut slow_slot, &mut slow, FIRST);
    let second = expect_output(&mut slow_slot, &mut slow, SECOND);
    assert_eq!(slow_slot.charged_bytes, WINDOW);
    assert_eq!(slow_slot.offer(&mut slow, PENDING.len()), Delivery::Blocked);

    let initial = expect_output(&mut fast_slot, &mut fast, FAST_START);
    for invalid in [
        initial, // the fast window really issued this same sequence
        Ack {
            binding: Binding {
                window: 9,
                ..slow_key
            },
            ..first
        },
        Ack {
            binding: Binding {
                terminal: 99,
                ..slow_key
            },
            ..first
        },
        Ack {
            binding: Binding {
                epoch: 1,
                ..slow_key
            },
            ..first
        },
        Ack { seq: 7, ..first }, // not sent
        second,                  // sent but not next to acknowledge
    ] {
        assert!(!slow_slot.acknowledge(invalid));
        assert_eq!(slow_slot.charged_bytes, WINDOW);
    }

    // Feed the fast producer only AFTER the slow window is confirmed full.
    assert!(fast_slot.acknowledge(initial));
    advance(&mut fast);
    let progress = expect_output(&mut fast_slot, &mut fast, FAST_PROGRESS);
    assert_eq!(progress.seq, initial.seq + 1);
    assert!(fast_slot.acknowledge(progress));
    expect_exit(&mut fast);
    assert_eq!(slow_slot.charged_bytes, WINDOW);
    assert_eq!(slow_slot.offer(&mut slow, PENDING.len()), Delivery::Blocked);

    // Only an exact in-order ACK frees credit. The blocked record was not drained.
    assert!(slow_slot.acknowledge(first));
    assert_eq!(slow_slot.charged_bytes, SECOND.len() + HEADER_CHARGE);
    let pending = expect_output(&mut slow_slot, &mut slow, PENDING);
    assert_eq!(pending.seq, second.seq + 1);
    let charge = slow_slot.charged_bytes;
    assert!(!slow_slot.acknowledge(first)); // duplicate
    assert_eq!(slow_slot.charged_bytes, charge);
    assert!(charge <= WINDOW);

    slow_slot.retire();
    assert_eq!(slow_slot.charged_bytes, 0);
    assert!(slow_slot.outstanding.is_empty());
    assert!(!slow_slot.acknowledge(second));
    assert_eq!(slow_slot.offer(&mut slow, 1), Delivery::Retired);
    // Retiring a subscriber does not kill its producer. It still reads the
    // fixed release byte and exits normally through its original PTY.
    advance(&mut slow);
    expect_exit(&mut slow);
    println!("Linux native PTY fixture: byte window held; foreign, stale, unsent, out-of-order and duplicate ACKs denied; neighbor progressed before slow credit returned; retired subscriber released credit without stopping producer.");
}

#[test]
#[ignore = "private native fixture child, never a product command"]
fn output_fixture_child() {
    let Ok(mode) = std::env::var("DREAMING_P54_OUTPUT_FIXTURE") else {
        return;
    };
    // SAFETY: valid termios buffer and this disposable child's own PTY only.
    unsafe {
        let mut terminal = std::mem::zeroed::<libc::termios>();
        assert_eq!(libc::tcgetattr(0, &mut terminal), 0);
        libc::cfmakeraw(&mut terminal);
        assert_eq!(libc::tcsetattr(0, libc::TCSANOW, &terminal), 0);
    }
    let mut out = io::stdout().lock();
    let batch = match mode.as_str() {
        "slow" => [READY, FIRST, SECOND, PENDING].concat(),
        "fast" => [READY, FAST_START].concat(),
        _ => panic!("unknown fixed fixture"),
    };
    out.write_all(&batch).unwrap();
    out.flush().unwrap();
    let mut release = [0];
    io::stdin().read_exact(&mut release).unwrap();
    assert_eq!(&release, b"+");
    if mode == "fast" {
        out.write_all(FAST_PROGRESS).unwrap();
        out.flush().unwrap();
    }
    std::process::exit(0);
}
