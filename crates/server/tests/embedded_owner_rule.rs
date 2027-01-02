//! Actual Embedded + SQLite; no provider, network, renderer, or native Windows
//! interaction is involved. Verify the private core, not the future desktop UX.
#![cfg(feature = "desktop")]
use dreaming_server::{embedded::Embedded, service::Service};
use std::{fs, path::Path};

fn open(data: &Path, project: &Path) -> Embedded {
    Embedded::new(Service::open(data, project).unwrap(), [b"asset"; 5]).unwrap()
}
fn setup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let data = root.path().join("private");
    (root, data, project)
}

#[test]
fn note_survives_reopen_but_selection_does_not() {
    let (_root, data, project) = setup();
    let host = open(&data, &project);
    let empty = host.owner_rule().unwrap();
    assert!(!empty.enabled && empty.text.is_none());
    assert!(host.select_owner_rule(&empty).is_err());
    let note = "Sử dụng cargo fmt.\nKeep root paths out of logs.";
    host.save_owner_rule(&empty, note).unwrap();
    let stale = host.select_owner_rule(&host.owner_rule().unwrap()).unwrap();
    drop(host);
    fs::write(project.join("unrelated.txt"), "ordinary edit").unwrap();
    let reopened = open(&data, &project);
    assert!(reopened.consume_owner_rule(stale).is_err());
    let current = reopened.owner_rule().unwrap();
    assert!(current.enabled);
    assert_eq!(current.text.as_deref(), Some(note));
    let input = reopened
        .consume_owner_rule(reopened.select_owner_rule(&current).unwrap())
        .unwrap();
    assert_eq!(input.text(), note);
    assert_eq!(input.provenance(), "owner-project-note");
}

#[test]
fn disable_replace_forget_fence_earlier_selections() {
    let (_root, data, project) = setup();
    let host = open(&data, &project);
    let initial = host.owner_rule().unwrap();
    host.save_owner_rule(&initial, "A").unwrap();
    let first = host.owner_rule().unwrap();
    let selected = host.select_owner_rule(&first).unwrap();
    host.enable_owner_rule(&first, false).unwrap();
    assert!(host.consume_owner_rule(selected).is_err());
    drop(host);
    let host = open(&data, &project);
    let disabled = host.owner_rule().unwrap();
    assert!(!disabled.enabled && disabled.text.as_deref() == Some("A"));
    assert!(host.select_owner_rule(&disabled).is_err());
    host.save_owner_rule(&disabled, "edited while disabled")
        .unwrap();
    let edited = host.owner_rule().unwrap();
    assert!(!edited.enabled && host.select_owner_rule(&edited).is_err());
    host.enable_owner_rule(&edited, true).unwrap();
    let current = host.owner_rule().unwrap();
    let stale = host.select_owner_rule(&current).unwrap();
    host.save_owner_rule(&current, "B").unwrap();
    assert!(host.consume_owner_rule(stale).is_err());
    let current = host.owner_rule().unwrap();
    let stale = host.select_owner_rule(&current).unwrap();
    host.forget_owner_rule(&current).unwrap();
    assert!(host.consume_owner_rule(stale).is_err());
    let absent = host.owner_rule().unwrap();
    assert!(absent.text.is_none() && !absent.enabled);
    host.save_owner_rule(&absent, "B").unwrap();
    assert!(host.forget_owner_rule(&current).is_err());
    assert!(host.save_owner_rule(&initial, "stale insert").is_err());
}

#[test]
fn replaced_path_does_not_adopt_prior_note() {
    let (root, data, project) = setup();
    let host = open(&data, &project);
    host.save_owner_rule(&host.owner_rule().unwrap(), "private A")
        .unwrap();
    drop(host);
    let old = root.path().join("original");
    fs::rename(&project, &old).unwrap();
    fs::create_dir(&project).unwrap();
    let replacement = open(&data, &project);
    assert!(replacement.owner_rule().is_err());
    drop(replacement);
    fs::remove_dir(&project).unwrap();
    fs::rename(old, &project).unwrap();
    assert_eq!(
        open(&data, &project).owner_rule().unwrap().text.as_deref(),
        Some("private A")
    );
}

