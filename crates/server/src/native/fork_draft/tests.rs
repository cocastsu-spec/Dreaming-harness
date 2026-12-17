use super::*;
use crate::embedded::{Embedded, ORIGIN, WINDOW};
use axum::{
    body::{to_bytes, Body},
    http::{header, Request},
};
use std::{fs, path::Path};
use tower::ServiceExt;

const SELECTED: &str = "selected user 🦀\nsecond line";
const RESUME: &str = "private-provider-resume-fixture";
const AFTER: &str = "nontransferred later answer";

fn history() -> History {
    serde_json::from_value(json!({
        "threads":[{
            "id":"source",
            "provider":"codex",
            "title":"Original",
            "turnId":"turn-3",
            "status":"completed",
            "stopping":false,
            "session":RESUME,
            "archiveRevision":4,
            "messages":[
                {"role":"user","text":"earlier user"},
                {"role":"assistant","text":"earlier <b>answer</b>"},
                {"role":"tool","text":"private tool bytes"},
                {"role":"context","text":"private different actor"},
                {"role":"system","text":"system markers"},
                {"role":"user","text":SELECTED},
                {"role":"assistant","text":AFTER},
                {"role":"user","text":SELECTED}
            ]
        }],
        "receipts":{
            "send-1":dreaming_slp::sha256(b"fixture native send 1"),
            "send-2":dreaming_slp::sha256(b"fixture native send 2"),
            "send-3":dreaming_slp::sha256(b"fixture native send 3")
        },
        "selections":{"send-1":"source","send-2":"source","send-3":"source"}
    }))
    .unwrap()
}

fn source(project: &str, epoch: &str) -> Source {
    Source {
        project_id: project.into(),
        read_epoch: epoch.into(),
        thread_id: "source".into(),
        turn_id: "turn-3".into(),
        archive_revision: 4,
        message_index: 5,
        text: SELECTED.into(),
    }
}

#[test]
fn selected_index_slices_only_earlier_allowed_text_and_does_not_change_source() {
    let h = history();
    let input = serde_json::to_vec(&h).unwrap();
    let epoch = dreaming_slp::sha256(b"temporary preview generation");
    let src = source("p", &epoch);
    let receipt = project(
        "p",
        &epoch,
        &h,
        Query::Preview {
            source: src.clone(),
        },
    )
    .unwrap();
    assert_eq!(receipt.material.source, src);
    assert_eq!(
        receipt.material.earlier,
        [
            Quote {
                role: Role::User,
                text: "earlier user".into()
            },
            Quote {
                role: Role::Assistant,
                text: "earlier <b>answer</b>".into()
            }
        ]
    );
    assert_eq!(receipt.material.omitted.non_dialogue, 3);
    assert_eq!(
        receipt.material.draft_text(false).as_deref(),
        Some(SELECTED)
    );
    let listed = choices("p", &epoch, &h, src.anchor()).unwrap();
    assert_eq!(
        listed
            .choices
            .iter()
            .map(|row| row.message_index)
            .collect::<Vec<_>>(),
        [7, 5, 0]
    );
    let bytes = serde_json::to_string(&receipt).unwrap();
    for absent in [
        RESUME,
        AFTER,
        "private tool bytes",
        "private different actor",
        "system markers",
    ] {
        assert!(!bytes.contains(absent));
    }
    let second = project(
        "p",
        &epoch,
        &h,
        Query::Confirm {
            source: src,
            preview_digest: receipt.preview_digest.clone(),
        },
    )
    .unwrap();
    assert_eq!(second, receipt);
    assert_eq!(serde_json::to_vec(&h).unwrap(), input);
}

