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

const WORKTREE: &str = r"C:\Đường dẫn\work%3A2";
const CONTEXT: &str = r#"{"prompt":"đọc câu hỏi\r\n📎","skills":[{"id":"build","version":"3","content":"first\n\n{\"role\":\"lead\"}\nlast"}]}"#;
fn scope(p: &SendPermit, role: &str) -> Value {
    json!({"actor":p.actor,"role":role,"mission_id":p.mission_id,"provider":p.binding.provider,
        "instance_id":p.binding.instance_id,"thread_id":p.binding.thread_id,"session_id":p.binding.session_id,
        "generation":p.generation,"context_epoch":3,"model":p.model,"injection":"additional_context"})
}
fn prepare(
    p: &SendPermit,
    kind: &str,
    data: &Value,
    scope: &Value,
    pin: &Value,
) -> Result<(ProviderSession, PreparedTurn), ProviderError> {
    let launch = LaunchInput {
        scope,
        pin,
        context_epoch: 3,
        worktree: WORKTREE,
        additional_context: CONTEXT,
    };
    ProviderSession::begin_with_context(kind, &p.intent_id, p.generation, data, p, &launch)
}

#[test]
fn exact_skill_bytes_go_to_a_single_framed_transport_not_session_or_argv() {
    use std::io::Read;
    for provider in [Provider::Codex, Provider::Claude] {
        let (p, data) = selection(provider);
        let (session, turn) = prepare(
            &p,
            "lead.plan",
            &data,
            &scope(&p, "lead"),
            &data["manifest"],
        )
        .unwrap();
        let persist = serde_json::to_string(&session).unwrap();
        assert!(!persist.contains("câu hỏi") && !persist.contains("first"));
        let mut session: ProviderSession = serde_json::from_str(&persist).unwrap();
        assert_eq!(turn.argv().is_some(), provider == Provider::Claude);
        if let Some(argv) = turn.argv() {
            assert!(!argv
                .iter()
                .any(|s| s.contains("câu hỏi") || s.contains("first")));
        }
        let (mut read, mut write) = std::io::pipe().unwrap();
        turn.handoff(&mut session, &p, 3, &mut write).unwrap();
        drop(write);
        let mut received = String::new();
        read.read_to_string(&mut received).unwrap();
        assert!(received.ends_with('\n'));
        assert_eq!(received.lines().count(), 1);
        let frame: Value = serde_json::from_str(&received).unwrap();
        let message = match provider {
            Provider::Codex => &frame["params"]["input"][0]["text"],
            Provider::Claude => &frame["message"]["content"],
        };
        let (sent, work) = message.as_str().unwrap().split_once("\n\n").unwrap();
        assert_eq!(sent, CONTEXT);
        assert_eq!(
            serde_json::from_str::<Value>(work).unwrap()["objective"],
            data["objective"]
        );
    }
}

#[test]
fn launch_scope_epoch_worktree_and_profile_cannot_drift() {
    let (mut p, data) = selection(Provider::Codex);
    let pin = &data["manifest"];
    for key in [
        "role",
        "actor",
        "model",
        "mission_id",
        "provider",
        "instance_id",
        "session_id",
        "thread_id",
        "generation",
        "context_epoch",
        "injection",
    ] {
        let mut context = scope(&p, "lead");
        context[key] = json!("different");
        assert!(
            prepare(&p, "lead.plan", &data, &context, pin).is_err(),
            "{key}"
        );
    }
    let mut other = pin.clone();
    other["profile_version"] = json!(9);
    assert!(matches!(
        prepare(&p, "lead.plan", &data, &scope(&p, "lead"), &other),
        Err(Denied)
    ));
    let (mut session, turn) = prepare(&p, "lead.plan", &data, &scope(&p, "lead"), pin).unwrap();
    let mut output = Vec::new();
    assert_eq!(turn.handoff(&mut session, &p, 4, &mut output), Err(Stale));
    let (mut session, turn) = prepare(&p, "lead.plan", &data, &scope(&p, "lead"), pin).unwrap();
    p.model = "new-pin".into();
    assert_eq!(turn.handoff(&mut session, &p, 3, &mut output), Err(Stale));
    assert!(output.is_empty());
}

