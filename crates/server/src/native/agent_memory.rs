//! Explicit private desktop owner memory management, not recall or provider
//! context. Same native owner operation gate as enrollment through final
//! publication, separate purpose-bound ticket and no credential/body in it.
use super::{agent_enrollment as enrollment,Chat,History,Host};
use crate::service::Service;
use axum::{body::{Body,Bytes},extract::State,http::{header,HeaderMap,StatusCode},response::Response};
use dreaming_store::agent_enrollment::{
    memory::Stamp as MemoryStamp,DirectWitness,Enrollment,Stamp as EnrollmentStamp,
};
use dreaming_ui_contract::{
    agent_enrollment::{Identity,Selection},
    agent_memory::{parse_workspace_revision,Provenance,Query,Reply,Summary,MAX_REQUEST_BYTES,MAX_RESPONSE_BYTES},
};
pub(crate) use dreaming_ui_contract::agent_memory::ROUTE;
use std::sync::{atomic::{AtomicBool,Ordering},Arc,Mutex};
use tokio::sync::watch;

#[derive(Clone)]
enum Purpose {
    Manage{save:Option<(Selection,DirectWitness)>},
    Revoke{count:usize},
}
#[derive(Clone)]
struct Ticket {
    id:String,
    scope:enrollment::Scope,
    generation:u64,
    identity:Identity,
    enrollment:EnrollmentStamp,
    memory:MemoryStamp,
    purpose:Purpose,
}

/// One independent memory ticket for the actual host, but no second
/// semaphore. The existing enrollment gate serializes both routes through
/// the final outer response; neither book supplies authentication.
pub(super) struct Access {
    supported:AtomicBool,
    current:Mutex<Option<Ticket>>,
    #[cfg(test)]
    after_commit:Mutex<Option<Box<dyn FnOnce()+Send>>>,
    #[cfg(test)]
    after_worker:Mutex<Option<(tokio::sync::oneshot::Sender<()>,tokio::sync::oneshot::Receiver<()>)>>,
}
impl Default for Access {
    fn default()->Self {
        Self {
            supported:AtomicBool::new(false),current:Mutex::new(None),
            #[cfg(test)]
            after_commit:Mutex::new(None),
            #[cfg(test)]
            after_worker:Mutex::new(None),
        }
    }
}

impl Chat {
    pub(crate) fn configure_agent_memory(&self) {
        self.agent_memory.supported.store(true,Ordering::Release);
    }
    pub(crate) fn agent_memory_supported(&self)->bool {
        self.agent_memory.supported.load(Ordering::Acquire)
    }
    pub(super) fn retire_agent_memory(&self) {
        if let Ok(mut slot)=self.agent_memory.current.lock() { *slot=None; }
    }
    // Each lock is dropped before the other is acquired. Called only after
    // exact purpose admission before a related Store mutation, or on loss
    // of the original authenticated private access. Never wait on Service
    // or History from a ticket lock.
    pub(super) fn retire_enrollment_memory_presentations(&self) {
        self.retire_agent_enrollment();
        self.retire_agent_memory();
    }

    #[cfg(test)]
    pub(crate) fn after_agent_memory_commit_for_test(&self,hook:impl FnOnce()+Send+'static) {
        let mut slot=self.agent_memory.after_commit.lock().unwrap();
        assert!(slot.is_none());
        *slot=Some(Box::new(hook));
    }
    #[cfg(test)]
    fn memory_committed_for_test(&self) {
        let hook=self.agent_memory.after_commit.lock().unwrap().take();
        if let Some(hook)=hook {hook();}
    }
    #[cfg(test)]
    pub(crate) fn hold_memory_publication_for_test(&self)
        ->(tokio::sync::oneshot::Receiver<()>,tokio::sync::oneshot::Sender<()>)
    {
        let (arrive,arrived)=tokio::sync::oneshot::channel();
        let (resume,wait)=tokio::sync::oneshot::channel();
        let mut slot=self.agent_memory.after_worker.lock().unwrap();
        assert!(slot.is_none());
        *slot=Some((arrive,wait));
        (arrived,resume)
    }
    #[cfg(test)]
    async fn memory_after_worker_for_test(&self) {
        let hook=self.agent_memory.after_worker.lock().unwrap().take();
        if let Some((arrive,wait))=hook {
            let _=arrive.send(());
            let _=wait.await;
        }
    }
}

