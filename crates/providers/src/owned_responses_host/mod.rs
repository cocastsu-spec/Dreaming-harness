//! Data-only host kernel for the isolated model-only Responses worker V1.
//!
//! This is not a provider runtime, native consent, process supervisor, credential
//! store or network API. It cannot launch a child or read anything except the
//! immutable text explicitly supplied by its Rust caller. Wire identities and
//! modeled child observations are correlation, NEVER a positive owner grant.
//! A future trusted native adapter must revalidate its physical project/window/
//! route lease before any copy, outbound write or publication; own the original
//! process/pipes and whole I/O deadline; and keep worker activation unavailable
//! until that separate boundary is proven. No persistent history, retry or resume.
mod wire;
mod lease;
mod ledger;
mod child;
mod catalog_wire;
pub mod catalog;

pub use child::{ChildObservation,ChildTicket};
pub use lease::{Receipt,Status,StopSignal,Ticket};
use child::Custody;
use ledger::Ledger;
use serde_json::json;
use std::time::{Duration,Instant};

#[cfg(test)]
mod tests;

const MAX_FRAME:usize=256*1024;
const MAX_SNAPSHOT:u32=32*1024;
const MAX_READ:u32=8*1024;
const MAX_CALLS:usize=4;
const MAX_ROUNDS:u8=4;
const MAX_TEXT:usize=32*1024;
const WHOLE_LIMIT:Duration=Duration::from_secs(90);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    InvalidInput, Busy, Random, Exhausted, Stale, Phase, Wire, Batch, Limit,
    Cancelled, Deadline, WorkerRejected, TransportUnconfirmed, Child,
    ExtraOutput, Quarantined,
}
pub type Result<T> = std::result::Result<T,Fault>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteKind { Hello, Configure, Secret, Start, Results }

#[derive(PartialEq,Eq)]
pub struct WriteTicket {
    lease_id:String,
    generation:u64,
    serial:u32,
    kind:WriteKind,
}

/// Local data; not a permission to write to a pipe. The future native owner
/// must check its own scope and held child immediately before I/O.
pub enum Payload {
    Frame(Vec<u8>),
    /// The native adapter must construct the exact approved route separately.
    HostConfigure,
    /// A state marker only: no credential ever enters this kernel.
    HostSecret,
}
pub struct Outbound {
    token:WriteTicket,
    payload:Payload,
}
impl Outbound {
    pub fn kind(&self)->WriteKind { self.token.kind }
    pub fn into_parts(self)->(WriteTicket,Payload) { (self.token,self.payload) }
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Progress { NextWrite, ResultsReady, CandidateHeld }

/// Safe only for inert native presentation after separate owner publication
/// checks. No serializer, Debug, renderer route or automatic history insertion.
pub struct FinalText {
    model:String,
    response_id:String,
    round:u8,
    text:String,
}
impl FinalText {
    pub fn model(&self)->&str { &self.model }
    pub fn response_id(&self)->&str { &self.response_id }
    pub fn round(&self)->u8 { self.round }
    pub fn text(&self)->&str { &self.text }
}

pub struct Outcome {
    receipt:Receipt,
    result:Option<FinalText>,
}
impl Outcome {
    pub fn into_parts(self)->(Receipt,Option<FinalText>) { (self.receipt,self.result) }
}

#[derive(Clone,Copy,Eq,PartialEq)]
enum Await { Ready, Configured, SecretAccepted, Reply }
#[derive(Clone,Copy,Eq,PartialEq)]
enum Phase {
    Prepared, Launching, Send(WriteKind), Writing(WriteKind,u32), Await(Await),
    Candidate, Terminal,
}

struct Attempt {
    ticket:Ticket,
    stop:StopSignal,
    deadline:Instant,
    model:String,
    question:String,
    snapshot:String,
    snapshot_digest:[u8;32],
    question_digest:[u8;32],
    model_digest:[u8;32],
    phase:Phase,
    fault:Option<Fault>,
    custody:Custody,
    ledger:Ledger,
    expected_round:u8,
    pending_results:Option<Vec<u8>>,
    candidate:Option<FinalText>,
    serial:u32,
    outbound_started:u32,
    outbound_completed:u32,
    result_writes_started:u32,
    result_writes_completed:u32,
    start_write_started:bool,
}

impl Attempt {
    fn retire(&mut self,fault:Fault) {
        if self.phase!=Phase::Terminal {
            self.phase=Phase::Terminal;
            self.fault=Some(fault);
            self.pending_results=None;
            self.candidate=None;
            self.snapshot=String::new();
            self.question=String::new();
        }
    }

