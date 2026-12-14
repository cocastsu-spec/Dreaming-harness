//! Transport fixture only. All Git, policy and domain transitions below are real.
use super::*;
use std::{fs, process::Command};

fn profiles() -> ProfileService {
    let mut profiles = ProfileService::default();
    for role in ["lead", "engineer", "reviewer"] {
        let mut grants = vec![];
        for file in ["one.txt", "two.txt"] {
            grants.push(json!({"capability":"read","resource":format!("tracked:{file}")}));
            if role == "engineer" {
                grants.push(json!({"capability":"write","resource":format!("tracked:{file}")}));
            }
        }
        profiles.apply("profile.create",json!({
            "id":role,"name":role,"profileVersion":0,"profile":{
                "role":role,"runtime":"codex","provider_instance":"codex","model":"fixture","reasoning":null,
                "mode":"ask","system_prompt":format!("Pinned {role} prompt"),"skills":[],"grants":grants,
                "worktree":"mission","environment":"project","supervisor_default":false
            }
        })).unwrap();
    }
    profiles
}

fn mission() -> Mission {
    Mission::new(
        "m%3A1".into(),
        "Update two independent text files".into(),
        "lead%3A1".into(),
        2,
    )
    .unwrap()
}

fn fixture(request: &str) -> String {
    let q: Value = serde_json::from_str(request).unwrap();
    match q["operation"].as_str().unwrap(){
        "plan"=>json!({"type":"plan","tasks":[
            {"id":"one","objective":"Update one","dependencies":[],"criteria":[{"id":"c","oracle":"tracked:one.txt","expected":"revised"}]},
            {"id":"two","objective":"Update two","dependencies":[],"criteria":[{"id":"d","oracle":"tracked:two.txt","expected":"second"}]}],
            "integration":[{"id":"i","oracle":"tracked:one.txt","expected":"revised"}],"assign":["one","two"]}),
        "decide"=>{
            if !q["stage"].is_null(){
                if q["integrationReview"]["decision"]=="pass" {
                    json!({"type":"complete","commit":q["stage"]["commit"]})
                }else{json!({"type":"request_integration_review"})}
            }else if let Some(task)=q["tasks"].as_array().unwrap().iter().find(|t|t["status"]!="accepted"){
                match task["status"].as_str().unwrap(){
                    "handback"=>json!({"type":"request_review","task":task["id"]}),
                    "revision_required"=>json!({"type":"revise","task":task["id"]}),
                    "reviewed"=>json!({"type":"accept","task":task["id"],"commit":task["commit"]}),
                    _=>panic!("unexpected state")
                }
            }else{json!({"type":"stage"})}
        },
        "engineer"=>{
            if q["task"]=="two"{ json!({"type":"submit","edits":{"two.txt":"second\n"}}) }
            else if q["priorReview"].is_null() { json!({"type":"submit","edits":{"one.txt":"needs review\n"}}) }
            else{assert_eq!(q["priorReview"]["decision"]["finding"],"missing required literal"); json!({"type":"submit","edits":{"one.txt":"revised\n"}}) }
        },
        "stage"=>json!({"type":"staged","edits":{}}),
        "review" if q["allChecksPassed"]==false=>json!({"type":"request_changes","commit":q["commit"],"finding":"missing required literal"}),
        "review"=>json!({"type":"pass","commit":q["commit"]}),
        _=>panic!("unexpected operation"),
    }.to_string()
}

#[test]
fn file_grants_skills_and_archival_are_checked_before_send() {
    for bad in [
        "tracked:../file.rs",
        "tracked:.git/config",
        "tracked:a\\b.rs",
        "tracked:password.txt",
        "tracked:a/../x.rs",
        "tracked:src/*.rs",
        "tracked:a.rs:stream",
    ] {
        assert!(dreaming_slp::checkout::mission::tracked(bad).is_none());
    }
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().canonicalize().unwrap();
    let mut svc = profiles();
    let mut p = svc.detail("lead", 1).unwrap().clone();
    let digest = sha256(b"use the formatter");
    p.skills.push(dreaming_slp::Skill {
        id: "format".into(),
        version: "1".into(),
        digest: digest.clone(),
        required: true,
    });
    svc.apply(
        "profile.edit",
        json!({"id":"lead","name":"Lead","profileVersion":1,"profile":p}),
    )
    .unwrap();
    assert!(start(&mut mission(), &svc, "lead", 2, &data, &data).is_err());
    fs::create_dir(data.join("skills")).unwrap();
    let path = data.join("skills").join(format!("{}.md", &digest[7..]));
    fs::write(&path, "wrong bytes").unwrap();
    assert!(start(&mut mission(), &svc, "lead", 2, &data, &data).is_err());
    fs::write(&path, "use the formatter").unwrap();
    let mut m = mission();
    let plan = start(&mut m, &svc, "lead", 2, &data, &data).unwrap();
    assert_eq!(svc.lead_view(&m).unwrap().profile_version, 2);
    p.system_prompt = "Later".into();
    svc.apply(
        "profile.edit",
        json!({"id":"lead","name":"Lead","profileVersion":2,"profile":p}),
    )
    .unwrap();
    assert!(plan.current(&svc));
    assert!(!svc.lead_view(&m).unwrap().current);
    svc.apply("profile.archive", json!({"id":"lead","profileVersion":3}))
        .unwrap();
    assert!(!plan.current(&svc));
}

