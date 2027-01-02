//! One explicit owner enrollment lifetime for an ordinary Direct chat.
//! No memory body, automatic capture, provider call, prompt, new grant or
//! current-recipient claim. A live completed row is not durable evidence:
//! the existing terminal finish path can return after a failed persistence.
use super::{fork_draft,Chat,History,Host,Thread,Provider};
use crate::service::Service;
use axum::{body::{Body,Bytes},extract::State,http::{header,HeaderMap,StatusCode},response::Response};
use dreaming_store::{agent_enrollment::{DirectWitness,Enrollment,Stamp},Error};
use dreaming_ui_contract::agent_enrollment::{
    parse_workspace_revision,Identity,Inspection,Query,Relation,Reply,Selection,
    MAX_REQUEST_BYTES,MAX_RESPONSE_BYTES,
};
pub(crate) use dreaming_ui_contract::agent_enrollment::ROUTE;
use std::{path::Path,sync::{atomic::{AtomicBool,Ordering},Arc,Mutex}};
use tokio::sync::{Semaphore,watch};

#[derive(Clone,PartialEq,Eq)]
pub(super) struct Scope {
    pub(super) project:String,
    pub(super) revision:u64,
    pub(super) physical:String,
}

enum Purpose {
    Enroll{selection:Selection,witness:DirectWitness},
    Revoke(Identity),
}
struct Ticket {
    id:String,
    scope:Scope,
    generation:u64,
    stamp:Stamp,
    purpose:Purpose,
}

/// Separate from Project Notes. One per native host, no raw credential,
/// transcript or provider session here. Short lock never nests any other
/// lock. Gate covers the worker even if the async requester disappears.
pub(super) struct Access {
    supported:AtomicBool,
    gate:Arc<Semaphore>,
    current:Mutex<Option<Ticket>>,
    #[cfg(test)]
    after_commit:Mutex<Option<Box<dyn FnOnce()+Send>>>,
    #[cfg(test)]
    after_worker:Mutex<Option<(tokio::sync::oneshot::Sender<()>,tokio::sync::oneshot::Receiver<()>)>>,
}

impl Default for Access {
    fn default()->Self {
        Self {
            supported:AtomicBool::new(false),gate:Arc::new(Semaphore::new(1)),
            current:Mutex::new(None),
            #[cfg(test)]
            after_commit:Mutex::new(None),
            #[cfg(test)]
            after_worker:Mutex::new(None),
        }
    }
}

impl Chat {
    pub(crate) fn configure_agent_enrollment(&self) {
        self.agent_enrollment.supported.store(true,Ordering::Release);
    }
    pub(crate) fn agent_enrollment_supported(&self)->bool {
        self.agent_enrollment.supported.load(Ordering::Acquire)
    }
    pub(super) fn retire_agent_enrollment(&self) {
        if let Ok(mut slot)=self.agent_enrollment.current.lock() { *slot=None; }
    }
    /// Both owner enrollment and memory routes keep this one gate through
    /// their blocking work AND final publication. Their ticket books remain
    /// separate; no other route gains permission through this gate.
    pub(super) fn enrollment_memory_gate(&self)->Arc<Semaphore> {
        self.agent_enrollment.gate.clone()
    }
    pub(super) fn enrollment_generation(&self)->Option<u64> {
        let generation=self.read_generation.load(Ordering::Relaxed);
        (generation!=u64::MAX).then_some(generation)
    }

    #[cfg(test)]
    pub(crate) fn after_agent_enrollment_commit_for_test(&self,hook:impl FnOnce()+Send+'static) {
        let mut slot=self.agent_enrollment.after_commit.lock().unwrap();
        assert!(slot.is_none());
        *slot=Some(Box::new(hook));
    }

    #[cfg(test)]
    pub(crate) fn hold_enrollment_publication_for_test(&self)
        ->(tokio::sync::oneshot::Receiver<()>,tokio::sync::oneshot::Sender<()>)
    {
        let (arrive,arrived)=tokio::sync::oneshot::channel();
        let (resume,wait)=tokio::sync::oneshot::channel();
        let mut slot=self.agent_enrollment.after_worker.lock().unwrap();
        assert!(slot.is_none());
        *slot=Some((arrive,wait));
        (arrived,resume)
    }