#[test]
fn fenced_before_write_is_not_a_failed_or_ambiguous_send() {
    let (p, data) = selection(Provider::Codex);
    let start = || {
        prepare(
            &p,
            "lead.plan",
            &data,
            &scope(&p, "lead"),
            &data["manifest"],
        )
        .unwrap()
    };
    let (mut session, turn) = start();
    session.fence(2).unwrap();
    let mut output = Vec::new();
    assert_eq!(turn.handoff(&mut session, &p, 3, &mut output), Err(Stale));
    assert!(output.is_empty());
    assert_eq!(session.phase(), &Phase::Fenced);
    let (mut session, turn) = start();
    session.fence(2).unwrap();
    turn.cancelled_before_write(&mut session, &p.intent_id)
        .unwrap();
    assert_eq!(session.phase(), &Phase::Stopped);
    let (mut session, turn) = start();
    let mut partial = [0u8; 5];
    assert_eq!(
        turn.handoff(&mut session, &p, 3, &mut &mut partial[..]),
        Err(Unknown)
    );
    assert_ne!(partial, [0; 5]);
    let (_, duplicate) = start();
    assert_eq!(
        duplicate.handoff(&mut session, &p, 3, &mut output),
        Err(Stale)
    );
    assert!(output.is_empty());
    session.fence(2).unwrap();
    let (_, duplicate) = start();
    assert_eq!(
        duplicate.cancelled_before_write(&mut session, &p.intent_id),
        Err(Stale)
    );
    assert_eq!(session.interrupt(&p.binding, None, "wait"), Err(Unknown));
    assert_eq!(session.phase(), &Phase::Fenced);
}

#[test]
fn work_roles_bind_exact_candidates_and_omit_foreign_metadata() {
    let (mut p, data) = selection(Provider::Codex);
    let pin = &data["manifest"];
    let artifact = json!({"digest":"c".repeat(64),"commit":"f".repeat(40)});
    for (kind, role) in [
        ("engineer.start", "engineer"),
        ("engineer.continue", "engineer"),
        ("engineer.revise", "engineer"),
        ("review.start", "reviewer"),
        ("integration.review", "reviewer"),
        ("integration.stage", "engineer"),
        ("integration.revise", "engineer"),
    ] {
        p.actor = role.into();
        let scope = scope(&p, role);
        let binding = json!({"actor":role,"worktree":WORKTREE,"manifest":pin});
        let mut payload = json!({"mission_id":"ship","generation":2,
            "criteria":[{"id":"test","oracle":"cargo test","expected":"exit 0"}],
            "private":"hidden","prior_review":{"reviewer":{"actor":"hidden"},
            "decision":{"verdict":"request_changes","finding":"preserve opaque ids"}}});
        if kind.starts_with("integration.") {
            payload["inputs"] = json!({"task":artifact});
        } else {
            payload["task_id"] = json!("t");
            payload["attempt_id"] = json!("run%3Ax");
            payload["assignment_id"] = json!("task_assignment");
            payload["dependencies"] = json!({});
        }
        let key = if role == "reviewer" {
            payload["candidate"] = artifact.clone();
            payload["reviewer"] = binding;
            "reviewer"
        } else if kind.starts_with("integration.") {
            payload["writer"] = binding;
            "writer"
        } else {
            payload["role"] = json!(role);
            payload["actor"] = json!(p.actor);
            payload["manifest"] = pin.clone();
            payload["worktree"] = json!(WORKTREE);
            payload["text"] = json!("repair");
            ""
        };
        let (mut session, turn) = prepare(&p, kind, &payload, &scope, pin).unwrap();
        let mut output = Vec::new();
        turn.handoff(&mut session, &p, 3, &mut output).unwrap();
        let frame: Value = serde_json::from_slice(&output).unwrap();
        let body = frame["params"]["input"][0]["text"].as_str().unwrap();
        assert!(!body.contains("hidden"));
        let view: Value = serde_json::from_str(body.split_once("\n\n").unwrap().1).unwrap();
        assert_eq!(view["kind"], kind);
        if role == "reviewer" {
            assert_eq!(view["candidate"], artifact);
        }
        if kind.ends_with(".revise") {
            assert_eq!(view["finding"], "preserve opaque ids");
        }
        let assigned = if key.is_empty() {
            &mut payload
        } else {
            &mut payload[key]
        };
        assigned["worktree"] = json!("different");
        assert!(matches!(
            prepare(&p, kind, &payload, &scope, pin),
            Err(Denied)
        ));
    }
}