    // The callback is only a negative cancellation signal, never a grant.
    // False cannot establish native authority or revive a stopped attempt.
    fn live(&mut self,cancel_if:&mut impl FnMut()->bool)->Result<()> {
        if self.phase==Phase::Terminal {
            return Err(self.fault.unwrap_or(Fault::Phase));
        }
        if cancel_if() { self.stop.request_stop(); }
        if self.stop.stopped() {
            self.retire(Fault::Cancelled);
            return Err(Fault::Cancelled);
        }
        if Instant::now()>=self.deadline {
            self.retire(Fault::Deadline);
            return Err(Fault::Deadline);
        }
        Ok(())
    }

    fn fail<T>(&mut self,fault:Fault)->Result<T> {
        self.retire(fault);
        Err(fault)
    }

    fn receipt(&self,status:Status)->Receipt {
        Receipt {
            ticket:self.ticket.clone(),status,fault:self.fault,
            snapshot_digest:self.snapshot_digest,question_digest:self.question_digest,model_digest:self.model_digest,
            read_count:self.ledger.read_count,read_bytes:self.ledger.read_bytes,
            outbound_started:self.outbound_started,outbound_completed:self.outbound_completed,
            result_writes_started:self.result_writes_started,result_writes_completed:self.result_writes_completed,
            start_write_started:self.start_write_started,
        }
    }

    fn status(&self)->Status {
        match self.phase {
            Phase::Prepared=>Status::Prepared,
            Phase::Launching=>Status::LaunchPending,
            Phase::Candidate=>Status::CandidateHeld,
            Phase::Terminal if !self.custody.safe_release()=>Status::Quarantined,
            Phase::Terminal if self.fault==Some(Fault::Cancelled)=>Status::StoppedLocally,
            Phase::Terminal=>Status::Unconfirmed,
            _=>Status::Running,
        }
    }

    fn ack(&self,ack:&wire::Ack)->bool {
        ack.lease_id==self.ticket.lease_id && ack.generation==self.ticket.generation
    }

    fn write_matches(&self,token:&WriteTicket)->bool {
        token.lease_id==self.ticket.lease_id && token.generation==self.ticket.generation
            && self.phase==Phase::Writing(token.kind,token.serial)
    }
}

/// One process-memory slot; generations never reuse within this slot. This
/// does not provide a restart-durable queue or OS process identity. Do not
/// create a fresh slot to escape unresolved original-child custody.
pub struct Slot {
    last_generation:u64,
    active:Option<Attempt>,
}
impl Default for Slot {
    fn default()->Self { Self::new() }
}
impl Slot {
    pub fn new()->Self { Self{last_generation:0,active:None} }

