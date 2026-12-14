use super::*;
use dreaming_providers::{Binding, Connection, NativeWriter, Provider};
use dreaming_server::service::{DiagnosticBinding, DiagnosticCheckout};
use dreaming_slp::checkout::{Custody, Registration};
use dreaming_slp::{
    sha256, Capability, Grant, Injection, LaunchContext, PreflightLease, ProfileService,
};
use std::{
    io::Write,
    path::{Path, PathBuf},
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

// A transport witness only. Git runs in private fixtures; no model starts or receives bytes.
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
    checkout: &Arc<DiagnosticCheckout>,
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
            generation: 1,
            task: "probe-scope".into(),
            checkout: checkout.clone(),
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
    let mut checkout = register(&project, id.as_str().unwrap());
    let authorize = || authority(id.as_str().unwrap(), &online, &checkout);
    for wrong in [
        "owner",
        "project",
        "lease",
        "pin",
        "expired",
        "instance",
        "skill",
        "task",
        "generation",
    ] {
        let (mut witness, writer) = authorize();
        match wrong {
            "owner" => witness.owner_id = "other".into(),
            "task" => witness.task = "other".into(),
            "generation" => witness.generation = 2,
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
    release(&mut checkout, id.as_str().unwrap());
}

// Test-only registration. The service never discovers a checkout from a browser
// request, a profile string or a user's existing working copy.
fn register(project: &Path, id: &str) -> Arc<DiagnosticCheckout> {
    use std::{env, process::Command};
    let git = env::split_paths(&env::var_os("PATH").unwrap())
        .filter(|p| p.is_absolute())
        .map(|p| p.join(if cfg!(windows) { "git.exe" } else { "git" }))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let run = |args: &[&str]| {
        let mut cmd = Command::new(&git);
        cmd.current_dir(project)
            .env_clear()
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args);
        #[cfg(windows)]
        if let Some(root) = env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "private test repo: {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    run(&["init", "-q", "--template=", "-b", "main"]);
    std::fs::write(project.join("seed"), b"original").unwrap();
    run(&["add", "seed"]);
    run(&["commit", "-q", "-m", "seed"]);
    let head = run(&["rev-parse", "HEAD"]);
    run(&["worktree", "add", "-q", "-b", "worker", "../linked", &head]);
    let guard = Custody::acquire(Registration {
        owner: "local-owner".into(),
        project_id: id.into(),
        task: "probe-scope".into(),
        generation: 1,
        worktree_id: "private-checkout".into(),
        lease_id: "private-fixture".into(),
        expires: Instant::now() + Duration::from_secs(90),
        executable: git,
        head,
        repository: project.canonicalize().unwrap(),
        worktree: project
            .parent()
            .unwrap()
            .join("linked")
            .canonicalize()
            .unwrap(),
        branch: Some("worker".into()),
    })
    .unwrap();
    Arc::new(DiagnosticCheckout::new(guard))
}
fn release(checkout: &mut Arc<DiagnosticCheckout>, id: &str) {
    Arc::get_mut(checkout)
        .unwrap()
        .release("local-owner", id, "probe-scope", 1)
        .unwrap();
}
#[test]
fn exact_repository_cannot_be_substituted_by_matching_labels() {
    let root = tempdir().unwrap();
    let project = root.path().join("project");
    let other = root.path().join("other");
    std::fs::create_dir(&project).unwrap();
    std::fs::create_dir(&other).unwrap();
    let mut s = Service::open(&root.path().join("data"), &project).unwrap();
    let id = s.view().unwrap().project_id;
    run(&mut s, setup(&json!(id)));
    // All labels match, including the project ID, but the repository does not.
    let mut guard = register(&other, &id);
    let (w, wrt) = authority(&id, &Arc::new(AtomicBool::new(true)), &guard);
    assert!(s.install_diagnostic(w, wrt).is_err());
    let row = run(&mut s, probe(&json!(id), 1));
    assert_eq!(selected(&row)["preflight"]["scope"], "operator_unbound");
    release(&mut guard, &id);
}
#[test]
fn dirty_checkout_latches_only_on_a_fresh_check_and_cannot_reinstall() {
    let root = tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let mut s = Service::open(&root.path().join("data"), &project).unwrap();
    let id = s.view().unwrap().project_id;
    let project_id = json!(id);
    run(&mut s, setup(&project_id));
    let mut guard = register(&project, &id);
    let online = Arc::new(AtomicBool::new(true));
    let (w, wrt) = authority(&id, &online, &guard);
    s.install_diagnostic(w, wrt).unwrap();
    assert_eq!(Arc::strong_count(&guard), 2);
    let first = run(&mut s, probe(&project_id, 1));
    assert_eq!(
        selected(&first)["preflight"]["decision"],
        "ready_for_recheck"
    );
    let seed = root.path().join("linked/seed");
    std::fs::write(&seed, b"dirty").unwrap();
    assert_eq!(run(&mut s, probe(&project_id, 1)), first);
    // Same id with a changed envelope must conflict before a Git walk or
    // invalidating the guard, even if the submitted revision is current.
    let mut changed = probe(&project_id, 2);
    changed["requestId"] = json!("query-1");
    assert!(matches!(
        s.command(serde_json::from_value(changed).unwrap()),
        Err(dreaming_store::Error::Conflict)
    ));
    std::fs::write(&seed, b"original").unwrap();
    let second = run(&mut s, probe(&project_id, 2));
    assert_eq!(
        selected(&second)["preflight"]["decision"],
        "ready_for_recheck"
    );
    std::fs::write(&seed, b"dirty").unwrap();
    let dirty = run(&mut s, probe(&project_id, 3));
    let record = &selected(&dirty)["preflight"];
    assert_eq!(record["decision"], "blocked");
    assert_eq!(record["scope"], "checkout_unbound");
    assert_eq!(record["checkedRevision"], 4);
    assert!(record["manifestDigest"].is_null());
    assert!(!dirty.to_string().contains("private-"));
    assert_eq!(dirty["missions"], json!([]));
    std::fs::write(&seed, b"original").unwrap();
    let cleaned = run(&mut s, probe(&project_id, 4));
    assert_eq!(selected(&cleaned)["preflight"]["scope"], "checkout_unbound");
    s.clear_diagnostic();
    let (w, wrt) = authority(&id, &online, &guard);
    assert!(s.install_diagnostic(w, wrt).is_err());
    release(&mut guard, &id);
}
