//! Test-only owned-stdio MCP 2025-11-25 constant fixture. The explicit
//! independently qualified example executable is not an arbitrary MCP server,
//! sandbox, provider, model, registry selection, product route or permission.
//! No launch from discovery. Start and Call are separate host decisions.
use super::*;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt, future::Future, io::Read};
use tokio::{io::AsyncBufRead, sync::{mpsc, oneshot, watch}, time::{timeout_at, Instant}};

const FRAME: usize = 32 * 1024; // including LF
const MAX_EXE: u64 = 64 * 1024 * 1024;
const START_LIMIT: Duration = Duration::from_secs(5);
const CALL_LIMIT: Duration = Duration::from_secs(2);
const SESSION_LIMIT: Duration = Duration::from_secs(15);
const KIT_REQUIRED: &str = "independently built, qualified fixed MCP example required";

const INIT: &[u8] = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"dreaming-fixture-host","version":"1"}}}"#;
const INIT_OK: &[u8] = br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"dreaming-constant-fixture","version":"1"}}}"#;
const INITIALIZED: &[u8] = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const LIST: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
const LIST_OK: &[u8] = br#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"read_constant","description":"Return the fixed fixture constant.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}}]}}"#;
const CALL: &[u8] = br#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_constant","arguments":{}}}"#;
const CALL_OK: &[u8] = br#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"dreaming-fixture-constant"}],"isError":false}}"#;

