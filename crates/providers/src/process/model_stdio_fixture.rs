//! Explicit, test-only Linux process fixture. Reuses the same portable
//! multi-round host/ledger over real stdio. Fixed synthetic bytes, not a
//! provider, inference, a product route, a sandbox or durable effect receipt.
use super::*;
use crate::tool_batch_loop::{current, multi_round::{counts, MultiRound}, Fault, Live};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read as SyncRead};
use tokio::{io::{join, AsyncRead, AsyncReadExt}, sync::watch, time::{timeout_at, Instant}};

const BASE: u64 = 41;
const WORK_LIMIT: Duration = Duration::from_secs(15);
const MAX_EXE: u64 = 64 * 1024 * 1024;
const STOP_READY: &[u8] = b"stop-before-end\n";
const DONE: &[u8] = b"peer-readback-done\n";
const LOST: &[u8] = b"full-text-without-end\n";
const KIT_REQUIRED: &str = "independently built, qualified fixed model_stdio_fixture ELF required";

struct FixturePin {
    path: PathBuf,
    stamp: ExecutableStamp,
    digest: [u8; 32],
}

fn ordinary(path: &Path) -> bool {
    path.is_absolute() && path.symlink_metadata().is_ok_and(|m| m.is_file())
        && path.canonicalize().is_ok_and(|p| p == path)
}

fn content(path: &Path) -> Option<[u8; 32]> {
    if !ordinary(path) { return None; }
    let mut file = std::fs::File::open(path).ok()?;
    let md = file.metadata().ok()?;
    let size = md.len();
    if !md.is_file() || !(4..=MAX_EXE).contains(&size) { return None; }
    let mut magic = [0; 4];
    SyncRead::read_exact(&mut file, &mut magic).ok()?;
    if magic != *b"\x7fELF" { return None; }
    let mut hash = Sha256::new();
    hash.update(magic);
    if std::io::copy(&mut file.take(size - 4 + 1), &mut hash).ok()? != size - 4 {
        return None;
    }
    Some(hash.finalize().into())
}

impl FixturePin {
    // Explicit qualified test kit only; no discovery, fallback or PATH.
    fn new(path: PathBuf, digest: [u8; 32]) -> Option<Self> {
        if !ordinary(&path) || path.file_name()?.to_str()? != "model_stdio_fixture" {
            return None;
        }
        let stamp = executable(&path)?;
        let pin = Self { path, stamp, digest };
        pin.valid().then_some(pin)
    }

    fn valid(&self) -> bool {
        ordinary(&self.path) && executable(&self.path).as_ref() == Some(&self.stamp)
            && content(&self.path) == Some(self.digest)
            && ordinary(&self.path) && executable(&self.path).as_ref() == Some(&self.stamp)
    }
}

fn outside_scope(path: &Path, project: &Path, data: &Path) -> bool {
    // Exclusions plus a trusted independent digest, not a proof of atomic
    // image identity or an OS capability sandbox.
    for root in [project, data] {
        if !root.is_absolute() || !root.is_dir()
            || root.canonicalize().ok().as_deref() != Some(root) || path.starts_with(root)
        { return false; }
    }
    let Some(home) = std::env::home_dir() else { return false; };
    if !home.is_absolute() { return false; }
    let Ok(home) = home.canonicalize() else { return false; };
    if path.starts_with(&home) { return false; }
    for (key, default) in [("CODEX_HOME", ".codex"), ("CLAUDE_CONFIG_DIR", ".claude")] {
        let configured = std::env::var_os(key).map(PathBuf::from);
        for root in configured.into_iter().chain(std::iter::once(home.join(default))) {
            if !root.is_absolute() || path.starts_with(&root) { return false; }
            match root.canonicalize() {
                Ok(canonical) if !path.starts_with(&canonical) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return false,
            }
        }
    }
    true
}

