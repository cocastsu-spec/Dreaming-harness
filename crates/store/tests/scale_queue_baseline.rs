//! Store-only synthetic scaling baseline. No scheduler, provider, worker, or UI.
//! Every positive handoff is selected by the exact public next_queued witness.
//! dispatch is a claim CAS, not an independent FIFO/exclusivity policy.
use dreaming_store::{Error, Replay, Store};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

const OWNER: &str = "scale-owner";
const PROJECT: &str = "scale-project";
const KIND: &str = "scale.fixture";
const BATCH: usize = 64;
const PAYLOAD_BYTES: usize = 512; // 510 plain ASCII bytes + two JSON quotes
const MAX_N: usize = 10_000;
const MAX_PAYLOAD_TOTAL: usize = 6 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 6 * 1024 * 1024;
const MAX_STABLE_DISK_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ELAPSED: Duration = Duration::from_secs(180);

fn stream(i: usize) -> String {
    format!("stream-{i:05}")
}

fn effect(i: usize) -> String {
    format!("effect-{i:05}")
}

fn payload(i: usize) -> String {
    let prefix = format!("{PROJECT}/{OWNER}/{}/{}:generation=1:", stream(i), effect(i));
    assert!(prefix.is_ascii() && prefix.len() <= PAYLOAD_BYTES - 2);
    let result = format!("{prefix}{}", "x".repeat(PAYLOAD_BYTES - 2 - prefix.len()));
    assert_eq!(serde_json::to_vec(&result).unwrap().len(), PAYLOAD_BYTES);
    result
}

fn range_payloads(lo: usize, hi: usize) -> Vec<String> {
    assert!(lo < hi && hi - lo <= BATCH && hi <= MAX_N);
    (lo..hi).map(payload).collect()
}

fn seed_envelope(lo: usize, hi: usize, revision: u64) -> Value {
    json!({"project":PROJECT,"actor":OWNER,"action":"fixture.seed",
           "expectedRevision":revision,"generation":1,"first":lo,"endExclusive":hi,
           "payloads":range_payloads(lo,hi)})
}

fn settle_envelope(lo: usize, hi: usize, revision: u64) -> Value {
    json!({"project":PROJECT,"actor":OWNER,"action":"fixture.synthetic-terminal",
           "expectedRevision":revision,"generation":1,"first":lo,"endExclusive":hi,
           "receipt":"synthetic-terminal-no-process"})
}

fn state_bytes(n: usize) -> usize {
    // A Vec<String> of these exact JSON strings: brackets + commas + strings.
    if n == 0 { 2 } else { n.checked_mul(PAYLOAD_BYTES + 1).unwrap() + 1 }
}

fn disk_bytes(root: &Path) -> u64 {
    // Direct temporary Store entries at a stable post-operation checkpoint.
    // Not SQL statistics or peak transient journal/disk usage.
    if !root.exists() { return 0; }
    fs::read_dir(root).unwrap().map(|entry| {
        let entry = entry.unwrap();
        let meta = entry.path().symlink_metadata().unwrap();
        assert!(meta.is_file(), "unexpected non-regular disposable Store entry");
        meta.len()
    }).try_fold(0_u64, |a,b| a.checked_add(b)).unwrap()
}

struct Progress {
    n: usize,
    accepted: usize,
    claimed: usize,
    settled: usize,
    start: Instant,
    stable_disk_peak: u64,
}

