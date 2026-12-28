//! Portable multi-round Direct loop oracle. This is a controlled, test-only
//! transport over one already-open read-only fixture file or fixed memory.
//! Not a model,
//! provider adapter, tool grant, durable request, external connection, or route.
//! Keep the original one-shot oracle independent; reuse its literal peer,
//! framing, owner cancellation and fixture setup, plus the existing ledger.
use super::*;
use serde_json::{json, Value};

const MAX_ROUNDS: usize = 3;
const MAX_CALLS_PER_ROUND: usize = 4;
const MAX_TURN_READ_BYTES: u64 = 64;
const VECTOR_LIMIT: usize = 4096;

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct LoopCounts {
    requests: usize,
    read_attempts: usize,
    read_bytes_attempted: u64,
    result_attempts: usize,
    result_flushed: usize,
    terminal_accepted: usize,
}

pub(crate) struct MultiRound<R = File> {
    scope: Scope,
    grant: FixtureGrant,
    ledger: Ledger,
    opened: R,
    size: u64,
    used: bool,
    counts: LoopCounts,
}

fn round_key(n: usize) -> String { format!("portable-fixture-round-{n}") }

// Discriminated response framing is not a permissive decoder. Only the two
// known response kinds, current owner-minted nonce and their exact size caps
// may allocate. The matching END is still independently required.
async fn reply(io: &mut (impl AsyncRead + Unpin), nonce: u64) -> Result<(u8, Vec<u8>), Fault> {
    let mut head = [0u8; HEADER];
    io.read_exact(&mut head).await.map_err(|_| Fault::Transport)?;
    let kind = head[0];
    let observed = u64::from_be_bytes(head[1..9].try_into().map_err(|_| Fault::Framing)?);
    let length = u32::from_be_bytes(head[9..13].try_into().map_err(|_| Fault::Framing)?) as usize;
    let cap = match kind { CALLS => CALL_LIMIT, TEXT => TEXT_LIMIT, _ => return Err(Fault::Framing) };
    if observed != nonce || length > cap { return Err(Fault::Framing); }
    let mut bytes = vec![0; length];
    io.read_exact(&mut bytes).await.map_err(|_| Fault::Transport)?;
    Ok((kind, bytes))
}

impl MultiRound<File> {
    fn new(local: &LocalFile) -> Self {
        // The existing independent local fixture creates the grant and opens
        // the fixed file. Never adopt a used one-shot or construct a second
        // ledger while a turn is in flight.
        let host = local.host();
        assert!(!host.used && host.counts == Counts::default());
        Self { scope:host.scope, grant:host.grant, ledger:host.ledger, opened:host.opened,
            size:host.size, used:false, counts:LoopCounts::default() }
    }

}

#[cfg(target_os = "linux")]
impl MultiRound<std::io::Cursor<&'static [u8]>> {
    // A fixed literal owned by the synthetic test host, not a path, a model
    // argument or a generic resource supplied by an executable. One grant
    // and ledger for this entire test exchange, including every round.
    pub(crate) fn fixed_stdio() -> Self {
        let bytes: &'static [u8] = b"abcdef";
        let size = bytes.len() as u64;
        let scope = Scope::new("fixture-owner", "fixture-project", "fixture-turn", "fixture-attempt", 1, 1)
            .expect("fixed scope");
        let grant = FixtureGrant::new(scope.clone(), &[(KEY, size)]).expect("fixed resource");
        let ledger = Ledger::new(grant.clone());
        Self { scope, grant, ledger, opened: std::io::Cursor::new(bytes), size, used: false,
            counts: LoopCounts::default() }
    }
}