#[derive(Debug, PartialEq, Eq)]
enum Wire {
    Bool(bool),
    Number(u64),
    Text(String),
    Array(Vec<Wire>),
    Object(BTreeMap<String, Wire>),
}
struct Depth(u8);
struct Fields(u8);
impl<'de> DeserializeSeed<'de> for Depth {
    type Value = Wire;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Wire,D::Error> {
        if self.0 > 8 { return Err(de::Error::custom("fixture nesting")); }
        d.deserialize_any(Fields(self.0))
    }
}
impl<'de> Visitor<'de> for Fields {
    type Value = Wire;
    fn expecting(&self, f:&mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded fixed fixture wire record")
    }
    fn visit_bool<E:de::Error>(self, v:bool) -> std::result::Result<Wire,E> { Ok(Wire::Bool(v)) }
    fn visit_u64<E:de::Error>(self, v:u64) -> std::result::Result<Wire,E> { Ok(Wire::Number(v)) }
    fn visit_i64<E:de::Error>(self, v:i64) -> std::result::Result<Wire,E> {
        u64::try_from(v).map(Wire::Number).map_err(|_| E::custom("fixture integer"))
    }
    fn visit_str<E:de::Error>(self, v:&str) -> std::result::Result<Wire,E> {
        if v.len()>4096 { return Err(E::custom("fixture text bound")); }
        Ok(Wire::Text(v.to_owned()))
    }
    fn visit_map<M:MapAccess<'de>>(self, mut m:M) -> std::result::Result<Wire,M::Error> {
        let mut fields=BTreeMap::new();
        while let Some(key)=m.next_key::<String>()? {
            // Reject before decoding a duplicate's value. No last-key-wins
            // JSON normalization and no untrusted value accepted piecemeal.
            if key.len()>128 || fields.len()==16 || fields.contains_key(&key) {
                return Err(de::Error::custom("fixture map field"));
            }
            fields.insert(key,m.next_value_seed(Depth(self.0+1))?);
        }
        Ok(Wire::Object(fields))
    }
    fn visit_seq<S:SeqAccess<'de>>(self, mut s:S) -> std::result::Result<Wire,S::Error> {
        let mut rows=Vec::new();
        while let Some(row)=s.next_element_seed(Depth(self.0+1))? {
            if rows.len()==16 { return Err(de::Error::custom("fixture sequence bound")); }
            rows.push(row);
        }
        Ok(Wire::Array(rows))
    }
}
fn decode(raw:&[u8]) -> Option<Wire> {
    if raw.is_empty() || raw.len()>=FRAME || raw.contains(&b'\n') { return None; }
    let mut d=serde_json::Deserializer::from_slice(raw);
    let value=Depth(0).deserialize(&mut d).ok()?;
    d.end().ok()?;
    Some(value)
}
// Closed exact typed shapes for this *fixture*, not a general MCP decoder.
// The raw duplicate-aware visitor finishes the complete record before comparison.
fn matches(raw:&[u8], expected:&[u8]) -> bool {
    matches!((decode(raw),decode(expected)),(Some(got),Some(want)) if got==want)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum End { Completed, Stopped, Revoked, Cancelled, Deadline, Invalid, Disconnected, Pin, Launch, Unconfirmed }
type TestResult<T> = std::result::Result<T,End>;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Owner { Live, Stop, Revoke }
fn cancelled(owner:&watch::Receiver<Owner>) -> Option<End> {
    match *owner.borrow() {
        Owner::Stop=>Some(End::Stopped),
        Owner::Revoke=>Some(End::Revoked),
        Owner::Live if owner.has_changed().unwrap_or(true)=>Some(End::Cancelled),
        Owner::Live=>None,
    }
}
async fn guarded<T>(owner:&mut watch::Receiver<Owner>, limit:Instant,
                    action:impl Future<Output=TestResult<T>>) -> TestResult<T> {
    if let Some(why)=cancelled(owner) { return Err(why); }
    let result=tokio::select! {
        biased;
        _=owner.changed()=>Err(match *owner.borrow() {
            Owner::Stop=>End::Stopped,Owner::Revoke=>End::Revoked,Owner::Live=>End::Cancelled
        }),
        r=timeout_at(limit,action)=>r.unwrap_or(Err(End::Deadline)),
    };
    if let Some(why)=cancelled(owner) { return Err(why); }
    result
}

struct FixturePin { path:PathBuf, stamp:ExecutableStamp, digest:[u8;32] }
fn ordinary(path:&Path) -> bool {
    path.is_absolute() && path.symlink_metadata().is_ok_and(|m| {
        if !m.is_file() { return false; }
        #[cfg(windows)] {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes()&0x400!=0 { return false; }
        }
        true
    }) && path.canonicalize().is_ok_and(|p|p==path)
}
fn content(path:&Path) -> Option<[u8;32]> {
    if !ordinary(path) { return None; }
    let file=std::fs::File::open(path).ok()?;
    let size=file.metadata().ok()?.len();
    if size==0 || size>MAX_EXE { return None; }
    let mut hash=Sha256::new();
    if std::io::copy(&mut file.take(size+1),&mut hash).ok()?!=size { return None; }
    Some(hash.finalize().into())
}
impl FixturePin {
    // These values belong only to an independently qualified explicit test
    // kit. No default/fallback path, PATH scan, download or registry package.
    fn new(path:PathBuf, digest:[u8;32]) -> Option<Self> {
        let expected_name=if cfg!(windows) { "mcp_fixture.exe" } else { "mcp_fixture" };
        if !ordinary(&path) || path.file_name()?.to_str()? != expected_name { return None; }
        let stamp=executable(&path)?;
        let pin=Self { path,stamp,digest };
        pin.valid().then_some(pin)
    }
    fn valid(&self) -> bool {
        ordinary(&self.path) && executable(&self.path).as_ref()==Some(&self.stamp)
            && content(&self.path)==Some(self.digest)
            && ordinary(&self.path) && executable(&self.path).as_ref()==Some(&self.stamp)
    }
}
// Point-in-time exclusion of the exact disposable project/data and either
// configured or default local provider account folder. The approved example
// digest is still needed; exclusion alone does not authorize an executable.
fn outside_scope(path:&Path, project:&Path, data:&Path)->bool {
    for root in [project,data] {
        if !root.is_absolute() || !root.is_dir()
            || root.canonicalize().ok().as_deref()!=Some(root) || path.starts_with(root) {
            return false;
        }
    }
    let home=std::env::home_dir();
    for (key,default) in [("CODEX_HOME",".codex"),("CLAUDE_CONFIG_DIR",".claude")] {
        let configured=std::env::var_os(key).map(PathBuf::from);
        let fallback=home.as_ref().map(|p|p.join(default));
        for root in configured.into_iter().chain(fallback) {
            if !root.is_absolute() || path.starts_with(&root) { return false; }
            match root.canonicalize() {
                Ok(canonical) if !path.starts_with(&canonical)=>{},
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                _=>return false
            }
        }
    }
    true
}
fn kit_pin() -> Option<FixturePin> {
    let path=PathBuf::from(std::env::var_os("DREAMING_TEST_MCP_FIXTURE_EXE")?);
    let text=std::env::var("DREAMING_TEST_MCP_FIXTURE_SHA256").ok()?;
    if text.len()!=64 || !text.bytes().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let mut digest=[0;32];
    for (i,b) in digest.iter_mut().enumerate() {
        *b=u8::from_str_radix(&text[i*2..i*2+2],16).ok()?;
    }
    FixturePin::new(path,digest)
}

