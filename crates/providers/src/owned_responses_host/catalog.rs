//! CatalogOnly V2 host protocol: a local, data-only, purpose-separated state
//! machine. No process, credentials, endpoint, network, model question, Start,
//! tool results, cache or UI route. A trusted future native adapter must own
//! the original process/pipe, its bounded I/O, the physical owner and route
//! generation, and a shared launch/admission budget across both purposes.
//! Neither a ticket nor a returned model ID is a positive grant or readiness.
//! The worker performs direct secret-reflection rejection; this host never
//! sees the secret and cannot attest provider provenance or absence of covert
//! encoding merely from an ID matching the fixed grammar.

use super::{catalog_wire as cw,child::Custody,lease,wire,ChildObservation,ChildTicket,Fault,Result,Status,StopSignal};
use serde_json::json;
use std::time::{Duration,Instant};

const WHOLE_LIMIT:Duration=Duration::from_secs(45);

#[derive(Clone,PartialEq,Eq)]
pub struct CatalogTicket {
    lease_id:String,
    generation:u64,
    route_generation:u64,
}
impl CatalogTicket {
    pub fn lease_id(&self)->&str { &self.lease_id }
    pub fn generation(&self)->u64 { self.generation }
    pub fn route_generation(&self)->u64 { self.route_generation }
}

/// Distinct from the Responses child ticket. The future owner must collect
/// observations from the original held OS handles, never from worker-supplied
/// IDs or exit messages.
pub struct CatalogChildTicket(ChildTicket);

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CatalogWriteKind { Hello, Configure, Secret }

#[derive(PartialEq,Eq)]
pub struct CatalogWriteTicket {
    lease_id:String,
    generation:u64,
    serial:u32,
    kind:CatalogWriteKind,
}
pub enum CatalogPayload {
    Frame(Vec<u8>),
    /// Native owner constructs a purpose-specific approved config under its
    /// own fence. No raw route or model field is accepted by this kernel.
    HostConfigure,
    /// Marker only. No credential ever enters this state machine.
    HostSecret,
}
pub struct CatalogOutbound {
    token:CatalogWriteTicket,
    payload:CatalogPayload,
}
impl CatalogOutbound {
    pub fn kind(&self)->CatalogWriteKind { self.token.kind }
    pub fn into_parts(self)->(CatalogWriteTicket,CatalogPayload) { (self.token,self.payload) }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CatalogProgress { NextWrite, AwaitModels, CandidateHeld }

/// A single returned ordered list, not exhaustive provider availability,
/// capabilities, supported reasoning or permission to use any model. It is
/// inert local data; explicit empty is successful only after clean custody.
pub struct CatalogModels {
    route_generation:u64,
    ids:Vec<String>,
}
impl CatalogModels {
    pub fn route_generation(&self)->u64 { self.route_generation }
    pub fn ids(&self)->&[String] { &self.ids }
}
pub struct CatalogReceipt {
    ticket:CatalogTicket,
    status:Status,
    fault:Option<Fault>,
    outbound_started:u32,
    outbound_completed:u32,
    request_write_started:bool,
}
impl CatalogReceipt {
    pub fn ticket(&self)->&CatalogTicket { &self.ticket }
    pub fn status(&self)->Status { self.status }
    pub fn fault(&self)->Option<Fault> { self.fault }
    pub fn outbound_started(&self)->u32 { self.outbound_started }
    pub fn outbound_completed(&self)->u32 { self.outbound_completed }
    /// Conservative local write boundary: once the Secret marker was handed
    /// out, the remote GET might be attempted by an integrated owner. This
    /// is NOT proof of credential delivery, network I/O or a provider ACK.
    pub fn possibly_requested_catalog(&self)->bool { self.request_write_started }
}
pub struct CatalogOutcome {
    receipt:CatalogReceipt,
    result:Option<CatalogModels>,
}
impl CatalogOutcome {
    pub fn into_parts(self)->(CatalogReceipt,Option<CatalogModels>) { (self.receipt,self.result) }
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum Await { Ready, Configured, SecretAccepted, Models }
#[derive(Clone,Copy,PartialEq,Eq)]
enum Phase {
    Prepared, Launching, Send(CatalogWriteKind), Writing(CatalogWriteKind,u32),
    Await(Await), Candidate, Terminal,
}
struct Attempt {
    ticket:CatalogTicket,
    stop:StopSignal,
    deadline:Instant,
    phase:Phase,
    fault:Option<Fault>,
    custody:Custody,
    candidate:Option<CatalogModels>,
    serial:u32,
    outbound_started:u32,
    outbound_completed:u32,
    request_write_started:bool,
}
impl Attempt {
    fn retire(&mut self,fault:Fault) {
        if self.phase!=Phase::Terminal {
            self.phase=Phase::Terminal;
            self.fault=Some(fault);
            self.candidate=None;
        }
    }
    // False is not authorization. Native adapter must separately hold and
    // revalidate physical owner, purpose, route, and executable/pipe identity.
    fn live(&mut self,cancel_if:&mut impl FnMut()->bool)->Result<()> {
        if self.phase==Phase::Terminal { return Err(self.fault.unwrap_or(Fault::Phase)); }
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
    fn receipt(&self,status:Status)->CatalogReceipt {
        CatalogReceipt{ticket:self.ticket.clone(),status,fault:self.fault,
            outbound_started:self.outbound_started,outbound_completed:self.outbound_completed,
            request_write_started:self.request_write_started}
    }
    fn matches(&self,lease_id:&str,generation:u64)->bool {
        self.ticket.lease_id==lease_id && self.ticket.generation==generation
    }
    fn write_matches(&self,token:&CatalogWriteTicket)->bool {
        self.matches(&token.lease_id,token.generation)
            && self.phase==Phase::Writing(token.kind,token.serial)
    }
}

/// One in-memory catalog slot. Do not create another to escape unresolved
/// child custody. This is not the native cross-purpose capacity controller.
pub struct CatalogSlot {
    last_generation:u64,
    active:Option<Attempt>,
}
impl Default for CatalogSlot { fn default()->Self { Self::new() } }
impl CatalogSlot {
    pub fn new()->Self { Self{last_generation:0,active:None} }