struct SyntheticTransport {
    executable: std::path::PathBuf,
    binding: Binding,
    model: String,
    connected: std::sync::Arc<std::sync::atomic::AtomicBool>,
    bytes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    fail_flush: bool,
}
impl std::io::Write for SyntheticTransport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes
            .fetch_add(buf.len(), std::sync::atomic::Ordering::Relaxed);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.fail_flush {
            Err(std::io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}
impl NativeWriter for SyntheticTransport {
    fn connected(&self) -> Option<Connection<'_>> {
        self.connected
            .load(std::sync::atomic::Ordering::Relaxed)
            .then_some(Connection {
                binding: &self.binding,
                model: &self.model,
                executable: &self.executable,
            })
    }
}

#[test]
fn startup_hints_never_enable_a_worker_or_disclose_paths() {
    let clients = NativeClients::default();
    for provider in [Provider::Codex, Provider::Claude] {
        assert!(matches!(
            clients.readiness(provider),
            Readiness::NotDetected | Readiness::NotApproved
        ));
    }
    let notice = clients.planning_notice();
    assert!(notice.contains("Codex: UNAVAILABLE") && notice.contains("Claude: UNAVAILABLE"));
    assert!(!notice.contains(['/', '\\']));
    let (p, data) = selection(Provider::Codex);
    let (mut session, turn) = prepare(
        &p,
        "lead.plan",
        &data,
        &scope(&p, "lead"),
        &data["manifest"],
    )
    .unwrap();
    assert_eq!(
        NativeClients::default().handoff(turn, &mut session, &p, 3),
        Err(Denied)
    );
}

#[test]
fn in_process_binding_rechecks_live_identity_and_fences_ambiguous_writes() {
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc,
    };
    let mut clients = NativeClients::default();
    let (p, data) = selection(Provider::Codex);
    // A real metadata target, never executed. This transport is a unit fixture only.
    let executable = std::env::current_exe().unwrap();
    let connected = Arc::new(AtomicBool::new(true));
    let bytes = Arc::new(AtomicUsize::new(0));
    let wire = |model: &str, fail_flush| {
        Box::new(SyntheticTransport {
            executable: executable.clone(),
            binding: p.binding.clone(),
            model: model.into(),
            connected: connected.clone(),
            bytes: bytes.clone(),
            fail_flush,
        })
    };
    let approved = || Connection {
        binding: &p.binding,
        executable: &executable,
        model: &p.model,
    };
    assert_eq!(
        clients.attach(approved(), wire("other", false)),
        Err(Denied)
    );
    clients.attach(approved(), wire(&p.model, false)).unwrap();
    assert_eq!(clients.readiness(Provider::Codex), Readiness::Ready);
    assert!(!clients.planning_notice().contains(&p.binding.thread_id));
    assert!(!clients.planning_notice().contains(&p.model));
    assert_eq!(
        clients.attach(approved(), wire(&p.model, false)),
        Err(DuplicateConflict)
    );
    let start = || {
        prepare(
            &p,
            "lead.plan",
            &data,
            &scope(&p, "lead"),
            &data["manifest"],
        )
        .unwrap()
    };
    let (mut session, turn) = start();
    connected.store(false, Relaxed);
    assert_eq!(clients.readiness(Provider::Codex), Readiness::Disconnected);
    assert_eq!(clients.handoff(turn, &mut session, &p, 3), Err(Denied));
    assert_eq!(bytes.load(Relaxed), 0);
    connected.store(true, Relaxed);
    let (mut session, turn) = start();
    clients.handoff(turn, &mut session, &p, 3).unwrap();
    assert!(bytes.load(Relaxed) > 0);
    clients.detach(&p.binding);
    clients.attach(approved(), wire(&p.model, true)).unwrap();
    let (mut session, turn) = start();
    assert_eq!(clients.handoff(turn, &mut session, &p, 3), Err(Unknown));
    assert_eq!(clients.readiness(Provider::Codex), Readiness::Disconnected);
    let written = bytes.load(Relaxed);
    assert_eq!(
        clients.preflight("codex", &p.binding.instance_id, &p.model, Some(&approved())),
        TransportCheck::Uncertain
    );
    let (mut session, turn) = start();
    assert_eq!(clients.handoff(turn, &mut session, &p, 3), Err(Denied));
    assert_eq!(bytes.load(Relaxed), written);
}