impl Progress {
    fn new(n: usize) -> Self {
        assert!([100,1_000,10_000].contains(&n));
        assert!(n <= MAX_N);
        if n.checked_mul(PAYLOAD_BYTES).unwrap() > MAX_PAYLOAD_TOTAL
            || state_bytes(n) > MAX_SNAPSHOT_BYTES
        {
            panic!("BLOCKED tier={n} accepted=0 payload/snapshot budget");
        }
        Self { n, accepted:0, claimed:0, settled:0, start:Instant::now(), stable_disk_peak:0 }
    }
    fn deadline(&self, phase: &str) {
        // Synchronous Store/SQLite calls cannot be preempted by this check.
        // The qualified runner must additionally enforce the external test
        // timeout documented in the manifest; never call this a wall-clock
        // watchdog or report a timed-out run as PASS.
        if self.start.elapsed() >= MAX_ELAPSED {
            panic!("BLOCKED tier={} phase={} accepted={} claimed={} settled={} elapsed_ms={} deadline",
                self.n,phase,self.accepted,self.claimed,self.settled,self.start.elapsed().as_millis());
        }
    }
    fn checkpoint(&mut self, root: &Path, phase: &str) {
        let disk = disk_bytes(root);
        self.stable_disk_peak = self.stable_disk_peak.max(disk);
        if self.accepted * PAYLOAD_BYTES > MAX_PAYLOAD_TOTAL
            || state_bytes(self.accepted) > MAX_SNAPSHOT_BYTES
            || disk > MAX_STABLE_DISK_BYTES
        {
            panic!("BLOCKED tier={} phase={} accepted={} claimed={} settled={} stable_disk_bytes={} byte budget",
                self.n,phase,self.accepted,self.claimed,self.settled,disk);
        }
        eprintln!("PROGRESS tier={} phase={} accepted={} claimed={} settled={} payload_json_bytes={} snapshot_json_bytes={} stable_disk_bytes={} elapsed_ms={}",
            self.n,phase,self.accepted,self.claimed,self.settled,self.accepted*PAYLOAD_BYTES,
            state_bytes(self.accepted),disk,self.start.elapsed().as_millis());
        self.deadline(phase);
    }
}

#[derive(Default)]
struct Timings {
    seed: Duration,
    hydrate: Duration,
    head: Duration,
    claim: Duration,
    settle: Duration,
    reopen: Duration,
}

fn check_state(db: &Store, expected: &[String], revision: u64, time: &mut Timings) {
    let start = Instant::now();
    let actual = db.read::<Vec<String>>().unwrap();
    time.hydrate += start.elapsed();
    assert_eq!(actual.revision,revision);
    assert_eq!(actual.state.as_slice(),expected);
    assert_eq!(serde_json::to_vec(&actual.state).unwrap().len(),state_bytes(expected.len()));
}

