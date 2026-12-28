//! Test-only controlled duplex fixture. This is real bounded, bidirectional
//! in-memory I/O and a disposable File read through the private typed kernel.
//! It is NOT a Codex/Claude/MCP adapter, a real model, a provider receipt,
//! process transport, durable effect, external connection or product route.
//! One synthetic owner, one opened fixture, one read, one result attempt.

use crate::tool_batch::{Admission, CallId, Error as KernelError, Finish, FixtureGrant, Ledger, Outcome, Request, Scope, Status};
use crate::tool_batch_wire::decode;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream},
    sync::watch,
    time::timeout,
};

const REQUEST: u8 = 1;
const CALLS: u8 = 2;
const END: u8 = 3;
const RESULT: u8 = 4;
const TEXT: u8 = 5;
const HEADER: usize = 13;
const CALL_LIMIT: usize = 32 * 1024;
const FIXTURE_LIMIT: u64 = 64;
const RESULT_LIMIT: usize = 1024;
const TEXT_LIMIT: usize = 256;
const KEY: &str = "fixture_key";
const BATCH: &str = "fixture_batch";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Live {
    Active,
    Stop,
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Framing,
    Transport,
    Timeout,
    Stopped,
    Revoked,
    Candidate,
    Denied,
    Tool,
    Unconfirmed,
    Continuation,
    Used,
}

pub(crate) fn current(control: &watch::Receiver<Live>) -> Result<(), Fault> {
    let state = *control.borrow();
    match state {
        Live::Stop => Err(Fault::Stopped),
        Live::Revoked => Err(Fault::Revoked),
        Live::Active if !matches!(control.has_changed(), Ok(false)) => Err(Fault::Stopped),
        Live::Active => Ok(()),
    }
}

async fn read_frame(
    io: &mut (impl AsyncRead + Unpin),
    kind: u8,
    nonce: u64,
    limit: usize,
) -> Result<Vec<u8>, Fault> {
    let mut head = [0u8; HEADER];
    io.read_exact(&mut head).await.map_err(|_| Fault::Transport)?;
    let observed = u64::from_be_bytes(head[1..9].try_into().map_err(|_| Fault::Framing)?);
    let length = u32::from_be_bytes(head[9..13].try_into().map_err(|_| Fault::Framing)?) as usize;
    if head[0] != kind || observed != nonce || length > limit {
        return Err(Fault::Framing);
    }
    // No payload allocation before exact correlation, type and size checks.
    let mut raw = vec![0u8; length];
    io.read_exact(&mut raw).await.map_err(|_| Fault::Transport)?;
    Ok(raw)
}

async fn write_frame(
    io: &mut (impl AsyncWrite + Unpin),
    kind: u8,
    nonce: u64,
    data: &[u8],
    limit: usize,
) -> Result<(), Fault> {
    if data.len() > limit {
        return Err(Fault::Framing);
    }
    let length = u32::try_from(data.len()).map_err(|_| Fault::Framing)?;
    let mut head = [0u8; HEADER];
    head[0] = kind;
    head[1..9].copy_from_slice(&nonce.to_be_bytes());
    head[9..13].copy_from_slice(&length.to_be_bytes());
    io.write_all(&head).await.map_err(|_| Fault::Transport)?;
    io.write_all(data).await.map_err(|_| Fault::Transport)?;
    io.flush().await.map_err(|_| Fault::Transport)
}

// This serialization is only the controlled fixture's result, never an
// authority DTO or a durable/remote acknowledgement. Numeric and string IDs
// stay distinct; it contains no scope, grant, path, key or provider identity.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum ResultId {
    Number(i64),
    Text(String),
}