    #[cfg(test)]
    async fn enrollment_after_worker_for_test(&self) {
        let hook=self.agent_enrollment.after_worker.lock().unwrap().take();
        if let Some((arrive,wait))=hook {
            let _=arrive.send(());
            let _=wait.await;
        }
    }

    #[cfg(test)]
    fn agent_enrollment_committed_for_test(&self) {
        let hook=self.agent_enrollment.after_commit.lock().unwrap().take();
        if let Some(hook)=hook { hook(); }
    }
}

fn private(host:&Host)->bool {
    host.origin==crate::embedded::ORIGIN
        && host.knowledge_root.is_some() && host.native.agent_enrollment_supported()
}
pub(super) fn authorized(host:&Host,headers:&HeaderMap)->bool {
    host.pairing.lock().is_ok_and(|p|p.authorized(headers))
}
pub(super) fn status(error:Error)->StatusCode {
    match error {
        Error::Conflict=>StatusCode::CONFLICT,
        Error::Invalid|Error::Rejected(_)=>StatusCode::UNPROCESSABLE_ENTITY,
        _=>StatusCode::INTERNAL_SERVER_ERROR,
    }
}
fn request(bytes:&[u8])->Result<Query,StatusCode> {
    if bytes.len()>MAX_REQUEST_BYTES {return Err(StatusCode::PAYLOAD_TOO_LARGE);}
    if bytes.iter().find(|b|!b.is_ascii_whitespace())!=Some(&b'{') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let query:Query=serde_json::from_slice(bytes).map_err(|_|StatusCode::BAD_REQUEST)?;
    if !query.valid() {return Err(StatusCode::UNPROCESSABLE_ENTITY);}
    Ok(query)
}

pub(super) fn current(host:&Host,service:&Service,headers:&HeaderMap,project:&str,revision:u64,generation:u64)
    ->Result<Scope,StatusCode>
{
    if !private(host) {return Err(StatusCode::FORBIDDEN);}
    if !authorized(host,headers) {return Err(StatusCode::UNAUTHORIZED);}
    // The existing Store revision method is a neutral scalar read; no
    // Project Notes ticket, scope, marker or authorization is consulted.
    if host.native.enrollment_generation()!=Some(generation) || host.native.project!=project
        || service.id!=project || host.native.cwd!=Path::new(&service.path)
        || *host.revisions.borrow()!=revision
        || service.store.project_notes_workspace_revision().map_err(status)?!=revision
    {
        return Err(StatusCode::CONFLICT);
    }
    let pinned=host.knowledge_root.as_deref().ok_or(StatusCode::FORBIDDEN)?;
    let physical=crate::embedded::owner_rules::identity(Path::new(&service.path),pinned)
        .map_err(|_|StatusCode::CONFLICT)?;
    Ok(Scope{project:project.to_owned(),revision,physical})
}

fn positive_thread<'a>(history:&'a History,selection:&Selection)->Option<&'a Thread> {
    if !selection.valid() || history.threads.len()>256 {return None;}
    let mut matches=history.threads.iter().filter(|t|t.id==selection.thread_id);
    let thread=matches.next()?;
    if matches.next().is_some()
        || thread.turn_id!=selection.turn_id || thread.archive_revision!=selection.archive_revision
        || history.threads.iter().filter(|t|t.turn_id==selection.turn_id).take(2).count()!=1
        || thread.provider!=Provider::Codex
        || !fork_draft::ordinary_settled(history,thread)
        || !fork_draft::known_owner_history(history,thread)
        || thread.reported_plan.is_some() || thread.retry_reported
        || thread.direct_tip.is_none()
        || !thread.session.as_deref().is_some_and(|s|
            s.len()<=4096 && !s.trim().is_empty() && !s.chars().any(char::is_control))
    {
        return None;
    }
    Some(thread)
}

