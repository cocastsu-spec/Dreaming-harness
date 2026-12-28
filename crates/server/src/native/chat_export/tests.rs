use super::*;

fn seed() -> Value {
    let thread = "a".repeat(64);
    json!({"threads":[{
        "id":thread,"turnId":"b".repeat(64),"provider":"codex","title":"Tiếng Việt 🦀",
        "mode":"read-only","status":"completed","stopping":false,"archiveRevision":7,
        "messages":[
            {"role":"user","text":"Tiếng Việt\r\n<owner> e\u{301}","at_ms":1},
            {"role":"context","text":"PRIVATE CONTEXT","at_ms":2},
            {"role":"tool","text":"PRIVATE TOOL","at_ms":3},
            {"role":"assistant","text":"  answer 👩‍💻\n","at_ms":4},
            {"role":"system","text":"PRIVATE SYSTEM","at_ms":5}
        ],
        "session":"private-fixture-session"
    }], "receipts":{"send-fixture":dreaming_slp::sha256(b"literal owner request")},
       "selections":{"send-fixture":thread}})
}

fn history() -> History {
    serde_json::from_value(seed()).unwrap()
}

fn isolated() {
    for name in ["DREAMING_CODEX_BIN","DREAMING_CLAUDE_BIN","DREAMING_PEER_BIN",
        "DREAMING_COCKPIT_GRANT","DREAMING_TERMINAL_BIN"] {
        assert!(std::env::var_os(name).is_none(), "isolated fixture only");
    }
}

fn fixture(seed: Option<History>) -> (tempfile::TempDir, Host, Arc<same_file::Handle>) {
    isolated();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let project = project.canonicalize().unwrap();
    let root = Arc::new(same_file::Handle::from_path(&project).unwrap());
    let mut service = Service::open(&dir.path().join("data"), &project).unwrap();
    if let Some(seed) = seed {
        service.store.chat_write(&seed).unwrap();
    }
    // Existing local fixture construction, no listener or provider dispatch.
    let mut host = crate::host(service, "dreaming.localhost".into(), crate::embedded::ORIGIN.into(),
        None, |_, _| Ok(axum::body::Bytes::from_static(b"fixture"))).unwrap();
    host.knowledge_root = Some(root.clone());
    (dir, host, root)
}

fn proposal(host: &Host) -> ExportProposal {
    let revision = *host.revisions.borrow();
    ExportProposal {
        identity: ExportIdentity { project_id: host.native.project.clone(),
            thread_id: "a".repeat(64), turn_id: "b".repeat(64), workspace_revision: revision,
            archive_revision: 7 },
        read_epoch: host.native.fork_draft_epoch(revision).unwrap(),
        rows: vec![
            ExportRow { role: ExportRole::User, text: "Tiếng Việt\n<owner> e\u{301}".into() },
            ExportRow { role: ExportRole::Assistant, text: "  answer 👩‍💻\n".into() },
        ],
    }
}

fn verify(host: &Host, root: &Arc<same_file::Handle>, proposal: &ExportProposal)
    -> Result<VerifiedChatExport, Error>
{
    host.native.verify_chat_export(host, root, proposal)
}

#[test]
fn exact_durable_settled_direct_proof_copies_only_literal_positive_rows() {
    for (provider, mode) in [(Provider::Codex, Mode::ReadOnly), (Provider::Codex, Mode::WorkspaceWrite),
        (Provider::Claude, Mode::ReadOnly)]
    {
        for status in ["completed", "failed", "interrupted"] {
            let mut h = history();
            h.threads[0].provider = provider;
            h.threads[0].mode = mode;
            h.threads[0].status = status.into();
            let (_dir, host, root) = fixture(Some(h));
            let p = proposal(&host);
            let before = {
                let service = host.service.lock().unwrap();
                (service.store.owner_history_chat_read::<Value>().unwrap(),
                    std::fs::read(service.data.join("dreaming.sqlite3")).unwrap())
            };
            let proof = verify(&host, &root, &p).unwrap();
            assert!(proof.identity() == &p.identity);
            assert_eq!(proof.provider(), provider);
            assert_eq!(proof.mode(), if mode == Mode::ReadOnly { "read-only" } else { "workspace-write" });
            assert_eq!(proof.status(), status);
            assert_eq!(proof.title(), Some("Tiếng Việt 🦀"));
            assert_eq!(proof.rows().len(), 2);
            assert_eq!(proof.rows()[0].role.as_str(), "user");
            assert_eq!(proof.rows()[0].text, "Tiếng Việt\r\n<owner> e\u{301}");
            assert_eq!(proof.rows()[1].role.as_str(), "assistant");
            assert_eq!(proof.rows()[1].text, "  answer 👩‍💻\n");
            assert!(proof.rows().iter().all(|r| !r.text.contains("PRIVATE") && !r.text.contains("session")));
            assert!(proof.same_prepared(&verify(&host, &root, &p).unwrap()));
            let service = host.service.lock().unwrap();
            assert_eq!(service.store.owner_history_chat_read::<Value>().unwrap(), before.0);
            assert_eq!(std::fs::read(service.data.join("dreaming.sqlite3")).unwrap(), before.1);
            assert!(service.store.next_queued("native.slp.step.v1").unwrap().is_none());
        }
    }
}

