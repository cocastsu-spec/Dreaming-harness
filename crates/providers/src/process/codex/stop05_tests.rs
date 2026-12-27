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
    assert!(stop_terminal(&good, "session", Some("turn")));
    assert!(!stop_terminal(&good, "session", None));
    assert!(!stop_terminal(&good, "unrelated", Some("turn")));
    assert!(!stop_terminal(&good, "session", Some("unrelated")));
    assert!(!stop_terminal(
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
        assert!(!stop_terminal(&frame, "session", Some("turn")));
    }
    for (status, error, accepted) in [
        ("completed", Value::Null, true),
        ("failed", json!({"message":"fixture failure"}), true),
        ("inProgress", Value::Null, false),
        ("unknown", Value::Null, false),
        ("completed", json!({"message":"contradictory"}), false),
    ] {
        let mut frame = good.clone();
        frame["params"]["turn"]["status"] = json!(status);
        frame["params"]["turn"]["error"] = error;
        assert_eq!(stop_terminal(&frame, "session", Some("turn")), accepted);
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
        assert!(!stop_terminal(&frame, "session", Some("turn")));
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
        send_interrupt(&mut pipe, "session", "turn", deadline),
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
import json, os, sys, time

terminal, mode, when = sys.argv[1:4]
mission = mode == "mission"

def read(method):
    msg = json.loads(sys.stdin.readline())
    assert msg["method"] == method, msg
    return msg

def send(msg):
    print(json.dumps(msg), flush=True)

def reply(method, result):
    request = read(method)
    send(dict(id=request["id"], result=result))
    return request

reply("initialize", {"userAgent": "dreaming/0.177.0"} if mission else {})
read("initialized")
reply("account/read", {"requiresOpenaiAuth": False})
if mission:
    reply("mcpServerStatus/list", {"data": []})
policy = "never" if mission else "untrusted"
opened = reply("thread/start", {
    "thread": {"id": "stop05-session"}, "cwd": os.getcwd(), "model": "fixture",
    "approvalPolicy": policy, "approvalsReviewer": "user",
    "sandbox": {"type": "readOnly", "networkAccess": False}
})
if mission:
    assert opened["params"]["environments"] == []
    assert opened["params"]["approvalPolicy"] == "never"
if terminal == "before-dispatch":
    assert not sys.stdin.read(), "request sent after local cancellation"
    sys.exit(0)
request = read("turn/start")
assert request["id"] == "turn"
assert request["params"]["threadId"] == "stop05-session"
if mission:
    assert request["params"]["environments"] == []
    assert request["params"]["approvalPolicy"] == "never"
if when in ("sent", "sent-notice"):
    # Stop was queued by Sent before a native ID was available. Neither
    # hybrid envelopes, foreign IDs nor an invalid ID can bind the interrupt.
    send({"id":"turn","method":"","result":{"turn":{
        "id":"hybrid", "status":"inProgress", "items":[]}}})
    send({"id":"turn","params":{"threadId":"other-thread"},"result":{"turn":{
        "id":"hybrid-params", "status":"inProgress", "items":[]}}})
    send({"id":"turn","params":{"threadId":"other-thread"},
        "error":{"code":-32603,"message":"hybrid params error"}})
    send({"id":"turn","result":{"turn":{
        "id":"foreign", "threadId":"other-thread", "status":"inProgress", "items":[]}}})
    send({"id":"turn","result":{"turn":{
        "id":"", "status":"inProgress", "items":[]}}})
    send({"id":"turn","method":"","error":{"code":-32603,"message":"hybrid error"}})
    send({"id":"hybrid-notice","method":"turn/started","params":{
        "threadId":"stop05-session","turn":{"id":"hybrid-notice"}}})
    send({"method":"turn/started","params":{
        "threadId":"stop05-session","turnId":"other-turn","turn":{"id":"bad-notice"}}})
if terminal == "rejected":
    send({"id":"turn","error":{"code":-32603,"message":"fixture rejection"}})
    assert not sys.stdin.read(), "interrupt sent without a valid turn"
    sys.exit(0)
if terminal == "full-stdin":
    # For Stop queued at Sent, delay the valid ID by two seconds before
    # witnessing full stdin. A fresh five-second interrupt budget is wrong.
    if when == "sent":
        time.sleep(2)
    # Open only the fixture process's own stdin pipe as a nonblocking
    # writer. Prove EAGAIN even on a one-byte write, then never read again.
    # No external file, command, provider or network is used.
    writer = os.open("/proc/self/fd/0", os.O_WRONLY | os.O_NONBLOCK)
    try:
        for size, attempts in ((4096, 1024), (1, 4096)):
            for _ in range(attempts):
                try:
                    os.write(writer, b"x" * size)
                except BlockingIOError:
                    break
            else:
                raise AssertionError("fixture stdin did not saturate")
    finally:
        os.close(writer)
if when == "sent-notice":
    send({"method":"turn/started","params":{"threadId":"stop05-session",
        "turn":{"id":"stop05-turn","status":"inProgress","items":[]}}})
else:
    send(dict(id=request["id"], result={"turn": {
        "id": "stop05-turn", "status": "inProgress", "items": []
    }}))
if terminal == "full-stdin":
    time.sleep(30)
    sys.exit(0)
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
# Unknown and in-progress statuses plus diagnostics are not terminal proof.
for status in ("inProgress", "unknown"):
    send({"method":"turn/completed","params":{"threadId":"stop05-session",
        "turn":{"id":"stop05-turn","status":status}}})
for retry in (False, True):
    send({"method":"error","params":{"threadId":"stop05-session","turnId":"stop05-turn",
        "willRetry":retry,"error":{"message":"fixture diagnostic"}}})
send({"id":"late-unsupported","method":"fixture/unsupported","params":{
    "threadId":"stop05-session","turnId":"stop05-turn"}})
if terminal != "disconnect":
    turn = {"id":"stop05-turn","status":terminal}
    if terminal == "failed":
        turn["error"] = {"message":"fixture terminal failure","codexErrorInfo":"sandboxError"}
    send({"method":"turn/completed","params":{"threadId":"stop05-session","turn":turn}})
else:
    os.close(1)
extra = sys.stdin.read()
assert not extra, ("unexpected frame after interrupt", extra)
"#;

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum StopMode {
    Direct,
    Standard,
    Mission,
}

#[cfg(target_os = "linux")]
async fn simulate_stop(when: &str, terminal: &str) -> Result<NativeEvent> {
    simulate_stop_for(when, terminal, StopMode::Direct).await
}

// One second of scheduling tolerance over the existing five-second limit.
// A delayed bind must consume more than that tolerance to detect a reset.
#[cfg(target_os = "linux")]
const FULL_STDIN_STOP_MAX: Duration = Duration::from_secs(6);
#[cfg(target_os = "linux")]
const DELAYED_BIND_MIN: Duration = Duration::from_millis(1500);

#[cfg(target_os = "linux")]
async fn simulate_stop_for(when: &str, terminal: &str, mode: StopMode) -> Result<NativeEvent> {
    let mode_name = match mode {
        StopMode::Direct => "direct",
        StopMode::Standard => "standard",
        StopMode::Mission => "mission",
    };
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let mut child = Command::new("/usr/bin/python3")
        .args(["-I", "-B", "-S", "-u", "-c", PEER, terminal, mode_name, when])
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
        no_tools: matches!(mode, StopMode::Mission),
    };
    let mut no_question = |_: &str| -> Option<String> { None };
    let purpose = match mode {
        StopMode::Direct => Purpose::Direct(None),
        StopMode::Standard => Purpose::Standard,
        StopMode::Mission => Purpose::Mission(&mut no_question),
    };
    let mut events = Vec::new();
    let mut stop_queued = None::<Instant>;
    let mut bind_delay = None::<Duration>;
    let result = timeout(
        Duration::from_secs(10),
        run(
            &request,
            &mut pipe,
            &mut rx,
            &mut |event| {
                if matches!(&event, NativeEvent::Started(_)) {
                    bind_delay = stop_queued.as_ref().map(|queued| queued.elapsed());
                }
                if (when == "session" && matches!(&event, NativeEvent::Session(_)))
                    || (matches!(when, "sent" | "sent-notice") && event == NativeEvent::Sent)
                    || (when == "started" && matches!(&event, NativeEvent::Started(_)))
                {
                    stop_queued = Some(Instant::now());
                    tx.try_send(NativeControl::Interrupt).unwrap();
                }
                events.push(event);
                Ok(())
            },
            None,
            None,
            purpose,
        ),
    )
    .await
    .expect("Stop exceeded the fixture watchdog");
    let elapsed = stop_queued.expect("fixture did not queue Stop").elapsed();
    drop(pipe);
    if terminal == "full-stdin" {
        // This is the event-to-result interval, not process reap or UI time.
        // The child witnessed full stdin before Started and never reads again.
        reap(&mut child).await.unwrap();
        assert!(elapsed >= STOP_LIMIT && elapsed < FULL_STDIN_STOP_MAX);
        if when == "sent" {
            let delay = bind_delay.expect("fixture did not bind after Stop");
            assert!(delay >= DELAYED_BIND_MIN && delay < STOP_LIMIT);
        }
    } else {
        assert!(timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
    }
    let expected = [
        NativeEvent::Session("stop05-session".into()),
        NativeEvent::Sending,
        NativeEvent::Sent,
        NativeEvent::Started("stop05-turn".into()),
    ];
    let count = if when == "session" {
        2
    } else if terminal == "rejected" {
        3
    } else {
        4
    };
    assert_eq!(events, expected[..count]);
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

#[cfg(target_os = "linux")]
async fn stop_terminals_for(mode: StopMode) {
    assert!(Path::new("/usr/bin/python3").is_file(), "NOT_RUN: inert Python fixture missing");
    assert_eq!(
        simulate_stop_for("session", "before-dispatch", mode).await.unwrap(),
        NativeEvent::Interrupted
    );
    assert_eq!(
        simulate_stop_for("sent", "interrupted", mode).await.unwrap(),
        NativeEvent::Interrupted
    );
    assert_eq!(
        simulate_stop_for("sent-notice", "interrupted", mode).await.unwrap(),
        NativeEvent::Interrupted
    );
    assert_eq!(
        simulate_stop_for("sent", "rejected", mode).await.unwrap_err(),
        "Codex rejected the turn. Check the model, quota and native sandbox."
    );
    assert_eq!(
        simulate_stop_for("started", "completed", mode).await.unwrap(),
        NativeEvent::Completed
    );
    assert_eq!(
        simulate_stop_for("started", "failed", mode).await.unwrap_err(),
        diagnostic::failure(&json!({"codexErrorInfo":"sandboxError"}))
    );
    assert_eq!(
        simulate_stop_for("started", "disconnect", mode).await.unwrap_err(),
        DISCONNECTED
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn standard_stop_waits_for_clean_id_and_exact_terminal_without_late_writes() {
    stop_terminals_for(StopMode::Standard).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn mission_stop_waits_for_clean_id_and_exact_terminal_without_late_writes() {
    stop_terminals_for(StopMode::Mission).await;
}

#[cfg(target_os = "linux")]
async fn stop_full_stdin_for(mode: StopMode) {
    assert!(
        Path::new("/usr/bin/python3").is_file() && Path::new("/proc/self/fd").is_dir(),
        "NOT_RUN: inert full-stdin fixture unavailable"
    );
    for when in ["started", "sent"] {
        assert_eq!(
            simulate_stop_for(when, "full-stdin", mode).await.unwrap_err(),
            STOP_UNCONFIRMED
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn standard_interrupt_dispatch_uses_stop_deadline_on_full_stdin() {
    stop_full_stdin_for(StopMode::Standard).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn mission_interrupt_dispatch_uses_stop_deadline_on_full_stdin() {
    stop_full_stdin_for(StopMode::Mission).await;
}