fn selected_receipts_equal(live:&History,durable:&History,id:&str)->bool {
    let count=|h:&History|h.selections.values().filter(|v|v.as_str()==id).count();
    count(live)==count(durable) && live.selections.iter().filter(|(_,v)|v.as_str()==id)
        .all(|(key,value)|durable.selections.get(key)==Some(value)
            && live.receipts.get(key)==durable.receipts.get(key))
}

fn same_selected(live:&Thread,durable:&Thread)->bool {
    // Only the selected row. Both sides passed all finite eligibility gates.
    // Compare exact safe metadata, private session/tip, and actual message
    // rows without copying a transcript or relying on count alone.
    live.id==durable.id && live.turn_id==durable.turn_id
        && live.archive_revision==durable.archive_revision
        && live.title==durable.title && live.title_revision==durable.title_revision
        && live.pinned==durable.pinned && live.pin_revision==durable.pin_revision
        && live.model==durable.model && live.effort==durable.effort
        && live.start_model==durable.start_model
        && live.session==durable.session && live.direct_tip==durable.direct_tip
        && live.messages.len()==durable.messages.len()
        && live.messages.iter().zip(&durable.messages).all(|(a,b)|
            a.role==b.role && a.at_ms==b.at_ms && a.text.as_str()==b.text.as_str())
}

// Called only by one deliberate Inspect/Enroll under History→Service.
// A missing, malformed, oversized, uncommitted or contradictory durable
// snapshot cannot be converted into a new enrollment. Never write it back.
pub(super) fn verified_witness(service:&Service,live:&History,selection:&Selection)->Option<DirectWitness> {
    let live_thread=positive_thread(live,selection)?;
    let durable:History=service.store.agent_enrollment_chat_read().ok()?;
    let durable_thread=positive_thread(&durable,selection)?;
    if !same_selected(live_thread,durable_thread)
        || !selected_receipts_equal(live,&durable,&selection.thread_id)
    {
        return None;
    }
    let tip=live_thread.direct_tip?;
    // Historical origin only. The private DirectTip is a transport proof,
    // not an agent identity, session credential, or fresh provider receipt.
    let digest=dreaming_slp::sha256(&serde_json::to_vec(&(
        "dreaming-owner-direct-enrollment-origin-tip-v1",
        &selection.thread_id,&selection.turn_id,tip
    )).ok()?);
    DirectWitness::new(&selection.thread_id,&selection.turn_id,&digest,selection.archive_revision).ok()
}

pub(super) fn identity(active:&Enrollment)->Identity {
    Identity{agent_id:active.agent_id().to_owned(),lifetime_id:active.lifetime_id().to_owned()}
}

fn retire(chat:&Chat)->Result<(),StatusCode> {
    *chat.agent_enrollment.current.try_lock().map_err(|_|StatusCode::CONFLICT)?=None;
    Ok(())
}
fn retire_attempt(chat:&Chat,id:Option<&str>) {
    let Some(id)=id else {return;};
    if let Ok(mut slot)=chat.agent_enrollment.current.lock() {
        if slot.as_ref().is_some_and(|t|t.id==id) { *slot=None; }
    }
}
fn take(chat:&Chat,scope:&Scope,generation:u64,id:&str)->Result<Ticket,StatusCode> {
    let mut slot=chat.agent_enrollment.current.try_lock().map_err(|_|StatusCode::CONFLICT)?;
    if chat.enrollment_generation()!=Some(generation)
        || !slot.as_ref().is_some_and(|t|t.id==id && &t.scope==scope && t.generation==generation)
    {
        return Err(StatusCode::CONFLICT);
    }
    slot.take().ok_or(StatusCode::CONFLICT)
}

struct Dispatch {
    bytes:Vec<u8>,
    generation:u64,
    revision:u64,
    // Conservative late-publication veto only; not proof of a persisted
    // chat or continuing provider identity. Actual actions recheck above.
    hints:watch::Receiver<()>,
}