fn real_pin(roots: &Roots) -> FixturePin {
    // Explicitly attempting this ignored fixture without its qualified kit
    // is a failed precondition, never a passing skip.
    let path = std::env::var_os("DREAMING_TEST_MODEL_STDIO_FIXTURE_EXE")
        .map(PathBuf::from).expect(KIT_REQUIRED);
    let text = std::env::var("DREAMING_TEST_MODEL_STDIO_FIXTURE_SHA256").expect(KIT_REQUIRED);
    assert!(text.len() == 64 && text.bytes().all(|b|
        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{KIT_REQUIRED}");
    let mut digest = [0; 32];
    for (i, b) in digest.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).expect(KIT_REQUIRED);
    }
    assert!(outside_scope(&path, &roots.project(), &roots.data()), "{KIT_REQUIRED}");
    FixturePin::new(path, digest).expect(KIT_REQUIRED)
}

// Only exact disposable sibling directories; never inspect project contents.
struct Roots(PathBuf);
impl Roots {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let path = std::env::temp_dir().canonicalize().unwrap()
            .join(format!(".model-stdio-fixture-{}", random_id().unwrap()));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700).create(&path).unwrap();
        let guard = Self(path);
        builder.create(guard.project()).unwrap();
        builder.create(guard.data()).unwrap();
        guard
    }
    fn project(&self) -> PathBuf { self.0.join("project") }
    fn data(&self) -> PathBuf { self.0.join("data") }
}
impl Drop for Roots {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(self.project());
        let _ = std::fs::remove_dir(self.data());
        let _ = std::fs::remove_dir(&self.0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Good, Stop, Lost, Extra }
impl Mode {
    fn arg(self) -> &'static str {
        match self { Self::Good => "good", Self::Stop => "stop",
            Self::Lost => "lost", Self::Extra => "extra" }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Failure { Pin, Launch, Deadline, Loop(Fault), Witness, ExtraOutput, Reap }
type MemoryHost = MultiRound<Cursor<&'static [u8]>>;

struct Report {
    host: MemoryHost,
    outcome: std::result::Result<String, Failure>,
    launched: bool,
    reaped: bool,
    stop_seen: bool,
    peer_verified: bool,
    protocol_candidate: bool,
    stdout_eof: bool,
    extra_byte: Option<u8>,
}
impl Report {
    fn new() -> Self {
        Self { host: MultiRound::fixed_stdio(), outcome: Err(Failure::Launch),
            launched: false, reaped: false, stop_seen: false, peer_verified: false,
            protocol_candidate: false, stdout_eof: false, extra_byte: None }
    }
    fn finish(mut self, outcome: std::result::Result<String, Failure>) -> Self {
        self.outcome = outcome;
        if self.outcome.is_err() {
            if let Err(fault) = self.host.retire() {
                self.outcome = Err(Failure::Loop(fault));
            }
        }
        self
    }
}

async fn fixed_marker(input: &mut (impl AsyncRead + Unpin), marker: &[u8],
    stop_at: Instant) -> bool
{
    let mut raw = [0; 64];
    if marker.len() > raw.len() { return false; }
    matches!(timeout_at(stop_at, input.read_exact(&mut raw[..marker.len()])).await,
        Ok(Ok(_))) && &raw[..marker.len()] == marker
}

async fn next_byte(input: &mut (impl AsyncRead + Unpin), stop_at: Instant)
    -> std::result::Result<Option<u8>, Failure>
{
    let mut b = [0; 1];
    match timeout_at(stop_at, input.read(&mut b)).await {
        Ok(Ok(0)) => Ok(None),
        Ok(Ok(_)) => Ok(Some(b[0])),
        Ok(Err(_)) => Err(Failure::Witness),
        Err(_) => Err(Failure::Deadline),
    }
}

// This task owns the original child/tree until bounded reap. The only
// asynchronous Stop decision is made by this trusted test host on the fixed
// pre-END witness. No task.abort, process-name search or reconnect.
async fn session(pin: FixturePin, roots: &Roots, mode: Mode, initial: Live) -> Report {
    let stop_at = Instant::now() + WORK_LIMIT;
    let mut report = Report::new();
    let (owner, control) = watch::channel(initial);
    if let Err(fault) = current(&control) {
        return report.finish(Err(Failure::Loop(fault)));
    }
    let project = roots.project();
    let data = roots.data();
    if !outside_scope(&pin.path, &project, &data) || !pin.valid() {
        return report.finish(Err(Failure::Pin));
    }
    let scratch = match scratch::Scratch::peer(&project, &data, &pin.path) {
        Ok(s) => s,
        Err(_) => return report.finish(Err(Failure::Pin)),
    };
    if !outside_scope(scratch.path(), &project, &data) {
        return report.finish(Err(Failure::Pin));
    }
    let mut command = Command::new(&pin.path);
    command.arg(mode.arg()).current_dir(scratch.path()).env_clear()
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    tree::configure(&mut command);
    if !outside_scope(&pin.path, &project, &data) || !pin.valid() {
        return report.finish(Err(Failure::Pin));
    }
    if let Err(fault) = current(&control) {
        return report.finish(Err(Failure::Loop(fault)));
    }
    if Instant::now() >= stop_at { return report.finish(Err(Failure::Deadline)); }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return report.finish(Err(Failure::Launch)),
    };
    report.launched = true;
    let tree = match tree::attach(&child) {
        Ok(tree) => tree,
        Err(_) => {
            drop(child.stdin.take());
            drop(child.stdout.take());
            drop(child.stderr.take());
            report.reaped = reap(&mut child).await.is_ok();
            let error = if report.reaped { Failure::Launch } else { Failure::Reap };
            return report.finish(Err(error));
        }
    };
    let observed = async {
        let output = child.stdout.take().ok_or(Failure::Launch)?;
        let input = child.stdin.take().ok_or(Failure::Launch)?;
        let mut side = child.stderr.take().ok_or(Failure::Launch)?;
        let mut io = join(output, input);
        // Reuse the exact existing host exchange, not a second loop. The
        // outer process owner supplies the remaining single work deadline.
        let run = report.host.run(&mut io, BASE, control.clone(),
            stop_at.saturating_duration_since(Instant::now()));
        let answer = if mode == Mode::Stop {
            let decide = async {
                let seen = fixed_marker(&mut side, STOP_READY, stop_at).await;
                // Missing/malformed witness also cancels for cleanup but
                // cannot satisfy the Stop oracle.
                let signaled = owner.send(Live::Stop).is_ok();
                seen && signaled
            };
            let (result, seen) = tokio::join!(run, decide);
            report.stop_seen = seen;
            result
        } else { run.await };
        report.protocol_candidate = answer.is_ok();
        let (mut output, input) = io.into_inner();
        drop(input);
        // On Stop the unread suffix of the intentionally incomplete response
        // may remain in stdout. It has no terminal authority. The peer
        // independently proves EOF with no later input via DONE.
        let closure = if mode == Mode::Stop { Ok(()) } else {
            match next_byte(&mut output, stop_at).await {
                Ok(None) => { report.stdout_eof = true; Ok(()) }
                Ok(Some(byte)) => {
                    report.extra_byte = Some(byte);
                    Err(Failure::ExtraOutput)
                }
                Err(e) => Err(e),
            }
        };
        drop(output);
        let marker = if mode == Mode::Lost { LOST } else { DONE };
        report.peer_verified = fixed_marker(&mut side, marker, stop_at).await
            && matches!(next_byte(&mut side, stop_at).await, Ok(None));
        if !report.peer_verified || (mode == Mode::Stop && !report.stop_seen) {
            return Err(Failure::Witness);
        }
        closure?;
        answer.map_err(Failure::Loop)
    }.await;
    // Drop all pipes, then the original owned tree before wait. The existing
    // bounded reap proves wait completed, not a natural exit code or empty tree.
    drop(child.stdin.take());
    drop(child.stdout.take());
    drop(child.stderr.take());
    drop(tree);
    report.reaped = reap(&mut child).await.is_ok(); // separate <=5s cleanup
    let outcome = if !report.reaped { Err(Failure::Reap) } else {
        observed.and_then(|candidate| {
            current(&control).map_err(Failure::Loop)?;
            if !report.stdout_eof { return Err(Failure::Witness); }
            Ok(candidate)
        })
    };
    report.finish(outcome)
}

fn no_terminal_after_first(report: &mut Report) {
    assert!(report.launched && report.reaped && report.peer_verified);
    assert!(!report.protocol_candidate && report.outcome.is_err());
    assert_eq!(report.host.counters(), &counts(2, 2, 6, 1, 1, 0));
    report.host.completed(0, 2);
    report.host.not_admitted(1);
    report.host.fenced(0);
}

#[tokio::test]
#[ignore = "explicit independently pinned ELF kit required"]
async fn stdio_two_batches_then_closed_terminal_and_owned_reap() {
    let roots = Roots::new();
    let report = session(real_pin(&roots), &roots, Mode::Good, Live::Active).await;
    assert!(report.launched && report.reaped && report.peer_verified);
    assert!(report.protocol_candidate && report.stdout_eof);
    assert_eq!(report.extra_byte, None);
    assert_eq!(report.outcome, Ok("two exact stdio batches".into()));
    assert_eq!(report.host.counters(), &counts(3, 3, 9, 2, 2, 1));
    report.host.completed(0, 2);
    report.host.completed(1, 1);
    report.host.not_admitted(2);
}

#[tokio::test]
#[ignore = "explicit independently pinned ELF kit required"]
async fn stdio_stop_before_end_preserves_prior_read_and_no_more_input() {
    let roots = Roots::new();
    let mut report = session(real_pin(&roots), &roots, Mode::Stop, Live::Active).await;
    assert!(report.stop_seen);
    assert_eq!(report.outcome, Err(Failure::Loop(Fault::Stopped)));
    no_terminal_after_first(&mut report);
}

#[tokio::test]
#[ignore = "explicit independently pinned ELF kit required"]
async fn stdio_complete_text_without_end_never_accepts_or_retries() {
    let roots = Roots::new();
    let mut report = session(real_pin(&roots), &roots, Mode::Lost, Live::Active).await;
    assert!(report.stdout_eof);
    assert_eq!(report.outcome, Err(Failure::Loop(Fault::Transport)));
    no_terminal_after_first(&mut report);
}

#[tokio::test]
#[ignore = "explicit independently pinned ELF kit required"]
async fn stdio_extra_after_terminal_candidate_fences_before_acceptance() {
    let roots = Roots::new();
    let mut report = session(real_pin(&roots), &roots, Mode::Extra, Live::Active).await;
    assert!(report.launched && report.reaped && report.peer_verified && report.protocol_candidate);
    assert!(!report.stdout_eof);
    assert_eq!(report.extra_byte, Some(b'!'));
    assert_eq!(report.outcome, Err(Failure::ExtraOutput));
    assert_eq!(report.host.counters(), &counts(3, 3, 9, 2, 2, 1));
    report.host.completed(0, 2);
    report.host.completed(1, 1);
    report.host.fenced(0);
    report.host.fenced(1);
}

fn no_launch(report: &mut Report) {
    assert!(!report.launched && !report.reaped && !report.protocol_candidate && !report.peer_verified);
    assert_eq!(report.host.counters(), &counts(0, 0, 0, 0, 0, 0));
    report.host.not_admitted(0);
    report.host.fenced(0);
}

#[tokio::test]
#[ignore = "explicit independently pinned ELF kit required"]
async fn stdio_preexisting_owner_stop_or_revoke_does_not_spawn() {
    let roots = Roots::new();
    for (state, fault) in [(Live::Stop, Fault::Stopped), (Live::Revoked, Fault::Revoked)] {
        let mut report = session(real_pin(&roots), &roots, Mode::Good, state).await;
        assert_eq!(report.outcome, Err(Failure::Loop(fault)));
        no_launch(&mut report);
    }
}

#[tokio::test]
#[ignore = "explicit independently pinned ELF kit required"]
async fn stdio_mismatched_pinned_digest_does_not_spawn() {
    let roots = Roots::new();
    let mut pin = real_pin(&roots);
    pin.digest[0] ^= 1;
    let mut report = session(pin, &roots, Mode::Good, Live::Active).await;
    assert_eq!(report.outcome, Err(Failure::Pin));
    no_launch(&mut report);
}
