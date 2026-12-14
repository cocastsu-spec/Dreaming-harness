use super::*;

const OBSERVE: &str = "supervisor.observeMission";

fn consent(ws: &Value, req: &str, idx: Option<usize>, enabled: bool) -> Value {
    let mut cmd = advisor_command(ws, req, idx, OBSERVE);
    cmd["payload"]["observe"] = json!(enabled);
    cmd
}

fn stop(ws: &Value) -> Value {
    let m = &ws["missions"][0];
    json!({"action":"stop","requestId":"stop-observed","projectId":ws["projectId"],
         "missionId":m["id"],"expectedRevision":m["revision"],"generation":m["generation"],"payload":{}})
}

async fn attached_sibling(app: &Router, cookie: &str) -> Value {
    let mut ws = two_missions(app, cookie).await;
    for (scope, id) in [(None, "base"), (Some(0), "focused"), (Some(1), "neighbor")] {
        let attached = post(
            app,
            cookie,
            advisor_command(&ws, id, scope, "supervisor.attach"),
        )
        .await;
        assert_eq!(attached.0, 200);
        ws = attached.2;
    }
    ws
}

#[tokio::test]
async fn grant_requires_cookie_exact_scope_and_revision_and_never_allows_client_events() {
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = attached_sibling(&app, &cookie).await;
    assert!(ws["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!(OBSERVE)));
    let valid = consent(&ws, "approve", Some(0), true);
    assert_eq!(post(&app, "", valid.clone()).await.0, 401);
    assert_eq!(
        post(&app, &cookie, consent(&ws, "ordinary", None, true))
            .await
            .0,
        422
    );
    for (k, v, code) in [
        ("projectId", json!("other"), 422),
        ("missionId", ws["missions"][1]["id"].clone(), 422),
        ("expectedRevision", json!(0), 409),
        ("generation", json!(0), 409),
        (
            "payload",
            json!({"threadId":valid["payload"]["threadId"],"observe":true,"status":"stopped"}),
            422,
        ),
    ] {
        let mut cmd = valid.clone();
        cmd[k] = v;
        assert_eq!(post(&app, &cookie, cmd).await.0, code, "{k}");
    }
    assert_eq!(request(&app, WS, None, &cookie, HOST, "").await.2, ws);
    let allowed = post(&app, &cookie, valid.clone()).await;
    assert_eq!(allowed.0, 200);
    assert_eq!(post(&app, &cookie, valid).await.2, allowed.2);
    let panel = &allowed.2["missions"][0]["supervisor"];
    assert_eq!(panel["observingMission"], true);
    assert_eq!(panel["observations"].as_array().unwrap().len(), 1);
    let event = &panel["observations"][0];
    assert_eq!(event["kind"], "missionStatus");
    assert_eq!(event["status"], "planning");
    assert_eq!(event["target"]["missionId"], ws["missions"][0]["id"]);
    assert_eq!(event["cursor"], ws["missions"][0]["revision"]);
    assert_eq!(allowed.2["supervisor"], ws["supervisor"]);
    assert_eq!(allowed.2["missions"][1], ws["missions"][1]);
}

#[tokio::test]
async fn stop_and_local_observation_commit_together_without_duplicate_on_reopen() {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = attached_sibling(&app, &cookie).await;
    let granted = post(&app, &cookie, consent(&ws, "approve", Some(0), true)).await;
    assert_eq!(granted.0, 200);
    let mut stale = stop(&granted.2);
    stale["expectedRevision"] = json!(0);
    assert_eq!(post(&app, &cookie, stale).await.0, 409);
    assert_eq!(
        request(&app, WS, None, &cookie, HOST, "").await.2,
        granted.2
    );
    let cmd = stop(&granted.2);
    let saved = post(&app, &cookie, cmd.clone()).await;
    assert_eq!(saved.0, 200);
    let last = &saved.2["missions"][0];
    assert_eq!(last["status"], "stopped");
    let events = &last["supervisor"]["observations"];
    assert_eq!(events.as_array().unwrap().len(), 2);
    assert_eq!(events[1]["cursor"], last["revision"]);
    assert_eq!(events[1]["status"], "stopped");
    assert_eq!(saved.2["supervisor"], ws["supervisor"]);
    assert_eq!(saved.2["missions"][1], ws["missions"][1]);
    assert_eq!(post(&app, &cookie, cmd.clone()).await.2, saved.2);
    drop(app);
    let service = Service::open(&dir.path().join("data"), &dir.path().join("project")).unwrap();
    let (app, code) = application(service, dir.path(), 39123).unwrap();
    assert_eq!(post(&app, &cookie, cmd.clone()).await.0, 401);
    let paired = pair(&app, &code).await;
    assert_eq!(post(&app, &paired, cmd).await.2, saved.2);
    let revoke = consent(&saved.2, "withdraw", Some(0), false);
    let hidden = post(&app, &paired, revoke).await;
    assert_eq!(hidden.0, 200);
    let pane = &hidden.2["missions"][0]["supervisor"];
    assert_eq!(pane["observingMission"], false);
    assert_eq!(pane["observations"], json!([]));
    assert_eq!(pane["grants"], json!([]));
}
