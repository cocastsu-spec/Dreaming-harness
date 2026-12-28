use super::*;
use serde_json::Value;

fn fixture() -> (tempfile::TempDir, Embedded) {
    for name in ["DREAMING_CODEX_BIN","DREAMING_CLAUDE_BIN","DREAMING_PEER_BIN",
        "DREAMING_COCKPIT_GRANT","DREAMING_TERMINAL_BIN"] {
        assert!(std::env::var_os(name).is_none(), "isolated fixture only");
    }
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir(&project).unwrap();
    let mut service = Service::open(&dir.path().join("data"), &project).unwrap();
    let id = "a".repeat(64);
    service.store.chat_write(&json!({"threads":[{
        "id":id,"turnId":"b".repeat(64),"title":"Saved owner chat","archiveRevision":3,
        "provider":"codex","mode":"read-only","status":"completed","stopping":false,
        "messages":[{"role":"user","text":"literal owner text","at_ms":1},
                    {"role":"assistant","text":"literal answer","at_ms":2}]
    }],"receipts":{"fixture-send":dreaming_slp::sha256(b"fixture")},
       "selections":{"fixture-send":id}})).unwrap();
    let app = Embedded::new(service,[b"static";5]).unwrap();
    (dir, app)
}

fn identity(app: &Embedded) -> ExportProposal {
    let revision = *app.native_host.revisions.borrow();
    ExportProposal {
        identity: ExportIdentity {
            project_id: app.service.lock().unwrap().id.clone(),
            thread_id: "a".repeat(64), turn_id: "b".repeat(64),
            workspace_revision: revision, archive_revision: 3,
        },
        read_epoch: app.chat.fork_draft_epoch(revision).unwrap(),
        rows: vec![
            ExportRow{role:ExportRole::User,text:"literal owner text".into()},
            ExportRow{role:ExportRole::Assistant,text:"literal answer".into()},
        ],
    }
}

async fn accepted(app: &Embedded) -> ExportProposal {
    let response = app.handle(WINDOW, Request::get("dreaming://localhost/api/v1/chat")
        .header(MARKER,"workspace").body(vec![]).unwrap()).await;
    assert_eq!(response.status(),200);
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    let body:Value = serde_json::from_slice(response.body()).unwrap();
    let p = identity(app);
    assert_eq!(body["forkDraftEpochV1"].as_str(),Some(p.read_epoch.as_str()));
    assert_eq!(body["projectId"].as_str(),Some(p.identity.project_id.as_str()));
    assert!(body.get("chatExportProof").is_none());
    p
}

#[tokio::test]
async fn native_export_proof_requires_current_private_read_and_never_rotates_or_grants() {
    let (_dir, app) = fixture();
    let unpaired = identity(&app);
    assert!(app.prepare_chat_export(&unpaired).is_err());
    assert!(app.grant.lock().unwrap().session.is_none());
    let p = accepted(&app).await;
    let proof = app.prepare_chat_export(&p).unwrap();
    assert_eq!(proof.rows().len(),2);
    assert!(app.revalidate_chat_export(&proof,&p).is_ok());
    let session_before = app.grant.lock().unwrap().session.clone();
    {
        let mut grant = app.grant.lock().unwrap();
        grant.issued -= SESSION_TTL;
    }
    assert!(app.prepare_chat_export(&p).is_err());
    assert!(app.revalidate_chat_export(&proof,&p).is_err());
    assert_eq!(app.grant.lock().unwrap().session, session_before);
    let renewed = accepted(&app).await;
    assert!(renewed.read_epoch != p.read_epoch);
    assert!(app.prepare_chat_export(&renewed).is_ok());
    assert!(app.revalidate_chat_export(&proof,&renewed).is_err());
    // Read lease unavailable, no waiting or automatic credential rotation.
    let _exclusive = app.rotation.write().await;
    assert!(app.prepare_chat_export(&renewed).is_err());
}

#[tokio::test]
async fn private_export_witness_is_not_a_route_or_transferable_to_another_host() {
    let (_dir, app) = fixture();
    let p = accepted(&app).await;
    let proof = app.prepare_chat_export(&p).unwrap();
    // The hypothetical path remains absent from both transport and router.
    for get in [true,false] {
        let request = if get {
            Request::get("dreaming://localhost/api/v1/chat/export")
                .header(MARKER,"workspace").body(vec![]).unwrap()
        } else {
            Request::post("dreaming://localhost/api/v1/chat/export")
                .header(MARKER,"workspace").header(header::ORIGIN,ORIGIN)
                .header(header::CONTENT_TYPE,"application/json")
                .body(b"{}".to_vec()).unwrap()
        };
        let denied = app.handle(WINDOW,request).await;
        assert_eq!(denied.status(),403);
        assert!(denied.body().is_empty());
        let cookie = {
            let grant = app.grant.lock().unwrap();
            format!("dreaming_session={}",grant.session.as_ref().unwrap())
        };
        let request = if get {
            Request::get("/api/v1/chat/export").header(header::HOST,HOST)
                .header(header::ORIGIN,ORIGIN).header(header::COOKIE,cookie.as_str())
                .body(Body::empty()).unwrap()
        } else {
            Request::post("/api/v1/chat/export").header(header::HOST,HOST)
                .header(header::ORIGIN,ORIGIN).header(header::COOKIE,cookie.as_str())
                .header(header::CONTENT_TYPE,"application/json")
                .body(Body::from("{}")).unwrap()
        };
        let denied = app.app.clone().oneshot(request).await.unwrap();
        assert!(!denied.status().is_success());
    }
    let (_other, other) = fixture();
    let target = accepted(&other).await;
    assert!(other.prepare_chat_export(&target).is_ok());
    assert!(other.revalidate_chat_export(&proof,&target).is_err());
    // Same physical project and durable literal rows, but a different host
    // instance and read epoch cannot adopt an old native proof either.
    let (project, history) = {
        let service = app.service.lock().unwrap();
        (std::path::PathBuf::from(&service.path),
            service.store.owner_history_chat_read::<Value>().unwrap())
    };
    let mut reopened_service = Service::open(&project.parent().unwrap().join("reopened-data"), &project).unwrap();
    reopened_service.store.chat_write(&history).unwrap();
    let reopened = Embedded::new(reopened_service,[b"static";5]).unwrap();
    let new = accepted(&reopened).await;
    assert!(new.identity == p.identity);
    assert!(new.read_epoch != p.read_epoch);
    assert!(reopened.prepare_chat_export(&new).is_ok());
    assert!(reopened.revalidate_chat_export(&proof,&new).is_err());
    let mut altered = p;
    altered.rows[0].text = "different rendered user row".into();
    assert!(app.revalidate_chat_export(&proof,&altered).is_err());
}
