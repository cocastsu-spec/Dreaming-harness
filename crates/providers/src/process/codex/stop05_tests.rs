use super::*;

#[tokio::test]
async fn expired_stop_does_not_poll_a_write_even_if_it_could_finish() {
    let result = within_stop_deadline(
        Instant::now(),
        std::future::poll_fn(|_| panic!("expired Stop polled a new write")),
    )
    .await;
    assert_eq!(result.unwrap_err(), STOP_UNCONFIRMED);
}

#[tokio::test]
async fn a_pending_interrupt_write_does_not_outlive_the_stop_deadline() {
    let result = within_stop_deadline(
        Instant::now() + Duration::from_millis(10),
        std::future::pending(),
    )
    .await;
    assert_eq!(result.unwrap_err(), STOP_UNCONFIRMED);
}

#[test]
fn direct_stop_requires_a_notification_for_the_exact_turn() {
    let good = json!({"method":"turn/completed","params":{
        "threadId":"session", "turnId":"turn", "turn":{"id":"turn","status":"interrupted"}
    }});
    assert!(direct_stop_terminal(&good, "session", Some("turn")));
    assert!(!direct_stop_terminal(&good, "session", None));
    assert!(!direct_stop_terminal(&good, "unrelated", Some("turn")));
    assert!(!direct_stop_terminal(&good, "session", Some("unrelated")));
    assert!(!direct_stop_terminal(
        &json!({"id":"interrupt","result":{}}),
        "session",
        Some("turn")
    ));
    for (path, value) in [
        ("id", json!("not-a-notification")),
        ("error", json!({"message":"failure"})),
        ("result", json!({})),
    ] {
        let mut frame = good.clone();
        frame[path] = value;
        assert!(!direct_stop_terminal(&frame, "session", Some("turn")));
    }
    for (path, value) in [
        ("/params/turnId", json!("unrelated")),
        ("/params/error", json!({"message":"contradictory"})),
        ("/params/turn/error", json!({"message":"contradictory"})),
        ("/params/turn/threadId", json!("unrelated")),
    ] {
        let mut frame = good.clone();
        let (root, key) = path.rsplit_once('/').unwrap();
        frame.pointer_mut(root).unwrap()[key] = value;
        assert!(!direct_stop_terminal(&frame, "session", Some("turn")));
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn direct_interrupt_dispatch_is_bounded_with_a_full_stdin_pipe() {
    if !Path::new("/usr/bin/python3").is_file() {
        eprintln!("NOT_RUN direct_interrupt_dispatch: /usr/bin/python3 unavailable");
        return;
    }
    // This inert child deliberately never reads from stdin. A real
    // saturated pipe exercises Pipe::write with no simulated I/O result.
    let mut child = Command::new("/usr/bin/python3")
        .args(["-I", "-B", "-S", "-c", "import time; time.sleep(10)"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut pipe = Pipe {
        input: child.stdin.take(),
        output: BufReader::new(child.stdout.take().unwrap()),
        partial: Vec::new(),
    };
    let filler = vec![b'x'; 4 * 1024 * 1024];
    assert!(timeout(
        Duration::from_millis(50),
        pipe.input.as_mut().unwrap().write_all(&filler),
    )
    .await
    .is_err());
    let deadline = Instant::now() + Duration::from_millis(50);
    let result = timeout(
        Duration::from_secs(3),
        send_interrupt(&mut pipe, "session", "turn", Some(deadline)),
    )
    .await
    .expect("interrupt write used its unrelated 15-second budget");
    assert_eq!(result.unwrap_err(), STOP_UNCONFIRMED);
    drop(pipe);
    reap(&mut child).await.unwrap();
}

// Real stdio, deterministic scripted peer. It reads only JSON from the test,
// never executes requested commands, uses no files, network, or credentials.
#[cfg(target_os = "linux")]
const PEER: &str = r#"
import json, os, sys

def read(method):
    msg = json.loads(sys.stdin.readline())
    assert msg["method"] == method, msg
    return msg

def send(msg):
    print(json.dumps(msg), flush=True)

def reply(method, result):
    request = read(method)
    send(dict(id=request["id"], result=result))

reply("initialize", {})
read("initialized")
reply("account/read", {"requiresOpenaiAuth": False})
reply("thread/start", {
    "thread": {"id": "stop05-session"}, "cwd": os.getcwd(), "model": "fixture",
    "approvalPolicy": "untrusted", "approvalsReviewer": "user",
    "sandbox": {"type": "readOnly", "networkAccess": False}
})
if sys.argv[1] == "before-dispatch":
    assert not sys.stdin.read(), "request sent after local cancellation"
    sys.exit(0)
request = read("turn/start")
assert request["id"] == "turn"
assert request["params"]["threadId"] == "stop05-session"
send(dict(id=request["id"], result={"turn": {
    "id": "stop05-turn", "status": "inProgress", "items": []
}}))
interrupt = read("turn/interrupt")
assert interrupt == {"id": "interrupt", "method": "turn/interrupt", "params": {
    "threadId": "stop05-session", "turnId": "stop05-turn"
}}, interrupt
send({"id": interrupt["id"], "result": {}})
# A duplicate matching start must not send a second interrupt.
send({"method": "turn/started", "params": {
    "threadId": "stop05-session", "turn": {"id": "stop05-turn"}
}})
# An unrelated terminal and a malformed matching response cannot settle Stop.
send({"method": "turn/completed", "params": {
    "threadId": "stop05-session", "turn": {"id": "other-turn", "status": "interrupted"}
}})
send({"id": "not-a-notification", "method": "turn/completed", "params": {
    "threadId": "stop05-session", "turn": {"id": "stop05-turn", "status": "interrupted"}
}})
send({"method": "turn/completed", "params": {
    "threadId": "stop05-session", "turn": {"id": "stop05-turn", "status": "interrupted",
                                         "error": {"message": "contradictory"}}
}})
send({"method": "turn/started", "params": {
    "threadId": "stop05-session", "turn": {"id": "malformed-second-start"}
}})
send({"id": "late-request", "method": "item/commandExecution/requestApproval", "params": {
    "threadId": "stop05-session", "turnId": "stop05-turn", "itemId": "late-item"
}})
if sys.argv[1] != "disconnect":
    send({"method": "turn/completed", "params": {
        "threadId": "stop05-session", "turn": {"id": "stop05-turn", "status": sys.argv[1]}
    }})
else:
    os.close(1)
extra = sys.stdin.read()
assert not extra, ("unexpected frame after interrupt", extra)
"#;

#[cfg(target_os = "linux")]
async fn simulate_stop(when: &str, terminal: &str) -> Result<NativeEvent> {
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let mut child = Command::new("/usr/bin/python3")
        .args(["-I", "-B", "-S", "-u", "-c", PEER, terminal])
        .env_clear()
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut pipe = Pipe {
        input: child.stdin.take(),
        output: BufReader::new(child.stdout.take().unwrap()),
        partial: Vec::new(),
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let request = NativeTurn {
        provider: Provider::Codex,
        cwd,
        resume: None,
        prompt: "Review an inert invoice sample.".into(),
        model: Some("fixture".into()),
        effort: None,
        writable: false,
        no_tools: false,
    };
    let mut events = Vec::new();
    let result = timeout(
        Duration::from_secs(10),
        run(
            &request,
            &mut pipe,
            &mut rx,
            &mut |event| {
                if (when == "session" && matches!(&event, NativeEvent::Session(_)))
                    || (when == "sent" && event == NativeEvent::Sent)
                    || (when == "started" && matches!(&event, NativeEvent::Started(_)))
                {
                    tx.try_send(NativeControl::Interrupt).unwrap();
                }
                events.push(event);
                Ok(())
            },
            None,
            None,
            Purpose::Direct(None),
        ),
    )
    .await
    .unwrap();
    drop(pipe);
    assert!(timeout(Duration::from_secs(3), child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    let expected = [
        NativeEvent::Session("stop05-session".into()),
        NativeEvent::Sending,
        NativeEvent::Sent,
        NativeEvent::Started("stop05-turn".into()),
    ];
    assert_eq!(events, expected[..if when == "session" { 2 } else { 4 }]);
    result
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn direct_stop_before_dispatch_does_not_write_a_turn_or_interrupt() {
    if !Path::new("/usr/bin/python3").is_file() {
        eprintln!("NOT_RUN direct_stop_before_dispatch: /usr/bin/python3 unavailable");
        return;
    }
    let result = simulate_stop("session", "before-dispatch").await;
    assert_eq!(result.unwrap(), NativeEvent::Interrupted);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn direct_stop_after_send_waits_for_id_and_does_not_resend() {
    if !Path::new("/usr/bin/python3").is_file() {
        eprintln!("NOT_RUN direct_stop_after_send: /usr/bin/python3 unavailable");
        return;
    }
    let result = simulate_stop("sent", "interrupted").await;
    assert_eq!(result.unwrap(), NativeEvent::Interrupted);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn direct_late_completion_is_not_interruption() {
    if !Path::new("/usr/bin/python3").is_file() {
        eprintln!("NOT_RUN direct_late_completion: /usr/bin/python3 unavailable");
        return;
    }
    let result = simulate_stop("started", "completed").await;
    assert_eq!(result.unwrap(), NativeEvent::Completed);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn direct_ack_then_disconnect_does_not_confirm_stop() {
    if !Path::new("/usr/bin/python3").is_file() {
        eprintln!("NOT_RUN direct_ack_then_disconnect: /usr/bin/python3 unavailable");
        return;
    }
    let result = simulate_stop("started", "disconnect").await;
    assert_eq!(result.unwrap_err(), DISCONNECTED);
}