fn baseline(n: usize) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let mut progress = Progress::new(n);
    let mut time = Timings::default();
    // Bounded deterministic oracle material. Never truncate to fit.
    let expected: Vec<_> = (0..n).map(payload).collect();
    assert_eq!(serde_json::to_vec(&expected).unwrap().len(),state_bytes(n));
    progress.deadline("open");
    let start = Instant::now();
    let mut db = Store::open(&root,PROJECT,OWNER).unwrap();
    let open = start.elapsed();
    check_state(&db,&[],0,&mut time);
    progress.checkpoint(&root,"initial-empty");
    let mut revision = 0_u64;

    for lo in (0..n).step_by(BATCH) {
        let hi = (lo+BATCH).min(n);
        progress.deadline("seed");
        let request = format!("seed-{lo}");
        let envelope = seed_envelope(lo,hi,revision);
        assert!(db.fresh_request(OWNER,&request,revision).unwrap());
        let start = Instant::now();
        let replay = db.mutate::<Vec<String>>(OWNER,&request,&envelope,|s,tx| {
            assert_eq!(s.revision,revision);
            assert_eq!(s.state.len(),lo);
            for i in lo..hi {
                tx.begin(&stream(i))?;
                tx.enqueue(&stream(i),1,&effect(i),KIND,&expected[i])?;
                s.state.push(expected[i].clone());
            }
            Ok(())
        }).unwrap();
        time.seed += start.elapsed();
        revision += 1;
        assert_eq!(replay,Replay::New(revision));
        progress.accepted = hi;
        progress.checkpoint(&root,"seed");
    }
    let seed_revision = revision;
    assert_eq!(seed_revision,((n+BATCH-1)/BATCH) as u64);
    check_state(&db,&expected,revision,&mut time);
    assert!(db.fresh_request(OWNER,"not-yet-used",revision).unwrap());
    assert!(!db.fresh_request(OWNER,"not-yet-used",0).unwrap());
    progress.checkpoint(&root,"hydrated-seeded");

    // Reopen before claiming any row. All logically accepted state is durable.
    drop(db);
    progress.deadline("reopen-seeded");
    let start = Instant::now();
    let mut db = Store::open(&root,PROJECT,OWNER).unwrap();
    time.reopen += start.elapsed();
    check_state(&db,&expected,revision,&mut time);
    progress.checkpoint(&root,"reopen-seeded");

    for lo in (0..n).step_by(BATCH) {
        let hi = (lo+BATCH).min(n);
        // Up to BATCH synthetic, independent outstanding rows; no workers!
        for i in lo..hi {
            progress.deadline("head");
            let start = Instant::now();
            let head = db.next_queued(KIND).unwrap().expect("exact admitted fixture head");
            time.head += start.elapsed();
            assert_eq!(head,(effect(i),stream(i)));
            assert!(db.outstanding(&head.1).unwrap().is_empty());
            progress.deadline("claim");
            let start = Instant::now();
            db.dispatch(&head.0,|claim| {
                assert_eq!(claim.id,head.0);
                assert_eq!(claim.stream,head.1);
                assert_eq!(claim.generation,1);
                assert_eq!(claim.kind,KIND);
                assert_eq!(claim.payload,json!(expected[i]));
                assert_eq!(serde_json::to_vec(&claim.payload).unwrap().len(),PAYLOAD_BYTES);
                // No process, callback side effect, or persisted receipt here.
            }).unwrap();
            time.claim += start.elapsed();
            progress.claimed += 1;
            assert_eq!(db.outstanding(&head.1).unwrap(),vec![head.0]);
            progress.deadline("claim");
        }
        let request = format!("settle-{lo}");
        let envelope = settle_envelope(lo,hi,revision);
        progress.deadline("settle");
        assert!(db.fresh_request(OWNER,&request,revision).unwrap());
        let start = Instant::now();
        let replay = db.mutate::<Vec<String>>(OWNER,&request,&envelope,|s,tx| {
            assert_eq!(s.revision,revision);
            assert_eq!(s.state.len(),n);
            for i in lo..hi {
                assert_eq!(s.state[i],expected[i]);
                // Trusted synthetic terminal witness ONLY for its exact
                // already-claimed row, not a real process or grant receipt.
                assert!(tx.settle(&stream(i),&effect(i),1,"synthetic-terminal-no-process")?);
            }
            Ok(())
        }).unwrap();
        time.settle += start.elapsed();
        revision += 1;
        assert_eq!(replay,Replay::New(revision));
        progress.settled = hi;
        for i in lo..hi {
            assert!(db.outstanding(&stream(i)).unwrap().is_empty());
            progress.deadline("settled-readback");
        }
        progress.checkpoint(&root,"claim-and-settle");
    }
    assert_eq!(revision,2*seed_revision);
    assert!(db.next_queued(KIND).unwrap().is_none());
    assert_eq!(progress.accepted,n);
    assert_eq!(progress.claimed,n);
    assert_eq!(progress.settled,n);
    check_state(&db,&expected,revision,&mut time);
    progress.checkpoint(&root,"drained");

    // Verify retained *owner-command* receipt identity after Store reopen.
    // A receipt is one mutation, not one row; no private effect-receipt query.
    drop(db);
    progress.deadline("reopen-drained");
    let start = Instant::now();
    let mut db = Store::open(&root,PROJECT,OWNER).unwrap();
    time.reopen += start.elapsed();
    check_state(&db,&expected,revision,&mut time);
    assert!(db.next_queued(KIND).unwrap().is_none());
    for i in 0..n {
        assert!(db.outstanding(&stream(i)).unwrap().is_empty());
        progress.deadline("reopened-outstanding");
    }

    let mut replayed = 0_u64;
    for (batch,lo) in (0..n).step_by(BATCH).enumerate() {
        let hi = (lo+BATCH).min(n);
        for (request,envelope,original_revision) in [
            (format!("seed-{lo}"),seed_envelope(lo,hi,batch as u64),batch as u64+1),
            (format!("settle-{lo}"),settle_envelope(lo,hi,seed_revision+batch as u64),
                seed_revision+batch as u64+1),
        ] {
            progress.deadline("owner-receipt-replay");
            assert!(!db.fresh_request(OWNER,&request,revision).unwrap());
            assert_eq!(db.mutate::<Vec<String>>(OWNER,&request,&envelope,|_,_| panic!("duplicate reran")).unwrap(),
                       Replay::Duplicate(original_revision));
            let mut changed = envelope;
            changed["action"] = json!("different-fixture-envelope");
            assert!(matches!(db.mutate::<Vec<String>>(OWNER,&request,&changed,|_,_| panic!("changed replay ran")),
                             Err(Error::Conflict)));
            replayed += 1;
        }
    }
    assert_eq!(replayed,revision);
    assert!(db.fresh_request(OWNER,"new-after-replay",revision).unwrap());
    assert!(!db.fresh_request(OWNER,"new-after-replay",revision-1).unwrap());
    check_state(&db,&expected,revision,&mut time);
    assert!(db.next_queued(KIND).unwrap().is_none());
    progress.checkpoint(&root,"owner-receipts");
    drop(db);
    // Wrong project/owner cannot open the same data root. Store actor strings
    // are receipt namespaces, not an authentication check.
    assert!(matches!(Store::open(&root,"foreign-project",OWNER),Err(Error::Invalid)));
    assert!(matches!(Store::open(&root,PROJECT,"foreign-owner"),Err(Error::Invalid)));
    progress.deadline("scope-controls");
    let start = Instant::now();
    let db = Store::open(&root,PROJECT,OWNER).unwrap();
    time.reopen += start.elapsed();
    check_state(&db,&expected,revision,&mut time);
    assert!(db.next_queued(KIND).unwrap().is_none());
    progress.checkpoint(&root,"complete");
    // Only sum timings of actual Store calls; no UI/latency percentile or
    // host capacity claim. Separate totals for phases, not a single throughput.
    println!("STORE_BASELINE tier={} accepted={} claimed={} settled={} revision={} owner_replays={} payload_json_bytes={} snapshot_json_bytes={} stable_disk_peak_bytes={} open_ns={} seed_mutate_ns={} hydrate_read_ns={} head_lookup_ns={} claim_dispatch_ns={} settle_mutate_ns={} reopen_ns={} elapsed_ms={}",
        n,progress.accepted,progress.claimed,progress.settled,revision,replayed,n*PAYLOAD_BYTES,state_bytes(n),
        progress.stable_disk_peak,open.as_nanos(),time.seed.as_nanos(),time.hydrate.as_nanos(),time.head.as_nanos(),
        time.claim.as_nanos(),time.settle.as_nanos(),time.reopen.as_nanos(),progress.start.elapsed().as_millis());
}