#[test]
fn native_run_terminal_revokes_only_its_own_approval_before_process_quiescence() {
    // Regression: contracts/slp.test.ts and client-runtime/state/threadRequests.test.ts.
    const RUN:&str="run:thread:workflow%3Ab9cf084c7bae2fe5456366e91ba2b71211bc25262e013cfcf893fc17c68cfab7:ordinal:1";
    let (p, data) = selection(Provider::Codex);
    let turn = NativeTurn {
        binding: &p.binding,
        intent_id: &p.intent_id,
        run_id: Some(RUN),
        turn_id: "turn%3A1",
    };
    let approval = Approval {
        request: RequestId::Text("ok%3A1".into()),
        turn_id: turn.turn_id.into(),
        action_digest: "c".repeat(64),
    };
    let mut runtime = begin(&p, &data);
    runtime.observe_start(turn).unwrap();
    runtime
        .observe_approval(&p.binding, approval.clone())
        .unwrap();
    let mut runtime: ProviderSession =
        serde_json::from_slice(&serde_json::to_vec(&runtime).unwrap()).unwrap();
    assert_eq!(runtime.native_run_id(), Some(RUN));
    let decoded = RUN.replace("%3A", ":");
    let mut wrong_source = p.binding.clone();
    wrong_source.instance_id = "other".into();
    for other in [
        NativeTurn {
            run_id: Some(&decoded),
            ..turn
        },
        NativeTurn {
            run_id: None,
            ..turn
        },
        NativeTurn {
            turn_id: "turn:1",
            ..turn
        },
        NativeTurn {
            binding: &wrong_source,
            ..turn
        },
        NativeTurn {
            intent_id: "other",
            ..turn
        },
    ] {
        assert!(runtime.observe_start(other).is_err());
        assert_eq!(
            runtime.observe_terminal(other, TerminalStatus::Interrupted),
            Err(Stale)
        );
        assert_eq!(runtime.settle_run(other, true), Err(Stale));
        assert_eq!(runtime.pending_approvals().count(), 1);
    }
    for outcome in [
        TerminalStatus::Completed,
        TerminalStatus::Interrupted,
        TerminalStatus::Cancelled,
        TerminalStatus::Failed,
        TerminalStatus::RolledBack,
    ] {
        let mut state = runtime.clone();
        state.observe_terminal(turn, outcome).unwrap();
        let mut state: ProviderSession =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        state.observe_terminal(turn, outcome).unwrap();
        assert_eq!(state.pending_approvals().count(), 0);
        assert_eq!(state.observe_start(turn), Err(Stale));
        assert_eq!(
            state.observe_approval(&p.binding, approval.clone()),
            Err(Stale)
        );
        assert_eq!(
            state.decide_codex(&p.binding, 2, &approval, true),
            Err(Stale)
        );
        state.resolved(&p.binding, &approval.request).unwrap();
        assert_eq!(state.settle_run(turn, false), Err(Unknown));
        assert_eq!(state.phase(), &Phase::Draining);
        assert_eq!(state.settle(&p.binding, turn.turn_id, true), Err(Stale));
        state.fence(2).unwrap();
        assert_eq!(
            state.interrupt(&p.binding, Some(turn.turn_id), "old-read"),
            Err(Stale)
        );
        assert_eq!(state.settle_run(turn, false), Err(Unknown));
        assert_eq!(state.phase(), &Phase::Fenced);
        state.settle_run(turn, true).unwrap();
        assert_eq!(state.phase(), &Phase::Stopped);
    }
}