impl From<CallId> for ResultId {
    fn from(value: CallId) -> Self {
        match value {
            CallId::Number(n) => Self::Number(n),
            CallId::Text(s) => Self::Text(s),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptFrame {
    id: ResultId,
    ordinal: usize,
    status: String,
    bytes: Vec<u8>,
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Counts {
    request_attempts: usize,
    read_attempts: usize,
    result_attempts: usize,
    result_flushed: usize,
    continuation_accepted: usize,
}

struct HostFixture {
    scope: Scope,
    grant: FixtureGrant,
    ledger: Ledger,
    opened: File,
    size: u64,
    used: bool,
    counts: Counts,
}

impl HostFixture {
    // Only the trusted fixture supplies the already-opened local file.
    // Nothing in a model-like response can produce a path or a new grant.
    fn new(opened: File, size: u64) -> Result<Self, Fault> {
        let md = opened.metadata().map_err(|_| Fault::Tool)?;
        if !md.is_file() || md.len() != size || size == 0 || size > FIXTURE_LIMIT {
            return Err(Fault::Denied);
        }
        let scope = Scope::new("fixture-owner", "fixture-project", "fixture-turn", "fixture-attempt", 1, 1)
            .map_err(|_| Fault::Denied)?;
        let grant = FixtureGrant::new(scope.clone(), &[(KEY, size)]).map_err(|_| Fault::Denied)?;
        let ledger = Ledger::new(grant.clone());
        Ok(Self { scope, grant, ledger, opened, size, used: false, counts: Counts::default() })
    }

    fn read_one(&mut self, request: &Request) -> Result<Vec<u8>, Fault> {
        let Request::ReadFixture { resource, offset, length } = request else {
            return Err(Fault::Denied);
        };
        if resource != KEY || *length == 0 || *length > FIXTURE_LIMIT
            || offset.checked_add(*length).is_none_or(|end| end > self.size)
            || self.counts.read_attempts != 0
        {
            return Err(Fault::Denied);
        }
        self.opened.seek(SeekFrom::Start(*offset)).map_err(|_| Fault::Tool)?;
        let mut bytes = vec![0; usize::try_from(*length).map_err(|_| Fault::Tool)?];
        // Count the actual read_exact invocation, not the model call or
        // receipt. The operation is on this finite preopened local handle.
        self.counts.read_attempts += 1;
        Read::read_exact(&mut self.opened, &mut bytes).map_err(|_| Fault::Tool)?;
        Ok(bytes)
    }

    // No retries, even if no result bytes reached the fixture. A single
    // whole-exchange deadline and separate owner control cover every wait.
    async fn run(
        &mut self,
        mut transport: DuplexStream,
        nonce: u64,
        mut control: watch::Receiver<Live>,
        deadline: Duration,
    ) -> Result<String, Fault> {
        if self.used {
            self.ledger.stop(&self.scope).map_err(|_| Fault::Tool)?;
            return Err(Fault::Used);
        }
        self.used = true;
        let result = match current(&control) {
            Err(e) => Err(e),
            Ok(()) => {
                let live = control.clone();
                tokio::select! {
                    biased;
                    _ = control.changed() => Err(current(&control).err().unwrap_or(Fault::Stopped)),
                    answer = timeout(deadline, self.exchange(&mut transport, nonce, &live)) =>
                        answer.unwrap_or(Err(Fault::Timeout)),
                }
            }
        };
        // Last current-owner check; a send already attempted may be
        // partial/observed. No result is retried and this isn't an atomic
        // permission lock or a claim that transport cancellation undoes it.
        let result = result.and_then(|text| {
            current(&control)?;
            self.counts.continuation_accepted += 1;
            Ok(text)
        });
        if result.is_err() {
            self.ledger.stop(&self.scope).map_err(|_| Fault::Tool)?;
        }
        // Drop this owned stream on success or error. There is no reconnect.
        result
    }

    async fn exchange(
        &mut self,
        transport: &mut DuplexStream,
        nonce: u64,
        control: &watch::Receiver<Live>,
    ) -> Result<String, Fault> {
        if nonce == 0 {
            return Err(Fault::Framing);
        }
        current(control)?;
        self.counts.request_attempts += 1;
        write_frame(transport, REQUEST, nonce, &[], 0).await?;
        let raw = read_frame(transport, CALLS, nonce, CALL_LIMIT).await?;
        read_frame(transport, END, nonce, 0).await?;
        current(control)?;
        // Only the exact, correlated full frame plus END supplies completion.
        // The opaque raw candidate has not passed through serde_json::Value.
        let calls = decode(Finish::CompleteToolCalls, &raw).map_err(|_| Fault::Candidate)?;
        if calls.len() != 1 {
            return Err(Fault::Candidate);
        }
        let admission = self.ledger.admit(
            &self.scope, Some(&self.grant), BATCH, Finish::CompleteToolCalls, &calls,
        ).map_err(|_| Fault::Denied)?;
        if admission != Admission::Prepared {
            return Err(Fault::Denied);
        }
        current(control)?;
        let claim = self.ledger.claim_next(&self.scope, Some(&self.grant), BATCH)
            .map_err(|_| Fault::Denied)?.ok_or(Fault::Denied)?;
        if claim.ordinal() != 0 || claim.call() != &calls[0] {
            return Err(Fault::Denied);
        }
        current(control)?;
        let data = match self.read_one(&claim.call().request) {
            Ok(data) => data,
            Err(e) => {
                let _ = self.ledger.finish(&self.scope, Some(&self.grant), claim, Outcome::Failed);
                return Err(e);
            }
        };
        current(control)?;
        self.ledger.finish(&self.scope, Some(&self.grant), claim, Outcome::Read(data))
            .map_err(|_| Fault::Tool)?;
        // Ordered status receipt and results are independent projections of
        // the same actual claimed read, not values supplied by the fixture peer.
        current(control)?;
        let receipts = self.ledger.receipts(&self.scope, BATCH).map_err(|_| Fault::Tool)?;
        let results = self.ledger.results(&self.scope, Some(&self.grant), BATCH).map_err(|_| Fault::Tool)?;
        let ([receipt], [result]) = (receipts.as_slice(), results.as_slice()) else {
            return Err(Fault::Tool);
        };
        if receipt.status != Status::Completed || receipt.id != result.id
            || receipt.ordinal != 0 || result.ordinal != receipt.ordinal
            || result.id != calls[0].id
        {
            return Err(Fault::Tool);
        }
        let projection = ReceiptFrame {
            id: result.id.clone().into(), ordinal: receipt.ordinal,
            status: "completed".into(), bytes: result.bytes.clone(),
        };
        let payload = serde_json::to_vec(&projection).map_err(|_| Fault::Tool)?;
        current(control)?;
        // A result write that starts is one attempt, even when partial.
        self.counts.result_attempts += 1;
        write_frame(transport, RESULT, nonce, &payload, RESULT_LIMIT).await
            .map_err(|_| Fault::Unconfirmed)?;
        current(control)?;
        write_frame(transport, END, nonce, &[], 0).await.map_err(|_| Fault::Unconfirmed)?;
        self.counts.result_flushed += 1;
        let text = read_frame(transport, TEXT, nonce, TEXT_LIMIT).await?;
        read_frame(transport, END, nonce, 0).await?;
        current(control)?;
        let text = String::from_utf8(text).map_err(|_| Fault::Continuation)?;
        if text.trim().is_empty() || text.chars().any(|c| c.is_control() && !matches!(c,'\n'|'\t')) {
            return Err(Fault::Continuation);
        }
        // A closed continuation is text only. There is no second call phase.
        Ok(text)
    }
}

// The test files are disposable, fixed bytes and names, never selected from
// the response. The host receives a File opened read-only before the exchange.
struct LocalFile {
    dir: PathBuf,
}

impl LocalFile {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..64 {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("dreaming-duplex-fixture-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => {
                    let local = Self { dir };
                    let mut f = OpenOptions::new().write(true).create_new(true)
                        .open(local.dir.join("fixture")).unwrap();
                    f.write_all(b"abcdef").unwrap();
                    drop(f);
                    return local;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("fixture creation: {e}"),
            }
        }
        panic!("fixture directory limit");
    }
    fn host(&self) -> HostFixture {
        HostFixture::new(File::open(self.dir.join("fixture")).unwrap(), 6).unwrap()
    }
    fn unchanged(&self) {
        // Separate trusted test oracle, not another tool dispatch.
        assert_eq!(fs::read(self.dir.join("fixture")).unwrap(), b"abcdef");
    }
}

impl Drop for LocalFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.dir.join("fixture"));
        let _ = fs::remove_dir(&self.dir);
    }
}