#[derive(Clone,Copy)]
enum Mode {
    Good, WrongVersion, DuplicateRoot, DuplicateNested, ExtraTool, Oversize,
    WrongId, ErrorFlag, InvalidUtf8, Truncated, Lost, Hold, ExtraFrame
}
impl Mode {
    fn arg(self)->&'static str {
        match self {
            Self::Good=>"good",Self::WrongVersion=>"wrong-version",
            Self::DuplicateRoot=>"duplicate-root",Self::DuplicateNested=>"duplicate-nested",
            Self::ExtraTool=>"extra-tool",Self::Oversize=>"oversize",
            Self::WrongId=>"wrong-id",Self::ErrorFlag=>"error-flag",
            Self::InvalidUtf8=>"invalid-utf8",Self::Truncated=>"truncated",
            Self::Lost=>"lost",Self::Hold=>"hold",Self::ExtraFrame=>"extra-frame"
        }
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Progress { Ready, CallFlushed, PartialResult }
#[derive(Clone,Copy)]
struct Call; // test host decision, never a wire/model argument
#[derive(Debug)]
struct Report {
    end:End, launched:bool, ready:bool, attempts:u8, flushed:bool,
    receipt:bool, reaped:bool,
}
impl Report {
    fn initial()->Self {
        Self { end:End::Launch, launched:false,ready:false,attempts:0,
            flushed:false,receipt:false,reaped:false }
    }
}

async fn raw_frame(input:&mut (impl AsyncBufRead+Unpin),
                    partial:Option<&mpsc::UnboundedSender<Progress>>) -> TestResult<Vec<u8>> {
    let mut out=Vec::new();
    let mut reported=false;
    loop {
        let chunk=input.fill_buf().await.map_err(|_|End::Disconnected)?;
        if chunk.is_empty() { return Err(if out.is_empty(){End::Disconnected}else{End::Invalid}); }
        let lf=chunk.iter().position(|&b|b==b'\n');
        let used=lf.map_or(chunk.len(),|i|i+1);
        let remaining=FRAME-out.len();
        if used>remaining || lf.is_none() && used==remaining { return Err(End::Invalid); }
        out.extend_from_slice(&chunk[..lf.unwrap_or(used)]);
        input.consume(used);
        if lf.is_some() { return Ok(out); }
        if !reported {
            if let Some(p)=partial { let _=p.send(Progress::PartialResult); }
            reported=true;
        }
    }
}
async fn write(input:&mut ChildStdin, text:&[u8]) -> TestResult<()> {
    if text.len()>=FRAME || text.contains(&b'\n') { return Err(End::Invalid); }
    input.write_all(text).await.map_err(|_|End::Disconnected)?;
    input.write_all(b"\n").await.map_err(|_|End::Disconnected)?;
    input.flush().await.map_err(|_|End::Disconnected)
}
async fn expect(output:&mut BufReader<ChildStdout>, expected:&[u8],
                progress:Option<&mpsc::UnboundedSender<Progress>>) -> TestResult<()> {
    if !matches(&raw_frame(output,progress).await?,expected) || !output.buffer().is_empty() {
        return Err(End::Invalid);
    }
    Ok(())
}
async fn handshake(input:&mut ChildStdin, output:&mut BufReader<ChildStdout>) -> TestResult<()> {
    write(input,INIT).await?;
    expect(output,INIT_OK,None).await?;
    write(input,INITIALIZED).await?;
    write(input,LIST).await?;
    expect(output,LIST_OK,None).await
}

// The test task remains the sole owner until actual bounded reap. Request
// cancellation is a watch signal, never abort/drop of this worker. The owned
// tree is not an OS security sandbox; the example is fixed reviewed code.
async fn session(pin:FixturePin, project:PathBuf, data:PathBuf, mode:Mode,
                 mut owner:watch::Receiver<Owner>, call:oneshot::Receiver<Call>,
                 progress:mpsc::UnboundedSender<Progress>) -> Report {
    let mut report=Report::initial();
    let stop_at=Instant::now()+SESSION_LIMIT;
    if let Some(end)=cancelled(&owner) { report.end=end; return report; }
    if !pin.valid() || !outside_scope(&pin.path,&project,&data) { report.end=End::Pin; return report; }
    let scratch=match scratch::Scratch::peer(&project,&data,&pin.path) {
        Ok(s)=>s,Err(_)=>{report.end=End::Pin;return report;}
    };
    let mut command=Command::new(&pin.path);
    command.arg(mode.arg()).current_dir(scratch.path()).env_clear()
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    for key in ["SystemRoot","WINDIR"] {
        if let Some(v)=std::env::var_os(key) { command.env(key,v); }
    }
    tree::configure(&mut command);
    // Point-in-time canonical image/digest/stamp and Stop checks before spawn.
    // Neither means an atomic executable lease nor arbitrary child containment.
    if !pin.valid() || !outside_scope(&pin.path,&project,&data) { report.end=End::Pin; return report; }
    if let Some(end)=cancelled(&owner) { report.end=end; return report; }
    if Instant::now()>=stop_at { report.end=End::Deadline; return report; }
    let mut child=match command.spawn() {
        Ok(c)=>c,Err(_)=>return report,
    };
    report.launched=true;
    let tree=match tree::attach(&child) {
        Ok(t)=>t,
        Err(_)=>{
            drop(child.stdin.take());
            drop(child.stdout.take());
            report.reaped=reap(&mut child).await.is_ok();
            if !report.reaped { report.end=End::Unconfirmed; }
            return report;
        }
    };
    let outcome=async {
        let mut input=child.stdin.take().ok_or(End::Disconnected)?;
        let mut output=BufReader::new(child.stdout.take().ok_or(End::Disconnected)?);
        guarded(&mut owner,stop_at.min(Instant::now()+START_LIMIT),
            handshake(&mut input,&mut output)).await?;
        if let Some(end)=cancelled(&owner) { return Err(end); }
        report.ready=true;
        progress.send(Progress::Ready).map_err(|_|End::Cancelled)?;
        // Start cannot dispatch the tool. No call until an explicit separate
        // trusted test-owned one-shot decision, and no second decision exists.
        guarded(&mut owner,stop_at,async { call.await.map_err(|_|End::Cancelled) }).await?;
        let deadline=stop_at.min(Instant::now()+CALL_LIMIT);
        guarded(&mut owner,deadline,async {
            report.attempts=1; // attempt only, not evidence of receipt
            write(&mut input,CALL).await?;
            report.flushed=true;
            progress.send(Progress::CallFlushed).map_err(|_|End::Cancelled)?;
            expect(&mut output,CALL_OK,Some(&progress)).await?;
            // This *fixed test server* exits on stdin EOF after one call.
            // No extra server traffic can be counted as an accepted receipt.
            drop(input);
            if !output.fill_buf().await.map_err(|_|End::Disconnected)?.is_empty() {
                return Err(End::Invalid);
            }
            Ok(())
        }).await?;
        if let Some(end)=cancelled(&owner) { return Err(end); }
        report.receipt=true;
        Ok(())
    }.await;
    // Futures above own their pipe handles and are dropped on any deadline,
    // malformed frame, owner change, lost receipt or normal completion.
    drop(child.stdin.take());
    drop(child.stdout.take());
    drop(tree);
    report.reaped=reap(&mut child).await.is_ok();
    report.end=if !report.reaped { End::Unconfirmed }
        else { outcome.map_or_else(|why|why,|()|End::Completed) };
    report
}

// Disposable siblings; remove only the exact empty directories we made.
struct Roots(PathBuf);
impl Roots {
    fn new()->Self {
        let path=std::env::temp_dir().canonicalize().unwrap().join(format!(".mcp-fixture-{}",random_id().unwrap()));
        let mut builder=std::fs::DirBuilder::new();
        #[cfg(unix)] {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).unwrap();
        let guard=Self(path);
        builder.create(guard.project()).unwrap();
        builder.create(guard.data()).unwrap();
        guard
    }
    fn project(&self)->PathBuf { self.0.join("project") }
    fn data(&self)->PathBuf { self.0.join("data") }
}
impl Drop for Roots {
    fn drop(&mut self) {
        let _=std::fs::remove_dir(self.project());
        let _=std::fs::remove_dir(self.data());
        let _=std::fs::remove_dir(&self.0);
    }
}
struct Running {
    owner:watch::Sender<Owner>,
    call:Option<oneshot::Sender<Call>>,
    events:mpsc::UnboundedReceiver<Progress>,
    worker:tokio::task::JoinHandle<Report>,
    _roots:Roots,
}
impl Running {
    fn start(pin:FixturePin,mode:Mode,initial:Owner)->Self {
        let roots=Roots::new();
        let (owner,control)=watch::channel(initial);
        let (call,decision)=oneshot::channel();
        let (notify,events)=mpsc::unbounded_channel();
        let worker=tokio::spawn(session(pin,roots.project(),roots.data(),mode,control,decision,notify));
        Self { owner,call:Some(call),events,worker,_roots:roots }
    }
    async fn next(&mut self)->Option<Progress> {
        timeout(SESSION_LIMIT,self.events.recv()).await.ok().flatten()
    }
    fn call(&mut self)->bool { self.call.take().is_some_and(|s|s.send(Call).is_ok()) }
    async fn finish(self)->Report {
        // The worker has finite Start/Call/idle and actual reap deadlines.
        // Do not abort its owned-child task to manufacture a shutdown result.
        self.worker.await.expect("fixture worker must finish")
    }
    fn stop(&self,value:Owner) { let _=self.owner.send(value); }
}
fn real_pin()->FixturePin {
    // Ignored by default. Explicitly initiating a real fixture test with
    // no qualified binary is an error, not a skipped or passing test.
    kit_pin().expect(KIT_REQUIRED)
}
fn no_receipt(report:&Report, end:End, attempts:u8, ready:bool) {
    assert_eq!(report.end,end,"{report:?}");
    assert_eq!(report.ready,ready);
    assert_eq!(report.attempts,attempts);
    assert!(!report.receipt && report.launched && report.reaped,"{report:?}");
}

#[test]
fn strict_fixture_wire_rejects_duplicate_and_inexact_typed_records() {
    assert!(matches(INIT_OK,INIT_OK) && matches(LIST_OK,LIST_OK) && matches(CALL_OK,CALL_OK));
    for raw in [
        br#"{"jsonrpc":"2.0","id":3,"id":3,"result":{}}"#.as_slice(),
        br#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"dreaming-fixture-constant","text":"dreaming-fixture-constant"}],"isError":false}}"#,
        br#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"dreaming-fixture-constant"}],"isError":false},"extra":null}"#,
        br#"{"jsonrpc":"2.0","id":"3","result":{"content":[{"type":"text","text":"dreaming-fixture-constant"}],"isError":false}}"#,
        br#"{"jsonrpc":"2.0","id":3.0,"result":{"content":[{"type":"text","text":"dreaming-fixture-constant"}],"isError":false}}"#,
        br#"["2.0",3,{"content":[{"type":"text","text":"dreaming-fixture-constant"}],"isError":false}]"#,
        br#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"dreaming-fixture-constant"}],"isError":false}} {}"#,
        b"\xff",b"{",b""
    ] { assert!(!matches(raw,CALL_OK)); }
    assert!(decode(&vec![b' ';FRAME]).is_none());
}

#[tokio::test]
#[ignore = "requires independently built and qualified fixed MCP fixture executable"]
async fn real_start_then_one_explicit_call_yields_constant_and_reaps() {
    let mut run=Running::start(real_pin(),Mode::Good,Owner::Live);
    let first=run.next().await;
    // Without an explicit Call there is no accepted call-flush progress.
    let idle=timeout(Duration::from_millis(50),run.events.recv()).await.is_err();
    let sent=run.call();
    let flushed=run.next().await;
    let report=run.finish().await;
    assert_eq!(first,Some(Progress::Ready));
    assert!(idle && sent);
    assert_eq!(flushed,Some(Progress::CallFlushed));
    assert_eq!(report.end,End::Completed,"{report:?}");
    assert!(report.launched && report.ready && report.flushed && report.receipt && report.reaped);
    assert_eq!(report.attempts,1);
}

#[tokio::test]
#[ignore = "requires independently built and qualified fixed MCP fixture executable"]
async fn real_invalid_start_frames_never_allow_call_and_reap() {
    for mode in [Mode::WrongVersion,Mode::DuplicateRoot,Mode::DuplicateNested,Mode::ExtraTool,Mode::Oversize] {
        let mut run=Running::start(real_pin(),mode,Owner::Live);
        let first=run.next().await;
        let report=run.finish().await;
        assert_eq!(first,None);
        no_receipt(&report,End::Invalid,0,false);
    }
}

#[tokio::test]
#[ignore = "requires independently built and qualified fixed MCP fixture executable"]
async fn real_invalid_lost_and_extra_call_results_never_replay() {
    for (mode,end) in [(Mode::WrongId,End::Invalid),(Mode::ErrorFlag,End::Invalid),
                       (Mode::InvalidUtf8,End::Invalid),(Mode::Truncated,End::Invalid),
                       (Mode::Lost,End::Disconnected),(Mode::ExtraFrame,End::Invalid)] {
        let mut run=Running::start(real_pin(),mode,Owner::Live);
        let ready=run.next().await;
        let sent=run.call();
        let report=run.finish().await;
        assert_eq!(ready,Some(Progress::Ready));
        assert!(sent && report.flushed);
        no_receipt(&report,end,1,true);
    }
}

#[tokio::test]
#[ignore = "requires independently built and qualified fixed MCP fixture executable"]
async fn real_stop_before_launch_and_stop_after_ready_never_call() {
    let run=Running::start(real_pin(),Mode::Good,Owner::Stop);
    let report=run.finish().await;
    assert_eq!(report.end,End::Stopped);
    assert!(!report.launched && !report.ready && !report.reaped && !report.receipt && report.attempts==0);
    // An unseen revocation followed by live is also a prelaunch fence.
    // Default single-thread Tokio test runtime has not polled the worker yet.
    let run=Running::start(real_pin(),Mode::Good,Owner::Live);
    run.stop(Owner::Revoke);
    run.stop(Owner::Live);
    let report=run.finish().await;
    assert_eq!(report.end,End::Cancelled);
    assert!(!report.launched && report.attempts==0 && !report.reaped);
    let mut run=Running::start(real_pin(),Mode::Good,Owner::Live);
    let ready=run.next().await;
    run.stop(Owner::Stop);
    let report=run.finish().await;
    assert_eq!(ready,Some(Progress::Ready));
    no_receipt(&report,End::Stopped,0,true);
}

#[tokio::test]
#[ignore = "requires independently built and qualified fixed MCP fixture executable"]
async fn real_partial_result_revocation_and_total_call_deadline_fence() {
    let mut run=Running::start(real_pin(),Mode::Hold,Owner::Live);
    let ready=run.next().await;
    let sent=run.call();
    let flushed=run.next().await;
    let partial=run.next().await; // child responded to exact Call, not fake event
    run.stop(Owner::Revoke);
    let report=run.finish().await;
    assert_eq!((ready,flushed,partial),(Some(Progress::Ready),Some(Progress::CallFlushed),Some(Progress::PartialResult)));
    assert!(sent && report.flushed);
    no_receipt(&report,End::Revoked,1,true);

    let mut run=Running::start(real_pin(),Mode::Hold,Owner::Live);
    let ready=run.next().await;
    let sent=run.call();
    let report=run.finish().await;
    assert_eq!(ready,Some(Progress::Ready));
    assert!(sent && report.flushed);
    no_receipt(&report,End::Deadline,1,true);
}

#[tokio::test]
#[ignore = "requires independently built and qualified fixed MCP fixture executable"]
async fn wrong_digest_fails_before_real_fixture_launch() {
    let mut pin=real_pin();
    pin.digest[0]^=1;
    let run=Running::start(pin,Mode::Good,Owner::Live);
    let report=run.finish().await;
    assert_eq!(report.end,End::Pin);
    assert!(!report.launched && report.attempts==0 && !report.receipt && !report.reaped);
}