#[test]
fn fenced_run_terminal_cannot_drop_stop_or_reopen_dispatch_after_restart() {
    let (p, data) = selection(Provider::Codex);
    let turn = NativeTurn {
        binding: &p.binding,
        intent_id: &p.intent_id,
        run_id: None,
        turn_id: "t",
    };
    let mut state = begin(&p, &data);
    state.fence(2).unwrap();
    state
        .started(&p.binding, turn.intent_id, turn.turn_id)
        .unwrap();
    state
        .observe_terminal(turn, TerminalStatus::Cancelled)
        .unwrap();
    let mut state: ProviderSession =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(
        state.observe_terminal(turn, TerminalStatus::Completed),
        Err(DuplicateConflict)
    );
    assert_eq!(state.phase(), &Phase::Fenced);
    assert_eq!(state.observe_start(turn), Err(Stale));
    state.settle_run(turn, true).unwrap();
    assert_eq!(state.phase(), &Phase::Stopped);
}

#[test]
fn windows_codex_cached_pwsh_matches_only_exact_review_and_staging_display() {
    // Literal display fixture from SlpCriterionRunner.windows.test.ts. No shell is run.
    let shell = r"C:\Users\Đội kiểm thử\.cache\codex-runtimes\codex-primary-runtime\dependencies\native\powershell\pwsh.exe";
    let expected = r"$ErrorActionPreference='Stop'; Set-Location 'E:\qa'; exit $LASTEXITCODE";
    let display = r#""C:\\Users\\Đội kiểm thử\\.cache\\codex-runtimes\\codex-primary-runtime\\dependencies\\native\\powershell\\pwsh.exe" -Command '$ErrorActionPreference='"'Stop'; Set-Location 'E:\\qa'; exit "'$LASTEXITCODE'"#;
    assert!(matches_powershell_display(display, shell, expected));
    for altered in [
        format!("{display}; exit 0"),
        display.replace("pwsh.exe", "other.exe"),
        display.replace("Đội", "Doi"),
        display.replace(" -Command ", " -Command  "),
    ] {
        assert!(!matches_powershell_display(&altered, shell, expected));
    }
    assert!(!matches_powershell_display(
        display,
        shell,
        &expected.replace("qa", "other")
    ));
}