#[test]
fn scale_queue_store_100() { baseline(100); }

#[test]
fn scale_queue_store_1000() { baseline(1_000); }

#[test]
fn scale_queue_store_10000() { baseline(10_000); }

// Separate focused fixture for queued/claimed/uncertain/fenced boundaries.
// This measures no native scheduling cap and does not intentionally invoke
// dispatch on the queued sibling behind a held claim.
#[test]
fn scale_queue_store_held_restart_fence_scope() {
    const A: &str = "held-stream";
    const B: &str = "independent-stream";
    const HELD: &str = "held-effect";
    const SIBLING: &str = "blocked-sibling";
    const OTHER: &str = "other-effect";
    const REPLACEMENT: &str = "explicit-new-generation";
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("held");
    let second = dir.path().join("separate");
    let mut db = Store::open(&root,PROJECT,OWNER).unwrap();
    // Same-root competing owner lease cannot attach to this live Store.
    // This is a real local lease observation when the test is executed;
    // it never requests or forces release of another owner.
    assert!(matches!(Store::open(&root,PROJECT,OWNER),Err(Error::Conflict)));
    // Normal owner transaction. Reference labels are synthetic, not launched.
    let seed = json!({"project":PROJECT,"actor":OWNER,"action":"fixture.seed-held",
                      "expectedRevision":0,"generation":1,"rows":[HELD,SIBLING,OTHER]});
    assert!(db.fresh_request(OWNER,"seed-held",0).unwrap());
    assert_eq!(db.mutate::<Vec<String>>(OWNER,"seed-held",&seed,|s,tx| {
        assert_eq!(s.revision,0);
        tx.begin(A)?;
        tx.begin(B)?;
        tx.enqueue(A,1,HELD,KIND,&HELD)?;
        tx.enqueue(A,1,SIBLING,KIND,&SIBLING)?;
        tx.enqueue(B,1,OTHER,KIND,&OTHER)?;
        s.state = vec![HELD.into(),SIBLING.into(),OTHER.into()];
        Ok(())
    }).unwrap(),Replay::New(1));
    let first = db.next_queued(KIND).unwrap().unwrap();
    assert_eq!(first,(HELD.to_owned(),A.to_owned()));
    db.dispatch(&first.0,|claim| {
        assert_eq!(claim.id,HELD);
        assert_eq!(claim.stream,A);
        assert_eq!(claim.generation,1);
        assert_eq!(claim.kind,KIND);
        assert_eq!(claim.payload,json!(HELD));
    }).unwrap();
    assert_eq!(db.outstanding(A).unwrap(),vec![HELD]);
    assert_eq!(db.next_queued(KIND).unwrap(),Some((OTHER.to_owned(),B.to_owned())));
    // Store reopen quarantines the unresolved claim. SIBLING must never
    // be directly dispatched: next_queued does not offer it while HELD exists.
    drop(db);
    let mut db = Store::open(&root,PROJECT,OWNER).unwrap();
    assert_eq!(db.outstanding(A).unwrap(),vec![HELD]);
    assert!(matches!(db.dispatch(HELD,|_| panic!("held claim replayed")),Err(Error::Conflict)));
    let other = db.next_queued(KIND).unwrap().unwrap();
    assert_eq!(other,(OTHER.to_owned(),B.to_owned()));
    db.dispatch(&other.0,|claim| {
        assert_eq!(claim.id,OTHER);
        assert_eq!(claim.stream,B);
        assert_eq!(claim.generation,1);
        assert_eq!(claim.kind,KIND);
        assert_eq!(claim.payload,json!(OTHER));
    }).unwrap();
    let other_terminal = json!({"project":PROJECT,"actor":OWNER,"action":"fixture.synthetic-terminal",
                                  "stream":B,"id":OTHER,"generation":1,"expectedRevision":1});
    assert_eq!(db.mutate::<Vec<String>>(OWNER,"other-terminal",&other_terminal,|_,tx| {
        assert!(tx.settle(B,OTHER,1,"synthetic-terminal-no-process")?);
        Ok(())
    }).unwrap(),Replay::New(2));
    assert!(db.outstanding(B).unwrap().is_empty());
    assert_eq!(db.outstanding(A).unwrap(),vec![HELD]);
    // Only the blocked sibling remains queued, and it is not eligible.
    assert!(db.next_queued(KIND).unwrap().is_none());

    let fence = json!({"project":PROJECT,"actor":OWNER,"action":"fixture.fence",
                       "stream":A,"generation":1,"expectedRevision":2});
    assert_eq!(db.mutate::<Vec<String>>(OWNER,"fence-held",&fence,|_,tx| {
        assert!(!tx.fence(A,1)?); // unresolved claim, not proved cancelled
        Ok(())
    }).unwrap(),Replay::New(3));
    assert_eq!(db.outstanding(A).unwrap(),vec![HELD]);
    assert!(db.next_queued(KIND).unwrap().is_none());
    // Explicit, distinct synthetic generation-2 row, NOT retry of HELD.
    // It must not be offered before generation-1 obligation is discharged.
    let new = json!({"project":PROJECT,"actor":OWNER,"action":"fixture.enqueue-new",
                     "stream":A,"generation":2,"id":REPLACEMENT,"payload":REPLACEMENT,
                     "expectedRevision":3});
    assert_eq!(db.mutate::<Vec<String>>(OWNER,"enqueue-new",&new,|s,tx| {
        tx.enqueue(A,2,REPLACEMENT,KIND,&REPLACEMENT)?;
        s.state.push(REPLACEMENT.into());
        Ok(())
    }).unwrap(),Replay::New(4));
    assert!(db.next_queued(KIND).unwrap().is_none());

    // Wrong scope or generation cannot discharge the original obligation.
    for (stream,generation,key) in [(B,1,"wrong-stream"),(A,2,"wrong-generation")] {
        let bad = json!({"project":PROJECT,"actor":OWNER,"action":"fixture.terminal",
                         "stream":stream,"generation":generation,"id":HELD,"expectedRevision":4});
        assert!(matches!(db.mutate::<Vec<String>>(OWNER,key,&bad,|_,tx| {
            tx.settle(stream,HELD,generation,"not-terminal-for-this-claim").map(drop)
        }),Err(Error::Conflict)));
        assert_eq!(db.read::<Vec<String>>().unwrap().revision,4);
        assert_eq!(db.outstanding(A).unwrap(),vec![HELD]);
        assert!(db.next_queued(KIND).unwrap().is_none());
    }
    drop(db);
    let mut db = Store::open(&root,PROJECT,OWNER).unwrap();
    assert_eq!(db.outstanding(A).unwrap(),vec![HELD]);
    assert!(db.next_queued(KIND).unwrap().is_none());
    let prior = db.read::<Vec<String>>().unwrap();
    let discharge = json!({"project":PROJECT,"actor":OWNER,"action":"fixture.stale-terminal",
                           "stream":A,"generation":1,"id":HELD,"expectedRevision":4});
    assert_eq!(db.mutate::<Vec<String>>(OWNER,"discharge-held",&discharge,|s,tx| {
        // A stale synthetic terminal may discharge; it cannot accept a result.
        assert!(!tx.settle(A,HELD,1,"synthetic-stale-terminal-no-process")?);
        assert_eq!(s.state,prior.state);
        Ok(())
    }).unwrap(),Replay::New(5));
    assert_eq!(db.read::<Vec<String>>().unwrap().state,prior.state);
    assert!(db.outstanding(A).unwrap().is_empty());
    let next = db.next_queued(KIND).unwrap().unwrap();
    assert_eq!(next,(REPLACEMENT.to_owned(),A.to_owned()));
    db.dispatch(&next.0,|claim| {
        assert_eq!(claim.id,REPLACEMENT);
        assert_eq!(claim.stream,A);
        assert_eq!(claim.generation,2);
        assert_eq!(claim.kind,KIND);
        assert_eq!(claim.payload,json!(REPLACEMENT));
    }).unwrap();
    let newer_terminal = json!({"project":PROJECT,"actor":OWNER,"action":"fixture.synthetic-terminal",
                                  "stream":A,"generation":2,"id":REPLACEMENT,"expectedRevision":5});
    assert_eq!(db.mutate::<Vec<String>>(OWNER,"new-terminal",&newer_terminal,|_,tx| {
        assert!(tx.settle(A,REPLACEMENT,2,"synthetic-terminal-no-process")?);
        Ok(())
    }).unwrap(),Replay::New(6));
    assert!(db.next_queued(KIND).unwrap().is_none());
    assert!(db.outstanding(A).unwrap().is_empty());
    let current = db.read::<Vec<String>>().unwrap();
    assert_eq!(current.revision,6);
    assert_eq!(current.state,prior.state);

    // Same full command bytes return its original revision after reopen;
    // fresh_request is an admission hint, not authorization.
    drop(db);
    let mut db = Store::open(&root,PROJECT,OWNER).unwrap();
    for (request,envelope,revision) in [
        ("seed-held",seed,1),("other-terminal",other_terminal,2),("fence-held",fence,3),
        ("enqueue-new",new,4),("discharge-held",discharge,5),("new-terminal",newer_terminal,6),
    ] {
        assert!(!db.fresh_request(OWNER,request,6).unwrap());
        assert_eq!(db.mutate::<Vec<String>>(OWNER,request,&envelope,|_,_| panic!("held fixture replay ran")).unwrap(),
                   Replay::Duplicate(revision));
        let mut changed = envelope;
        changed["action"] = json!("different-fixture-envelope");
        assert!(matches!(db.mutate::<Vec<String>>(OWNER,request,&changed,|_,_| panic!("changed fixture replay ran")),
                         Err(Error::Conflict)));
    }
    assert!(!db.fresh_request(OWNER,"fresh-key",5).unwrap());
    assert!(db.fresh_request(OWNER,"fresh-key",6).unwrap());
    assert!(db.next_queued(KIND).unwrap().is_none());
    assert!(db.outstanding(A).unwrap().is_empty());
    assert!(db.outstanding(B).unwrap().is_empty());
    assert_eq!(db.read::<Vec<String>>().unwrap().revision,6);
    assert_eq!(db.read::<Vec<String>>().unwrap().state,current.state);
    // Independently scoped second Store with overlapping effect and request
    // identifiers cannot affect A. No claim that actor strings authenticate.
    assert!(matches!(Store::open(&root,PROJECT,"separate-owner"),Err(Error::Conflict)));
    let mut foreign = Store::open(&second,"separate-project","separate-owner").unwrap();
    let foreign_seed = json!({"project":"separate-project","actor":"separate-owner","action":"fixture.seed",
                              "expectedRevision":0,"generation":1,"id":HELD});
    assert_eq!(foreign.mutate::<Vec<String>>("separate-owner","seed-held",&foreign_seed,|s,tx| {
        tx.begin(A)?;
        tx.enqueue(A,1,HELD,KIND,&"separate-payload")?;
        s.state.push("separate-payload".into());
        Ok(())
    }).unwrap(),Replay::New(1));
    assert_eq!(foreign.next_queued(KIND).unwrap(),Some((HELD.to_owned(),A.to_owned())));
    assert!(db.next_queued(KIND).unwrap().is_none());
    assert!(db.outstanding(A).unwrap().is_empty());
    assert_eq!(db.read::<Vec<String>>().unwrap().state,current.state);
    drop(foreign);
    drop(db);
    assert!(matches!(Store::open(&root,"separate-project",OWNER),Err(Error::Invalid)));
    assert!(matches!(Store::open(&root,PROJECT,"separate-owner"),Err(Error::Invalid)));
    let db = Store::open(&root,PROJECT,OWNER).unwrap();
    assert_eq!(db.read::<Vec<String>>().unwrap().revision,6);
    assert_eq!(db.read::<Vec<String>>().unwrap().state,current.state);
    assert!(db.next_queued(KIND).unwrap().is_none());
    assert!(db.outstanding(A).unwrap().is_empty());
    assert!(db.outstanding(B).unwrap().is_empty());
    println!("STORE_HELD_CONTROL accepted=4 synthetic_claims=3 stale_discharge=1 current_terminal=2 blocked_sibling_never_dispatched=true revision=6 owner_replays=6 separate_queued=1");
}