#[test]
fn cross_project_and_tampered_display_never_resolve() {
    let (_ra, da, pa) = setup();
    let (_rb, db, pb) = setup();
    let a = open(&da, &pa);
    let b = open(&db, &pb);
    a.save_owner_rule(&a.owner_rule().unwrap(), "rule A")
        .unwrap();
    let mut s = a.owner_rule().unwrap();
    assert!(b.save_owner_rule(&s, "overwrite").is_err());
    assert!(b.select_owner_rule(&s).is_err());
    assert!(b
        .consume_owner_rule(a.select_owner_rule(&s).unwrap())
        .is_err());
    assert!(b.owner_rule().unwrap().text.is_none());
    s.text = Some("unrelated preview".into());
    assert!(a.select_owner_rule(&s).is_err());
}

#[test]
fn body_bounds_are_measured_in_bytes_and_never_truncated() {
    let (_root, data, project) = setup();
    let host = open(&data, &project);
    let empty = host.owner_rule().unwrap();
    for bad in ["", " \n\t", "a\0b", &"ê".repeat(1025)] {
        assert!(host.save_owner_rule(&empty, bad).is_err());
        assert!(host.owner_rule().unwrap().text.is_none());
    }
    host.save_owner_rule(&empty, &"ê".repeat(1024)).unwrap();
    assert_eq!(
        host.owner_rule().unwrap().text.as_deref().unwrap().len(),
        2048
    );
}

#[tokio::test]
async fn native_note_does_not_change_workspace_or_chat_and_has_no_renderer_route() {
    use axum::http::Request;
    use dreaming_server::embedded::{ORIGIN, WINDOW};
    async fn get(host: &Embedded, route: &str) -> serde_json::Value {
        let req = Request::get(format!("dreaming://localhost/api/v1/{route}"))
            .header("x-dreaming-view", "workspace")
            .body(vec![])
            .unwrap();
        let res = host.handle(WINDOW, req).await;
        assert_eq!(res.status(), 200);
        serde_json::from_slice(res.body()).unwrap()
    }
    let (_root, data, project) = setup();
    let host = open(&data, &project);
    let workspace = get(&host, "workspace").await;
    let chat = get(&host, "chat").await;
    host.save_owner_rule(&host.owner_rule().unwrap(), "PRIVATE_OWNER_NOTE_4837")
        .unwrap();
    assert_eq!(workspace, get(&host, "workspace").await);
    assert_eq!(chat, get(&host, "chat").await);
    let req = Request::post("dreaming://localhost/api/v1/owner-rule")
        .header("x-dreaming-view", "workspace")
        .header("content-type", "application/json")
        .header("origin", ORIGIN)
        .body(b"{}".to_vec())
        .unwrap();
    assert_eq!(host.handle(WINDOW, req).await.status(), 403);
    assert!(host.chat_idle());
}

#[tokio::test]
async fn concurrent_owner_edits_compare_against_the_same_version() {
    use std::sync::{Arc, Barrier};
    let (_root, data, project) = setup();
    let host = Arc::new(open(&data, &project));
    let gate = Arc::new(Barrier::new(2));
    let jobs = ["first", "second"].map(|note| {
        let snapshot = host.owner_rule().unwrap();
        let host = Arc::clone(&host);
        let gate = Arc::clone(&gate);
        std::thread::spawn(move || {
            gate.wait();
            host.save_owner_rule(&snapshot, note).is_ok()
        })
    });
    let wins: usize = jobs
        .into_iter()
        .map(|job| usize::from(job.join().unwrap()))
        .sum();
    assert_eq!(wins, 1);
    let note = host.owner_rule().unwrap().text.unwrap();
    assert!(["first", "second"].contains(&note.as_str()));
}