impl<R: Read + Seek> MultiRound<R> {
    fn read_claimed(&mut self, request: &Request) -> Result<Vec<u8>, Fault> {
        let Request::ReadFixture { resource, offset, length } = request else {
            return Err(Fault::Denied);
        };
        let total = self.counts.read_bytes_attempted.checked_add(*length).ok_or(Fault::Denied)?;
        if resource != KEY || *length == 0 || *length > FIXTURE_LIMIT
            || offset.checked_add(*length).is_none_or(|end| end > self.size)
            || total > MAX_TURN_READ_BYTES
            || self.counts.read_attempts >= MAX_ROUNDS * MAX_CALLS_PER_ROUND
        {
            return Err(Fault::Denied);
        }
        self.opened.seek(SeekFrom::Start(*offset)).map_err(|_| Fault::Tool)?;
        let mut bytes = vec![0; usize::try_from(*length).map_err(|_| Fault::Tool)?];
        self.counts.read_attempts += 1;
        self.counts.read_bytes_attempted = total;
        Read::read_exact(&mut self.opened, &mut bytes).map_err(|_| Fault::Tool)?;
        Ok(bytes)
    }

    pub(crate) async fn run(&mut self, mut io: impl AsyncRead + AsyncWrite + Unpin,
        base: u64, mut control: watch::Receiver<Live>,
        deadline: Duration) -> Result<String, Fault>
    {
        if self.used {
            self.ledger.stop(&self.scope).map_err(|_| Fault::Tool)?;
            return Err(Fault::Used);
        }
        self.used = true;
        // Reserve the entire finite correlation space before the first send.
        let result = if base == 0 || base.checked_add(MAX_ROUNDS as u64).is_none() {
            Err(Fault::Framing)
        } else {
            match current(&control) {
                Err(e) => Err(e),
                Ok(()) => {
                    let live = control.clone();
                    tokio::select! {
                        biased;
                        _ = control.changed() => Err(current(&control).err().unwrap_or(Fault::Stopped)),
                        answer = timeout(deadline, self.exchange(&mut io, base, &live)) =>
                            answer.unwrap_or(Err(Fault::Timeout)),
                    }
                }
            }
        };
        let result = result.and_then(|text| {
            current(&control)?;
            self.counts.terminal_accepted += 1;
            Ok(text)
        });
        if result.is_err() {
            // Completed read metadata remains; no result bytes or second
            // claim become available after transport/owner uncertainty.
            self.ledger.stop(&self.scope).map_err(|_| Fault::Tool)?;
        }
        // Never reconnect or resend even after a partial flush.
        result
    }