const NONCE: u64 = 41;
const VALID: &[u8] = br#"{"calls":[{"id":7,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":3,"length":3}}]}"#;
const TEXT_ID: &[u8] = br#"{"calls":[{"id":"7","tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":3}}]}"#;
const DENIED: &[u8] = br#"{"calls":[{"id":7,"tool":"read_fixture","arguments":{"resource":"other_key","offset":0,"length":1}}]}"#;
const DEADLINE: Duration = Duration::from_secs(2);

// Peer oracles use their own literal byte header construction/inspection,
// not the host's framing methods or synthetic NativeEvent production.
async fn peer_send(io: &mut DuplexStream, kind: u8, nonce: u64, raw: &[u8]) {
    let mut bytes = vec![kind];
    bytes.extend(nonce.to_be_bytes());
    bytes.extend(u32::try_from(raw.len()).unwrap().to_be_bytes());
    bytes.extend(raw);
    io.write_all(&bytes).await.unwrap();
    io.flush().await.unwrap();
}

async fn peer_header(io: &mut DuplexStream, kind: u8, nonce: u64, cap: usize) -> usize {
    let mut bytes = [0; 13];
    io.read_exact(&mut bytes).await.unwrap();
    assert_eq!(bytes[0], kind);
    assert_eq!(&bytes[1..9], &nonce.to_be_bytes());
    let count = u32::from_be_bytes(bytes[9..13].try_into().unwrap()) as usize;
    assert!(count <= cap);
    count
}