    /// Data admission only: route generation is correlation, not a grant.
    pub fn begin(&mut self,route_generation:u64)->Result<(CatalogTicket,StopSignal)> {
        if self.active.is_some() { return Err(Fault::Busy); }
        if route_generation==0 { return Err(Fault::InvalidInput); }
        let generation=self.last_generation.checked_add(1).ok_or(Fault::Exhausted)?;
        let ticket=CatalogTicket{lease_id:lease::random_id()?,generation,route_generation};
        let stop=StopSignal::new();
        let deadline=Instant::now().checked_add(WHOLE_LIMIT).ok_or(Fault::Deadline)?;
        self.active=Some(Attempt{ticket:ticket.clone(),stop:stop.clone(),deadline,
            phase:Phase::Prepared,fault:None,custody:Custody::new(),candidate:None,
            serial:0,outbound_started:0,outbound_completed:0,request_write_started:false});
        self.last_generation=generation;
        Ok((ticket,stop))
    }
    fn attempt(&mut self,ticket:&CatalogTicket)->Result<&mut Attempt> {
        self.active.as_mut().filter(|a|&a.ticket==ticket).ok_or(Fault::Stale)
    }
    /// Check budget before the future owner's bounded actual I/O; no OS wait.
    pub fn remaining(&mut self,ticket:&CatalogTicket)->Result<Duration> {
        let a=self.attempt(ticket)?;
        a.live(&mut ||false)?;
        Ok(a.deadline.saturating_duration_since(Instant::now()))
    }
    pub fn begin_launch(&mut self,ticket:&CatalogTicket,cancel_if:&mut impl FnMut()->bool)
        ->Result<CatalogChildTicket>
    {
        let a=self.attempt(ticket)?;
        a.live(cancel_if)?;
        if a.phase!=Phase::Prepared { return Err(Fault::Phase); }
        let child=a.custody.begin(a.ticket.generation)?;
        a.phase=Phase::Launching;
        Ok(CatalogChildTicket(child))
    }
    pub fn observe_child(&mut self,ticket:&CatalogTicket,child:&CatalogChildTicket,event:ChildObservation)
        ->Result<()>
    {
        let a=self.attempt(ticket)?;
        if let Err(fault)=a.custody.observe(&child.0,event) {
            if fault!=Fault::Stale { a.retire(fault); }
            return Err(fault);
        }
        if a.phase!=Phase::Terminal { let _=a.live(&mut ||false); }
        match event {
            ChildObservation::Created if a.phase==Phase::Launching=>a.phase=Phase::Send(CatalogWriteKind::Hello),
            ChildObservation::Created if a.phase!=Phase::Terminal=>a.retire(Fault::Child),
            ChildObservation::NotCreated=>a.retire(Fault::Child),
            ChildObservation::StdoutEof if !matches!(a.phase,Phase::Candidate|Phase::Terminal)=>
                a.retire(Fault::TransportUnconfirmed),
            ChildObservation::StderrBytes|ChildObservation::PipeFault|ChildObservation::WaitUnconfirmed=>
                a.retire(Fault::TransportUnconfirmed),
            ChildObservation::NaturalExit(code) if code!=0=>a.retire(Fault::Child),
            ChildObservation::ReapedAfterStopAndPipesClosed=>a.retire(Fault::TransportUnconfirmed),
            ChildObservation::OwnedPipesClosed if !a.custody.clean_eof()=>a.retire(Fault::TransportUnconfirmed),
            _=>(),
        }
        Ok(())
    }
    /// Returned data/markers are not permission to write, nor proof of a
    /// write. There is no Start, Results, continuation, retry or raw config.
    pub fn begin_write(&mut self,ticket:&CatalogTicket,cancel_if:&mut impl FnMut()->bool)
        ->Result<CatalogOutbound>
    {
        let a=self.attempt(ticket)?;
        a.live(cancel_if)?;
        let Phase::Send(kind)=a.phase else { return Err(Fault::Phase); };
        if !a.custody.can_write() { return a.fail(Fault::TransportUnconfirmed); }
        let payload=match kind {
            CatalogWriteKind::Hello=>match wire::encode(wire::HELLO,
                &json!({"protocol":cw::PROTOCOL,"lease_id":a.ticket.lease_id})) {
                Ok(frame)=>CatalogPayload::Frame(frame),
                Err(e)=>return a.fail(e),
            },
            CatalogWriteKind::Configure=>CatalogPayload::HostConfigure,
            CatalogWriteKind::Secret=>CatalogPayload::HostSecret,
        };
        a.live(cancel_if)?;
        let Some(serial)=a.serial.checked_add(1) else { return a.fail(Fault::Exhausted); };
        a.serial=serial;
        a.outbound_started+=1;
        if kind==CatalogWriteKind::Secret { a.request_write_started=true; }
        a.phase=Phase::Writing(kind,serial);
        Ok(CatalogOutbound{token:CatalogWriteTicket{lease_id:a.ticket.lease_id.clone(),
            generation:a.ticket.generation,serial,kind},payload})
    }
    pub fn complete_write(&mut self,ticket:&CatalogTicket,token:&CatalogWriteTicket)->Result<()> {
        let a=self.attempt(ticket)?;
        if !a.write_matches(token) { return Err(Fault::Stale); }
        a.outbound_completed+=1;
        a.live(&mut ||false)?;
        a.phase=Phase::Await(match token.kind {
            CatalogWriteKind::Hello=>Await::Ready,
            CatalogWriteKind::Configure=>Await::Configured,
            CatalogWriteKind::Secret=>Await::SecretAccepted,
        });
        Ok(())
    }
    /// Ambiguous/partial write consumes this attempt; never reissue a marker.
    pub fn fail_write(&mut self,ticket:&CatalogTicket,token:&CatalogWriteTicket)->Result<()> {
        let a=self.attempt(ticket)?;
        if !a.write_matches(token) { return Err(Fault::Stale); }
        a.retire(Fault::TransportUnconfirmed);
        Ok(())
    }
    /// Exactly one already bounded complete frame from the held original pipe.
    /// The native actor must independently cap/time actual reads before allocation.
    pub fn ingest(&mut self,ticket:&CatalogTicket,frame:&[u8],cancel_if:&mut impl FnMut()->bool)
        ->Result<CatalogProgress>
    {
        let a=self.attempt(ticket)?;
        a.live(cancel_if)?;
        if a.phase==Phase::Candidate { return a.fail(Fault::ExtraOutput); }
        if !a.custody.pipe_open() { return a.fail(Fault::TransportUnconfirmed); }
        let Phase::Await(expected)=a.phase else { return a.fail(Fault::Wire); };
        let message=match cw::decode(frame) { Ok(msg)=>msg,Err(e)=>return a.fail(e) };
        match (expected,message) {
            (_,cw::Message::Rejected)=>a.fail(Fault::WorkerRejected),
            (Await::Ready,cw::Message::Ready(v))
                if v.protocol==cw::PROTOCOL && v.lease_id==a.ticket.lease_id=>{
                    a.live(cancel_if)?;
                    a.phase=Phase::Send(CatalogWriteKind::Configure); Ok(CatalogProgress::NextWrite)
                }
            (Await::Configured,cw::Message::Configured(v)) if a.matches(&v.lease_id,v.generation)=>{
                a.live(cancel_if)?;
                a.phase=Phase::Send(CatalogWriteKind::Secret); Ok(CatalogProgress::NextWrite)
            }
            (Await::SecretAccepted,cw::Message::SecretAccepted(v))
                if a.matches(&v.lease_id,v.generation)=>{
                    a.live(cancel_if)?;
                    a.phase=Phase::Await(Await::Models); Ok(CatalogProgress::AwaitModels)
                }
            (Await::Models,cw::Message::Models(v)) if a.matches(&v.lease_id,v.generation)=>{
                a.live(cancel_if)?;
                a.candidate=Some(CatalogModels{route_generation:a.ticket.route_generation,ids:v.ids});
                a.phase=Phase::Candidate;
                Ok(CatalogProgress::CandidateHeld)
            }
            _=>a.fail(Fault::Wire),
        }
    }
    pub fn stop(&mut self,ticket:&CatalogTicket)->Result<()> {
        let a=self.attempt(ticket)?;
        a.stop.request_stop();
        a.retire(Fault::Cancelled);
        Ok(())
    }
    pub fn receipt(&mut self,ticket:&CatalogTicket)->Result<CatalogReceipt> {
        let a=self.attempt(ticket)?;
        if a.phase!=Phase::Terminal { let _=a.live(&mut ||false); }
        Ok(a.receipt(a.status()))
    }