    async fn exchange(&mut self, io: &mut (impl AsyncRead + AsyncWrite + Unpin), base: u64,
        control: &watch::Receiver<Live>) -> Result<String, Fault>
    {
        for round in 0..=MAX_ROUNDS {
            let nonce = base.checked_add(round as u64).ok_or(Fault::Framing)?;
            current(control)?;
            self.counts.requests += 1;
            // This is a correlated synthetic continuation, not another
            // user prompt or permission to reopen the owner turn.
            write_frame(io, REQUEST, nonce, &[], 0).await?;
            let (kind, raw) = reply(io, nonce).await?;
            read_frame(io, END, nonce, 0).await?;
            current(control)?;
            if kind == TEXT {
                let text = String::from_utf8(raw).map_err(|_| Fault::Continuation)?;
                if text.trim().is_empty() || text.chars().any(|c|
                    c.is_control() && !matches!(c, '\n' | '\t'))
                {
                    return Err(Fault::Continuation);
                }
                return Ok(text);
            }
            // At round cap only a terminal response is admitted.
            if round == MAX_ROUNDS { return Err(Fault::Candidate); }
            let calls = decode(Finish::CompleteToolCalls, &raw).map_err(|_| Fault::Candidate)?;
            if calls.is_empty() || calls.len() > MAX_CALLS_PER_ROUND { return Err(Fault::Candidate); }
            // Check the aggregate turn cap before claiming any of this batch.
            // The existing ledger independently validates all IDs, lengths,
            // resource grants, offsets and the complete observation boundary.
            let bytes = calls.iter().try_fold(self.counts.read_bytes_attempted, |sum, call| {
                let Request::ReadFixture { length, .. } = &call.request else { return None; };
                sum.checked_add(*length).filter(|sum| *sum <= MAX_TURN_READ_BYTES)
            }).ok_or(Fault::Denied)?;
            let batch = round_key(round);
            current(control)?;
            if self.ledger.admit(&self.scope, Some(&self.grant), &batch,
                Finish::CompleteToolCalls, &calls).map_err(|_| Fault::Denied)? != Admission::Prepared
            {
                // A duplicate returns historical metadata only, not another
                // read or a result replay. Reject this continuation.
                return Err(Fault::Denied);
            }
            for (ordinal, call) in calls.iter().enumerate() {
                current(control)?;
                let claim = self.ledger.claim_next(&self.scope, Some(&self.grant), &batch)
                    .map_err(|_| Fault::Denied)?.ok_or(Fault::Denied)?;
                if claim.ordinal() != ordinal || claim.call() != call { return Err(Fault::Denied); }
                current(control)?;
                let data = match self.read_claimed(&claim.call().request) {
                    Ok(data) => data,
                    Err(e) => {
                        let _ = self.ledger.finish(&self.scope, Some(&self.grant), claim, Outcome::Failed);
                        return Err(e);
                    }
                };
                current(control)?;
                self.ledger.finish(&self.scope, Some(&self.grant), claim, Outcome::Read(data))
                    .map_err(|_| Fault::Tool)?;
            }
            if self.counts.read_bytes_attempted != bytes { return Err(Fault::Tool); }
            current(control)?;
            let receipts = self.ledger.receipts(&self.scope, &batch).map_err(|_| Fault::Tool)?;
            let results = self.ledger.results(&self.scope, Some(&self.grant), &batch).map_err(|_| Fault::Tool)?;
            if receipts.len() != calls.len() || results.len() != calls.len() { return Err(Fault::Tool); }
            let mut projection = Vec::with_capacity(calls.len());
            for (ordinal, (receipt, result)) in receipts.iter().zip(results).enumerate() {
                if receipt.status != Status::Completed || receipt.ordinal != ordinal
                    || result.ordinal != ordinal || receipt.id != result.id
                    || result.id != calls[ordinal].id
                {
                    return Err(Fault::Tool);
                }
                projection.push(ReceiptFrame { id:result.id.into(), ordinal,
                    status:"completed".into(), bytes:result.bytes });
            }
            let payload = serde_json::to_vec(&projection).map_err(|_| Fault::Tool)?;
            if payload.len() > VECTOR_LIMIT { return Err(Fault::Tool); }
            current(control)?;
            self.counts.result_attempts += 1;
            write_frame(io, RESULT, nonce, &payload, VECTOR_LIMIT).await.map_err(|_| Fault::Unconfirmed)?;
            current(control)?;
            write_frame(io, END, nonce, &[], 0).await.map_err(|_| Fault::Unconfirmed)?;
            self.counts.result_flushed += 1;
            // A flushed frame is not proof a real provider received or
            // consumed it. The next synthetic request carries a fresh nonce.
        }
        Err(Fault::Continuation)
    }

    pub(crate) fn completed(&self, round: usize, n: usize) {
        let receipts = self.ledger.receipts(&self.scope, &round_key(round)).unwrap();
        assert_eq!(receipts.len(), n);
        assert!(receipts.iter().enumerate().all(|(i,r)| r.ordinal==i && r.status==Status::Completed));
    }