#[test]
fn selected_transport_requires_current_exact_connection_not_a_path_hint() {
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc,
    };
    use TransportCheck as T;
    for (runtime, provider) in [("codex", Provider::Codex), ("claude", Provider::Claude)] {
        let mut clients = NativeClients::default();
        let (p, _) = selection(provider);
        let binding = &p.binding;
        let model = &p.model;
        let instance = &binding.instance_id;
        let path = std::env::current_exe().unwrap();
        let approved = Connection {
            binding,
            model,
            executable: &path,
        };
        let connected = Arc::new(AtomicBool::new(true));
        let bytes = Arc::new(AtomicUsize::new(0));
        assert!(matches!(
            clients.preflight(runtime, instance, model, None),
            T::NotApproved | T::NotDetected
        ));
        assert_eq!(
            clients.preflight(runtime, instance, model, Some(&approved)),
            T::Disconnected
        );
        clients
            .attach(
                Connection { ..approved },
                Box::new(SyntheticTransport {
                    executable: path.clone(),
                    binding: binding.clone(),
                    model: model.clone(),
                    connected: connected.clone(),
                    bytes: bytes.clone(),
                    fail_flush: false,
                }),
            )
            .unwrap();
        let check = |conn: &Connection<'_>| clients.preflight(runtime, instance, model, Some(conn));
        assert!(check(&approved).ready());
        assert_eq!(check(&approved).code(), "ready");
        assert_eq!(
            clients.preflight(runtime, instance, model, None),
            T::NotApproved
        );
        assert_eq!(
            clients.preflight("planning", instance, model, Some(&approved)),
            T::UnsupportedRuntime
        );
        assert_eq!(
            clients.preflight(runtime, "other", model, Some(&approved)),
            T::BindingMismatch
        );
        assert_eq!(
            clients.preflight(runtime, instance, "other", Some(&approved)),
            T::BindingMismatch
        );
        for invalid in ["unavailable", "default", "-option", "", " spaced"] {
            assert_eq!(
                clients.preflight(runtime, instance, invalid, Some(&approved)),
                T::InvalidSelection
            );
        }
        for changed in [
            Binding {
                thread_id: binding.thread_id.replace("%3A", ":"),
                ..binding.clone()
            },
            Binding {
                session_id: "00000000-0000-0000-0000-000000000000".into(),
                ..binding.clone()
            },
            Binding {
                provider: if provider == Provider::Codex {
                    Provider::Claude
                } else {
                    Provider::Codex
                },
                ..binding.clone()
            },
        ] {
            assert!(!check(&Connection {
                binding: &changed,
                ..approved
            })
            .ready());
        }
        assert_eq!(
            check(&Connection {
                model: "replacement",
                ..approved
            }),
            T::BindingMismatch
        );
        let mut alias = path.as_os_str().to_owned();
        alias.push(std::path::MAIN_SEPARATOR_STR);
        let alias = std::path::PathBuf::from(alias);
        assert_eq!(
            check(&Connection {
                executable: &alias,
                ..approved
            }),
            T::BindingMismatch
        );
        connected.store(false, Relaxed);
        assert_eq!(check(&approved), T::Disconnected);
        clients.detach(binding);
        assert_eq!(
            clients.preflight(runtime, instance, model, Some(&approved)),
            T::Disconnected
        );
        assert_eq!(bytes.load(Relaxed), 0);
    }
}

#[test]
#[cfg(any(unix, windows))]
fn replacing_or_removing_pinned_executable_blocks_without_writes() {
    use std::{
        fs,
        io::Write,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
            Arc,
        },
    };
    let mut clients = NativeClients::default();
    let (p, data) = selection(Provider::Codex);
    let path = std::env::temp_dir().join(format!(
        "dreaming-transport-test-{}.exe",
        std::process::id()
    ));
    // Synthetic metadata only. Open exclusively; never execute a fixture.
    let mut file = fs::File::create_new(&path).unwrap();
    file.write_all(b"fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o700))
            .unwrap();
    }
    let approved = Connection {
        binding: &p.binding,
        model: &p.model,
        executable: &path,
    };
    let bytes = Arc::new(AtomicUsize::new(0));
    clients
        .attach(
            Connection { ..approved },
            Box::new(SyntheticTransport {
                executable: path.clone(),
                binding: p.binding.clone(),
                model: p.model.clone(),
                connected: Arc::new(AtomicBool::new(true)),
                bytes: bytes.clone(),
                fail_flush: false,
            }),
        )
        .unwrap();
    let check = |clients: &NativeClients| {
        clients.preflight("codex", &p.binding.instance_id, &p.model, Some(&approved))
    };
    assert_eq!(check(&clients), TransportCheck::Ready);
    file.write_all(b" changed").unwrap();
    drop(file);
    assert_eq!(check(&clients), TransportCheck::ExecutableUnavailable);
    let (mut session, turn) = prepare(
        &p,
        "lead.plan",
        &data,
        &scope(&p, "lead"),
        &data["manifest"],
    )
    .unwrap();
    assert_eq!(clients.handoff(turn, &mut session, &p, 3), Err(Denied));
    fs::remove_file(path.as_path()).unwrap();
    assert_eq!(check(&clients), TransportCheck::ExecutableUnavailable);
    assert_eq!(bytes.load(Relaxed), 0);
}