    /// Final list is withheld until the SAME original child supplies clean
    /// modeled terminal observations. Current route correlation is an
    /// additional negative fence, not positive owner proof. The native owner
    /// must check generation, physical binding and the atomic Stop/handoff
    /// while holding its actual publication fence; never retain a candidate
    /// for later publication after rebind.
    pub fn take_outcome(&mut self,ticket:&CatalogTicket,current_route_generation:u64,
        cancel_if:&mut impl FnMut()->bool)->Result<CatalogOutcome>
    {
        let a=self.attempt(ticket)?;
        if a.phase!=Phase::Terminal {
            if current_route_generation!=a.ticket.route_generation { a.retire(Fault::Stale); }
            else { let _=a.live(cancel_if); }
        }
        if a.phase==Phase::Candidate && a.custody.clean_terminal() && !a.stop.claim_final() {
            a.retire(Fault::Cancelled);
        }
        let status=if a.phase==Phase::Candidate && a.custody.clean_terminal() {
            Status::Completed
        } else if a.phase==Phase::Terminal {
            if !a.custody.safe_release() { return Err(Fault::Quarantined); }
            a.status()
        } else { return Err(Fault::Busy); };
        let mut a=self.active.take().ok_or(Fault::Stale)?;
        let result=if status==Status::Completed { a.candidate.take() } else { None };
        if status==Status::Completed && result.is_none() { return Err(Fault::Phase); }
        Ok(CatalogOutcome{receipt:a.receipt(status),result})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    fn begin()->(CatalogSlot,CatalogTicket,StopSignal) {
        let mut slot=CatalogSlot::new();
        let (ticket,stop)=slot.begin(7).unwrap();
        (slot,ticket,stop)
    }
    fn frame(tag:u8,value:Value)->Vec<u8> { wire::encode(tag,&value).unwrap() }
    fn raw(tag:u8,body:&[u8])->Vec<u8> {
        let mut v=((body.len()+1) as u32).to_be_bytes().to_vec();
        v.push(tag);v.extend_from_slice(body);v
    }
    fn ready(t:&CatalogTicket)->Vec<u8> {
        frame(0x81,json!({"lease_id":t.lease_id(),"protocol":cw::PROTOCOL}))
    }
    fn ack(t:&CatalogTicket,tag:u8)->Vec<u8> {
        frame(tag,json!({"lease_id":t.lease_id(),"generation":t.generation()}))
    }
    fn models(t:&CatalogTicket,ids:Value)->Vec<u8> {
        frame(0x86,json!({"lease_id":t.lease_id(),"generation":t.generation(),"models":ids}))
    }
    fn start(slot:&mut CatalogSlot,t:&CatalogTicket)->CatalogChildTicket {
        let c=slot.begin_launch(t,&mut ||false).unwrap();
        slot.observe_child(t,&c,ChildObservation::Created).unwrap();
        c
    }
    fn write(slot:&mut CatalogSlot,t:&CatalogTicket,k:CatalogWriteKind)->CatalogPayload {
        let o=slot.begin_write(t,&mut ||false).unwrap();
        assert_eq!(o.kind(),k);
        let (wt,p)=o.into_parts();
        slot.complete_write(t,&wt).unwrap();
        p
    }
    fn through_config(slot:&mut CatalogSlot,t:&CatalogTicket)->CatalogChildTicket {
        let c=start(slot,t);
        let CatalogPayload::Frame(hello)=write(slot,t,CatalogWriteKind::Hello) else { panic!() };
        assert_eq!(hello[4],wire::HELLO);
        assert_eq!(serde_json::from_slice::<Value>(&hello[5..]).unwrap(),
            json!({"protocol":cw::PROTOCOL,"lease_id":t.lease_id()}));
        assert_eq!(slot.ingest(t,&ready(t),&mut ||false),Ok(CatalogProgress::NextWrite));
        assert!(matches!(write(slot,t,CatalogWriteKind::Configure),CatalogPayload::HostConfigure));
        assert_eq!(slot.ingest(t,&ack(t,0x82),&mut ||false),Ok(CatalogProgress::NextWrite));
        c
    }
    fn handshake(slot:&mut CatalogSlot,t:&CatalogTicket)->CatalogChildTicket {
        let c=through_config(slot,t);
        assert!(matches!(write(slot,t,CatalogWriteKind::Secret),CatalogPayload::HostSecret));
        assert_eq!(slot.ingest(t,&ack(t,0x83),&mut ||false),Ok(CatalogProgress::AwaitModels));
        assert!(matches!(slot.begin_write(t,&mut ||false),Err(Fault::Phase)));
        c
    }
    fn clean(slot:&mut CatalogSlot,t:&CatalogTicket,c:&CatalogChildTicket) {
        for e in [ChildObservation::NaturalExit(0),ChildObservation::StdoutEof,ChildObservation::StderrEofEmpty] {
            slot.observe_child(t,c,e).unwrap();
        }
    }
    fn forced(slot:&mut CatalogSlot,t:&CatalogTicket,c:&CatalogChildTicket)->CatalogReceipt {
        slot.observe_child(t,c,ChildObservation::ReapedAfterStopAndPipesClosed).unwrap();
        let (r,result)=slot.take_outcome(t,7,&mut ||false).unwrap().into_parts();
        assert!(result.is_none());
        r
    }

    #[test]
    fn catalog_admission_zero_busy_saturation_and_no_response_payload() {
        let mut slot=CatalogSlot::new();
        assert!(matches!(slot.begin(0),Err(Fault::InvalidInput)));
        let (t,_)=slot.begin(7).unwrap();
        assert_eq!(t.route_generation(),7);
        assert_eq!(slot.receipt(&t).unwrap().status(),Status::Prepared);
        assert!(matches!(slot.begin(8),Err(Fault::Busy)));
        slot.stop(&t).unwrap();
        assert!(slot.take_outcome(&t,7,&mut ||false).unwrap().into_parts().1.is_none());
        slot.last_generation=u64::MAX;
        assert!(matches!(slot.begin(7),Err(Fault::Exhausted)));
        assert!(slot.active.is_none());
    }

    #[test]
    fn catalog_exact_ordered_case_sensitive_ids_require_clean_original_terminal() {
        let (mut s,t,_)=begin();
        let c=handshake(&mut s,&t);
        assert_eq!(s.ingest(&t,&models(&t,json!(["fixture/Z","Fixture/Z","gpt-test:preview@local"])),&mut ||false),
            Ok(CatalogProgress::CandidateHeld));
        let pending=s.receipt(&t).unwrap();
        assert_eq!((pending.outbound_started(),pending.outbound_completed()),(3,3));
        assert!(pending.possibly_requested_catalog());
        assert!(matches!(s.take_outcome(&t,7,&mut ||false),Err(Fault::Busy)));
        s.observe_child(&t,&c,ChildObservation::NaturalExit(0)).unwrap();
        s.observe_child(&t,&c,ChildObservation::StdoutEof).unwrap();
        assert!(matches!(s.take_outcome(&t,7,&mut ||false),Err(Fault::Busy)));
        s.observe_child(&t,&c,ChildObservation::StderrEofEmpty).unwrap();
        let (r,list)=s.take_outcome(&t,7,&mut ||false).unwrap().into_parts();
        let list=list.unwrap();
        assert_eq!(r.status(),Status::Completed);
        assert_eq!(list.route_generation(),7);
        assert_eq!(list.ids(),&["fixture/Z","Fixture/Z","gpt-test:preview@local"]);
        assert!(matches!(s.receipt(&t),Err(Fault::Stale)));
    }

    #[test]
    fn catalog_explicit_empty_success_is_not_worker_rejection_or_missing() {
        let (mut s,t,_)=begin();
        let c=handshake(&mut s,&t);
        s.ingest(&t,&models(&t,json!([])),&mut ||false).unwrap();
        clean(&mut s,&t,&c);
        let (r,list)=s.take_outcome(&t,7,&mut ||false).unwrap().into_parts();
        assert_eq!(r.status(),Status::Completed);
        assert!(list.unwrap().ids().is_empty());
        let (t,_)=s.begin(7).unwrap();
        let c=handshake(&mut s,&t);
        assert_eq!(s.ingest(&t,&frame(0xff,json!({"code":"PROVIDER_UNAUTHORIZED"})),&mut ||false),Err(Fault::WorkerRejected));
        let r=forced(&mut s,&t,&c);
        assert_eq!(r.fault(),Some(Fault::WorkerRejected));
        assert_eq!(r.status(),Status::Unconfirmed);
    }

    #[test]
    fn catalog_closed_models_shape_and_frame_length_fail_without_list() {
        for k in 0..7 {
            let (mut s,t,_)=begin();
            let c=handshake(&mut s,&t);
            let bad=match k {
                0=>raw(0x86,format!(r#"{{"lease_id":"{}","generation":{},"models":[],"models":[]}}"#,t.lease_id(),t.generation()).as_bytes()),
                1=>frame(0x86,json!([t.lease_id(),t.generation(),[]])),
                2=>frame(0x86,json!({"lease_id":t.lease_id(),"generation":t.generation(),"models":[],"reasoning":"high"})),
                3=>frame(0x86,json!({"lease_id":t.lease_id(),"generation":t.generation(),"models":{}})),
                4=>frame(0x86,json!({"lease_id":t.lease_id(),"generation":t.generation()})),
                5=>{let mut x=models(&t,json!([]));x.push(0);x},
                _=>vec![0;super::super::MAX_FRAME+6],
            };
            assert_eq!(s.ingest(&t,&bad,&mut ||false),Err(Fault::Wire));
            assert_eq!(forced(&mut s,&t,&c).fault(),Some(Fault::Wire));
        }
    }

    #[test]
    fn catalog_list_bound_and_id_validation_are_closed_and_all_or_nothing() {
        for ids in [json!(["ok","ok"]),json!(["ok","bad space"]),json!(["ok",""]),
            json!(["ok","x".repeat(129)]),json!(["ok",12]),
            json!((0..257).map(|n|format!("m{n}")).collect::<Vec<_>>())] {
            let (mut s,t,_)=begin();
            let c=handshake(&mut s,&t);
            assert_eq!(s.ingest(&t,&models(&t,ids),&mut ||false),Err(Fault::Wire));
            assert_eq!(forced(&mut s,&t,&c).fault(),Some(Fault::Wire));
        }
        let (mut s,t,_)=begin();
        let c=handshake(&mut s,&t);
        let expected=(0..256).map(|n|format!("m{n}")).collect::<Vec<_>>();
        s.ingest(&t,&models(&t,json!(&expected)),&mut ||false).unwrap();
        clean(&mut s,&t,&c);
        assert_eq!(s.take_outcome(&t,7,&mut ||false).unwrap().into_parts().1.unwrap().ids(),expected.as_slice());
    }

    #[test]
    fn catalog_cross_protocol_and_early_or_foreign_messages_retire() {
        let (mut s,t,_)=begin();
        let c=start(&mut s,&t);
        write(&mut s,&t,CatalogWriteKind::Hello);
        assert_eq!(s.ingest(&t,&frame(0x81,json!({"lease_id":t.lease_id(),"protocol":"dreaming-owned-responses/1"})),&mut ||false),Err(Fault::Wire));
        forced(&mut s,&t,&c);
        for k in 0..5 {
            let (mut s,t,_)=begin();
            let c=handshake(&mut s,&t);
            let bad=match k {
                0=>frame(0x84,json!({})),
                1=>frame(0x85,json!({})),
                2=>frame(0x86,json!({"lease_id":"wrong","generation":t.generation(),"models":[]})),
                3=>frame(0x86,json!({"lease_id":t.lease_id(),"generation":t.generation()+1,"models":[]})),
                _=>ack(&t,0x83),
            };
            assert_eq!(s.ingest(&t,&bad,&mut ||false),Err(Fault::Wire));
            forced(&mut s,&t,&c);
        }
        for k in 0..3 {
            let (mut s,t,_)=begin();
            let c=start(&mut s,&t);
            write(&mut s,&t,CatalogWriteKind::Hello);
            if k==0 {
                assert_eq!(s.ingest(&t,&frame(0x81,json!({"protocol":cw::PROTOCOL,"lease_id":"wrong"})),&mut ||false),Err(Fault::Wire));
            } else {
                s.ingest(&t,&ready(&t),&mut ||false).unwrap();
                write(&mut s,&t,CatalogWriteKind::Configure);
                if k==1 {
                    assert_eq!(s.ingest(&t,&frame(0x82,json!({"lease_id":t.lease_id(),"generation":t.generation()+1})),&mut ||false),Err(Fault::Wire));
                } else {
                    s.ingest(&t,&ack(&t,0x82),&mut ||false).unwrap();
                    write(&mut s,&t,CatalogWriteKind::Secret);
                    assert_eq!(s.ingest(&t,&frame(0x83,json!({"lease_id":"wrong","generation":t.generation()})),&mut ||false),Err(Fault::Wire));
                }
            }
            forced(&mut s,&t,&c);
        }
        let (mut s,t,_)=begin();
        let c=through_config(&mut s,&t);
        write(&mut s,&t,CatalogWriteKind::Secret);
        assert_eq!(s.ingest(&t,&models(&t,json!([])),&mut ||false),Err(Fault::Wire));
        forced(&mut s,&t,&c);
    }

    #[test]
    fn catalog_old_ticket_child_write_and_stop_cannot_touch_next_attempt() {
        let (mut s,a,old_stop)=begin();
        let old_child=start(&mut s,&a);
        let (old_w,_)=s.begin_write(&a,&mut ||false).unwrap().into_parts();
        s.fail_write(&a,&old_w).unwrap();
        forced(&mut s,&a,&old_child);
        let (b,_)=s.begin(7).unwrap();
        assert_eq!(b.generation(),a.generation()+1);
        let child=start(&mut s,&b);
        let (w,_)=s.begin_write(&b,&mut ||false).unwrap().into_parts();
        old_stop.request_stop();
        assert!(matches!(s.receipt(&a),Err(Fault::Stale)));
        assert_eq!(s.complete_write(&b,&old_w),Err(Fault::Stale));
        assert_eq!(s.observe_child(&b,&old_child,ChildObservation::StdoutEof),Err(Fault::Stale));
        let r=s.receipt(&b).unwrap();
        assert_eq!((r.status(),r.outbound_started(),r.outbound_completed()),(Status::Running,1,0));
        s.complete_write(&b,&w).unwrap();
        assert_eq!(s.ingest(&b,&ready(&b),&mut ||false),Ok(CatalogProgress::NextWrite));
        s.stop(&b).unwrap();
        forced(&mut s,&b,&child);
    }

    #[test]
    fn catalog_stop_during_launch_requires_original_absence_or_reap() {
        for created in [false,true] {
            let (mut s,t,signal)=begin();
            let c=s.begin_launch(&t,&mut ||false).unwrap();
            signal.request_stop();
            assert!(matches!(s.take_outcome(&t,7,&mut ||false),Err(Fault::Quarantined)));
            s.observe_child(&t,&c,if created {ChildObservation::Created} else {ChildObservation::NotCreated}).unwrap();
            if created {
                assert!(matches!(s.take_outcome(&t,7,&mut ||false),Err(Fault::Quarantined)));
                assert!(matches!(s.begin(7),Err(Fault::Busy)));
                assert_eq!(forced(&mut s,&t,&c).status(),Status::StoppedLocally);
            } else {
                let (r,m)=s.take_outcome(&t,7,&mut ||false).unwrap().into_parts();
                assert_eq!(r.status(),Status::StoppedLocally);
                assert!(m.is_none());
            }
        }
    }

    #[test]
    fn catalog_stop_during_decode_or_after_candidate_never_publishes() {
        let (mut s,t,_)=begin();
        let c=handshake(&mut s,&t);
        let mut checks=0;
        assert_eq!(s.ingest(&t,&models(&t,json!(["m"])),&mut ||{checks+=1;checks==2}),Err(Fault::Cancelled));
        assert_eq!(forced(&mut s,&t,&c).status(),Status::StoppedLocally);
        let (t,signal)=s.begin(7).unwrap();
        let c=handshake(&mut s,&t);
        s.ingest(&t,&models(&t,json!(["m"])),&mut ||false).unwrap();
        clean(&mut s,&t,&c);
        signal.request_stop();
        let (r,m)=s.take_outcome(&t,7,&mut ||false).unwrap().into_parts();
        assert_eq!(r.status(),Status::StoppedLocally);
        assert!(m.is_none());
    }

    #[test]
    fn catalog_failed_secret_marker_write_is_uncertain_no_retry() {
        let (mut s,t,_)=begin();
        let c=through_config(&mut s,&t);
        let (w,p)=s.begin_write(&t,&mut ||false).unwrap().into_parts();
        assert!(matches!(p,CatalogPayload::HostSecret));
        s.fail_write(&t,&w).unwrap();
        assert!(matches!(s.begin_write(&t,&mut ||false),Err(Fault::TransportUnconfirmed)));
        let r=s.receipt(&t).unwrap();
        assert!(r.possibly_requested_catalog());
        assert_eq!((r.outbound_started(),r.outbound_completed()),(3,2));
        assert!(matches!(s.take_outcome(&t,7,&mut ||false),Err(Fault::Quarantined)));
        assert_eq!(forced(&mut s,&t,&c).fault(),Some(Fault::TransportUnconfirmed));
    }

    #[test]
    fn catalog_trailing_output_and_unclean_terminal_cannot_publish() {
        for k in 0..5 {
            let (mut s,t,_)=begin();
            let c=handshake(&mut s,&t);
            s.ingest(&t,&models(&t,json!(["m"])),&mut ||false).unwrap();
            match k {
                0=>{
                    assert_eq!(s.ingest(&t,&models(&t,json!(["other"])),&mut ||false),Err(Fault::ExtraOutput));
                    assert_eq!(forced(&mut s,&t,&c).fault(),Some(Fault::ExtraOutput));
                }
                1=>{
                    s.observe_child(&t,&c,ChildObservation::NaturalExit(0)).unwrap();
                    s.observe_child(&t,&c,ChildObservation::StdoutEof).unwrap();
                    assert!(matches!(s.take_outcome(&t,7,&mut ||false),Err(Fault::Busy)));
                    s.observe_child(&t,&c,ChildObservation::OwnedPipesClosed).unwrap();
                    let (r,m)=s.take_outcome(&t,7,&mut ||false).unwrap().into_parts();
                    assert_eq!(r.fault(),Some(Fault::TransportUnconfirmed));assert!(m.is_none());
                }
                2=>{
                    s.observe_child(&t,&c,ChildObservation::NaturalExit(1)).unwrap();
                    s.observe_child(&t,&c,ChildObservation::StdoutEof).unwrap();
                    s.observe_child(&t,&c,ChildObservation::StderrEofEmpty).unwrap();
                    let (r,m)=s.take_outcome(&t,7,&mut ||false).unwrap().into_parts();
                    assert_eq!(r.fault(),Some(Fault::Child));assert!(m.is_none());
                }
                3=>{
                    s.observe_child(&t,&c,ChildObservation::StderrBytes).unwrap();
                    assert_eq!(forced(&mut s,&t,&c).fault(),Some(Fault::TransportUnconfirmed));
                }
                _=>{
                    clean(&mut s,&t,&c);
                    assert_eq!(s.ingest(&t,&ready(&t),&mut ||false),Err(Fault::ExtraOutput));
                    let (r,m)=s.take_outcome(&t,7,&mut ||false).unwrap().into_parts();
                    assert_eq!(r.fault(),Some(Fault::ExtraOutput));assert!(m.is_none());
                }
            }
        }
    }

    #[test]
    fn catalog_route_generation_change_and_deadline_fence_after_models() {
        let (mut s,t,_)=begin();
        let c=handshake(&mut s,&t);
        s.ingest(&t,&models(&t,json!(["m"])),&mut ||false).unwrap();
        clean(&mut s,&t,&c);
        let (r,m)=s.take_outcome(&t,8,&mut ||false).unwrap().into_parts();
        assert_eq!(r.fault(),Some(Fault::Stale));
        assert_eq!(r.status(),Status::Unconfirmed);assert!(m.is_none());
        let (t,_)=s.begin(7).unwrap();
        let c=handshake(&mut s,&t);
        s.ingest(&t,&models(&t,json!(["m"])),&mut ||false).unwrap();
        s.active.as_mut().unwrap().deadline=Instant::now();
        assert_eq!(s.remaining(&t),Err(Fault::Deadline));
        assert_eq!(forced(&mut s,&t,&c).fault(),Some(Fault::Deadline));
    }
}