    /// Data admission only. The native caller must supply an already approved
    /// immutable snapshot and route generation; this method cannot authorize it.
    pub fn begin(&mut self,route_generation:u64,model:String,question:String,snapshot:String)
        ->Result<(Ticket,StopSignal)>
    {
        if self.active.is_some() { return Err(Fault::Busy); }
        if route_generation==0 || !ledger::model_id(&model)
            || question.trim().is_empty() || !ledger::text(&question,8192)
            || snapshot.is_empty() || !ledger::text(&snapshot,MAX_SNAPSHOT as usize)
        { return Err(Fault::InvalidInput); }
        let generation=self.last_generation.checked_add(1).ok_or(Fault::Exhausted)?;
        let lease_id=lease::random_id()?;
        let resource_id=lease::random_id()?;
        if lease_id==resource_id { return Err(Fault::Random); }
        let deadline=Instant::now().checked_add(WHOLE_LIMIT).ok_or(Fault::Deadline)?;
        let ticket=Ticket { lease_id,generation,resource_id,route_generation };
        let stop=StopSignal::new();
        self.active=Some(Attempt {
            ticket:ticket.clone(),stop:stop.clone(),deadline,
            snapshot_digest:lease::digest(snapshot.as_bytes()),
            question_digest:lease::digest(question.as_bytes()),model_digest:lease::digest(model.as_bytes()),
            model,question,snapshot,phase:Phase::Prepared,fault:None,custody:Custody::new(),
            ledger:Ledger::new(),expected_round:1,pending_results:None,candidate:None,
            serial:0,outbound_started:0,outbound_completed:0,result_writes_started:0,
            result_writes_completed:0,start_write_started:false,
        });
        self.last_generation=generation;
        Ok((ticket,stop))
    }

    fn attempt(&mut self,ticket:&Ticket)->Result<&mut Attempt> {
        self.active.as_mut().filter(|a|&a.ticket==ticket).ok_or(Fault::Stale)
    }

    /// Observe the time budget before the native actor's bounded I/O. This
    /// does not interrupt a blocked OS read/write; the actor must do that.
    pub fn remaining(&mut self,ticket:&Ticket)->Result<Duration> {
        let a=self.attempt(ticket)?;
        a.live(&mut ||false)?;
        Ok(a.deadline.saturating_duration_since(Instant::now()))
    }

    /// Record launch intent BEFORE the native actor attempts process creation.
    /// Stop racing this point cannot assume that no child was created.
    pub fn begin_launch(&mut self,ticket:&Ticket,cancel_if:&mut impl FnMut()->bool)->Result<ChildTicket> {
        let a=self.attempt(ticket)?;
        a.live(cancel_if)?;
        if a.phase!=Phase::Prepared { return Err(Fault::Phase); }
        let child=a.custody.begin(a.ticket.generation)?;
        a.phase=Phase::Launching;
        Ok(child)
    }

    /// Data-only original child observations. Never use a worker PID, stdout
    /// or this ticket as proof of a kernel process; the native actor must hold
    /// the actual original handle and pipes. A stale observation cannot affect B.
    pub fn observe_child(&mut self,ticket:&Ticket,child:&ChildTicket,event:ChildObservation)->Result<()> {
        let a=self.attempt(ticket)?;
        if let Err(fault)=a.custody.observe(child,event) {
            if fault!=Fault::Stale { a.retire(fault); }
            return Err(fault);
        }
        if a.phase!=Phase::Terminal { let _=a.live(&mut ||false); }
        match event {
            ChildObservation::Created if a.phase==Phase::Launching=>a.phase=Phase::Send(WriteKind::Hello),
            ChildObservation::Created if a.phase!=Phase::Terminal=>a.retire(Fault::Child),
            ChildObservation::NotCreated=>a.retire(Fault::Child),
            ChildObservation::StdoutEof if !matches!(a.phase,Phase::Candidate|Phase::Terminal)=>
                a.retire(Fault::TransportUnconfirmed),
            ChildObservation::StderrBytes | ChildObservation::PipeFault | ChildObservation::WaitUnconfirmed=>
                a.retire(Fault::TransportUnconfirmed),
            ChildObservation::NaturalExit(code) if code!=0=>a.retire(Fault::Child),
            ChildObservation::ReapedAfterStopAndPipesClosed=>a.retire(Fault::TransportUnconfirmed),
            ChildObservation::OwnedPipesClosed if !a.custody.clean_eof()=>a.retire(Fault::TransportUnconfirmed),
            _=>(),
        }
        Ok(())
    }