    pub(crate) fn fenced(&mut self, round: usize) {
        assert_eq!(self.ledger.results(&self.scope, Some(&self.grant), &round_key(round)),
            Err(KernelError::Fenced));
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn counters(&self) -> &LoopCounts { &self.counts }

    #[cfg(target_os = "linux")]
    pub(crate) fn not_admitted(&self, round: usize) {
        assert_eq!(self.ledger.receipts(&self.scope, &round_key(round)), Err(KernelError::NotReady));
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn retire(&mut self) -> Result<(), Fault> {
        self.used = true;
        self.ledger.stop(&self.scope).map_err(|_| Fault::Tool)
    }
}

// Peer constructs the response independently from the fixture's typed call
// decoder and validates literal bytes, numeric/string IDs and order.
fn batch(rows: &[(Value,u64,u64)]) -> Vec<u8> {
    serde_json::to_vec(&json!({"calls":rows.iter().map(|(id,offset,length)| json!({
        "id":id,"tool":"read_fixture","arguments":{"resource":KEY,"offset":offset,"length":length}
    })).collect::<Vec<_>>()})).unwrap()
}
async fn vector(io: &mut DuplexStream, nonce: u64) -> Vec<ReceiptFrame> {
    let bytes = peer_receive(io, RESULT, nonce, VECTOR_LIMIT).await;
    let decoded = serde_json::from_slice(&bytes).unwrap();
    assert!(peer_receive(io, END, nonce, 0).await.is_empty());
    decoded
}
fn receipt(id: ResultId, ordinal: usize, bytes: &[u8]) -> ReceiptFrame {
    ReceiptFrame { id, ordinal, status:"completed".into(), bytes:bytes.to_vec() }
}
async fn text(io: &mut DuplexStream, nonce: u64, bytes: &[u8]) {
    assert!(peer_receive(io, REQUEST, nonce, 0).await.is_empty());
    peer_send(io, TEXT, nonce, bytes).await;
    peer_send(io, END, nonce, &[]).await;
}
pub(crate) fn counts(requests: usize, reads: usize, bytes: u64, attempts: usize, flushed: usize, terminal: usize)
    -> LoopCounts
{
    LoopCounts { requests, read_attempts:reads, read_bytes_attempted:bytes,
        result_attempts:attempts, result_flushed:flushed, terminal_accepted:terminal }
}

#[tokio::test]
async fn tool_free_reply_is_one_correlated_terminal_without_any_read() {
    let local = LocalFile::new();
    let mut host = MultiRound::new(&local);
    let (_owner, control) = watch::channel(Live::Active);
    let (left, mut right) = tokio::io::duplex(32);
    let (answer, ()) = tokio::join!(host.run(left, NONCE, control, DEADLINE),
        text(&mut right, NONCE, b"fixture terminal"));
    assert_eq!(answer.unwrap(),"fixture terminal");
    assert_eq!(host.counts,counts(1,0,0,0,0,1));
    assert_eq!(host.ledger.receipts(&host.scope,&round_key(0)),Err(KernelError::NotReady));
    local.unchanged();
}

#[tokio::test]
async fn two_complete_batches_preserve_each_read_and_order_before_terminal() {
    let local = LocalFile::new();
    let mut host = MultiRound::new(&local);
    let (_owner, control) = watch::channel(Live::Active);
    let (left, mut right) = tokio::io::duplex(32);
    let peer = async {
        peer_batch(&mut right,NONCE,&batch(&[(json!(7),3,3),(json!("7"),0,3)])).await;
        assert_eq!(vector(&mut right,NONCE).await,vec![
            receipt(ResultId::Number(7),0,b"def"), receipt(ResultId::Text("7".into()),1,b"abc")]);
        peer_batch(&mut right,NONCE+1,&batch(&[(json!(8),1,3)])).await;
        assert_eq!(vector(&mut right,NONCE+1).await,vec![receipt(ResultId::Number(8),0,b"bcd")]);
        text(&mut right,NONCE+2,b"two exact batches").await;
    };
    let (answer, ()) = tokio::join!(host.run(left,NONCE,control,DEADLINE),peer);
    assert_eq!(answer.unwrap(),"two exact batches");
    assert_eq!(host.counts,counts(3,3,9,2,2,1));
    host.completed(0,2);
    host.completed(1,1);
    local.unchanged();
}

#[tokio::test]
async fn stale_round_nonce_and_repeated_call_identity_never_reopen_prior_read() {
    let local = LocalFile::new();
    for stale in [true,false] {
        let mut host = MultiRound::new(&local);
        let (_owner, control) = watch::channel(Live::Active);
        let (left, mut right) = tokio::io::duplex(1024);
        let peer = async {
            peer_batch(&mut right,NONCE,VALID).await;
            assert_eq!(vector(&mut right,NONCE).await,vec![receipt(ResultId::Number(7),0,b"def")]);
            assert!(peer_receive(&mut right,REQUEST,NONCE+1,0).await.is_empty());
            let observed = if stale {NONCE} else {NONCE+1};
            peer_send(&mut right,CALLS,observed,VALID).await;
            peer_send(&mut right,END,observed,&[]).await;
            peer_no_result(&mut right).await;
        };
        let (answer, ())=tokio::join!(host.run(left,NONCE,control,DEADLINE),peer);
        assert_eq!(answer,Err(if stale {Fault::Framing}else{Fault::Denied}));
        assert_eq!(host.counts,counts(2,1,3,1,1,0));
        host.completed(0,1);
        assert_eq!(host.ledger.receipts(&host.scope,&round_key(1)),Err(KernelError::NotReady));
        host.fenced(0);
    }
    local.unchanged();
}

#[tokio::test]
async fn a_bad_later_batch_never_dispatches_any_of_its_calls() {
    let local=LocalFile::new();
    for case in 0..3 {
        let mut host=MultiRound::new(&local);
        let (_owner,control)=watch::channel(Live::Active);
        let (left,mut right)=tokio::io::duplex(1024);
        let peer=async {
            peer_batch(&mut right,NONCE,VALID).await;
            assert_eq!(vector(&mut right,NONCE).await,vec![receipt(ResultId::Number(7),0,b"def")]);
            assert!(peer_receive(&mut right,REQUEST,NONCE+1,0).await.is_empty());
            let raw=match case {
                0=>br#"{"calls":[{"id":8,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}},{"id":9,"tool":"read_fixture","arguments":{"resource":"other_key","offset":0,"length":1}}]}"#.to_vec(),
                1=>br#"{"calls":[{"id":8,"tool":"read_fixture","arguments":{"resource":"fixture_key","offset":0,"length":1}},{"id":9}]}"#.to_vec(),
                _=>batch(&[(json!(8),0,1)]),
            };
            peer_send(&mut right,CALLS,NONCE+1,&raw).await;
            peer_send(&mut right,END,if case==2 {NONCE} else {NONCE+1},&[]).await;
            peer_no_result(&mut right).await;
        };
        let (answer,())=tokio::join!(host.run(left,NONCE,control,DEADLINE),peer);
        assert_eq!(answer,Err([Fault::Denied,Fault::Candidate,Fault::Framing][case]));
        assert_eq!(host.counts,counts(2,1,3,1,1,0));
        host.completed(0,1);
        assert_eq!(host.ledger.receipts(&host.scope,&round_key(1)),Err(KernelError::NotReady));
        host.fenced(0);
    }
    local.unchanged();
}

#[tokio::test]
async fn round_call_and_aggregate_caps_refuse_whole_excess_batch() {
    let local=LocalFile::new();
    for case in 0..3 {
        let mut host=MultiRound::new(&local);
        let (_owner,control)=watch::channel(Live::Active);
        let (left,mut right)=tokio::io::duplex(1024);
        let peer=async {
            match case {
                0=>{
                    let rows:Vec<_>=(0..5).map(|i|(json!(i),0,1)).collect();
                    peer_batch(&mut right,NONCE,&batch(&rows)).await;
                }
                1=>{
                    for r in 0..2 {
                        let rows:Vec<_>=(0..4).map(|i|(json!(4*r+i),0,6)).collect();
                        peer_batch(&mut right,NONCE+r,&batch(&rows)).await;
                        assert_eq!(vector(&mut right,NONCE+r).await,
                            (0..4).map(|i|receipt(ResultId::Number((4*r+i) as i64),i as usize,b"abcdef")).collect::<Vec<_>>());
                    }
                    let rows:Vec<_>=(8..11).map(|i|(json!(i),0,6)).collect();
                    peer_batch(&mut right,NONCE+2,&batch(&rows)).await;
                }
                _=>{
                    for r in 0..MAX_ROUNDS {
                        peer_batch(&mut right,NONCE+r as u64,&batch(&[(json!(r),0,1)])).await;
                        assert_eq!(vector(&mut right,NONCE+r as u64).await,
                            vec![receipt(ResultId::Number(r as i64),0,b"a")]);
                    }
                    peer_batch(&mut right,NONCE+MAX_ROUNDS as u64,&batch(&[(json!(99),0,1)])).await;
                }
            }
            peer_no_result(&mut right).await;
        };
        let (answer,())=tokio::join!(host.run(left,NONCE,control,DEADLINE),peer);
        let (fault,want,denied)=match case {
            0=>(Fault::Candidate,counts(1,0,0,0,0,0),0),
            1=>(Fault::Denied,counts(3,8,48,2,2,0),2),
            _=>(Fault::Candidate,counts(4,3,3,3,3,0),3),
        };
        assert_eq!(answer,Err(fault));
        assert_eq!(host.counts,want);
        assert_eq!(host.ledger.receipts(&host.scope,&round_key(denied)),Err(KernelError::NotReady));
        host.fenced(0);
    }
    local.unchanged();
}

#[tokio::test]
async fn later_partial_result_revocation_fences_without_replaying_either_round() {
    let local=LocalFile::new();
    let mut host=MultiRound::new(&local);
    let (owner,control)=watch::channel(Live::Active);
    let (left,mut right)=tokio::io::duplex(8);
    let peer=async {
        peer_batch(&mut right,NONCE,VALID).await;
        assert_eq!(vector(&mut right,NONCE).await,vec![receipt(ResultId::Number(7),0,b"def")]);
        peer_batch(&mut right,NONCE+1,TEXT_ID).await;
        let size=peer_header(&mut right,RESULT,NONCE+1,VECTOR_LIMIT).await;
        assert!(size>9);
        let mut first=[0u8;1];
        right.read_exact(&mut first).await.unwrap();
        owner.send(Live::Revoked).unwrap();
        owner.closed().await;
        let mut rest=Vec::new();
        right.read_to_end(&mut rest).await.unwrap();
        assert!(rest.len()<size);
    };
    let (answer,())=tokio::join!(host.run(left,NONCE,control,DEADLINE),peer);
    assert_eq!(answer,Err(Fault::Revoked));
    assert_eq!(host.counts,counts(2,2,6,2,1,0));
    host.completed(0,1);
    host.completed(1,1);
    host.fenced(0); host.fenced(1);
    let (_owner,new_control)=watch::channel(Live::Active);
    let (left,mut right)=tokio::io::duplex(32);
    assert_eq!(host.run(left,NONCE+1,new_control,DEADLINE).await,Err(Fault::Used));
    peer_no_result(&mut right).await;
    assert_eq!(host.counts,counts(2,2,6,2,1,0));
    local.unchanged();
}

#[tokio::test]
async fn owner_aba_or_stop_before_later_end_cannot_admit_second_batch() {
    let local=LocalFile::new();
    for aba in [true,false] {
        let mut host=MultiRound::new(&local);
        let (owner,control)=watch::channel(Live::Active);
        let (left,mut right)=tokio::io::duplex(1024);
        let peer=async {
            peer_batch(&mut right,NONCE,VALID).await;
            assert_eq!(vector(&mut right,NONCE).await,vec![receipt(ResultId::Number(7),0,b"def")]);
            assert!(peer_receive(&mut right,REQUEST,NONCE+1,0).await.is_empty());
            peer_send(&mut right,CALLS,NONCE+1,TEXT_ID).await;
            if aba {
                owner.send(Live::Revoked).unwrap();
                owner.send(Live::Active).unwrap();
            } else { owner.send(Live::Stop).unwrap(); }
            peer_no_result(&mut right).await;
        };
        let (answer,())=tokio::join!(host.run(left,NONCE,control,DEADLINE),peer);
        assert_eq!(answer,Err(Fault::Stopped));
        assert_eq!(host.counts,counts(2,1,3,1,1,0));
        host.completed(0,1);
        assert_eq!(host.ledger.receipts(&host.scope,&round_key(1)),Err(KernelError::NotReady));
        host.fenced(0);
    }
    local.unchanged();
}

#[tokio::test]
async fn lost_later_result_or_wrong_terminal_never_retries_or_accepts_text() {
    let local=LocalFile::new();
    for lost in [true,false] {
        let mut host=MultiRound::new(&local);
        let (_owner,control)=watch::channel(Live::Active);
        let (left,mut right)=tokio::io::duplex(1024);
        let peer=async move {
            peer_batch(&mut right,NONCE,VALID).await;
            assert_eq!(vector(&mut right,NONCE).await,vec![receipt(ResultId::Number(7),0,b"def")]);
            peer_batch(&mut right,NONCE+1,TEXT_ID).await;
            if lost { drop(right); }
            else {
                assert_eq!(vector(&mut right,NONCE+1).await,vec![receipt(ResultId::Text("7".into()),0,b"abc")]);
                assert!(peer_receive(&mut right,REQUEST,NONCE+2,0).await.is_empty());
                peer_send(&mut right,TEXT,NONCE+1,b"stale completion").await;
                peer_send(&mut right,END,NONCE+1,&[]).await;
                peer_no_result(&mut right).await;
            }
        };
        let (answer,())=tokio::join!(host.run(left,NONCE,control,DEADLINE),peer);
        assert_eq!(answer,Err(if lost {Fault::Unconfirmed}else{Fault::Framing}));
        assert_eq!(host.counts,if lost {counts(2,2,6,2,1,0)}else{counts(3,2,6,2,2,0)});
        host.completed(0,1); host.completed(1,1);
        host.fenced(0); host.fenced(1);
    }
    local.unchanged();
}

#[tokio::test]
async fn zero_or_overflowing_nonce_is_rejected_before_any_request() {
    let local=LocalFile::new();
    for base in [0,u64::MAX-1] {
        let mut host=MultiRound::new(&local);
        let (_owner,control)=watch::channel(Live::Active);
        let (left,mut right)=tokio::io::duplex(32);
        assert_eq!(host.run(left,base,control,DEADLINE).await,Err(Fault::Framing));
        peer_no_result(&mut right).await;
        assert_eq!(host.counts,counts(0,0,0,0,0,0));
        host.fenced(0);
    }
    local.unchanged();
}

#[tokio::test]
async fn exact_round_and_turn_byte_ceiling_allows_only_the_terminal_reply() {
    let local=LocalFile::new();
    let mut host=MultiRound::new(&local);
    let (_owner,control)=watch::channel(Live::Active);
    let (left,mut right)=tokio::io::duplex(32);
    let peer=async {
        for r in 0..2u64 {
            let rows:Vec<_>=(0..4u64).map(|i|(json!(4*r+i),0,6)).collect();
            peer_batch(&mut right,NONCE+r,&batch(&rows)).await;
            assert_eq!(vector(&mut right,NONCE+r).await,
                (0..4u64).map(|i|receipt(ResultId::Number((4*r+i) as i64),i as usize,b"abcdef")).collect::<Vec<_>>());
        }
        peer_batch(&mut right,NONCE+2,&batch(&[(json!(8),0,6),(json!(9),0,6),(json!(10),1,4)])).await;
        assert_eq!(vector(&mut right,NONCE+2).await,vec![
            receipt(ResultId::Number(8),0,b"abcdef"),receipt(ResultId::Number(9),1,b"abcdef"),
            receipt(ResultId::Number(10),2,b"bcde")]);
        text(&mut right,NONCE+3,b"exact finite limit").await;
    };
    let (answer,())=tokio::join!(host.run(left,NONCE,control,DEADLINE),peer);
    assert_eq!(answer.unwrap(),"exact finite limit");
    assert_eq!(host.counts,counts(4,11,64,3,3,1));
    host.completed(0,4); host.completed(1,4); host.completed(2,3);
    local.unchanged();
}

#[tokio::test]
async fn one_whole_turn_deadline_fences_an_incomplete_later_batch() {
    let local=LocalFile::new();
    let mut host=MultiRound::new(&local);
    let (_owner,control)=watch::channel(Live::Active);
    let (left,mut right)=tokio::io::duplex(1024);
    let peer=async {
        peer_batch(&mut right,NONCE,VALID).await;
        assert_eq!(vector(&mut right,NONCE).await,vec![receipt(ResultId::Number(7),0,b"def")]);
        assert!(peer_receive(&mut right,REQUEST,NONCE+1,0).await.is_empty());
        peer_send(&mut right,CALLS,NONCE+1,TEXT_ID).await;
        // Exactly correlated raw calls cannot cross the claim boundary
        // without their complete END, even after an earlier result flush.
        peer_no_result(&mut right).await;
    };
    let (answer,())=tokio::join!(host.run(left,NONCE,control,Duration::from_millis(500)),peer);
    assert_eq!(answer,Err(Fault::Timeout));
    assert_eq!(host.counts,counts(2,1,3,1,1,0));
    host.completed(0,1);
    assert_eq!(host.ledger.receipts(&host.scope,&round_key(1)),Err(KernelError::NotReady));
    host.fenced(0);
    local.unchanged();
}