fn private(host:&Host)->bool {
    host.origin==crate::embedded::ORIGIN && host.knowledge_root.is_some()
        && host.native.agent_enrollment_supported() && host.native.agent_memory_supported()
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

fn current_enrollment(service:&Service,scope:&enrollment::Scope,expected:&Identity)
    ->Result<(Enrollment,EnrollmentStamp),StatusCode>
{
    let snapshot=service.store.agent_enrollment_read(&scope.physical).map_err(enrollment::status)?;
    let active=snapshot.active.ok_or(StatusCode::CONFLICT)?;
    if &enrollment::identity(&active)!=expected {return Err(StatusCode::CONFLICT);}
    Ok((active,snapshot.stamp))
}

fn selected_proof(service:&Service,history:&History,active:&Enrollment,selection:&Selection)->Option<DirectWitness> {
    // Historic enrollment fixes thread and archive epoch. A legitimate
    // continuation has a newer current turn/tip; never demand the origin
    // turn/tip, infer a recipient, or reuse a stale observation.
    if active.witness().thread_id()!=selection.thread_id.as_str()
        || active.witness().archive_revision()!=selection.archive_revision
    {return None;}
    enrollment::verified_witness(service,history,selection)
}

fn issue(revoke:bool)->Result<String,StatusCode> {
    let token=crate::key().map_err(enrollment::status)?;
    Ok(format!("amt-v1-{}-{token}",if revoke {'r'} else {'m'}))
}
fn retire(chat:&Chat)->Result<(),StatusCode> {
    *chat.agent_memory.current.try_lock().map_err(|_|StatusCode::CONFLICT)?=None;
    Ok(())
}
fn retire_attempt(chat:&Chat,id:Option<&str>) {
    let Some(id)=id else {return;};
    if let Ok(mut slot)=chat.agent_memory.current.lock() {
        if slot.as_ref().is_some_and(|t|t.id==id) { *slot=None; }
    }
}
fn acquire_ticket(chat:&Chat,scope:&enrollment::Scope,generation:u64,identity:&Identity,id:&str,take:bool)
    ->Result<Ticket,StatusCode>
{
    let mut slot=chat.agent_memory.current.try_lock().map_err(|_|StatusCode::CONFLICT)?;
    if chat.enrollment_generation()!=Some(generation)
        || !slot.as_ref().is_some_and(|t|t.id==id && &t.scope==scope
            && t.generation==generation && &t.identity==identity)
    {return Err(StatusCode::CONFLICT);}
    (if take {slot.take()} else {slot.as_ref().cloned()}).ok_or(StatusCode::CONFLICT)
}

fn same_enrollment(ticket:&Ticket,actual:&EnrollmentStamp)->Result<(),StatusCode> {
    if &ticket.enrollment!=actual || ticket.memory.enrollment_epoch()!=actual.epoch() {
        return Err(StatusCode::CONFLICT);
    }
    Ok(())
}
fn same_current(host:&Host,service:&Service,headers:&HeaderMap,scope:&enrollment::Scope,generation:u64)
    ->Result<(),StatusCode>
{
    if !private(host) {return Err(StatusCode::FORBIDDEN);}
    let observed=enrollment::current(host,service,headers,&scope.project,scope.revision,generation)?;
    if &observed!=scope {return Err(StatusCode::CONFLICT);}
    Ok(())
}
fn verify_mutation(old:&MemoryStamp,new:&MemoryStamp,count:usize)->Result<(),StatusCode> {
    if new.enrollment_epoch()!=old.enrollment_epoch()
        || old.revision().checked_add(1)!=Some(new.revision())
        || new.live_count()!=count
    {return Err(StatusCode::INTERNAL_SERVER_ERROR);}
    Ok(())
}

struct Dispatch {
    bytes:Vec<u8>,
    generation:u64,
    revision:u64,
    physical:String,
    // Only positive Save selection/readback depends on current chat
    // activity. Owner management of an unavailable enrolled lifetime is
    // independent; no claim of a live provider recipient in any operation.
    hints:Option<watch::Receiver<()>>,
}

fn checked(host:&Host,headers:&HeaderMap,query:Query)->Result<Dispatch,StatusCode> {
    let history=host.native.state.try_lock().map_err(|_|StatusCode::CONFLICT)?;
    let mut service=host.service.try_lock().map_err(|_|StatusCode::CONFLICT)?;
    if !private(host) {return Err(StatusCode::FORBIDDEN);}
    let generation=host.native.enrollment_generation().ok_or(StatusCode::CONFLICT)?;
    let revision=parse_workspace_revision(query.expected_revision()).ok_or(StatusCode::BAD_REQUEST)?;
    let scope=enrollment::current(host,&service,headers,query.project_id(),revision,generation)?;
    let identity=query.enrollment().clone();
    let (active,enrollment_stamp)=current_enrollment(&service,&scope,&identity)?;
    let epoch=enrollment_stamp.epoch().to_string();
    let project=scope.project.clone();
    let rev=revision.to_string();
    let mut issued=None;
    let mut retained=None;
    let mut check_hint=false;
    let reply=match query {
        Query::List{selection,..}=>{
            retire(&host.native)?;
            let listing=service.store.agent_memory_list(&scope.physical,&enrollment_stamp).map_err(enrollment::status)?;
            if listing.stamp.enrollment_epoch()!=enrollment_stamp.epoch()
                || listing.stamp.live_count()!=listing.notes.len()
            {return Err(StatusCode::INTERNAL_SERVER_ERROR);}
            let save=if listing.can_save {
                selection.as_ref().and_then(|s|selected_proof(&service,&history,&active,s).map(|w|(s.clone(),w)))
            } else {None};
            let can_save=save.is_some();
            check_hint=can_save;
            let token=issue(false)?;
            let memory_revision=listing.stamp.revision().to_string();
            let live_count=listing.stamp.live_count();
            let notes=listing.notes.into_iter().map(|n|Summary{id:n.id,preview:n.preview,
                body_bytes:n.body_bytes,preview_truncated:n.preview_truncated}).collect();
            issued=Some(Ticket{id:token.clone(),scope:scope.clone(),generation,identity:identity.clone(),
                enrollment:enrollment_stamp,memory:listing.stamp,purpose:Purpose::Manage{save}});
            Reply::List{project_id:project,revision:rev,enrollment:identity,enrollment_epoch:epoch,memory_revision,
                live_count,selection,ticket:token,notes,can_save}
        }
        Query::Read{ticket:id,note_id,..}=>{
            let ticket=acquire_ticket(&host.native,&scope,generation,&identity,&id,false)?;
            same_enrollment(&ticket,&enrollment_stamp)?;
            if !matches!(&ticket.purpose,Purpose::Manage{..}) {return Err(StatusCode::CONFLICT);}
            let note=service.store.agent_memory_read(&scope.physical,&ticket.memory,&note_id).map_err(enrollment::status)?;
            if note.id!=note_id || note.provenance()!="owner-statement" {
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
            retained=Some(id.clone());
            Reply::Read{project_id:project,revision:rev,enrollment:identity,enrollment_epoch:epoch,
                memory_revision:ticket.memory.revision().to_string(),live_count:ticket.memory.live_count(),
                ticket:id,note_id:note.id,body:note.body,provenance:Provenance::OwnerStatement}
        }
        Query::Save{ticket:id,selection,body,..}=>{
            let ticket=acquire_ticket(&host.native,&scope,generation,&identity,&id,true)?;
            same_enrollment(&ticket,&enrollment_stamp)?;
            let Purpose::Manage{save:Some((prior,witness))}=ticket.purpose else {return Err(StatusCode::CONFLICT);};
            if prior!=selection || selected_proof(&service,&history,&active,&selection)!=Some(witness) {
                return Err(StatusCode::CONFLICT);
            }
            same_current(host,&service,headers,&scope,generation)?;
            // Retire both presentations BEFORE the accepted Store action.
            // A committed outcome denied by any later guard is unconfirmed,
            // never a reusable ticket or automatic retry.
            host.native.retire_enrollment_memory_presentations();
            let receipt=service.store.agent_memory_save(&scope.physical,&ticket.memory,&body).map_err(enrollment::status)?;
            let count=ticket.memory.live_count().checked_add(1).ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
            verify_mutation(&ticket.memory,&receipt.stamp,count)?;
            check_hint=true;
            Reply::Save{project_id:project,revision:rev,enrollment:identity,enrollment_epoch:epoch,
                memory_revision:receipt.stamp.revision().to_string(),live_count:receipt.stamp.live_count(),
                ticket:id,note_id:receipt.id,selection}
        }
        Query::Withdraw{ticket:id,note_id,..}=>{
            let ticket=acquire_ticket(&host.native,&scope,generation,&identity,&id,true)?;
            same_enrollment(&ticket,&enrollment_stamp)?;
            if !matches!(&ticket.purpose,Purpose::Manage{..}) {return Err(StatusCode::CONFLICT);}
            same_current(host,&service,headers,&scope,generation)?;
            host.native.retire_enrollment_memory_presentations();
            let receipt=service.store.agent_memory_withdraw(&scope.physical,&ticket.memory,&note_id).map_err(enrollment::status)?;
            let count=ticket.memory.live_count().checked_sub(1).ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
            verify_mutation(&ticket.memory,&receipt.stamp,count)?;
            if receipt.id!=note_id {return Err(StatusCode::INTERNAL_SERVER_ERROR);}
            Reply::Withdraw{project_id:project,revision:rev,enrollment:identity,enrollment_epoch:epoch,
                memory_revision:receipt.stamp.revision().to_string(),live_count:receipt.stamp.live_count(),
                ticket:id,note_id:receipt.id}
        }
        Query::PrepareRevoke{ticket:id,..}=>{
            // No Store write. Consume the manage ticket; re-read the actual
            // complete memory stamp/count (not client count or old preview)
            // and issue one distinct destructive-confirmation purpose.
            let ticket=acquire_ticket(&host.native,&scope,generation,&identity,&id,true)?;
            same_enrollment(&ticket,&enrollment_stamp)?;
            if !matches!(&ticket.purpose,Purpose::Manage{..}) {return Err(StatusCode::CONFLICT);}
            let listing=service.store.agent_memory_list(&scope.physical,&enrollment_stamp).map_err(enrollment::status)?;
            let count=listing.stamp.live_count();
            if listing.stamp!=ticket.memory || count==0 || count!=listing.notes.len() {
                return Err(StatusCode::CONFLICT);
            }
            let token=issue(true)?;
            let memory_revision=listing.stamp.revision().to_string();
            issued=Some(Ticket{id:token.clone(),scope:scope.clone(),generation,identity:identity.clone(),
                enrollment:enrollment_stamp,memory:listing.stamp,purpose:Purpose::Revoke{count}});
            Reply::PrepareRevoke{project_id:project,revision:rev,enrollment:identity,enrollment_epoch:epoch,
                memory_revision,live_count:count,consumed_ticket:id,ticket:token}
        }
        Query::RevokeWithMemory{ticket:id,confirmed_live_count,..}=>{
            let ticket=acquire_ticket(&host.native,&scope,generation,&identity,&id,true)?;
            same_enrollment(&ticket,&enrollment_stamp)?;
            let Purpose::Revoke{count}=ticket.purpose else {return Err(StatusCode::CONFLICT);};
            if count!=confirmed_live_count || count!=ticket.memory.live_count() || count==0 {
                return Err(StatusCode::CONFLICT);
            }
            same_current(host,&service,headers,&scope,generation)?;
            host.native.retire_enrollment_memory_presentations();
            // The Store independently validates both complete stamps and
            // exact positive live count again, then deletes current rows
            // and clears the enrollment in one actual transaction.
            let receipt=service.store.agent_enrollment_revoke_with_memory(
                &scope.physical,&ticket.enrollment,&ticket.memory,count).map_err(enrollment::status)?;
            if receipt.enrollment.active.is_some() || receipt.memory_revision!=0 || receipt.withdrawn_count!=count
                || ticket.enrollment.epoch().checked_add(1)!=Some(receipt.enrollment.stamp.epoch())
            {return Err(StatusCode::INTERNAL_SERVER_ERROR);}
            Reply::RevokeWithMemory{project_id:project,revision:rev,enrollment:identity,
                enrollment_epoch:receipt.enrollment.stamp.epoch().to_string(),
                memory_revision:receipt.memory_revision.to_string(),live_count:0,ticket:id,
                withdrawn_count:receipt.withdrawn_count}
        }
    };
    #[cfg(test)]
    if matches!(&reply,Reply::Save{..}|Reply::Withdraw{..}|Reply::RevokeWithMemory{..}) {
        host.native.memory_committed_for_test();
    }
    if !reply.valid() {return Err(StatusCode::INTERNAL_SERVER_ERROR);}
    let bytes=serde_json::to_vec(&reply).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    if bytes.len()>MAX_RESPONSE_BYTES {return Err(StatusCode::INTERNAL_SERVER_ERROR);}
    same_current(host,&service,headers,&scope,generation)?;
    if let Some(issued)=issued {
        let mut slot=host.native.agent_memory.current.try_lock().map_err(|_|StatusCode::CONFLICT)?;
        if host.native.enrollment_generation()!=Some(generation) {return Err(StatusCode::CONFLICT);}
        *slot=Some(issued);
    } else if let Some(id)=retained {
        let _=acquire_ticket(&host.native,&scope,generation,reply_identity(&reply),&id,false)?;
    }
    Ok(Dispatch{bytes,generation,revision,physical:scope.physical,
        hints:check_hint.then(||host.native.changes.subscribe())})
}

fn reply_identity(reply:&Reply)->&Identity {
    match reply {
        Reply::List{enrollment,..}|Reply::Read{enrollment,..}|Reply::Save{enrollment,..}
        |Reply::Withdraw{enrollment,..}|Reply::PrepareRevoke{enrollment,..}
        |Reply::RevokeWithMemory{enrollment,..}=>enrollment,
    }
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
        Query::List{..}=>None,
        Query::Read{ticket,..}|Query::Save{ticket,..}|Query::Withdraw{ticket,..}
        |Query::PrepareRevoke{ticket,..}|Query::RevokeWithMemory{ticket,..}=>Some(ticket.clone()),
    };
    let headers=Arc::new(headers);
    let worker_headers=headers.clone();let worker_host=host.clone();
    let result=tokio::task::spawn_blocking(move || {
        let result=checked(&worker_host,&worker_headers,query);
        (result,permit)
    }).await;
    #[cfg(test)]
    host.native.memory_after_worker_for_test().await;
    // The same permit as enrollment remains in the result tuple through
    // construction of the final guarded response. This is not proof of
    // WebView delivery or a provider dispatch barrier. Original-cookie
    // expiry does not authorize replay.
    if !enrollment::authorized(&host,&headers) {
        host.native.retire_enrollment_memory_presentations();
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    match result {
        Ok((Ok(result),_permit))=>{
            // Observe the same held physical root again after the worker.
            // This is a last observation, not an exclusive filesystem lease.
            let physical_current=host.knowledge_root.as_deref().is_some_and(|pinned|{
                crate::embedded::owner_rules::identity(&host.native.cwd,pinned)
                    .is_ok_and(|physical|physical==result.physical)
            });
            // The metadata check can take time; original-cookie expiry still
            // wins over any late conflict. Do not replay either outcome.
            if !enrollment::authorized(&host,&headers) {
                host.native.retire_enrollment_memory_presentations();
                return crate::problem(StatusCode::UNAUTHORIZED);
            }
            if host.native.enrollment_generation()!=Some(result.generation)
                || *host.revisions.borrow()!=result.revision
                || result.hints.as_ref().is_some_and(|h|h.has_changed().unwrap_or(true))
                || !physical_current
            {
                host.native.retire_agent_memory();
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
            host.native.retire_agent_memory();
            crate::problem(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}