    /// A returned frame is local data only, not permission or proof of a
    /// write. Once this transition succeeds, a later Stop cannot guarantee
    /// that bytes never reached the private peer.
    pub fn begin_write(&mut self,ticket:&Ticket,cancel_if:&mut impl FnMut()->bool)->Result<Outbound> {
        let a=self.attempt(ticket)?;
        a.live(cancel_if)?;
        let Phase::Send(kind)=a.phase else { return Err(Fault::Phase); };
        if !a.custody.can_write() { return a.fail(Fault::TransportUnconfirmed); }
        let payload=match kind {
            WriteKind::Hello=>wire::encode(wire::HELLO,&json!({"protocol":wire::PROTOCOL,"lease_id":a.ticket.lease_id})).map(Payload::Frame),
            WriteKind::Configure=>Ok(Payload::HostConfigure),
            WriteKind::Secret=>Ok(Payload::HostSecret),
            WriteKind::Start=>wire::encode(wire::START,&json!({"lease_id":a.ticket.lease_id,"generation":a.ticket.generation,
                "resource_id":a.ticket.resource_id,"byte_len":a.snapshot.len(),"question":a.question})).map(Payload::Frame),
            WriteKind::Results=>a.pending_results.take().map(Payload::Frame).ok_or(Fault::Phase),
        };
        let payload=match payload { Ok(p)=>p,Err(e)=>return a.fail(e) };
        // Re-check after encoding/copying and before returning any local bytes.
        a.live(cancel_if)?;
        let Some(serial)=a.serial.checked_add(1) else { return a.fail(Fault::Exhausted); };
        a.serial=serial;
        a.outbound_started+=1;
        if kind==WriteKind::Start { a.start_write_started=true; a.question=String::new(); }
        if kind==WriteKind::Results { a.result_writes_started+=1; }
        a.phase=Phase::Writing(kind,serial);
        Ok(Outbound { token:WriteTicket{lease_id:a.ticket.lease_id.clone(),generation:a.ticket.generation,serial,kind},payload })
    }

    /// The actor observed a complete local write, not a provider ACK.
    pub fn complete_write(&mut self,ticket:&Ticket,token:&WriteTicket)->Result<()> {
        let a=self.attempt(ticket)?;
        if !a.write_matches(token) { return Err(Fault::Stale); }
        a.outbound_completed+=1;
        if token.kind==WriteKind::Results { a.result_writes_completed+=1; }
        a.live(&mut ||false)?;
        a.phase=Phase::Await(match token.kind {
            WriteKind::Hello=>Await::Ready,
            WriteKind::Configure=>Await::Configured,
            WriteKind::Secret=>Await::SecretAccepted,
            WriteKind::Start=>Await::Reply,
            WriteKind::Results=>{
                a.expected_round=a.expected_round.checked_add(1).ok_or(Fault::Limit)?;
                Await::Reply
            }
        });
        Ok(())
    }

    /// Partial/failed/ambiguous writes consume the attempt. No retry.
    pub fn fail_write(&mut self,ticket:&Ticket,token:&WriteTicket)->Result<()> {
        let a=self.attempt(ticket)?;
        if !a.write_matches(token) { return Err(Fault::Stale); }
        a.retire(Fault::TransportUnconfirmed);
        Ok(())
    }