async fn peer_receive(io: &mut DuplexStream, kind: u8, nonce: u64, cap: usize) -> Vec<u8> {
    let count = peer_header(io, kind, nonce, cap).await;
    let mut raw = vec![0; count];
    io.read_exact(&mut raw).await.unwrap();
    raw
}

async fn peer_batch(io: &mut DuplexStream, nonce: u64, raw: &[u8]) {
    assert!(peer_receive(io, REQUEST, nonce, 0).await.is_empty());
    peer_send(io, CALLS, nonce, raw).await;
    peer_send(io, END, nonce, &[]).await;
}

async fn peer_result(io: &mut DuplexStream, nonce: u64) -> ReceiptFrame {
    let content = peer_receive(io, RESULT, nonce, RESULT_LIMIT).await;
    let result = serde_json::from_slice::<ReceiptFrame>(&content).unwrap();
    assert!(peer_receive(io, END, nonce, 0).await.is_empty());
    result
}

async fn peer_no_result(io: &mut DuplexStream) {
    let mut byte = [0; 1];
    // No result header, continuation or other frame may appear.
    assert_eq!(io.read(&mut byte).await.unwrap(), 0);
}

fn fenced(host: &mut HostFixture) {
    assert_eq!(host.ledger.results(&host.scope, Some(&host.grant), BATCH), Err(KernelError::Fenced));
}
fn not_dispatched(host: &mut HostFixture) {
    assert_eq!(host.counts.read_attempts, 0);
    assert_eq!(host.counts.result_attempts, 0);
    assert_eq!(host.counts.result_flushed, 0);
    assert_eq!(host.counts.continuation_accepted, 0);
    assert_eq!(host.ledger.receipts(&host.scope, BATCH), Err(KernelError::NotReady));
    fenced(host);
}

#[tokio::test]
async fn duplex_reads_one_exact_file_range_and_receipt_before_text_continuation() {
    let local = LocalFile::new();
    for (raw, id, bytes) in [(VALID, ResultId::Number(7), b"def".as_slice()),
                             (TEXT_ID, ResultId::Text("7".into()), b"abc".as_slice())] {
        let mut host = local.host();
        let (_owner, control) = watch::channel(Live::Active);
        let (left, mut right) = tokio::io::duplex(32);
        let peer = async {
            peer_batch(&mut right, NONCE, raw).await;
            let received = peer_result(&mut right, NONCE).await;
            assert_eq!(received, ReceiptFrame { id, ordinal: 0, status:"completed".into(), bytes:bytes.to_vec() });
            peer_send(&mut right, TEXT, NONCE, b"fixture received exact bytes").await;
            peer_send(&mut right, END, NONCE, &[]).await;
        };
        let (answer, ()) = tokio::join!(host.run(left, NONCE, control, DEADLINE), peer);
        assert_eq!(answer.unwrap(), "fixture received exact bytes");
        assert_eq!(host.counts, Counts {request_attempts:1, read_attempts:1,
            result_attempts:1, result_flushed:1, continuation_accepted:1});
        let receipts = host.ledger.receipts(&host.scope, BATCH).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].ordinal, 0);
        assert_eq!(receipts[0].status, Status::Completed);
        drop(host);
        local.unchanged();
    }
}