fn checked(host:&Host,headers:&HeaderMap,query:Query)->Result<Dispatch,StatusCode> {
    // Existing native edits/terminal persistence take History then Service.
    // Hold both across admission, exact durable proof, CAS and postcheck.
    // No provider launch, callback or await while holding either lock.
    let history=host.native.state.try_lock().map_err(|_|StatusCode::CONFLICT)?;
    let mut service=host.service.try_lock().map_err(|_|StatusCode::CONFLICT)?;
    let generation=host.native.enrollment_generation().ok_or(StatusCode::CONFLICT)?;
    let revision=parse_workspace_revision(query.expected_revision()).ok_or(StatusCode::BAD_REQUEST)?;
    let scope=current(host,&service,headers,query.project_id(),revision,generation)?;
    let project=scope.project.clone();
    let rev=revision.to_string();
    let mut issued=None;
    let reply=match query {
        Query::Inspect{selection,..}=>{
            // Every admitted explicit Inspect supersedes the old book.
            retire(&host.native)?;
            let snapshot=service.store.agent_enrollment_read(&scope.physical).map_err(status)?;
            let epoch=snapshot.stamp.epoch();
            let inspection=if let Some(active)=snapshot.active {
                let enrollment=identity(&active);
                // Owner can request revocation without eligibility. If stored
                // private memories exist, Store requires their separate explicit
                // confirmation; this original action cannot delete them.
                let selected=selection.as_ref().is_some_and(|s|
                    active.witness().thread_id()==s.thread_id.as_str()
                    && active.witness().archive_revision()==s.archive_revision
                    && verified_witness(&service,&history,s).is_some());
                let relation=if selected {Relation::Selected} else {Relation::OtherOrUnavailable};
                let id=crate::key().map_err(status)?;
                issued=Some(Ticket{id:id.clone(),scope:scope.clone(),generation,
                    stamp:snapshot.stamp,purpose:Purpose::Revoke(enrollment.clone())});
                Inspection::Enrolled{enrollment,relation,ticket:id}
            } else if let Some((selected,witness))=selection.as_ref()
                .filter(|_|epoch.checked_add(2).is_some())
                .and_then(|s|verified_witness(&service,&history,s).map(|w|(s,w)))
            {
                let id=crate::key().map_err(status)?;
                issued=Some(Ticket{id:id.clone(),scope:scope.clone(),generation,
                    stamp:snapshot.stamp,purpose:Purpose::Enroll{selection:selected.clone(),witness}});
                Inspection::Eligible{ticket:id}
            } else {
                Inspection::Unavailable
            };
            Reply::Inspect{project_id:project,revision:rev,enrollment_epoch:epoch.to_string(),
                selection,inspection}
        }
        Query::Enroll{selection,ticket:id,..}=>{
            // Consume before checking the new proof or mutating storage.
            // Even an uncertain outcome cannot reuse this presentation.
            let ticket=take(&host.native,&scope,generation,&id)?;
            let Purpose::Enroll{selection:prior,witness}=ticket.purpose else {
                return Err(StatusCode::CONFLICT);
            };
            if prior!=selection || verified_witness(&service,&history,&selection)!=Some(witness.clone()) {
                return Err(StatusCode::CONFLICT);
            }
            // Recheck exact physical/project/session after the bounded
            // decode and immediately before the real Store CAS.
            if current(host,&service,headers,&scope.project,revision,generation)?!=scope {
                return Err(StatusCode::CONFLICT);
            }
            host.native.retire_enrollment_memory_presentations();
            let receipt=service.store.agent_enroll(&scope.physical,&ticket.stamp,&witness).map_err(status)?;
            let active=receipt.active.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
            if active.witness()!=&witness || ticket.stamp.epoch().checked_add(1)!=Some(receipt.stamp.epoch()) {
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
            Reply::Enroll{project_id:project,revision:rev,enrollment_epoch:receipt.stamp.epoch().to_string(),
                selection,enrollment:identity(&active),ticket:id}
        }
        Query::Revoke{enrollment,ticket:id,..}=>{
            let ticket=take(&host.native,&scope,generation,&id)?;
            let Purpose::Revoke(prior)=ticket.purpose else {return Err(StatusCode::CONFLICT);};
            if prior!=enrollment {return Err(StatusCode::CONFLICT);}
            if current(host,&service,headers,&scope.project,revision,generation)?!=scope {
                return Err(StatusCode::CONFLICT);
            }
            host.native.retire_enrollment_memory_presentations();
            let receipt=service.store.agent_enrollment_revoke(&scope.physical,&ticket.stamp).map_err(status)?;
            if receipt.active.is_some() || ticket.stamp.epoch().checked_add(1)!=Some(receipt.stamp.epoch()) {
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
            Reply::Revoke{project_id:project,revision:rev,enrollment_epoch:receipt.stamp.epoch().to_string(),
                enrollment,ticket:id}
        }
    };
    #[cfg(test)]
    if matches!(&reply,Reply::Enroll{..}|Reply::Revoke{..}) {
        host.native.agent_enrollment_committed_for_test();
    }
    if !reply.valid() {return Err(StatusCode::INTERNAL_SERVER_ERROR);}
    let bytes=serde_json::to_vec(&reply).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    if bytes.len()>MAX_RESPONSE_BYTES {return Err(StatusCode::INTERNAL_SERVER_ERROR);}
    if current(host,&service,headers,&scope.project,revision,generation)?!=scope {
        return Err(StatusCode::CONFLICT);
    }
    if let Some(issued)=issued {
        let mut slot=host.native.agent_enrollment.current.try_lock().map_err(|_|StatusCode::CONFLICT)?;
        if host.native.enrollment_generation()!=Some(generation) {return Err(StatusCode::CONFLICT);}
        *slot=Some(issued);
    }
    Ok(Dispatch{bytes,generation,revision,hints:host.native.changes.subscribe()})
}

pub(crate) async fn operate(State(host):State<Host>,headers:HeaderMap,body:Bytes)->Response {
    if !private(&host) {return crate::problem(StatusCode::FORBIDDEN);}
    if crate::unique(&headers,header::CONTENT_TYPE)!=Some("application/json") {
        return crate::problem(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let query=match request(&body) {Ok(v)=>v,Err(e)=>return crate::problem(e)};
    let Ok(permit)=host.native.enrollment_memory_gate().try_acquire_owned() else {
        return crate::problem(StatusCode::TOO_MANY_REQUESTS);
    };
    let attempted=match &query {
        Query::Inspect{..}=>None,
        Query::Enroll{ticket,..}|Query::Revoke{ticket,..}=>Some(ticket.clone()),
    };
    let headers=Arc::new(headers);
    let worker_headers=headers.clone();
    let worker_host=host.clone();
    let result=tokio::task::spawn_blocking(move || {
        let result=checked(&worker_host,&worker_headers,query);
        (result,permit)
    }).await;
    #[cfg(test)]
    host.native.enrollment_after_worker_for_test().await;
    // Existing private Embedded rotation lease encloses this response. Do
    // not replay on late original-cookie expiry or a changed accepted scope.
    if !authorized(&host,&headers) {
        host.native.retire_enrollment_memory_presentations();
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    match result {
        Ok((Ok(result),_permit))=>{
            if host.native.enrollment_generation()!=Some(result.generation)
                || *host.revisions.borrow()!=result.revision
                || result.hints.has_changed().unwrap_or(true)
            {
                host.native.retire_agent_enrollment();
                return crate::problem(StatusCode::CONFLICT);
            }
            let mut response=Response::new(Body::from(result.bytes));
            response.headers_mut().insert(header::CONTENT_TYPE,header::HeaderValue::from_static("application/json"));
            response.headers_mut().insert(header::CACHE_CONTROL,header::HeaderValue::from_static("no-store"));
            response
        }
        Ok((Err(e),_permit))=>{
            retire_attempt(&host.native,attempted.as_deref());
            crate::problem(e)
        }
        Err(_)=>{
            host.native.retire_agent_enrollment();
            crate::problem(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

#[cfg(test)]
pub(crate) fn enrollment_fixture_history()->serde_json::Value {
    // Synthetic private history for real Store/host admission. No provider is
    // started or represented as actually tested in this source fixture.
    let id="a".repeat(64);
    let tip=dreaming_providers::process::DirectTip::observed("fixture-private-session","fixture-provider-turn").unwrap();
    serde_json::json!({
        "threads":[{
            "id":id,"provider":"codex","title":"fixture-only owner chat","turnId":"b".repeat(64),
            "status":"completed","stopping":false,"session":"fixture-private-session",
            "directTip":tip,"archiveRevision":4,
            "messages":[{"role":"user","text":"fixture private owner prompt","at_ms":1},
                {"role":"assistant","text":"fixture private answer","at_ms":2}]
        }],
        "receipts":{"fixture-owner-send":dreaming_slp::sha256(b"fixture native owner send")},
        "selections":{"fixture-owner-send":id}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection()->Selection {
        Selection{thread_id:"a".repeat(64),turn_id:"b".repeat(64),archive_revision:4}
    }
    fn fixture()->(tempfile::TempDir,Service,History) {
        let dir=tempfile::tempdir().unwrap();
        let root=dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let mut service=Service::open(&dir.path().join("data"),&root).unwrap();
        let h:History=serde_json::from_value(enrollment_fixture_history()).unwrap();
        service.store.chat_write(&h).unwrap();
        (dir,service,h)
    }

    #[test]
    fn enrollment_requires_the_same_durable_selected_native_witness_not_live_completion() {
        let (_dir,mut service,live)=fixture();
        let selection=selection();
        let good=verified_witness(&service,&live,&selection).unwrap();
        assert_eq!(good.thread_id(),selection.thread_id);
        assert_eq!(good.origin_turn_id(),selection.turn_id);
        assert_eq!(good.archive_revision(),4);
        // A successful live terminal observation with failed final persist
        // cannot enroll. All variations keep the other side intact.
        for changing in 0..8 {
            let mut durable=live.clone();
            match changing {
                0=>durable.threads[0].status="running".into(),
                1=>durable.threads[0].turn_id="c".repeat(64),
                2=>durable.threads[0].archive_revision=5,
                3=>durable.threads[0].session=Some("other transport session".into()),
                4=>durable.threads[0].direct_tip=dreaming_providers::process::DirectTip::observed("different","previous"),
                5=>durable.threads[0].messages[0].text="changed owner row".to_owned().into(),
                6=>{durable.receipts.insert("fixture-owner-send".into(),dreaming_slp::sha256(b"other receipt"));},
                _=>{durable.selections.remove("fixture-owner-send");
                    durable.selections.insert("other-send".into(),selection.thread_id.clone());
                    durable.receipts.insert("other-send".into(),dreaming_slp::sha256(b"other send"));}
            }
            service.store.chat_write(&durable).unwrap();
            assert!(verified_witness(&service,&live,&selection).is_none(),"case {changing}");
        }
        service.store.chat_write(&live).unwrap();
        let restored=verified_witness(&service,&live,&selection).unwrap();
        assert!(restored==good);
        let stale=Selection{archive_revision:3,..selection.clone()};
        assert!(verified_witness(&service,&live,&stale).is_none());
        assert_eq!(serde_json::to_value(service.store.agent_enrollment_chat_read::<History>().unwrap()).unwrap(),
            serde_json::to_value(&live).unwrap());
    }

    #[test]
    fn enrollment_rejects_unsupported_or_uncertain_owner_direct_history_even_when_persisted() {
        let (_dir,mut service,baseline)=fixture();
        let selection=selection();
        assert!(verified_witness(&service,&baseline,&selection).is_some());
        let mut variants=Vec::new();
        for case in 0..12 {
            let mut h=baseline.clone();
            match case {
                0=>h.threads[0].direct_tip=None,
                1=>h.threads[0].provider=Provider::Claude,
                2=>h.threads[0].mode=super::super::Mode::WorkspaceWrite,
                3=>h.threads[0].stopping=true,
                4=>h.threads[0].supervisor_for=Some("other".into()),
                5=>h.threads[0].approval=Some(super::super::Approval{id:"fixture".into(),description:"blocked".into()}),
                6=>h.threads[0].archived=true,
                7=>{h.receipts.clear();},
                8=>h.threads[0].messages[0].role="peer".into(),
                9=>{h.threads.push(h.threads[0].clone());},
                10=>{let mut duplicate=h.threads[0].clone();duplicate.id="c".repeat(64);h.threads.push(duplicate);},
                _=>{let (tx,_)=tokio::sync::mpsc::channel(1);h.active.insert(selection.turn_id.clone(),tx);}
            }
            variants.push(h);
        }
        // The actual historical resolved Relay ledger independently vetoes
        // a wrapper even when all existing native owner counts still match.
        let mut full=serde_json::to_value(&baseline).unwrap();
        full["relay"]["exchanges"]=serde_json::json!([{
            "sender":selection.thread_id,"recipient":"other","generation":1,"turn":"finished-peer",
            "offset":1,"route":null,"seq":null,"delivery":null,"done":true
        }]);
        variants.push(serde_json::from_value(full).unwrap());

        // Exact typed public persisted Pin shape, not a title/profile name
        // or arbitrary display-field inference.
        let mut pinned=serde_json::to_value(&baseline).unwrap();
        let digest=dreaming_slp::sha256(b"fixture pin");
        pinned["threads"][0]["profile"]=serde_json::json!({
            "id":"fixture-profile","version":1,"name":"fixture","manifestDigest":digest,
            "contextDigest":digest,"injection":dreaming_slp::Injection::System,"requested":[],"effective":[],
            "loadedSkills":0,"omittedOptional":0,"sent":true
        });
        variants.push(serde_json::from_value(pinned).unwrap());
        let mut routed=baseline.clone();
        routed.threads[0].cockpit_pin=Some(dreaming_cockpit::Pin{
            instance_id:"fixture-cockpit".into(),execution:dreaming_cockpit::Execution::RouterApi,
            requested:"fixture-model".into(),effective:"fixture-model".into(),reasoning:None,observed_at:1,
        });
        variants.push(routed);
        for (i,h) in variants.into_iter().enumerate() {
            service.store.chat_write(&h).unwrap();
            assert!(verified_witness(&service,&h,&selection).is_none(),"case {i}");
        }
    }

    #[test]
    fn enrollment_ticket_purpose_and_generation_never_reuse_saturated_epoch() {
        let (_dir,service,history)=fixture();
        let selection=selection();
        let witness=verified_witness(&service,&history,&selection).unwrap();
        let chat=Chat::new(&service).unwrap();
        let scope=Scope{project:service.id.clone(),revision:0,physical:dreaming_slp::sha256(b"fixture root")};
        let stamp=service.store.agent_enrollment_read(&scope.physical).unwrap().stamp;
        let id="c".repeat(64);
        *chat.agent_enrollment.current.lock().unwrap()=Some(Ticket{
            id:id.clone(),scope:scope.clone(),generation:0,stamp:stamp.clone(),
            purpose:Purpose::Enroll{selection:selection.clone(),witness:witness.clone()}
        });
        assert!(take(&chat,&scope,0,&"d".repeat(64)).is_err());
        let t=take(&chat,&scope,0,&id).unwrap();
        assert!(matches!(t.purpose,Purpose::Enroll{selection:s,witness:w} if s==selection && w==witness));
        assert!(take(&chat,&scope,0,&id).is_err());
        *chat.agent_enrollment.current.lock().unwrap()=Some(Ticket{
            id:id.clone(),scope:scope.clone(),generation:0,stamp,
            purpose:Purpose::Enroll{selection,witness}
        });
        chat.read_generation.store(u64::MAX,Ordering::Relaxed);
        assert!(chat.enrollment_generation().is_none());
        assert!(take(&chat,&scope,0,&id).is_err());
        chat.invalidate_readbacks();
        assert!(chat.agent_enrollment.current.lock().unwrap().is_none());
        assert!(chat.enrollment_generation().is_none());
    }
}