#[test]
fn known_owner_history_vetoes_completed_relay_sender_recipient_and_supervisor() {
    for (sender, recipient) in [("a".repeat(64), "c".repeat(64)), ("c".repeat(64), "a".repeat(64))] {
        let mut v = serde_json::to_value(history()).unwrap();
        // Matching receipt count does not convert a synthetic "user" wrapper
        // or either participant in a completed Relay into a direct owner.
        v["relay"]["exchanges"] = json!([{
            "sender":sender,"recipient":recipient,"generation":1,"turn":"finished-peer",
            "offset":1,"route":null,"seq":null,"delivery":null,"done":true
        }]);
        v["threads"][0]["messages"][0]["text"] = json!(
            "Compose one concise question for the selected peer. Your next answer will be shared with that peer. Do not include credentials, files or unrelated context. Operator request:\nfixture");
        let h: History = serde_json::from_value(v).unwrap();
        let (_dir, host, root) = fixture(Some(h));
        let mut p = proposal(&host);
        p.rows[0].text = "Compose one concise question for the selected peer. Your next answer will be shared with that peer. Do not include credentials, files or unrelated context. Operator request:\nfixture".into();
        assert!(verify(&host, &root, &p).is_err());
    }
    for (source, supervisor) in [("a".repeat(64), "c".repeat(64)), ("c".repeat(64), "a".repeat(64))] {
        let mut v = serde_json::to_value(history()).unwrap();
        v["relay"]["supervisors"] = json!([{
            "projectId":"fixture","requestId":"historical-supervision","threadId":source,
            "missionId":null,"provider":"codex","model":null,"systemPrompt":"fixture",
            "enabled":false,"observeTranscript":false,"observeTools":false,"observeFiles":false,
            "allowSend":false,"generation":1,"supervisorThreadId":supervisor,"historyStart":0,
            "observations":[]
        }]);
        let h: History = serde_json::from_value(v).unwrap();
        let (_dir, host, root) = fixture(Some(h));
        assert!(verify(&host, &root, &proposal(&host)).is_err());
    }
}

#[test]
fn unknown_legacy_mixed_history_is_denied_despite_ordinary_visible_roles() {
    for case in 0..5 {
        let mut h = history();
        match case {
            0 => h.selections.clear(),
            1 => { h.receipts.clear(); },
            2 => { h.receipts.insert("send-fixture".into(), "legacy-opaque".into()); },
            3 => { h.threads[0].messages[1].role = "peer".into(); },
            _ => { h.threads[0].messages[2].role = "future-private-role".into(); },
        }
        let (_dir, host, root) = fixture(Some(h));
        assert!(verify(&host, &root, &proposal(&host)).is_err(), "case {case}");
    }
}