#[test]
fn denied_on_scope_state_or_message_mismatch_and_same_turn_changed_prefix() {
    let epoch = dreaming_slp::sha256(b"read scope");
    let src = source("p", &epoch);
    let preview = |h: &History, source: Source| project("p", &epoch, h, Query::Preview { source });
    for invalid_source in [
        Source {
            project_id: "different".into(),
            ..src.clone()
        },
        Source {
            read_epoch: dreaming_slp::sha256(b"restart"),
            ..src.clone()
        },
        Source {
            turn_id: "stale turn".into(),
            ..src.clone()
        },
        Source {
            archive_revision: 3,
            ..src.clone()
        },
        Source {
            text: "mismatched text".into(),
            ..src.clone()
        },
        Source {
            message_index: 3,
            text: "private different actor".into(),
            ..src.clone()
        },
    ] {
        assert!(matches!(
            preview(&history(), invalid_source),
            Err(Error::Conflict)
        ));
    }
    let mut h = history();
    let receipt = preview(&h, src.clone()).unwrap();
    h.threads[0].messages[1]
        .text
        .push_str(" changed before review");
    assert!(matches!(
        project(
            "p",
            &epoch,
            &h,
            Query::Confirm {
                source: src.clone(),
                preview_digest: receipt.preview_digest
            }
        ),
        Err(Error::Conflict)
    ));
    for case in 0..8 {
        let mut h = history();
        let thread = &mut h.threads[0];
        match case {
            0 => thread.archived = true,
            1 => thread.status = "running".into(),
            2 => thread.status = "failed".into(),
            3 => thread.mode = Mode::WorkspaceWrite,
            4 => thread.supervisor_for = Some("not-direct".into()),
            5 => thread.stopping = true,
            6 => {
                thread.approval = Some(Approval {
                    id: "old".into(),
                    description: "not carried".into(),
                })
            }
            _ => {
                let duplicate = thread.clone();
                h.threads.push(duplicate);
            }
        }
        assert!(
            matches!(preview(&h, src.clone()), Err(Error::Conflict)),
            "case {case}"
        );
    }
}

#[test]
fn bounded_before_window_accounts_for_non_dialogue_and_utf8_bytes() {
    let h = history();
    let epoch = dreaming_slp::sha256(b"view");
    let mut src = source("p", &epoch);
    let seq: Vec<_> = (0..MAX_LOOKBACK + 11)
        .map(|i| Message {
            at_ms: i as u64,
            role: if i == MAX_LOOKBACK + 10 {
                "tool"
            } else {
                "user"
            }
            .into(),
            text: if i == MAX_LOOKBACK + 9 {
                "🦀".repeat(MAX_CONTEXT / 4 + 1).into()
            } else {
                format!("human {i}").into()
            },
        })
        .collect();
    src.message_index = seq.len() as u32;
    let material = project_material(src, &seq);
    assert_eq!(material.earlier.len(), MAX_QUOTES);
    assert_eq!(material.omitted.older, 11);
    assert_eq!(material.omitted.non_dialogue, 1);
    assert_eq!(material.omitted.size_or_format, 1);
    assert_eq!(
        material.omitted.limit,
        (MAX_LOOKBACK - MAX_QUOTES - 2) as u32
    );
    assert!(material.valid());
    assert_eq!(h.threads[0].messages[6].text.as_str(), AFTER);
}

#[test]
fn legacy_and_known_completed_relay_with_matching_selection_counts_have_no_chooser() {
    let epoch = dreaming_slp::sha256(b"owner source");
    let src = source("p", &epoch);
    let reject = |h: &History| {
        assert!(matches!(
            choices("p", &epoch, h, src.anchor()),
            Err(Error::Rejected(_))
        ));
        assert!(matches!(
            project(
                "p",
                &epoch,
                h,
                Query::Preview {
                    source: src.clone()
                }
            ),
            Err(Error::Rejected(_))
        ));
    };
    let mut h = history();
    h.selections.remove("send-2"); // unproven historical operator row
    reject(&h);
    let mut h = history();
    h.receipts.insert("send-2".into(), "legacy-opaque".into());
    reject(&h);
    let mut h = history();
    h.threads[0].messages[3].role = "peer".into(); // missing or partial historical ledger
    reject(&h);
    for (sender, recipient) in [("source", "other"), ("other", "source")] {
        let mut json = serde_json::to_value(history()).unwrap();
        // Exact completed on-disk Relay shape from send_peer's durable
        // Exchange; assert the independent veto even with a matching native
        // receipt count and without relying on any wrapper text marker.
        json["relay"]["exchanges"] = json!([{
            "sender":sender,"recipient":recipient,"generation":1,"turn":"finished-peer",
            "offset":1,"route":null,"seq":null,"delivery":null,"done":true
        }]);
        let h = serde_json::from_value::<History>(json).unwrap();
        assert!(h.relay.archive_dependencies().next().is_none());
        reject(&h);
    }
}