#[tokio::test]
async fn duplex_rejects_whole_bad_candidate_or_untrusted_correlation_before_read() {
    let local = LocalFile::new();
    let bads: &[&[u8]] = &[
        br#"{"calls":[{"id":7,"id":8,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}}]}"#,
        br#"{"calls":[{"id":7,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}},{"id":8}]}"#,
        br#"{"calls":[{"id":7,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}},{"id":8,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}}]}"#,
        br#"{"calls":[{"id":7,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}},{"id":7,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}}]}"#,
        br#"{"calls":[{"id":7,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}}]} null"#,
        DENIED,
    ];
    for (i, raw) in bads.iter().enumerate() {
        let mut host = local.host();
        let (_owner, control) = watch::channel(Live::Active);
        let (left, mut right) = tokio::io::duplex(1024);
        let peer = async {
            peer_batch(&mut right, NONCE, raw).await;
            peer_no_result(&mut right).await;
        };
        let (answer, ()) = tokio::join!(host.run(left, NONCE, control, DEADLINE), peer);
        assert_eq!(answer, Err(if i == bads.len()-1 {Fault::Denied} else {Fault::Candidate}));
        not_dispatched(&mut host);
    }
    for wrong_end in [false, true] {
        let mut host = local.host();
        let (_owner, control) = watch::channel(Live::Active);
        let (left, mut right) = tokio::io::duplex(1024);
        let peer = async {
            assert!(peer_receive(&mut right, REQUEST, NONCE, 0).await.is_empty());
            peer_send(&mut right, CALLS, if wrong_end { NONCE } else { NONCE+1 }, VALID).await;
            if wrong_end {peer_send(&mut right, END, NONCE+1, &[]).await;}
            peer_no_result(&mut right).await;
        };
        let (answer, ()) = tokio::join!(host.run(left, NONCE, control, DEADLINE), peer);
        assert_eq!(answer, Err(Fault::Framing));
        not_dispatched(&mut host);
    }
    local.unchanged();
}

#[tokio::test]
async fn duplex_requires_complete_end_and_bounds_oversize_truncated_and_deadline() {
    let local = LocalFile::new();
    for case in 0..3 {
        let mut host = local.host();
        let (_owner, control) = watch::channel(Live::Active);
        let (left, mut right) = tokio::io::duplex(1024);
        let peer = async {
            assert!(peer_receive(&mut right, REQUEST, NONCE, 0).await.is_empty());
            match case {
                0 => {
                    // A deliberately oversized declared raw frame; host
                    // must reject before attempting to allocate or read it.
                    let mut header = vec![CALLS];
                    header.extend(NONCE.to_be_bytes());
                    header.extend(((CALL_LIMIT+1) as u32).to_be_bytes());
                    right.write_all(&header).await.unwrap();
                }
                1 => {
                    let mut partial = vec![CALLS];
                    partial.extend(NONCE.to_be_bytes());
                    partial.extend(10u32.to_be_bytes());
                    partial.extend(b"{");
                    right.write_all(&partial).await.unwrap();
                    right.shutdown().await.unwrap();
                }
                _ => peer_send(&mut right, CALLS, NONCE, VALID).await,
            }
            peer_no_result(&mut right).await;
        };
        let (answer, ()) = tokio::join!(
            host.run(left, NONCE, control, if case==2 {Duration::from_millis(150)} else {DEADLINE}),
            peer
        );
        assert_eq!(answer, Err(match case {0=>Fault::Framing, 1=>Fault::Transport, _=>Fault::Timeout}));
        not_dispatched(&mut host);
    }
    local.unchanged();
}

#[tokio::test]
async fn duplex_preexisting_stop_and_mid_frame_revocation_fence_before_read() {
    let local = LocalFile::new();
    for (state, fault) in [(Live::Stop, Fault::Stopped), (Live::Revoked, Fault::Revoked)] {
        let mut host = local.host();
        let (_owner, control) = watch::channel(state);
        let (left, mut right) = tokio::io::duplex(32);
        assert_eq!(host.run(left, NONCE, control, DEADLINE).await, Err(fault));
        peer_no_result(&mut right).await;
        assert_eq!(host.counts.request_attempts, 0);
        not_dispatched(&mut host);
    }
    // A changed grant cannot be revived by flipping back to Active before
    // the receiver observes the boundary. No first request may leave.
    let mut stale = local.host();
    let (stale_owner, stale_control) = watch::channel(Live::Active);
    stale_owner.send(Live::Revoked).unwrap();
    stale_owner.send(Live::Active).unwrap();
    let (stale_left, mut stale_right) = tokio::io::duplex(32);
    assert_eq!(stale.run(stale_left, NONCE, stale_control, DEADLINE).await, Err(Fault::Stopped));
    peer_no_result(&mut stale_right).await;
    assert_eq!(stale.counts.request_attempts, 0);
    not_dispatched(&mut stale);
    let mut host = local.host();
    let (owner, control) = watch::channel(Live::Active);
    let (left, mut right) = tokio::io::duplex(1024);
    let peer = async {
        assert!(peer_receive(&mut right, REQUEST, NONCE, 0).await.is_empty());
        peer_send(&mut right, CALLS, NONCE, VALID).await;
        // Exact raw calls alone are not completion: revoke before END.
        owner.send(Live::Revoked).unwrap();
        peer_no_result(&mut right).await;
    };
    let (answer, ()) = tokio::join!(host.run(left, NONCE, control, DEADLINE), peer);
    assert_eq!(answer, Err(Fault::Revoked));
    not_dispatched(&mut host);
    local.unchanged();
}