#[test]
fn current_private_active_or_unsupported_thread_is_never_exported() {
    for case in 0..10 {
        let mut v = seed();
        let t = &mut v["threads"][0];
        match case {
            0 => t["archived"] = json!(true),
            1 => t["stopping"] = json!(true),
            2 => t["status"] = json!("running"),
            3 => t["status"] = json!("unknown"),
            4 => t["approval"] = json!({"id":"held","description":"private"}),
            5 => t["supervisorFor"] = json!("other"),
            6 => t["cockpitPin"] = json!({"instanceId":"fixture","execution":"native_codex",
                "requested":"fixture-model","effective":"fixture-model","reasoning":null,"observedAt":1}),
            7 => t["profile"] = json!({"id":"fixture","version":1,"name":"fixture",
                "manifestDigest":dreaming_slp::sha256(b"fixture"),"contextDigest":dreaming_slp::sha256(b"fixture"),
                "injection":dreaming_slp::Injection::System,"requested":[],"effective":[],
                "loadedSkills":0,"omittedOptional":0,"sent":true}),
            8 => { t["mode"] = json!("workspace-write"); t["provider"] = json!("claude"); },
            _ => t["status"] = json!("approval"),
        }
        let h: History = serde_json::from_value(v).unwrap();
        let (_dir, host, root) = fixture(Some(h));
        assert!(verify(&host, &root, &proposal(&host)).is_err(), "case {case}");
    }
    let (_dir, host, root) = fixture(Some(history()));
    let (sender, _receiver) = mpsc::channel(1);
    host.native.state.lock().unwrap().active.insert("b".repeat(64), sender);
    assert!(verify(&host, &root, &proposal(&host)).is_err());
}

#[test]
fn union_identity_and_stale_view_are_rejected_even_with_matching_roles() {
    let (_dir, host, root) = fixture(Some(history()));
    for case in 0..7 {
        let mut p = proposal(&host);
        match case {
            0 => p.identity.project_id = dreaming_slp::sha256(b"foreign"),
            1 => p.identity.thread_id = "d".repeat(64),
            2 => p.identity.turn_id = "d".repeat(64),
            3 => p.identity.archive_revision += 1,
            4 => p.identity.workspace_revision += 1,
            5 => p.read_epoch = dreaming_slp::sha256(b"stale"),
            _ => p.identity.thread_id = "legacy".into(),
        }
        assert!(verify(&host, &root, &p).is_err(), "case {case}");
    }
    let old = proposal(&host);
    host.native.invalidate_readbacks();
    assert!(verify(&host, &root, &old).is_err());
    assert!(verify(&host, &root, &proposal(&host)).is_ok());
    for reused_turn in [false, true] {
        let mut h = history();
        let mut second = h.threads[0].clone();
        if reused_turn { second.id = "c".repeat(64); } else { second.turn_id = "c".repeat(64); }
        h.threads.push(second);
        let (_dir, host, root) = fixture(Some(h));
        assert!(verify(&host, &root, &proposal(&host)).is_err());
    }
}

#[test]
fn live_terminal_without_matching_durable_selected_state_is_denied() {
    let (_dir, host, root) = fixture(Some(history()));
    let p = proposal(&host);
    for case in 0..9 {
        let mut durable = history();
        match case {
            0 => durable.threads[0].status = "failed".into(),
            1 => durable.threads[0].messages[0].text = "different user text".to_owned().into(),
            2 => durable.threads[0].messages[2].text = "different hidden tool".to_owned().into(),
            3 => durable.threads[0].messages[3].at_ms += 1,
            4 => { durable.receipts.insert("send-fixture".into(), dreaming_slp::sha256(b"changed")); },
            5 => {
                durable.selections.remove("send-fixture");
                durable.selections.insert("different-send".into(), "a".repeat(64));
                durable.receipts.insert("different-send".into(), dreaming_slp::sha256(b"fixture"));
            },
            6 => durable.threads[0].session = Some("different-transport".into()),
            7 => durable.threads[0].title_revision += 1,
            _ => durable.threads[0].messages[0].role = "assistant".into(),
        }
        host.service.lock().unwrap().store.chat_write(&durable).unwrap();
        assert!(verify(&host, &root, &p).is_err(), "case {case}");
    }
    let (_dir, host, root) = fixture(None);
    *host.native.state.lock().unwrap() = history();
    assert!(verify(&host, &root, &proposal(&host)).is_err(), "no durable singleton");
    host.service.lock().unwrap().store.chat_write(&json!({"invalid":"fixture"})).unwrap();
    assert!(verify(&host, &root, &proposal(&host)).is_err(), "malformed durable singleton");
    host.service.lock().unwrap().store.chat_write(
        &json!({"oversized":"x".repeat(MAX_SELECTED_BYTES+1)})).unwrap();
    assert!(verify(&host, &root, &proposal(&host)).is_err(), "oversized durable BLOB");
}