#[test]
fn exact_picker_bounds_enforced_for_both_preview_and_confirm() {
    let epoch = dreaming_slp::sha256(b"bounded view");
    let mut h = history();
    h.threads[0].messages.clear();
    h.selections.clear();
    h.receipts.clear();
    for i in 0..130 {
        let req = format!("direct-{i}");
        h.threads[0].message("user", format!("owner message {i}"));
        h.receipts
            .insert(req.clone(), dreaming_slp::sha256(req.as_bytes()));
        h.selections.insert(req, "source".into());
    }
    let mut src = source("p", &epoch);
    let replies = choices("p", &epoch, &h, src.anchor()).unwrap().choices;
    assert_eq!(replies.len(), 24);
    assert_eq!(
        (
            replies[0].message_index,
            replies.last().unwrap().message_index
        ),
        (129, 106)
    );
    for i in [0, 105] {
        src.message_index = i;
        src.text = format!("owner message {i}");
        assert!(matches!(
            project(
                "p",
                &epoch,
                &h,
                Query::Preview {
                    source: src.clone()
                }
            ),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            project(
                "p",
                &epoch,
                &h,
                Query::Confirm {
                    source: src.clone(),
                    preview_digest: dreaming_slp::sha256(b"fake-equivalent")
                }
            ),
            Err(Error::Conflict)
        ));
    }
    h.threads[0].messages.drain(1..);
    h.selections.retain(|k, _| k == "direct-0");
    for _ in 0..128 {
        h.threads[0].message("tool", "internal-only".into());
    }
    src.message_index = 0;
    src.text = "owner message 0".into();
    assert!(matches!(
        choices("p", &epoch, &h, src.anchor()),
        Err(Error::Rejected(_))
    ));
    assert!(matches!(
        project("p", &epoch, &h, Query::Preview { source: src }),
        Err(Error::Conflict)
    ));
}

fn fixture(root: &Path) -> Service {
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    let mut service = Service::open(&root.join("data"), &project).unwrap();
    service.store.chat_write(&history()).unwrap();
    service
}

fn private_query(arr: &Query) -> Request<Vec<u8>> {
    Request::post(format!("dreaming://localhost{ROUTE}"))
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-dreaming-view", "workspace")
        .body(serde_json::to_vec(arr).unwrap())
        .unwrap()
}

async fn view(app: &Embedded) -> Value {
    let req = Request::get("dreaming://localhost/api/v1/chat")
        .header("x-dreaming-view", "workspace")
        .body(Vec::new())
        .unwrap();
    let r = app.handle(WINDOW, req).await;
    assert_eq!(r.status(), 200);
    serde_json::from_slice(r.body()).unwrap()
}