    /// Accept exactly one complete bounded output frame. A future actor must
    /// cap and time reads BEFORE allocation; this kernel has no I/O.
    pub fn ingest(&mut self,ticket:&Ticket,frame:&[u8],cancel_if:&mut impl FnMut()->bool)->Result<Progress> {
        let a=self.attempt(ticket)?;
        a.live(cancel_if)?;
        if a.phase==Phase::Candidate { return a.fail(Fault::ExtraOutput); }
        if !a.custody.pipe_open() { return a.fail(Fault::TransportUnconfirmed); }
        let Phase::Await(expected)=a.phase else { return a.fail(Fault::Wire); };
        let message=match wire::decode(frame) { Ok(m)=>m,Err(e)=>return a.fail(e) };
        match (expected,message) {
            (_,wire::Message::Rejected)=>a.fail(Fault::WorkerRejected),
            (Await::Ready,wire::Message::Ready(ready))
                if ready.protocol==wire::PROTOCOL && ready.lease_id==a.ticket.lease_id=>{
                    a.phase=Phase::Send(WriteKind::Configure); Ok(Progress::NextWrite)
                }
            (Await::Configured,wire::Message::Configured(ack)) if a.ack(&ack)=>{
                a.phase=Phase::Send(WriteKind::Secret); Ok(Progress::NextWrite)
            }
            (Await::SecretAccepted,wire::Message::SecretAccepted(ack)) if a.ack(&ack)=>{
                a.phase=Phase::Send(WriteKind::Start); Ok(Progress::NextWrite)
            }
            (Await::Reply,wire::Message::Batch(batch))=>{
                if !a.custody.can_write() { return a.fail(Fault::TransportUnconfirmed); }
                let results=a.ledger.read_batch(&a.ticket,a.expected_round,batch,&a.snapshot,&a.stop,a.deadline,cancel_if);
                let results=match results { Ok(r)=>r,Err(e)=>return a.fail(e) };
                a.live(cancel_if)?;
                a.pending_results=Some(results);
                a.phase=Phase::Send(WriteKind::Results);
                Ok(Progress::ResultsReady)
            }
            (Await::Reply,wire::Message::Final(value))=>{
                if !a.ledger.final_valid(&a.ticket,a.expected_round,&a.model,&value) {
                    return a.fail(Fault::Wire);
                }
                a.live(cancel_if)?;
                a.candidate=Some(FinalText {model:value.model,response_id:value.response_id,
                    round:value.round,text:value.text});
                a.phase=Phase::Candidate;
                Ok(Progress::CandidateHeld)
            }
            _=>a.fail(Fault::Wire),
        }
    }

    pub fn stop(&mut self,ticket:&Ticket)->Result<()> {
        let a=self.attempt(ticket)?;
        a.stop.request_stop();
        a.retire(Fault::Cancelled);
        Ok(())
    }

    /// Poll current state and apply local Stop/deadline. No result is exposed.
    pub fn receipt(&mut self,ticket:&Ticket)->Result<Receipt> {
        let a=self.attempt(ticket)?;
        if a.phase!=Phase::Terminal { let _=a.live(&mut ||false); }
        Ok(a.receipt(a.status()))
    }

    /// Terminal candidate is withheld until clean modeled observations from
    /// the SAME original child, then a fresh local cancellation check. The
    /// native adapter still must revalidate physical owner/window/route and
    /// derive observations from the actual held handle, not this data model.
    pub fn take_outcome(&mut self,ticket:&Ticket,cancel_if:&mut impl FnMut()->bool)->Result<Outcome> {
        let a=self.attempt(ticket)?;
        if a.phase!=Phase::Terminal { let _=a.live(cancel_if); }
        // Local Stop and final handoff have one atomic winner. The future
        // native owner must perform this claim under its current publication
        // fence, not retain a result for later use after scope changes.
        if a.phase==Phase::Candidate && a.custody.clean_terminal()
            && !a.stop.claim_final()
        { a.retire(Fault::Cancelled); }
        let status=if a.phase==Phase::Candidate && a.custody.clean_terminal() {
            Status::Completed
        } else if a.phase==Phase::Terminal {
            if !a.custody.safe_release() { return Err(Fault::Quarantined); }
            a.status()
        } else { return Err(Fault::Busy); };
        let mut a=self.active.take().ok_or(Fault::Stale)?;
        let result=if status==Status::Completed { a.candidate.take() } else { None };
        if status==Status::Completed && result.is_none() { return Err(Fault::Phase); }
        Ok(Outcome{receipt:a.receipt(status),result})
    }
}