#[test]
fn resolution_first_stays_closed_after_restart_without_aliasing_ids() {
    let (p, data) = selection(Provider::Codex);
    let mut state = begin(&p, &data);
    let turn = NativeTurn {
        binding: &p.binding,
        intent_id: &p.intent_id,
        run_id: Some("run%3A1"),
        turn_id: "turn%3A1",
    };
    state.observe_start(turn).unwrap();
    let request = |id| Approval {
        request: id,
        turn_id: turn.turn_id.into(),
        action_digest: "a".repeat(64),
    };
    let stale = request(RequestId::Number(1));
    let live = request(RequestId::Text("1".into()));
    // Rehydrate a pre-guard snapshot; no new constructor, IDs or statuses.
    let saved = serde_json::to_value(state).unwrap();
    assert!(saved.get("early_resolutions").is_none());
    let mut state: ProviderSession = serde_json::from_value(saved).unwrap();
    for _ in 0..256 {
        assert_eq!(
            state.resolve_codex(turn, p.generation, &stale.request),
            Ok(Resolution::Recorded)
        );
    }
    let saved = serde_json::to_vec(&state).unwrap();
    let mut state: ProviderSession = serde_json::from_slice(&saved).unwrap();
    assert_eq!(
        state.observe_approval(&p.binding, stale.clone()),
        Err(Stale)
    );
    assert_eq!(
        state.decide_codex(&p.binding, p.generation, &stale, true),
        Err(Stale)
    );
    assert_eq!(state.pending_approvals().count(), 0);
    state.observe_approval(&p.binding, live.clone()).unwrap();
    assert_eq!(state.pending_approvals().count(), 1);
    assert_eq!(state.resolved(&p.binding, &live.request), Err(Stale));
    assert_eq!(state.pending_approvals().count(), 1);
    assert_eq!(
        state.resolve_codex(turn, p.generation, &live.request),
        Ok(Resolution::Recorded)
    );
    state.observe_approval(&p.binding, live.clone()).unwrap();
    assert_eq!(state.pending_approvals().count(), 0);
    assert_eq!(
        state.decide_codex(&p.binding, p.generation, &live, false),
        Err(Stale)
    );
}