#[tokio::test]
async fn private_route_readback_is_bound_to_app_and_restarts_retire_it() {
    let temp = tempfile::tempdir().unwrap();
    let app = Embedded::new(fixture(temp.path()), [b"fixture"; 5]).unwrap();
    let data = view(&app).await;
    let src = source(
        data["projectId"].as_str().unwrap(),
        data["forkDraftEpochV1"].as_str().unwrap(),
    );
    let q = Query::Preview {
        source: src.clone(),
    };
    assert_eq!(
        app.handle("other-window", private_query(&q)).await.status(),
        403
    );
    let mut wrong_origin = private_query(&q);
    wrong_origin
        .headers_mut()
        .insert(header::ORIGIN, "https://elsewhere.invalid".parse().unwrap());
    assert_eq!(app.handle(WINDOW, wrong_origin).await.status(), 403);
    let mut spoof = private_query(&q);
    spoof.headers_mut().insert(
        header::COOKIE,
        "dreaming_session=not-authority".parse().unwrap(),
    );
    assert_eq!(app.handle(WINDOW, spoof).await.status(), 403);
    let mut no_marker = private_query(&q);
    no_marker.headers_mut().remove("x-dreaming-view");
    assert_eq!(app.handle(WINDOW, no_marker).await.status(), 403);

    let output = app.handle(WINDOW, private_query(&q)).await;
    assert_eq!(output.status(), 200);
    assert_eq!(output.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!output.headers().contains_key(header::SET_COOKIE));
    let body = serde_json::from_slice::<Receipt>(output.body()).unwrap();
    assert_eq!(body.material.source, src);
    let confirm = Query::Confirm {
        source: src,
        preview_digest: body.preview_digest.clone(),
    };
    assert_eq!(
        app.handle(WINDOW, private_query(&confirm)).await.status(),
        200
    );
    assert_eq!(data, view(&app).await);
    drop(app);

    let fresh_service =
        Service::open(&temp.path().join("data"), &temp.path().join("project")).unwrap();
    // Reopening yields new randomized HashMap iteration order. Compare
    // the full typed persisted content (including every receipt, selection,
    // and private original session), not serializer key ordering.
    assert_eq!(
        serde_json::to_value(fresh_service.store.chat_read::<History>().unwrap()).unwrap(),
        serde_json::to_value(history()).unwrap()
    );
    let restarted = Embedded::new(fresh_service, [b"fixture"; 5]).unwrap();
    assert_eq!(
        restarted
            .handle(WINDOW, private_query(&confirm))
            .await
            .status(),
        409
    );

    let data = view(&restarted).await;
    let src = source(
        data["projectId"].as_str().unwrap(),
        data["forkDraftEpochV1"].as_str().unwrap(),
    );
    let project = temp.path().join("project");
    fs::rename(&project, temp.path().join("retired-project")).unwrap();
    fs::create_dir(&project).unwrap();
    assert_eq!(
        restarted
            .handle(WINDOW, private_query(&Query::Preview { source: src }))
            .await
            .status(),
        409
    );
}

#[tokio::test]
async fn authenticated_paired_network_never_mounts_this_capability() {
    let temp = tempfile::tempdir().unwrap();
    let port = "127.0.0.1:41910";
    let origin = format!("http://{port}");
    let token = crate::key().unwrap();
    let host = crate::host(
        fixture(temp.path()),
        port.into(),
        origin.clone(),
        Some(token.clone()),
        |_, _| Ok(axum::body::Bytes::from_static(b"fixture")),
    )
    .unwrap();
    let network = crate::router(host, true);
    let request = |method: &str, path: &str, cookie: Option<&str>, body: String| {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, port)
            .header(header::ORIGIN, origin.as_str())
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            b = b.header(header::COOKIE, cookie);
        }
        b.body(Body::from(body)).unwrap()
    };
    let p = network
        .clone()
        .oneshot(request(
            "POST",
            "/api/v1/pair",
            None,
            json!({"token":token}).to_string(),
        ))
        .await
        .unwrap();
    assert_eq!(p.status(), 200);
    let cookie = p.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let get = network
        .clone()
        .oneshot(request("GET", "/api/v1/chat", Some(&cookie), String::new()))
        .await
        .unwrap();
    assert_eq!(get.status(), 200);
    let snapshot: Value =
        serde_json::from_slice(&to_bytes(get.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert!(snapshot.get("forkDraftEpochV1").is_none());
    for cookie in [None, Some(cookie.as_str())] {
        let r = network
            .clone()
            .oneshot(request("POST", ROUTE, cookie, "{}".into()))
            .await
            .unwrap();
        assert_eq!(
            r.status().as_u16(),
            if cookie.is_some() { 405 } else { 401 }
        );
        let body = to_bytes(r.into_body(), 1024).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains(SELECTED));
    }
}