#[test]
fn durable_workspace_revision_and_saturated_epoch_are_independent_fences() {
    let (_dir, host, root) = fixture(Some(history()));
    let p = proposal(&host);
    assert!(verify(&host,&root,&p).is_ok());
    host.service.lock().unwrap().store.mutate("local-owner","fixture-revision-drift",&"synthetic no-change",
        |_snapshot:&mut dreaming_store::Snapshot<Value>, _tx| Ok(())).unwrap();
    assert_eq!(*host.revisions.borrow(),p.identity.workspace_revision);
    assert!(verify(&host,&root,&p).is_err(), "durable revision independently changed");

    let (_dir, host, root) = fixture(Some(history()));
    let p = proposal(&host);
    host.native.read_generation.store(u64::MAX, Ordering::Relaxed);
    assert!(host.native.fork_draft_epoch(p.identity.workspace_revision).is_none());
    assert!(verify(&host,&root,&p).is_err(), "saturated epoch");
}

#[test]
fn only_complete_bounded_literal_positive_projection_matches() {
    let (_dir, host, root) = fixture(Some(history()));
    for case in 0..8 {
        let mut p = proposal(&host);
        match case {
            0 => { p.rows.remove(1); },
            1 => p.rows.swap(0,1),
            2 => p.rows[0].role = ExportRole::Assistant,
            3 => p.rows[1].text = p.rows[1].text.trim().to_owned(),
            4 => p.rows[0].text = "PRIVATE CONTEXT".into(),
            5 => p.rows[0].text = "bad\0text".into(),
            6 => p.rows[0].text = "x".repeat(MAX_POSITIVE_BYTES+1),
            _ => p.rows[0].text = p.rows[0].text.replace('\n', "\r\n"),
        }
        assert!(verify(&host, &root, &p).is_err(), "case {case}");
    }
    for case in 0..3 {
        let mut h = history();
        if case == 0 {
            h.threads[0].messages[0].text = "a".repeat(MAX_POSITIVE_BYTES+1).into();
        } else if case == 1 {
            h.threads[0].messages.extend((0..MAX_POSITIVE_ROWS).map(|_| Message {
                role:"assistant".into(),at_ms:0,text:"".to_owned().into()
            }));
        } else {
            h.threads[0].messages.extend((0..MAX_PROVENANCE_ROWS).map(|_| Message {
                role:"tool".into(),at_ms:0,text:"".to_owned().into()
            }));
        }
        let (_dir, host, root) = fixture(Some(h));
        assert!(verify(&host, &root, &proposal(&host)).is_err(), "bounded case {case}");
    }
}

#[test]
fn renewed_positive_scope_cannot_adopt_changed_hidden_custody_or_receipts() {
    let (_dir, host, root) = fixture(Some(history()));
    let p = proposal(&host);
    let old = verify(&host, &root, &p).unwrap();
    for case in 0..3 {
        let mut h = history();
        match case {
            0 => h.threads[0].messages[2].text = "changed hidden fixture".to_owned().into(),
            1 => { h.receipts.insert("send-fixture".into(), dreaming_slp::sha256(b"changed")); },
            _ => h.threads[0].title = "second title".into(),
        }
        host.service.lock().unwrap().store.chat_write(&h).unwrap();
        *host.native.state.lock().unwrap() = h;
        let fresh = verify(&host, &root, &p).unwrap();
        assert!(!old.same_prepared(&fresh), "case {case}");
    }
}

#[cfg(unix)]
#[test]
fn held_physical_root_replacement_and_busy_locks_fail_closed() {
    let (dir, host, root) = fixture(Some(history()));
    let p = proposal(&host);
    let foreign = Arc::new(same_file::Handle::from_path(dir.path()).unwrap());
    assert!(verify(&host, &foreign, &p).is_err());
    {
        let _held = host.native.state.lock().unwrap();
        assert!(verify(&host, &root, &p).is_err());
    }
    {
        let _held = host.service.lock().unwrap();
        assert!(verify(&host, &root, &p).is_err());
    }
    assert!(verify(&host, &root, &p).is_ok());
    let path = host.native.cwd.clone();
    std::fs::rename(&path, dir.path().join("old-project")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(verify(&host, &root, &p).is_err());
}