#[test]
fn resolutions_require_observed_turn_run_and_generation() {
    let (p, data) = selection(Provider::Codex);
    let mut state = begin(&p, &data);
    let old = NativeTurn {
        binding: &p.binding,
        intent_id: &p.intent_id,
        run_id: Some("run%3A1"),
        turn_id: "turn%3A1",
    };
    let next = NativeTurn {
        run_id: Some("run%3A2"),
        ..old
    };
    let mut other = p.binding.clone();
    other.thread_id.push('!');
    let request = Approval {
        request: RequestId::Text("req%3A1".into()),
        turn_id: old.turn_id.into(),
        action_digest: "0".repeat(64),
    };
    assert_eq!(
        state.resolve_codex(old, p.generation, &request.request),
        Err(Stale)
    );
    state.observe_start(old).unwrap();
    state
        .resolve_codex(old, p.generation, &request.request)
        .unwrap();
    state.fence(p.generation).unwrap();
    assert_eq!(
        state.resolve_codex(old, p.generation + 1, &request.request),
        Err(Stale)
    );
    state.settle_run(old, true).unwrap();
    assert!(serde_json::to_value(&state)
        .unwrap()
        .get("early_resolutions")
        .is_none());
    let mut active = begin(&p, &data);
    active.observe_start(next).unwrap();
    for projected in [false, true] {
        if projected {
            active
                .observe_approval(&p.binding, request.clone())
                .unwrap();
        }
        let before = serde_json::to_vec(&active).unwrap();
        for stale in [
            old,
            NativeTurn {
                binding: &other,
                ..next
            },
            NativeTurn {
                run_id: None,
                ..next
            },
            NativeTurn {
                intent_id: "other",
                ..next
            },
            NativeTurn {
                turn_id: "turn:1",
                ..next
            },
        ] {
            assert_eq!(
                active.resolve_codex(stale, p.generation, &request.request),
                Err(Stale)
            );
        }
        assert_eq!(
            active.resolve_codex(next, p.generation + 1, &request.request),
            Err(Stale)
        );
        assert_eq!(
            active.resolve_codex(next, p.generation, &RequestId::Text("".into())),
            Err(Invalid)
        );
        assert_eq!(active.resolved(&p.binding, &request.request), Err(Stale));
        assert_eq!(serde_json::to_vec(&active).unwrap(), before);
    }
    assert_eq!(active.pending_approvals().count(), 1);
    assert_eq!(
        active
            .decide_codex(&p.binding, p.generation, &request, false)
            .unwrap(),
        json!({"id":"req%3A1","result":{"decision":"decline"}})
    );
    let (c, data) = selection(Provider::Claude);
    let mut claude = begin(&c, &data);
    let target = NativeTurn {
        binding: &c.binding,
        intent_id: &c.intent_id,
        ..next
    };
    claude.observe_start(target).unwrap();
    assert_eq!(
        claude.resolve_codex(target, c.generation, &request.request),
        Err(Unsupported)
    );
}

#[test]
fn resolution_pressure_fails_closed_until_quiescent_without_evicting_old_ids() {
    let (p, data) = selection(Provider::Codex);
    let mut state = begin(&p, &data);
    let turn = NativeTurn {
        binding: &p.binding,
        intent_id: &p.intent_id,
        run_id: Some("run"),
        turn_id: "turn",
    };
    state.observe_start(turn).unwrap();
    let pending = Approval {
        request: RequestId::Number(999),
        turn_id: "turn".into(),
        action_digest: "1".repeat(64),
    };
    state.observe_approval(&p.binding, pending.clone()).unwrap();
    for n in 0..127 {
        assert_eq!(
            state.resolve_codex(turn, p.generation, &RequestId::Number(n)),
            Ok(Resolution::Recorded)
        );
    }
    assert_eq!(state.pending_approvals().count(), 1);
    assert_eq!(
        state.resolve_codex(turn, p.generation, &RequestId::Number(127)),
        Ok(Resolution::Suspended)
    );
    let before = serde_json::to_vec(&state).unwrap();
    let mut state: ProviderSession = serde_json::from_slice(&before).unwrap();
    assert_eq!(state.pending_approvals().count(), 0);
    for n in 128..256 {
        assert_eq!(
            state.resolve_codex(turn, p.generation, &RequestId::Number(n)),
            Ok(Resolution::Suspended)
        );
    }
    assert_eq!(
        state.decide_codex(&p.binding, p.generation, &pending, true),
        Err(Backpressure)
    );
    for n in [0, 128, 256] {
        assert_eq!(
            state.observe_approval(
                &p.binding,
                Approval {
                    request: RequestId::Number(n),
                    ..pending.clone()
                }
            ),
            Err(Backpressure)
        );
    }
    assert_eq!(serde_json::to_vec(&state).unwrap(), before);
    state
        .observe_terminal(turn, TerminalStatus::Completed)
        .unwrap();
    assert_eq!(state.settle_run(turn, false), Err(Unknown));
    assert_eq!(state.phase(), &Phase::Draining);
    state.settle_run(turn, true).unwrap();
    assert!(serde_json::to_value(state)
        .unwrap()
        .get("early_resolutions")
        .is_none());
}
