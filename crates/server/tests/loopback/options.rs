use super::*;
use std::{fs, path::Path, process::Command};

const OPTIONS: &str = "/api/v1/profile-options";
const CREATE: &str = "/api/v1/worktrees";
const ID: &str = "cfa431ce-8356-444e-86d3-294c677691bb";

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(path)
        .args([
            "-c",
            "user.name=Local test",
            "-c",
            "user.email=owner@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    String::from_utf8(output.stdout).unwrap()
}
fn seed(project: &Path) {
    git(project, &["init", "-b", "main"]);
    fs::write(project.join("file.txt"), "original").unwrap();
    git(project, &["add", "file.txt"]);
    git(project, &["commit", "-m", "fixture"]);
}

#[tokio::test]
async fn options_create_requires_paired_exact_project_and_revision() {
    let (d, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let w = request(&app, WS, None, &cookie, HOST, "").await.2;
    let q = json!({"projectId":w["projectId"],"expectedRevision":0});
    let mut c = q.clone();
    c["requestId"] = json!(ID);
    let post = |path, body| request(&app, path, Some(body), &cookie, HOST, ORIGIN);
    let mut private = q.clone();
    private["listInstalledSkills"] = json!(true);
    assert_eq!(post(OPTIONS, private).await.0, 422);
    let choices = post(OPTIONS, q.clone()).await;
    assert_eq!(choices.0, 200);
    assert_eq!(choices.2["canCreateWorktree"], false);
    assert_eq!(choices.2["router"]["status"], "unconfigured");
    assert_eq!(choices.2["runtimes"][0]["available"], true);
    assert_eq!(choices.2["runtimes"][1]["id"], "codex");
    assert_eq!(choices.2["runtimes"][2]["id"], "claude");
    assert_eq!(choices.2["runtimes"][1]["available"], false);
    assert_eq!(post(CREATE, c.clone()).await.0, 422);
    let repo = d.path().join("project");
    seed(&repo);
    assert_eq!(
        request(&app, OPTIONS, Some(q.clone()), "", HOST, ORIGIN)
            .await
            .0,
        401
    );
    assert_eq!(
        request(&app, CREATE, Some(c.clone()), "", HOST, ORIGIN)
            .await
            .0,
        401
    );
    assert_eq!(
        request(&app, CREATE, Some(c.clone()), &cookie, HOST, "")
            .await
            .0,
        403
    );
    for (key, value, status) in [
        ("projectId", json!("wrong-project"), 409),
        ("expectedRevision", json!(1), 409),
        ("path", json!("../other"), 422),
        ("requestId", json!("../other"), 422),
        ("branch", json!("main"), 422),
    ] {
        let mut forged = c.clone();
        forged[key] = value;
        assert_eq!(post(CREATE, forged).await.0, status, "{key}");
    }
    assert_eq!(post(OPTIONS, c.clone()).await.0, 422);
    assert_eq!(post(OPTIONS, q.clone()).await.2["worktrees"], json!([]));
    git(&repo, &["config", "filter.local.clean", "cat"]);
    assert_eq!(post(OPTIONS, q.clone()).await.2["canCreateWorktree"], false);
    assert_eq!(post(CREATE, c).await.0, 422);
    assert_eq!(git(&repo, &["worktree", "list"]).lines().count(), 1);
}

#[tokio::test]
async fn options_creates_one_real_checkout_at_head_without_changing_the_original_or_database() {
    let (d, app, token) = fixture();
    let repo = d.path().join("project");
    seed(&repo);
    fs::write(repo.join("file.txt"), "dirty").unwrap();
    let cookie = pair(&app, &token).await;
    let w = request(&app, WS, None, &cookie, HOST, "").await.2;
    let q = json!({"projectId":w["projectId"],"expectedRevision":0});
    let mut c = q.clone();
    c["requestId"] = json!(ID);
    let options = request(&app, OPTIONS, Some(q.clone()), &cookie, HOST, ORIGIN).await;
    assert_eq!(options.2["canCreateWorktree"], true);
    let created = request(&app, CREATE, Some(c.clone()), &cookie, HOST, ORIGIN).await;
    assert_eq!(created.0, 200);
    let list = &created.2["worktrees"];
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(created.2["createdWorktree"], list[0]["id"]);
    assert!(list[0]["id"].as_str().unwrap().starts_with("wt-"));
    assert!(list[0]["label"]
        .as_str()
        .unwrap()
        .starts_with("dreaming/profile-"));
    assert!(!created.2.to_string().contains(d.path().to_str().unwrap()));
    let repeat = request(&app, CREATE, Some(c.clone()), &cookie, HOST, ORIGIN).await;
    assert_eq!(repeat.2, created.2);
    assert_eq!(git(&repo, &["worktree", "list"]).lines().count(), 2);
    assert_eq!(git(&repo, &["branch", "--show-current"]).trim(), "main");
    assert_eq!(fs::read_to_string(repo.join("file.txt")).unwrap(), "dirty");
    let tree = fs::read_dir(d.path())
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("dreaming-"))
        .unwrap()
        .path();
    assert_eq!(
        git(&repo, &["rev-parse", "HEAD"]),
        git(&tree, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        fs::read_to_string(tree.join("file.txt")).unwrap(),
        "original"
    );
    assert_eq!(request(&app, WS, None, &cookie, HOST, "").await.2, w);
    drop(app);
    let (service, token) = application(
        Service::open(&d.path().join("data"), &repo).unwrap(),
        d.path(),
        39123,
    )
    .unwrap();
    let cookie = pair(&service, &token).await;
    assert_eq!(
        request(&service, OPTIONS, Some(q), &cookie, HOST, ORIGIN)
            .await
            .2["worktrees"],
        *list
    );
    assert_eq!(
        request(&service, CREATE, Some(c), &cookie, HOST, ORIGIN)
            .await
            .2,
        created.2
    );
}

#[tokio::test]
async fn options_never_overwrites_a_collision_or_initializes_the_wrong_project() {
    let (d, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let w = request(&app, WS, None, &cookie, HOST, "").await.2;
    let project = d.path().join("project");
    seed(&project);
    let id =
        dreaming_slp::sha256(format!("{}\0{ID}", w["projectPath"].as_str().unwrap()).as_bytes());
    let target = d.path().join(format!("dreaming-{}", &id[7..31]));
    fs::create_dir(&target).unwrap();
    let file = target.join("unrelated.txt");
    fs::write(&file, "untouched").unwrap();
    let req = json!({"projectId":w["projectId"],"expectedRevision":0,"requestId":ID});
    assert_eq!(
        request(&app, CREATE, Some(req), &cookie, HOST, ORIGIN)
            .await
            .0,
        422
    );
    assert_eq!(fs::read_to_string(file).unwrap(), "untouched");
    assert_eq!(git(&project, &["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(&project, &["branch", "--list"]).lines().count(), 1);
    // Offer an existing externally-created checkout by label and opaque ID.
    let extra = d.path().join("other");
    git(
        &project,
        &["worktree", "add", "-b", "existing", extra.to_str().unwrap()],
    );
    let q = json!({"projectId":w["projectId"],"expectedRevision":0});
    let options = request(&app, OPTIONS, Some(q.clone()), &cookie, HOST, ORIGIN).await;
    assert_eq!(options.2["worktrees"][0]["label"], "existing");
    assert!(!options.2.to_string().contains(extra.to_str().unwrap()));
    git(&project, &["worktree", "lock", extra.to_str().unwrap()]);
    let options = request(&app, OPTIONS, Some(q), &cookie, HOST, ORIGIN).await;
    assert_eq!(options.2["worktrees"], json!([]));
}

#[tokio::test]
async fn local_catalog_is_opt_in_authenticated_revision_scoped_and_never_a_cockpit_result() {
    let (_d, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let w = request(&app, WS, None, &cookie, HOST, "").await.2;
    let mut q = json!({"projectId":w["projectId"],"expectedRevision":0});
    let post = |body| request(&app, OPTIONS, Some(body), &cookie, HOST, ORIGIN);
    assert!(post(q.clone()).await.2.get("localCodex").is_none());
    q["discoverLocalCodex"] = json!(true);
    assert_eq!(
        request(&app, OPTIONS, Some(q.clone()), "", HOST, ORIGIN)
            .await
            .0,
        401
    );
    assert_eq!(
        request(&app, OPTIONS, Some(q.clone()), &cookie, HOST, "")
            .await
            .0,
        403
    );
    for (key, value, status) in [
        ("projectId", json!("wrong"), 409),
        ("expectedRevision", json!(2), 409),
        ("executable", json!("/untrusted/path"), 422),
        ("account", json!("other"), 422),
        ("modelProvider", json!("other"), 422),
    ] {
        let mut altered = q.clone();
        altered[key] = value;
        assert_eq!(post(altered).await.0, status);
    }
    let result = post(q).await;
    assert_eq!(result.0, 200);
    assert_eq!(result.2["localCodex"]["status"], "unavailable");
    assert_eq!(result.2["localCodex"]["models"], json!([]));
    assert_eq!(result.2["localCodex"]["source"], "codex-app-server");
    assert!(result.2["localCodex"]["observedAtMs"].as_u64().unwrap() > 0);
    assert_eq!(result.2["projectId"], w["projectId"]);
    assert_eq!(result.2["revision"], 0);
    assert!(result.2.get("router").is_none() && result.2.get("worktrees").is_none());
    assert_eq!(request(&app, WS, None, &cookie, HOST, "").await.2, w);
}

#[tokio::test]
async fn desktop_check_never_grants_launch_or_leaks_pinned_material() {
    let (d, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let id = request(&app, WS, None, &cookie, HOST, "").await.2["projectId"].clone();
    let body = "private test content";
    let digest = dreaming_slp::sha256(body.as_bytes());
    let create = json!({"action":"profile.create","requestId":"builder",
        "projectId":id,"expectedRevision":0,"payload":{"id":"build","name":"Builder","profileVersion":0,
        "profile":{"role":"engineer","runtime":"codex","provider_instance":"codex","model":"fixture",
        "reasoning":null,"system_prompt":"Not for diagnostics","mode":"ask","environment":"project","worktree":"project",
        "supervisor_default":false,"skills":[{"id":"secret-name","version":"1","required":true,"digest":digest},
        {"id":"optional","version":"1","required":false,"digest":dreaming_slp::sha256(b"optional")}],
        "grants":[{"capability":"read","resource":"host-readable"},{"capability":"write","resource":"project"},
        {"capability":"shell","resource":"sandbox"}]}}});
    let created = post(&app, &cookie, create).await;
    assert_eq!(created.0, 200);
    let q = json!({"projectId":id,"expectedRevision":1,"checkDesktopProfile":{"id":"build","version":1}});
    let check = |body| request(&app, OPTIONS, Some(body), &cookie, HOST, ORIGIN);
    assert_eq!(
        request(&app, OPTIONS, Some(q.clone()), "", HOST, ORIGIN)
            .await
            .0,
        401
    );
    assert_eq!(
        request(&app, OPTIONS, Some(q.clone()), &cookie, HOST, "")
            .await
            .0,
        403
    );
    for (key, value, expected) in [
        ("projectId", json!("different"), 409),
        ("expectedRevision", json!(0), 409),
        ("discoverLocalCodex", json!(true), 422),
        ("checkDesktopProfile", json!(null), 422),
        (
            "checkDesktopProfile",
            json!({"id":"build","version":2}),
            409,
        ),
        (
            "checkDesktopProfile",
            json!({"id":"build","version":1,"grants":[]}),
            422,
        ),
    ] {
        let mut altered = q.clone();
        altered[key] = value;
        assert_eq!(check(altered).await.0, expected, "{key}");
    }
    let mut planning = q.clone();
    planning["checkDesktopProfile"]["id"] = json!("local-planning");
    let lead = check(planning).await;
    assert_eq!(lead.2["desktopProfile"]["status"], "blocked");
    assert!(lead.2["desktopProfile"]["reason"]
        .as_str()
        .unwrap()
        .contains("Engineer"));
    let before = check(q.clone()).await;
    assert_eq!(before.0, 200);
    assert_eq!(before.2["desktopProfile"]["status"], "blocked");
    let reason = before.2["desktopProfile"]["reason"].as_str().unwrap();
    assert!(reason.contains("skill unavailable"));
    assert!(reason.contains("matching file you trust"));
    assert!(reason.contains("Project → Install Markdown skill"));
    let folder = d.path().join("data/skills");
    fs::create_dir(&folder).unwrap();
    let file = folder.join(format!("{}.md", &digest[7..]));
    fs::write(&file, body).unwrap();
    let answer = check(q.clone()).await;
    assert_eq!(answer.0, 200);
    assert_eq!(
        answer.2,
        json!({"projectId":id,"revision":1,"desktopProfile":{
            "id":"build","version":1,"status":"matched","cliConfigured":false,
            "loadedSkills":1,"omittedOptional":1
        }})
    );
    fs::write(&file, "different").unwrap();
    let changed = check(q.clone()).await;
    assert_eq!(changed.2["desktopProfile"]["status"], "blocked");
    assert!(changed.2["desktopProfile"]["reason"]
        .as_str()
        .unwrap()
        .contains("SHA-256"));
    for reply in [before.2, answer.2, changed.2] {
        for secret in [
            body,
            &digest,
            "secret-name",
            "Not for diagnostics",
            "grants",
            "router",
            "worktrees",
            "localCodex",
        ] {
            assert!(!reply.to_string().contains(secret), "{secret}");
        }
    }
    let current = request(&app, WS, None, &cookie, HOST, "").await.2;
    assert_eq!(current["revision"], 1);
    assert_eq!(current["missions"], json!([]));
    let chat = request(&app, "/api/v1/chat", None, &cookie, HOST, "")
        .await
        .2;
    assert_eq!(chat["threads"], json!([]));
    assert_eq!(chat["workspaceWriteAvailable"], false);
    let archive = json!({"action":"profile.archive","requestId":"archive-builder",
       "projectId":id,"expectedRevision":1,"payload":{"id":"build","profileVersion":1}});
    assert_eq!(post(&app, &cookie, archive).await.0, 200);
    assert_eq!(check(q.clone()).await.0, 409);
    let mut fresh = q;
    fresh["expectedRevision"] = json!(2);
    assert_eq!(check(fresh).await.0, 409);
}

#[tokio::test]
async fn paired_preview_has_no_desktop_working_tree_route_or_scope() {
    let (_root, app, token) = fixture();
    let cookie = pair(&app, &token).await;
    let chat = request(&app, "/api/v1/chat", None, &cookie, HOST, ORIGIN).await;
    assert_eq!(chat.0, 200);
    for key in [
        "workspaceEditScope",
        "editScopeV1",
        "workspaceStatusSupported",
        "workspaceStatusScope",
    ] {
        assert!(chat.2.get(key).is_none());
    }
    let data = json!({"projectId":chat.2["projectId"],"expectedRevision":0,"expectedStatusScope":"not-an-authority"});
    assert_eq!(
        request(
            &app,
            "/api/v1/chat/changes",
            Some(data),
            &cookie,
            HOST,
            ORIGIN
        )
        .await
        .0,
        405
    );
}
