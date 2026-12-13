use super::*;
use dreaming_providers::{Binding, Connection, NativeWriter, Provider};
use dreaming_server::service::DiagnosticBinding;
use dreaming_slp::{
    sha256, Capability, Grant, Injection, LaunchContext, PreflightLease, ProfileService,
};
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
fn profile() -> Value {
    json!({"role":"lead","runtime":"codex","provider_instance":"editor","model":"dedicated",
        "reasoning":null,"system_prompt":"private-instruction","mode":"supervised",
        "skills":[{"id":"private-skill","required":true,"version":"rev-1","digest":sha256(b"private-skill-text")}],
        "grants":[{"capability":"read","resource":"private-grant"}],
        "environment":"private-environment","worktree":"private-checkout","supervisor_default":false})
}
fn setup(project: &Value) -> Value {
    json!({"action":"profile.create","projectId":project,"requestId":"create","expectedRevision":0,
        "payload":{"id":"probe","name":"Diagnostic","profileVersion":0,"profile":profile()}})
}
fn probe(project: &Value, rev: u64) -> Value {
    json!({"action":"profile.preflight","projectId":project,"requestId":format!("query-{rev}"),"expectedRevision":rev,
        "payload":{"profileId":"probe","profileVersion":1}})
}
fn selected(value: &Value) -> &Value {
    value["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "probe")
        .unwrap()
}

#[tokio::test]
async fn unbound_check_is_one_immutable_diagnostic_without_launch_grant_or_private_state() {
    let (dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let id = &ws["projectId"];
    assert_eq!(post(&app, &cookie, setup(id)).await.0, 200);
    let ask = probe(id, 1);
    let checked = post(&app, &cookie, ask.clone()).await;
    assert_eq!(checked.0, 200);
    assert_eq!(checked.2["revision"], 2);
    assert_eq!(checked.2["missions"], json!([]));
    assert!(!checked.2.to_string().contains("private-"));
    let row = selected(&checked.2);
    assert_eq!(row["eligibility"]["canStart"], false);
    let receipt = &row["preflight"];
    assert_eq!(receipt["checkedRevision"], 2);
    assert_eq!(receipt["profileVersion"], 1);
    assert_eq!(receipt["decision"], "blocked");
    assert_eq!(receipt["scope"], "operator_unbound");
    assert!(matches!(
        receipt["transport"].as_str(),
        Some("not_detected" | "not_approved")
    ));
    for hidden in ["manifestDigest", "loadedSkills", "effectiveGrants"] {
        assert!(receipt[hidden].is_null());
    }
    assert_eq!(post(&app, &cookie, ask.clone()).await.2, checked.2);
    let mut begin = start(id);
    begin["expectedRevision"] = json!(2);
    begin["payload"]["profileId"] = json!("probe");
    assert_eq!(post(&app, &cookie, begin).await.0, 422);
    drop(app);
    let service = Service::open(&dir.path().join("data"), &dir.path().join("project")).unwrap();
    let (app, token) = application(service, dir.path(), 39123).unwrap();
    let cookie = pair(&app, &token).await;
    assert_eq!(post(&app, &cookie, ask.clone()).await.2, checked.2);
    let mut edit = setup(id);
    edit["action"] = json!("profile.edit");
    edit["requestId"] = json!("v2");
    edit["expectedRevision"] = json!(2);
    edit["payload"]["profileVersion"] = json!(1);
    edit["payload"]["profile"]["model"] = json!("next");
    let updated = post(&app, &cookie, edit).await;
    assert_eq!(updated.0, 200);
    assert!(selected(&updated.2).get("preflight").is_none());
    assert_eq!(post(&app, &cookie, ask).await.2, updated.2);
    assert_eq!(post(&app, &cookie, probe(id, 3)).await.0, 409);
}

#[tokio::test]
async fn preflight_denies_client_authority_wrong_scope_and_conflicts_without_mutating() {
    let (_dir, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let ws = request(&app, WS, None, &cookie, HOST, "").await.2;
    let id = &ws["projectId"];
    let created = post(&app, &cookie, setup(id)).await;
    assert_eq!(created.0, 200);
    assert_eq!(post(&app, "", probe(id, 1)).await.0, 401);
    assert_eq!(post(&app, &cookie, probe(&json!("other"), 1)).await.0, 422);
    assert_eq!(post(&app, &cookie, probe(id, 0)).await.0, 409);
    for (pointer, value, status) in [
        ("/payload/profileVersion", json!(2), 409),
        ("/payload/profileId", json!("local-planning"), 422),
        ("/payload/profileId", json!("local-supervisor"), 422),
    ] {
        let mut bad = probe(id, 1);
        *bad.pointer_mut(pointer).unwrap() = value;
        assert_eq!(post(&app, &cookie, bad).await.0, status);
    }
    for key in [
        "grants",
        "host",
        "lease",
        "approved",
        "transport",
        "decision",
    ] {
        let mut bad = probe(id, 1);
        bad["payload"][key] = json!(true);
        assert_eq!(post(&app, &cookie, bad).await.0, 422);
    }
    let mut bad = probe(id, 1);
    bad["missionId"] = json!("other");
    assert_eq!(post(&app, &cookie, bad).await.0, 409);
    assert_eq!(
        request(&app, WS, None, &cookie, HOST, "").await.2,
        created.2
    );
    assert_eq!(post(&app, &cookie, probe(id, 1)).await.0, 200);
}

// A transport witness only. The test never starts a process or delivers bytes.
struct Observer {
    executable: PathBuf,
    binding: Binding,
    online: Arc<AtomicBool>,
}
impl Write for Observer {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        panic!("preflight must never write")
    }
    fn flush(&mut self) -> std::io::Result<()> {
        panic!("preflight must never flush")
    }
}
impl NativeWriter for Observer {
    fn connected(&self) -> Option<Connection<'_>> {
        self.online.load(Ordering::Relaxed).then_some(Connection {
            executable: &self.executable,
            binding: &self.binding,
            model: "dedicated",
        })
    }
}
fn authority(
    project: &str,
    online: &Arc<AtomicBool>,
) -> (DiagnosticBinding, Box<dyn NativeWriter>) {
    let mut profiles = ProfileService::default();
    profiles
        .apply("profile.create", setup(&json!(project))["payload"].clone())
        .unwrap();
    let grants = std::collections::BTreeSet::from([Grant {
        capability: Capability::Read,
        resource: "private-grant".into(),
    }]);
    let context = LaunchContext {
        context_id: "private-context".into(),
        runtime: "codex".into(),
        provider_instance: "editor".into(),
        model: "dedicated".into(),
        reasoning: None,
        worktree: "private-checkout".into(),
        environment: "private-environment".into(),
        injection: Injection::AdditionalContext,
        operator: grants.clone(),
        system: grants.clone(),
        supported: grants.clone(),
        enforced: grants,
        approvals_supported: true,
        skill_bodies: std::collections::BTreeMap::from([(
            ("private-skill".into(), "rev-1".into()),
            b"private-skill-text".to_vec(),
        )]),
    };
    let lease = PreflightLease {
        project_id: project.into(),
        exclusive: true,
        worktree: context.worktree.clone(),
        environment: context.environment.clone(),
    };
    let approved = profiles
        .preflight("probe", 1, project, Some(&context), Some(&lease))
        .unwrap()
        .pin()
        .clone();
    let executable = std::env::current_exe().unwrap().canonicalize().unwrap();
    let binding = Binding {
        provider: Provider::Codex,
        instance_id: "editor".into(),
        session_id: "private-session".into(),
        thread_id: "private-thread".into(),
    };
    let writer = Observer {
        executable: executable.clone(),
        binding: binding.clone(),
        online: online.clone(),
    };
    (
        DiagnosticBinding {
            project_id: project.into(),
            owner_id: "local-owner".into(),
            approved,
            expires: Instant::now() + Duration::from_secs(60),
            context,
            lease,
            executable,
            binding,
        },
        Box::new(writer),
    )
}
fn run(s: &mut Service, cmd: Value) -> Value {
    serde_json::to_value(s.command(serde_json::from_value(cmd).unwrap()).unwrap()).unwrap()
}
#[test]
fn host_probe_never_dispatches_or_confers_start_and_is_not_restored_as_authority() {
    let dir = tempdir().unwrap();
    let project = dir.path().join("project");
    let data = dir.path().join("data");
    std::fs::create_dir(&project).unwrap();
    let mut service = Service::open(&data, &project).unwrap();
    let id = json!(service.view().unwrap().project_id);
    run(&mut service, setup(&id));
    let online = Arc::new(AtomicBool::new(true));
    let authorize = || authority(id.as_str().unwrap(), &online);
    for wrong in [
        "owner", "project", "lease", "pin", "expired", "instance", "skill",
    ] {
        let (mut witness, writer) = authorize();
        match wrong {
            "owner" => witness.owner_id = "other".into(),
            "project" => witness.project_id = "other".into(),
            "lease" => witness.lease.exclusive = false,
            "pin" => witness.approved.manifest_digest = sha256(b"other"),
            "expired" => witness.expires = Instant::now(),
            "instance" => witness.binding.instance_id = "other".into(),
            "skill" => witness.context.skill_bodies.clear(),
            _ => unreachable!(),
        }
        assert!(service.install_diagnostic(witness, writer).is_err());
    }
    let (witness, writer) = authorize();
    service.install_diagnostic(witness, writer).unwrap();
    let valid = run(&mut service, probe(&id, 1));
    let row = selected(&valid);
    assert_eq!(row["preflight"]["decision"], "ready_for_recheck");
    assert_eq!(row["preflight"]["loadedSkills"], 1);
    assert_eq!(row["preflight"]["effectiveGrants"], 1);
    assert_eq!(row["eligibility"]["canStart"], false);
    assert!(!valid.to_string().contains("private-"));
    assert_eq!(valid["missions"], json!([]));
    let mut begin = start(&id);
    begin["expectedRevision"] = json!(2);
    begin["payload"]["profileId"] = json!("probe");
    assert!(service
        .command(serde_json::from_value(begin).unwrap())
        .is_err());
    online.store(false, Ordering::Relaxed);
    let offline = run(&mut service, probe(&id, 2));
    assert_eq!(selected(&offline)["preflight"]["transport"], "disconnected");
    assert_eq!(selected(&offline)["preflight"]["decision"], "blocked");
    service.clear_diagnostic();
    online.store(true, Ordering::Relaxed);
    let cleared = run(&mut service, probe(&id, 3));
    assert_eq!(selected(&cleared)["preflight"]["scope"], "operator_unbound");
    let (witness, writer) = authorize();
    service.install_diagnostic(witness, writer).unwrap();
    run(&mut service, probe(&id, 4));
    drop(service);
    let mut reopened = Service::open(&data, &project).unwrap();
    let historical = serde_json::to_value(reopened.view().unwrap()).unwrap();
    assert_eq!(
        selected(&historical)["preflight"]["decision"],
        "ready_for_recheck"
    );
    let checked = run(&mut reopened, probe(&id, 5));
    assert_eq!(selected(&checked)["preflight"]["scope"], "operator_unbound");
    assert_eq!(checked["missions"], json!([]));
}
