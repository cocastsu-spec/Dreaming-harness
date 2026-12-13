use dreaming_providers::*;
use serde_json::{json, Value};
use ProviderError::*;

fn selection(provider: Provider) -> (SendPermit, Value) {
    let permit = SendPermit {
        intent_id: "plan%3A1".into(),
        generation: 2,
        mission_id: "ship".into(),
        actor: "lead".into(),
        manifest_digest: "a".repeat(64),
        model: "catalog/known-pin".into(),
        binding: Binding {
            provider,
            instance_id: "agent:1".into(),
            session_id: "12345678-9abc-43de-abcd-123456789000".into(),
            thread_id: "原点%3A%2523".into(),
        },
    };
    let payload = json!({"generation":2,"mission_id":"ship","lead":"lead",
        "objective":"Read C:\\Tên dự án\\\r\n'$x!' and explain.",
        "manifest":{"profile_id":"approved","profile_version":3,"manifest_digest":permit.manifest_digest}});
    (permit, payload)
}
fn begin(p: &SendPermit, data: &Value) -> ProviderSession {
    ProviderSession::begin("lead.plan", &p.intent_id, p.generation, data, p)
        .unwrap()
        .0
}

#[test]
fn dispatch_requires_admission_and_exact_intent_scope() {
    let (mut p, data) = selection(Provider::Codex);
    let frame = dispatch("lead.plan", "plan%3A1", 2, &data, &p).unwrap();
    let Dispatch::Codex { request } = frame else {
        panic!()
    };
    assert_eq!(
        request,
        json!({"id":"plan%3A1","method":"turn/start","params":{
        "threadId":"原点%3A%2523","model":"catalog/known-pin",
        "input":[{"type":"text","text":data["objective"]}]}})
    );
    assert_eq!(dispatch("lead.plan", "plan:1", 2, &data, &p), Err(Stale));
    assert_eq!(
        dispatch("lead.plan", &p.intent_id, 3, &data, &p),
        Err(Stale)
    );
    assert_eq!(
        dispatch("stop", &p.intent_id, 2, &data, &p),
        Err(Unsupported)
    );
    let mut changed = data.clone();
    changed["generation"] = json!(1);
    assert_eq!(
        dispatch("lead.plan", &p.intent_id, 2, &changed, &p),
        Err(Stale)
    );
    p.manifest_digest = "b".repeat(64);
    assert_eq!(
        dispatch("lead.plan", &p.intent_id, 2, &data, &p),
        Err(Denied)
    );
}
#[test]
fn claude_resume_does_not_interpolate_content_into_argv_or_select_a_path() {
    let (mut p, data) = selection(Provider::Claude);
    let Dispatch::Claude { argv, stdin } =
        dispatch("lead.plan", &p.intent_id, 2, &data, &p).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        argv,
        [
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--resume",
            "12345678-9abc-43de-abcd-123456789000",
            "--model",
            "catalog/known-pin"
        ]
    );
    assert_eq!(stdin["message"]["content"], data["objective"]);
    p.binding.session_id = r"C:\Tên dự án\a.jsonl".into();
    assert_eq!(
        dispatch("lead.plan", &p.intent_id, 2, &data, &p),
        Err(Unsupported)
    );
    assert_eq!(inspect_thread(&p.binding, "read"), Err(Unsupported));
}
#[test]
fn stop_racing_start_survives_lost_read_and_late_start() {
    let (p, data) = selection(Provider::Codex);
    let mut session = begin(&p, &data);
    session.fence(2).unwrap();
    let mut session: ProviderSession =
        serde_json::from_slice(&serde_json::to_vec(&session).unwrap()).unwrap();
    session.fence(2).unwrap();
    assert_eq!(session.generation(), 3);
    assert_eq!(session.interrupt(&p.binding, None, "req"), Err(Unknown));
    session
        .started(&p.binding, &p.intent_id, "turn%3Ax")
        .unwrap();
    assert_eq!(session.phase(), &Phase::Fenced);
    assert_eq!(
        session.interrupt(&p.binding, Some("turn:x"), "req"),
        Err(Stale)
    );
    assert_eq!(
        session
            .interrupt(&p.binding, Some("turn%3Ax"), "req")
            .unwrap(),
        Dispatch::Codex {
            request: json!({"id":"req","method":"turn/interrupt","params":{
            "threadId":"原点%3A%2523","turnId":"turn%3Ax"}})
        }
    );
    assert_eq!(session.settle(&p.binding, "turn%3Ax", false), Err(Unknown));
    session.settle(&p.binding, "turn%3Ax", true).unwrap();
    assert_eq!(
        session.started(&p.binding, &p.intent_id, "turn%3Ax"),
        Err(Stale)
    );
    assert_eq!(session.phase(), &Phase::Stopped);
}
#[test]
fn pending_requests_resolve_once_and_do_not_leak_across_stop() {
    let (p, data) = selection(Provider::Codex);
    let mut session = begin(&p, &data);
    session.started(&p.binding, &p.intent_id, "turn").unwrap();
    let a = Approval {
        request: RequestId::Number(7),
        turn_id: "turn".into(),
        action_digest: "b".repeat(64),
    };
    let b = Approval {
        request: RequestId::Text("7".into()),
        ..a.clone()
    };
    session.observe_approval(&p.binding, a.clone()).unwrap();
    session.observe_approval(&p.binding, b.clone()).unwrap();
    assert_eq!(session.pending_approvals().count(), 2);
    let mut wrong = a.clone();
    wrong.action_digest = "d".repeat(64);
    assert_eq!(
        session.decide_codex(&p.binding, 2, &wrong, true),
        Err(Denied)
    );
    session.resolved(&p.binding, &a.request).unwrap();
    assert_eq!(session.decide_codex(&p.binding, 2, &a, true), Err(Stale));
    assert_eq!(
        session.decide_codex(&p.binding, 2, &b, false).unwrap(),
        json!({"id":"7","result":{"decision":"decline"}})
    );
    assert_eq!(session.decide_codex(&p.binding, 2, &b, true), Err(Stale));
    let delayed = Approval {
        request: RequestId::Number(8),
        ..a
    };
    session
        .observe_approval(&p.binding, delayed.clone())
        .unwrap();
    session.fence(2).unwrap();
    assert_eq!(session.pending_approvals().count(), 0);
    assert_eq!(
        session.decide_codex(&p.binding, 2, &delayed, true),
        Err(Stale)
    );
}
#[test]
fn codex_windows_display_is_exact_even_when_quotes_switch() {
    let shell = r"C:\Tên dự án\pwsh.exe";
    let observed = r#""C:\\Tên dự án\\pwsh.exe" -Command "abc "'$!'"'end'""#;
    assert!(matches_powershell_display(observed, shell, "abc $!'end'"));
    assert!(!matches_powershell_display(
        &format!("{observed} extra"),
        shell,
        "abc $!'end'"
    ));
    assert!(!matches_powershell_display(observed, shell, "abc $!'End'"));
    let command = "Write-Output こんにちは\r\nnext";
    let rendered = format!("\"{shell}\" -Command \"{command}\"");
    assert!(matches_powershell_display(&rendered, shell, command));
    assert!(!matches_powershell_display(
        &rendered.replace("\r\n", "\n"),
        shell,
        command
    ));
}