#[tokio::test]
async fn duplex_lost_result_is_one_actual_read_and_no_retry_or_continuation() {
    let local = LocalFile::new();
    let mut host = local.host();
    let (_owner, control) = watch::channel(Live::Active);
    let (left, mut right) = tokio::io::duplex(1024);
    let peer = async move {
        peer_batch(&mut right, NONCE, VALID).await;
        // All request frames were sent. Close this peer before receipt read.
        drop(right);
    };
    let (answer, ()) = tokio::join!(host.run(left, NONCE, control, DEADLINE), peer);
    assert_eq!(answer, Err(Fault::Unconfirmed));
    assert_eq!(host.counts, Counts {request_attempts:1, read_attempts:1,
        result_attempts:1, result_flushed:0, continuation_accepted:0});
    fenced(&mut host);
    let (_owner2, second) = watch::channel(Live::Active);
    let (left2, mut right2) = tokio::io::duplex(32);
    assert_eq!(host.run(left2, NONCE, second, DEADLINE).await, Err(Fault::Used));
    peer_no_result(&mut right2).await;
    assert_eq!(host.counts.read_attempts, 1);
    assert_eq!(host.counts.result_attempts, 1);
    local.unchanged();
}

#[tokio::test]
async fn duplex_revoked_during_partial_result_never_retries_or_accepts_text() {
    let local = LocalFile::new();
    let mut host = local.host();
    let (owner, control) = watch::channel(Live::Active);
    // Backpressure ensures only a prefix of the result can cross the stream
    // before the trusted owner revokes. Do not call this non-delivery.
    let (left, mut right) = tokio::io::duplex(8);
    let peer = async {
        peer_batch(&mut right, NONCE, VALID).await;
        let count = peer_header(&mut right, RESULT, NONCE, RESULT_LIMIT).await;
        assert!(count > 9);
        let mut prefix = [0; 1];
        right.read_exact(&mut prefix).await.unwrap();
        owner.send(Live::Revoked).unwrap();
        // Keep backpressure until host fences and closes; no further read
        // before the revoke. A prefix might already have been delivered.
        owner.closed().await;
        let mut rest = Vec::new();
        right.read_to_end(&mut rest).await.unwrap();
        assert!(rest.len() < count);
    };
    let (answer, ()) = tokio::join!(host.run(left, NONCE, control, DEADLINE), peer);
    assert_eq!(answer, Err(Fault::Revoked));
    assert_eq!(host.counts, Counts {request_attempts:1, read_attempts:1,
        result_attempts:1, result_flushed:0, continuation_accepted:0});
    fenced(&mut host);
    local.unchanged();
}

#[tokio::test]
async fn duplex_wrong_continuation_or_second_call_frame_never_opens_another_read() {
    let local = LocalFile::new();
    for (kind, nonce, payload) in [(TEXT, NONCE+1, b"wrong turn".as_slice()), (CALLS, NONCE, VALID)] {
        let mut host = local.host();
        let (_owner, control) = watch::channel(Live::Active);
        let (left, mut right) = tokio::io::duplex(1024);
        let peer = async {
            peer_batch(&mut right, NONCE, VALID).await;
            assert_eq!(peer_result(&mut right, NONCE).await.bytes, b"def");
            peer_send(&mut right, kind, nonce, payload).await;
            peer_no_result(&mut right).await;
        };
        let (answer, ()) = tokio::join!(host.run(left, NONCE, control, DEADLINE), peer);
        assert_eq!(answer, Err(Fault::Framing));
        assert_eq!(host.counts, Counts {request_attempts:1, read_attempts:1,
            result_attempts:1, result_flushed:1, continuation_accepted:0});
        fenced(&mut host);
    }
    local.unchanged();
}

pub(crate) mod multi_round;
