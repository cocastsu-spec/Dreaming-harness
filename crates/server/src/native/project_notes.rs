//! Explicit private-desktop owner notes only. No provider, agent, external
//! browser, file-path input, prompt injection or bearer authorization. Ticket
//! book is one bounded host-local presentation witness and never keeps text.
use super::{Chat, Host};
use crate::service::{project_notes::Scope, Service};
use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::Response,
};
use dreaming_store::{project_notes::Stamp, Error};
use dreaming_ui_contract::project_notes::{
    parse_workspace_revision, valid_body, valid_note_id, Provenance, Query, Reply, Summary,
    MAX_BODY_BYTES, MAX_LIVE, MAX_PREVIEW_BYTES, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
};
pub(crate) use dreaming_ui_contract::project_notes::ROUTE;
use std::{
    path::Path,
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
};
use tokio::sync::Semaphore;

struct Ticket {
    id: String,
    scope: Scope,
    generation: u64,
    stamp: Stamp,
}

/// Shared only by clones of a single native Chat/Host. New host, new book.
/// The gate limits one explicit note operation including its final return.
/// The short ticket lock never nests history, service, pairing or awaiting.
pub(super) struct Access {
    supported: AtomicBool,
    gate: Arc<Semaphore>,
    current: Mutex<Option<Ticket>>,
    #[cfg(test)]
    after_commit: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_worker: Mutex<Option<(tokio::sync::oneshot::Sender<()>, tokio::sync::oneshot::Receiver<()>)>>,
}

impl Default for Access {
    fn default() -> Self {
        Self {
            supported: AtomicBool::new(false),
            gate: Arc::new(Semaphore::new(1)),
            current: Mutex::new(None),
            #[cfg(test)]
            after_commit: Mutex::new(None),
            #[cfg(test)]
            after_worker: Mutex::new(None),
        }
    }
}

impl Chat {
    pub(crate) fn configure_project_notes(&self) {
        self.project_notes.supported.store(true,Ordering::Release);
    }

    pub(crate) fn project_notes_supported(&self) -> bool {
        self.project_notes.supported.load(Ordering::Acquire)
    }

    pub(super) fn retire_project_notes(&self) {
        if let Ok(mut slot)=self.project_notes.current.lock() {
            *slot=None;
        }
    }

    #[cfg(test)]
    pub(crate) fn after_project_notes_commit_for_test(&self, hook:impl FnOnce() + Send + 'static) {
        let mut slot=self.project_notes.after_commit.lock().unwrap();
        assert!(slot.is_none());
        *slot=Some(Box::new(hook));
    }

    #[cfg(test)]
    fn project_notes_committed_for_test(&self) {
        let hook=self.project_notes.after_commit.lock().unwrap().take();
        if let Some(hook)=hook { hook(); }
    }

    #[cfg(test)]
    fn hold_notes_publication_for_test(&self)
        -> (tokio::sync::oneshot::Receiver<()>, tokio::sync::oneshot::Sender<()>)
    {
        let (arrive,arrived)=tokio::sync::oneshot::channel();
        let (resume,wait)=tokio::sync::oneshot::channel();
        let mut slot=self.project_notes.after_worker.lock().unwrap();
        assert!(slot.is_none());
        *slot=Some((arrive,wait));
        (arrived,resume)
    }

    #[cfg(test)]
    async fn notes_after_worker_for_test(&self) {
        let hook=self.project_notes.after_worker.lock().unwrap().take();
        if let Some((arrive,wait))=hook {
            let _=arrive.send(());
            let _=wait.await;
        }
    }

    fn notes_generation(&self) -> Option<u64> {
        let generation=self.read_generation.load(Ordering::Relaxed);
        (generation != u64::MAX).then_some(generation)
    }
}