#[tokio::test]
async fn isolated_replies_drive_git_revision_acceptance_and_integration() {
    let temp = tempfile::Builder::new()
        .prefix("dreaming SLP %3A λ ")
        .tempdir()
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join("main");
    let data = root.join("data");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&data).unwrap();
    let exe = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file() && p.is_absolute())
        .unwrap()
        .canonicalize()
        .unwrap();
    let git = |args: &[&str]| {
        let mut command = Command::new(&exe);
        command
            .current_dir(&source)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .args([
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@localhost",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args);
        #[cfg(windows)]
        if let Some(path) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", path);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "fixture Git failed {:?}", args);
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "--template=", "-b", "main", "-q"]);
    for path in ["one.txt", "two.txt"] {
        fs::write(source.join(path), "seed\n").unwrap();
    }
    git(&["add", "--", "one.txt", "two.txt"]);
    git(&["commit", "-qm", "seed"]);
    let profiles = profiles();
    let mut m = mission();
    let mut plan = start(&mut m, &profiles, "lead", 1, &source, &data).unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = observed.clone();
    let host = Host {
        profiles: &profiles,
        repo: Repository {
            executable: &exe,
            root: &source,
            data: &data,
        },
        cancel: Arc::new(AtomicBool::new(false)),
        runtime: NativeRuntime::from_env(),
        observe: Observe {
            event: Arc::new(move |mission, actor, kind, text| {
                assert_eq!(mission, "m%3A1");
                capture
                    .lock()
                    .unwrap()
                    .push((actor.to_owned(), kind.to_owned(), text.to_owned()));
            }),
            mail: Arc::new(|_, _, _| None),
        },
        fixture: Some(fixture),
    };
    let mut original = None;
    for _ in 0..20 {
        let phase = plan.phase().to_owned();
        let outcome = host
            .advance(m, plan)
            .await
            .unwrap_or_else(|e| panic!("{phase}: {e}"));
        m = outcome.mission;
        plan = serde_json::from_slice(&serde_json::to_vec(&outcome.plan).unwrap()).unwrap();
        if let Some(task) = m.task("one") {
            let current = (
                task.engineer().unwrap().to_owned(),
                task.worktree().unwrap().to_owned(),
            );
            assert_eq!(&current, original.get_or_insert(current.clone()));
            assert_ne!(task.worktree(), m.task("two").unwrap().worktree());
        }
        if outcome.done {
            break;
        }
    }
    assert_eq!(m.status(), Status::Completed);
    {
        let events = observed.lock().unwrap();
        for expected in ["active", "decision", "fileRead", "fileWrite"] {
            assert!(events.iter().any(|(_, kind, _)| kind == expected));
        }
        assert!(events.iter().any(|(actor, kind, text)| actor == "lead%3A1"
            && kind == "decision"
            && text.contains("plan")));
        assert!(!events
            .iter()
            .any(|(_, _, text)| text.contains("Pinned ") || text.contains("needs review")));
    }
    assert_eq!(m.task("one").unwrap().review_rounds(), 2);
    assert_eq!(m.task("two").unwrap().review_rounds(), 1);
    assert!(m.integration_history().last().unwrap().accepted);
    assert!(plan.receipts.iter().all(|(turn, r)| turn.contains("%3A")
        && r.scope.thread_id.contains("%3A")
        && r.provider_acknowledged.is_none()));
    assert_eq!(
        git(&[
            "show",
            &format!("{}:one.txt", m.staged_artifact().unwrap().commit)
        ]),
        "revised\n"
    );
    assert_eq!(
        git(&[
            "show",
            &format!("{}:two.txt", m.staged_artifact().unwrap().commit)
        ]),
        "second\n"
    );
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert_eq!(
        fs::read_to_string(source.join("one.txt")).unwrap(),
        "seed\n"
    );
}