fn status(error: Error) -> StatusCode {
    match error {
        Error::Conflict => StatusCode::CONFLICT,
        Error::Invalid | Error::Rejected(_) => StatusCode::UNPROCESSABLE_ENTITY,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn request(bytes: &[u8]) -> Result<Query, StatusCode> {
    if bytes.len()>MAX_REQUEST_BYTES { return Err(StatusCode::PAYLOAD_TOO_LARGE); }
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(StatusCode::BAD_REQUEST);
    }
    // Do not parse through Value first: duplicate keys must not disappear.
    let query:Query=serde_json::from_slice(bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !query.valid() { return Err(StatusCode::UNPROCESSABLE_ENTITY); }
    Ok(query)
}

fn private(host: &Host) -> bool {
    host.origin==crate::embedded::ORIGIN
        && host.knowledge_root.is_some()
        && host.native.project_notes_supported()
}

fn authorized(host: &Host, headers: &HeaderMap) -> bool {
    host.pairing.lock().is_ok_and(|p| p.authorized(headers))
}

fn current(
    host:&Host, service:&Service, headers:&HeaderMap,
    project:&str, revision:u64, generation:u64,
) -> Result<Scope,StatusCode> {
    if !private(host) { return Err(StatusCode::FORBIDDEN); }
    if !authorized(host,headers) { return Err(StatusCode::UNAUTHORIZED); }
    if host.native.notes_generation()!=Some(generation)
        || host.native.project != project
        || host.native.cwd!=Path::new(&service.path)
        || *host.revisions.borrow()!=revision
    {
        return Err(StatusCode::CONFLICT);
    }
    let pinned=host.knowledge_root.as_deref().ok_or(StatusCode::FORBIDDEN)?;
    service.current_project_notes_scope(pinned,project,revision).map_err(status)
}

// Caller holds the Service guard, then acquires this short lock. Clone a
// read witness or remove a mutation ticket before any store/auth operation.
fn ticket(
    chat:&Chat, scope:&Scope, generation:u64, id:&str, consume:bool,
) -> Result<Stamp,StatusCode> {
    let mut slot=chat.project_notes.current.try_lock().map_err(|_| StatusCode::CONFLICT)?;
    if chat.notes_generation()!=Some(generation)
        || !slot.as_ref().is_some_and(|t| t.id==id && &t.scope==scope && t.generation==generation)
    {
        return Err(StatusCode::CONFLICT);
    }
    if consume {
        slot.take().map(|t| t.stamp).ok_or(StatusCode::CONFLICT)
    } else {
        slot.as_ref().map(|t| t.stamp.clone()).ok_or(StatusCode::CONFLICT)
    }
}

fn retire(chat:&Chat) -> Result<(),StatusCode> {
    let mut slot=chat.project_notes.current.try_lock().map_err(|_| StatusCode::CONFLICT)?;
    *slot=None;
    Ok(())
}

fn retire_attempt(chat:&Chat, id:Option<&str>) {
    let Some(id)=id else {return;};
    if let Ok(mut slot)=chat.project_notes.current.lock() {
        if slot.as_ref().is_some_and(|t| t.id==id) {
            *slot=None;
        }
    }
}

fn encode(reply:&Reply) -> Result<Vec<u8>,StatusCode> {
    let body=serde_json::to_vec(reply).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if body.len()>MAX_RESPONSE_BYTES { return Err(StatusCode::INTERNAL_SERVER_ERROR); }
    Ok(body)
}

fn revision_string(stamp:&Stamp) -> Result<String,StatusCode> {
    let revision=stamp.revision();
    if revision<0 { return Err(StatusCode::UNPROCESSABLE_ENTITY); }
    Ok(revision.to_string())
}

struct Dispatch {
    bytes: Vec<u8>,
    generation: u64,
    revision: u64,
}

fn checked(host:&Host, headers:&HeaderMap, query:Query) -> Result<Dispatch,StatusCode> {
    let mut service=host.service.try_lock().map_err(|_| StatusCode::CONFLICT)?;
    let generation=host.native.notes_generation().ok_or(StatusCode::CONFLICT)?;
    let revision=parse_workspace_revision(query.expected_revision()).ok_or(StatusCode::BAD_REQUEST)?;
    let scope=current(host,&service,headers,query.project_id(),revision,generation)?;
    let project=scope.project_id().to_owned();
    let rev=scope.revision().to_string();
    let mut issued=None;
    let mut read_ticket=None;
    let reply=match query {
        Query::List {..} => {
            // Any admitted explicit List supersedes the old presentation.
            retire(&host.native)?;
            let listing=service.list_project_notes(&scope).map_err(status)?;
            if listing.notes.len()>MAX_LIVE { return Err(StatusCode::UNPROCESSABLE_ENTITY); }
            let notes=listing.notes.into_iter().map(|n| {
                if !valid_note_id(&n.id) || n.preview.len()>MAX_PREVIEW_BYTES
                    || n.body_bytes==0 || n.body_bytes>MAX_BODY_BYTES
                    || n.preview.len()>n.body_bytes
                    || (!n.preview_truncated && n.preview.len()!=n.body_bytes)
                {
                    return Err(StatusCode::UNPROCESSABLE_ENTITY);
                }
                Ok(Summary { id:n.id, preview:n.preview, body_bytes:n.body_bytes,
                    preview_truncated:n.preview_truncated })
            }).collect::<Result<Vec<_>,_>>()?;
            let note_revision=revision_string(&listing.stamp)?;
            let id=crate::key().map_err(status)?;
            issued=Some(Ticket { id:id.clone(), scope:scope.clone(), generation, stamp:listing.stamp });
            Reply::List { project_id:project, revision:rev, note_revision, ticket:id, notes }
        }
        Query::Read {ticket:id,note_id,..} => {
            let stamp=ticket(&host.native,&scope,generation,&id,false)?;
            let note=service.read_project_note(&scope,&stamp,&note_id).map_err(status)?;
            if note.id!=note_id || !valid_body(&note.body) || note.provenance()!="owner-statement" {
                return Err(StatusCode::UNPROCESSABLE_ENTITY);
            }
            let note_revision=revision_string(&stamp)?;
            read_ticket=Some(id.clone());
            Reply::Read { project_id:project, revision:rev, note_revision, ticket:id,
                note_id:note.id, body:note.body, provenance:Provenance::OwnerStatement }
        }
        Query::Save {ticket:id,body,..} => {
            // A started mutation consumes its presentation, even if storage
            // or the later readback is uncertain. Never replay or reissue it.
            let stamp=ticket(&host.native,&scope,generation,&id,true)?;
            let receipt=service.save_project_note(&scope,&stamp,&body).map_err(status)?;
            if Some(receipt.stamp.revision())!=stamp.revision().checked_add(1)
                || !valid_note_id(&receipt.id)
            {
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
            Reply::Save { project_id:project, revision:rev, note_revision:revision_string(&receipt.stamp)?,
                ticket:id, note_id:receipt.id }
        }
        Query::Withdraw {ticket:id,note_id,..} => {
            let stamp=ticket(&host.native,&scope,generation,&id,true)?;
            let receipt=service.withdraw_project_note(&scope,&stamp,&note_id).map_err(status)?;
            if receipt.id!=note_id || Some(receipt.stamp.revision())!=stamp.revision().checked_add(1) {
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
            Reply::Withdraw { project_id:project, revision:rev, note_revision:revision_string(&receipt.stamp)?,
                ticket:id, note_id:receipt.id }
        }
    };
    #[cfg(test)]
    if matches!(&reply,Reply::Save {..} | Reply::Withdraw {..}) {
        // The Store really committed. A test may expire the real original
        // credential now, before the same actual post-commit guard/response.
        // No production callback, fake result or fabricated DB mutation.
        host.native.project_notes_committed_for_test();
    }
    // Serialize only the scoped bounded result. Recheck the actual durable
    // workspace, native root and cookie while the same Service guard holds.
    // A committed old-scope mutation may now be unconfirmed, never retried.
    let bytes=encode(&reply)?;
    if current(host,&service,headers,scope.project_id(),revision,generation)?!=scope {
        return Err(StatusCode::CONFLICT);
    }
    if let Some(issued)=issued {
        let mut slot=host.native.project_notes.current.try_lock().map_err(|_| StatusCode::CONFLICT)?;
        if host.native.notes_generation()!=Some(generation) {
            return Err(StatusCode::CONFLICT);
        }
        *slot=Some(issued);
    } else if let Some(id)=read_ticket {
        // Grant/credential invalidation can retire a retained Read ticket
        // independently of the service lock. Do not publish a retired view.
        let _=ticket(&host.native,&scope,generation,&id,false)?;
    }
    Ok(Dispatch {bytes,generation,revision})
}

pub(crate) async fn operate(State(host):State<Host>,headers:HeaderMap,body:Bytes) -> Response {
    if !private(&host) { return crate::problem(StatusCode::FORBIDDEN); }
    if crate::unique(&headers,header::CONTENT_TYPE)!=Some("application/json") {
        return crate::problem(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let input=match request(&body) {
        Ok(v)=>v,
        Err(e)=>return crate::problem(e),
    };
    let Ok(permit)=host.native.project_notes.gate.clone().try_acquire_owned() else {
        return crate::problem(StatusCode::TOO_MANY_REQUESTS);
    };
    // Original request headers live only for this request. Never copy a
    // cookie into the presentation book, response, durable data or logs.
    let attempted=match &input {
        Query::List {..} => None,
        Query::Read {ticket,..} | Query::Save {ticket,..} | Query::Withdraw {ticket,..} => Some(ticket.clone()),
    };
    let headers=Arc::new(headers);
    let worker_headers=headers.clone();
    let worker_host=host.clone();
    // The blocking owner keeps the gate if its async caller is cancelled;
    // on normal return this very permit stays with the final publication.
    let result=tokio::task::spawn_blocking(move || {
        let result=checked(&worker_host,&worker_headers,input);
        (result,permit)
    }).await;
    #[cfg(test)]
    if matches!(&result,Ok((Ok(_),_))) {
        // The real checked worker succeeded and released its Service guard.
        // Keep the same operation permit through the final response.
        host.native.notes_after_worker_for_test().await;
    }
    // The held native root and canonical cwd belong to this very host.
    // Recheck physical identity at the last publication boundary, without
    // a new Service/Store lock or path supplied by the caller. This catches
    // a replacement completed after checked(); it cannot make the OS name
    // and subsequent response delivery one atomic operation.
    let root_current=match &result {
        Ok((Ok(_),_))=>host.knowledge_root.as_deref().is_some_and(|held| {
            crate::embedded::owner_rules::identity(&host.native.cwd,held).is_ok()
        }),
        _=>true,
    };
    // Embedded holds its rotation read lease across this entire response.
    // Original-cookie expiry retains precedence over a stale view. A
    // committed old-scope mutation can now be unconfirmed, never retried.
    if !authorized(&host,&headers) {
        host.native.retire_project_notes();
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    match result {
        Ok((Ok(result),_permit)) => {
            if !root_current || host.native.notes_generation()!=Some(result.generation)
                || *host.revisions.borrow()!=result.revision
            {
                host.native.retire_project_notes();
                return crate::problem(StatusCode::CONFLICT);
            }
            let mut response=Response::new(Body::from(result.bytes));
            response.headers_mut().insert(header::CONTENT_TYPE,header::HeaderValue::from_static("application/json"));
            response.headers_mut().insert(header::CACHE_CONTROL,header::HeaderValue::from_static("no-store"));
            response
        }
        Ok((Err(e),_permit)) => {
            // An old/mismatched attempt never retires a newer List ticket.
            // If the failed operation still owns its presentation, retire
            // only that exact one. An admitted List already retired its own
            // predecessor before reading; errors never return a new ticket.
            retire_attempt(&host.native,attempted.as_deref());
            crate::problem(e)
        }
        Err(_) => {
            host.native.retire_project_notes();
            crate::problem(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_notes_saturated_generation_never_reuses_the_last_ticket() {
        let dir=tempfile::tempdir().unwrap();
        let root=dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service=Service::open(&dir.path().join("data"),&root).unwrap();
        let chat=Chat::new(&service).unwrap();
        chat.configure_project_notes();
        let handle=same_file::Handle::from_path(&root).unwrap();
        let scope=service.current_project_notes_scope(&handle,&service.id,0).unwrap();
        let stamp=service.list_project_notes(&scope).unwrap().stamp;
        let id="a".repeat(64);
        *chat.project_notes.current.lock().unwrap()=Some(Ticket {
            id:id.clone(), scope:scope.clone(), generation:0, stamp,
        });
        assert!(ticket(&chat,&scope,0,&id,false).is_ok());
        chat.read_generation.store(u64::MAX,Ordering::Relaxed);
        assert!(chat.notes_generation().is_none());
        assert!(matches!(ticket(&chat,&scope,0,&id,true),Err(StatusCode::CONFLICT)));
        chat.invalidate_readbacks();
        assert!(chat.notes_generation().is_none());
        assert!(chat.project_notes.current.lock().unwrap().is_none());
    }


    // Same private Router as Embedded uses, with an internally generated
    // owner session; this does not exercise the outer WebView/rotation lease.
    #[cfg(unix)]
    #[tokio::test]
    async fn private_notes_final_publication_refuses_replaced_physical_root() {
        use axum::{body::to_bytes, http::Request, Router};
        use serde_json::{json, Value};
        use std::{fs, time::{Duration, Instant}};
        use tower::ServiceExt;

        fn fixture(project:&Path,data:&Path) -> (Host,Router,header::HeaderValue) {
            fs::create_dir(project).unwrap();
            let service=Service::open(data,project).unwrap();
            let held=Arc::new(same_file::Handle::from_path(&service.path).unwrap());
            let mut host=crate::host(service,"dreaming.localhost".into(),
                crate::embedded::ORIGIN.into(),None,|_,_| Ok(Bytes::from_static(b"fixture"))).unwrap();
            host.knowledge_root=Some(held);
            host.native.configure_project_notes();
            let key=crate::key().unwrap();
            let mut cookie=header::HeaderValue::from_str(&format!("dreaming_session={key}")).unwrap();
            cookie.set_sensitive(true);
            {
                let mut pairing=host.pairing.lock().unwrap();
                assert!(pairing.code.is_none() && pairing.session.is_none());
                pairing.session=Some(key);
                pairing.issued=Instant::now();
            }
            let router=crate::router(host.clone(),false);
            (host,router,cookie)
        }
        fn post(cookie:&header::HeaderValue,query:&Value)->Request<Body> {
            Request::post(ROUTE)
                .header(header::HOST,"dreaming.localhost")
                .header(header::ORIGIN,crate::embedded::ORIGIN)
                .header(header::COOKIE,cookie.clone())
                .header(header::CONTENT_TYPE,"application/json")
                .body(Body::from(serde_json::to_vec(query).unwrap())).unwrap()
        }
        async fn response(reply:Response,status:StatusCode)->Value {
            assert_eq!(reply.status(),status);
            assert_eq!(reply.headers()[header::CACHE_CONTROL],"no-store");
            assert!(!reply.headers().contains_key(header::SET_COOKIE));
            let bytes=to_bytes(reply.into_body(),MAX_RESPONSE_BYTES).await.unwrap();
            let value:Value=serde_json::from_slice(&bytes).unwrap();
            if status!=StatusCode::OK {
                // Exact generic error: no note body, preview, ID, ticket,
                // physical witness, cookie, or other private response data.
                assert_eq!(value,json!({"error":status.canonical_reason().unwrap()}));
            }
            value
        }
        async fn call(router:&Router,cookie:&header::HeaderValue,query:&Value,status:StatusCode)->Value {
            response(router.clone().oneshot(post(cookie,query)).await.unwrap(),status).await
        }
        fn list(host:&Host)->Value {
            json!({"operation":"list","projectId":host.native.project,"expectedRevision":"0"})
        }
        fn read(host:&Host,ticket:&Value,id:&Value)->Value {
            json!({"operation":"read","projectId":host.native.project,"expectedRevision":"0",
                "ticket":ticket,"noteId":id})
        }
        async fn seed(host:&Host,router:&Router,cookie:&header::HeaderValue,body:&str)->Value {
            let empty=call(router,cookie,&list(host),StatusCode::OK).await;
            assert_eq!(empty["noteRevision"],"0");
            assert_eq!(empty["notes"],json!([]));
            let saved=call(router,cookie,&json!({"operation":"save","projectId":host.native.project,
                "expectedRevision":"0","ticket":empty["ticket"],"body":body}),StatusCode::OK).await;
            assert_eq!(saved["noteRevision"],"1");
            saved["noteId"].clone()
        }
        fn unaffected(host:&Host)->(u64,Value,Value,bool,bool) {
            let service=host.service.lock().unwrap();
            let project=service.store.read::<Value>().unwrap();
            (project.revision,project.state,service.store.chat_read::<Value>().unwrap(),
                service.store.next_queued(dreaming_store::PLANNING_PENDING).unwrap().is_some(),
                service.store.next_queued("native.slp.step.v1").unwrap().is_some())
        }
        async fn fresh(host:&Host,router:&Router,cookie:&header::HeaderValue,id:&Value,body:&str)->Value {
            let listing=call(router,cookie,&list(host),StatusCode::OK).await;
            assert_eq!(listing["revision"],"0");
            assert_eq!(listing["noteRevision"],"1");
            assert_eq!(listing["notes"].as_array().unwrap().len(),1);
            assert_eq!(listing["notes"][0]["id"],*id);
            let exact=call(router,cookie,&read(host,&listing["ticket"],id),StatusCode::OK).await;
            assert_eq!(exact["body"],body);
            assert_eq!(exact["noteRevision"],"1");
            assert_eq!(exact["provenance"],"owner-statement");
            listing["ticket"].clone()
        }

        let dir=tempfile::tempdir().unwrap();
        let root_a=dir.path().join("owner-a");
        let root_b=dir.path().join("owner-b");
        let away=dir.path().join("held-a");
        let (a,ar,ac)=fixture(&root_a,&dir.path().join("store-a"));
        let (b,br,bc)=fixture(&root_b,&dir.path().join("store-b"));
        let root_a=root_a.canonicalize().unwrap();
        let root_b=root_b.canonicalize().unwrap();
        let id_a=seed(&a,&ar,&ac,"private original A statement β").await;
        let id_b=seed(&b,&br,&bc,"private replacement B statement 🧪").await;
        let before_a=unaffected(&a);
        let before_b=unaffected(&b);
        let mut ticket_a=fresh(&a,&ar,&ac,&id_a,"private original A statement β").await;
        fresh(&b,&br,&bc,&id_b,"private replacement B statement 🧪").await;
        let held_a=a.knowledge_root.as_deref().unwrap();
        let held_b=b.knowledge_root.as_deref().unwrap();
        let physical_a=crate::embedded::owner_rules::identity(&root_a,held_a).unwrap();
        let physical_b=crate::embedded::owner_rules::identity(&root_b,held_b).unwrap();
        assert_ne!(physical_a,physical_b);
        let generation=a.native.notes_generation().unwrap();
        assert_eq!(*a.revisions.borrow(),0);

        // Both a body-bearing Read and a preview-bearing List can finish
        // checked() before a directory replacement is observed.
        for listing in [false,true] {
            let previous=ticket_a.clone();
            let query=if listing {list(&a)} else {read(&a,&previous,&id_a)};
            let request=post(&ac,&query);
            assert!(authorized(&a,request.headers()));
            let (arrived,resume)=a.native.hold_notes_publication_for_test();
            let router=ar.clone();
            let pending=tokio::spawn(async move {router.oneshot(request).await.unwrap()});
            tokio::time::timeout(Duration::from_secs(5),arrived).await.unwrap().unwrap();
            assert!(a.service.try_lock().is_ok()); // checked() released the Service guard
            assert_eq!(a.native.project_notes.gate.available_permits(),0);
            assert_eq!(a.native.notes_generation(),Some(generation));
            assert_eq!(*a.revisions.borrow(),0);
            assert!(a.native.project_notes.current.lock().unwrap().is_some());
            // The original cookie and generation stay valid; an explicit
            // concurrent operation cannot steal the single operation permit.
            assert!(authorized(&a,post(&ac,&query).headers()));
            call(&ar,&ac,&list(&a),StatusCode::TOO_MANY_REQUESTS).await;

            fs::rename(&root_a,&away).unwrap();
            fs::rename(&root_b,&root_a).unwrap();
            assert!(same_file::Handle::from_path(&root_a).as_ref().is_ok_and(|h| h==held_b));
            assert!(crate::embedded::owner_rules::identity(&root_a,held_a).is_err());
            assert!(authorized(&a,post(&ac,&query).headers()));
            assert_eq!(a.native.notes_generation(),Some(generation));
            assert_eq!(*a.revisions.borrow(),0);
            resume.send(()).unwrap();
            let reply=tokio::time::timeout(Duration::from_secs(5),pending).await.unwrap().unwrap();
            response(reply,StatusCode::CONFLICT).await;
            assert!(a.native.project_notes.current.lock().unwrap().is_none());
            assert_eq!(a.native.project_notes.gate.available_permits(),1);
            // Only explicit requests are made, and the replacement cannot
            // obtain the old ledger or any positive ticket.
            call(&ar,&ac,&list(&a),StatusCode::CONFLICT).await;
            assert_eq!(unaffected(&a),before_a);
            assert_eq!(unaffected(&b),before_b);

            fs::rename(&root_a,&root_b).unwrap();
            fs::rename(&away,&root_a).unwrap();
            assert_eq!(crate::embedded::owner_rules::identity(&root_a,held_a).unwrap(),physical_a);
            assert_eq!(crate::embedded::owner_rules::identity(&root_b,held_b).unwrap(),physical_b);
            call(&ar,&ac,&read(&a,&previous,&id_a),StatusCode::CONFLICT).await;
            ticket_a=fresh(&a,&ar,&ac,&id_a,"private original A statement β").await;
            assert_ne!(ticket_a,previous);
            fresh(&b,&br,&bc,&id_b,"private replacement B statement 🧪").await;
            assert_eq!(unaffected(&a),before_a);
            assert_eq!(unaffected(&b),before_b);
        }
    }

    // Distinct from credential expiry and held Read/List tests: the real
    // mutation has already committed when its physical-root name changes.
    #[cfg(unix)]
    #[tokio::test]
    async fn private_notes_committed_save_physical_replacement_returns_no_receipt_or_duplicate() {
        use axum::{body::to_bytes, http::Request, Router};
        use serde_json::{json, Value};
        use std::{fs, time::{Duration, Instant}};
        use tower::ServiceExt;

        fn fixture(project:&Path,data:&Path) -> (Host,Router,header::HeaderValue) {
            fs::create_dir(project).unwrap();
            let service=Service::open(data,project).unwrap();
            let held=Arc::new(same_file::Handle::from_path(&service.path).unwrap());
            let mut host=crate::host(service,"dreaming.localhost".into(),
                crate::embedded::ORIGIN.into(),None,|_,_| Ok(Bytes::from_static(b"fixture"))).unwrap();
            host.knowledge_root=Some(held);
            host.native.configure_project_notes();
            let key=crate::key().unwrap();
            let mut cookie=header::HeaderValue::from_str(&format!("dreaming_session={key}")).unwrap();
            cookie.set_sensitive(true);
            {
                let mut pairing=host.pairing.lock().unwrap();
                assert!(pairing.code.is_none() && pairing.session.is_none());
                pairing.session=Some(key);
                pairing.issued=Instant::now();
            }
            let router=crate::router(host.clone(),false);
            (host,router,cookie)
        }
        fn post(cookie:&header::HeaderValue,query:&Value)->Request<Body> {
            Request::post(ROUTE)
                .header(header::HOST,"dreaming.localhost")
                .header(header::ORIGIN,crate::embedded::ORIGIN)
                .header(header::COOKIE,cookie.clone())
                .header(header::CONTENT_TYPE,"application/json")
                .body(Body::from(serde_json::to_vec(query).unwrap())).unwrap()
        }
        async fn response(reply:Response,status:StatusCode)->Value {
            assert_eq!(reply.status(),status);
            assert_eq!(reply.headers()[header::CACHE_CONTROL],"no-store");
            assert!(!reply.headers().contains_key(header::SET_COOKIE));
            let bytes=to_bytes(reply.into_body(),MAX_RESPONSE_BYTES).await.unwrap();
            let value:Value=serde_json::from_slice(&bytes).unwrap();
            if status!=StatusCode::OK {
                assert_eq!(value,json!({"error":status.canonical_reason().unwrap()}));
            }
            value
        }
        async fn call(router:&Router,cookie:&header::HeaderValue,query:&Value,status:StatusCode)->Value {
            response(router.clone().oneshot(post(cookie,query)).await.unwrap(),status).await
        }
        fn list(host:&Host)->Value {
            json!({"operation":"list","projectId":host.native.project,"expectedRevision":"0"})
        }
        fn unrelated(host:&Host)->(u64,Value,Value,bool,bool) {
            let service=host.service.lock().unwrap();
            let project=service.store.read::<Value>().unwrap();
            (project.revision,project.state,service.store.chat_read::<Value>().unwrap(),
                service.store.next_queued(dreaming_store::PLANNING_PENDING).unwrap().is_some(),
                service.store.next_queued("native.slp.step.v1").unwrap().is_some())
        }

        const BODY:&str="committed A statement before physical replacement β";
        let dir=tempfile::tempdir().unwrap();
        let root_a=dir.path().join("owner-a");
        let root_b=dir.path().join("owner-b");
        let away=dir.path().join("held-a");
        let (a,ar,ac)=fixture(&root_a,&dir.path().join("store-a"));
        let (b,br,bc)=fixture(&root_b,&dir.path().join("store-b"));
        let root_a=root_a.canonicalize().unwrap();
        let root_b=root_b.canonicalize().unwrap();
        let held_a=a.knowledge_root.as_deref().unwrap();
        let held_b=b.knowledge_root.as_deref().unwrap();
        let physical_a=crate::embedded::owner_rules::identity(&root_a,held_a).unwrap();
        let physical_b=crate::embedded::owner_rules::identity(&root_b,held_b).unwrap();
        assert_ne!(physical_a,physical_b);

        let a_empty=call(&ar,&ac,&list(&a),StatusCode::OK).await;
        assert_eq!(a_empty["noteRevision"],"0");
        assert_eq!(a_empty["notes"],json!([]));
        let b_empty=call(&br,&bc,&list(&b),StatusCode::OK).await;
        assert_eq!(b_empty["noteRevision"],"0");
        assert_eq!(b_empty["notes"],json!([]));
        let before_a=unrelated(&a);
        let before_b=unrelated(&b);
        let generation=a.native.notes_generation().unwrap();
        let save=json!({"operation":"save","projectId":a.native.project,"expectedRevision":"0",
            "ticket":a_empty["ticket"],"body":BODY});
        let request=post(&ac,&save);
        assert!(authorized(&a,request.headers()));
        let (arrived,resume)=a.native.hold_notes_publication_for_test();
        let router=ar.clone();
        let pending=tokio::spawn(async move {router.oneshot(request).await.unwrap()});
        tokio::time::timeout(Duration::from_secs(5),arrived).await.unwrap().unwrap();

        // No invented mutation: the real Store revision/readback already
        // witnessed this body and its exact newly allocated ID before rename.
        let committed={
            let service=a.service.try_lock().unwrap();
            let scope=service.current_project_notes_scope(held_a,&a.native.project,0).unwrap();
            let listing=service.list_project_notes(&scope).unwrap();
            assert_eq!(listing.stamp.revision(),1);
            assert_eq!(listing.notes.len(),1);
            let id=&listing.notes[0].id;
            let note=service.read_project_note(&scope,&listing.stamp,id).unwrap();
            assert_eq!(note.id,*id);
            assert_eq!(note.body,BODY);
            id.clone()
        };
        assert_eq!(a.native.project_notes.gate.available_permits(),0);
        assert!(a.native.project_notes.current.lock().unwrap().is_none());
        assert_eq!(a.native.notes_generation(),Some(generation));
        assert_eq!(*a.revisions.borrow(),0);
        call(&ar,&ac,&list(&a),StatusCode::TOO_MANY_REQUESTS).await;

        fs::rename(&root_a,&away).unwrap();
        fs::rename(&root_b,&root_a).unwrap();
        assert!(same_file::Handle::from_path(&root_a).as_ref().is_ok_and(|h|h==held_b));
        assert!(crate::embedded::owner_rules::identity(&root_a,held_a).is_err());
        assert!(authorized(&a,post(&ac,&save).headers()));
        assert_eq!(a.native.notes_generation(),Some(generation));
        assert_eq!(*a.revisions.borrow(),0);
        resume.send(()).unwrap();
        let reply=tokio::time::timeout(Duration::from_secs(5),pending).await.unwrap().unwrap();
        response(reply,StatusCode::CONFLICT).await;
        assert!(a.native.project_notes.current.lock().unwrap().is_none());
        assert_eq!(a.native.project_notes.gate.available_permits(),1);
        call(&ar,&ac,&list(&a),StatusCode::CONFLICT).await;
        assert_eq!(unrelated(&a),before_a);
        assert_eq!(unrelated(&b),before_b);

        fs::rename(&root_a,&root_b).unwrap();
        fs::rename(&away,&root_a).unwrap();
        assert_eq!(crate::embedded::owner_rules::identity(&root_a,held_a).unwrap(),physical_a);
        assert_eq!(crate::embedded::owner_rules::identity(&root_b,held_b).unwrap(),physical_b);
        // No synthesized retry: before any new ticket exists, the durable
        // revision is exactly one. The old Save remains non-replayable.
        {
            let service=a.service.lock().unwrap();
            let scope=service.current_project_notes_scope(held_a,&a.native.project,0).unwrap();
            let listing=service.list_project_notes(&scope).unwrap();
            assert_eq!(listing.stamp.revision(),1);
            assert_eq!(listing.notes.len(),1);
            assert_eq!(listing.notes[0].id,committed);
        }
        call(&ar,&ac,&save,StatusCode::CONFLICT).await;
        let fresh=call(&ar,&ac,&list(&a),StatusCode::OK).await;
        assert_ne!(fresh["ticket"],a_empty["ticket"]);
        assert_eq!(fresh["noteRevision"],"1");
        assert_eq!(fresh["notes"].as_array().unwrap().len(),1);
        assert_eq!(fresh["notes"][0]["id"],committed);
        let read=json!({"operation":"read","projectId":a.native.project,"expectedRevision":"0",
            "ticket":fresh["ticket"],"noteId":committed});
        let exact=call(&ar,&ac,&read,StatusCode::OK).await;
        assert_eq!(exact["noteRevision"],"1");
        assert_eq!(exact["provenance"],"owner-statement");
        assert_eq!(exact["body"],BODY);
        let other=call(&br,&bc,&list(&b),StatusCode::OK).await;
        assert_eq!(other["noteRevision"],"0");
        assert_eq!(other["notes"],json!([]));
        assert_eq!(unrelated(&a),before_a);
        assert_eq!(unrelated(&b),before_b);
    }
}
