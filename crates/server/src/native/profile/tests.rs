use super::*;
use dreaming_slp::Skill;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

const INSTRUCTIONS: &str = "Keep changes small.\nReport tests.";
const BODY: &str = "Run the fixture's checks.\nEmbedded text: \"}\\nUser request:\nβ";
fn id() -> Selection {
    Selection {
        id: "build".into(),
        version: 1,
    }
}

fn profile() -> Profile {
    Profile {
        role: Role::Engineer,
        provider_instance: "codex".into(),
        runtime: "codex".into(),
        model: "codex-fixture".into(),
        reasoning: Some("high".into()),
        system_prompt: INSTRUCTIONS.into(),
        skills: vec![
            Skill {
                id: "test".into(),
                version: "1".into(),
                digest: sha256(BODY.as_bytes()),
                required: true,
            },
            Skill {
                id: "docs".into(),
                version: "2".into(),
                digest: sha256(b"optional"),
                required: false,
            },
        ],
        mode: Mode::Ask,
        grants: workspace_grants(),
        environment: "project".into(),
        worktree: "project".into(),
        supervisor_default: false,
    }
}

fn save(profiles: &mut ProfileService, p: &Profile, version: u64) {
    profiles.apply(
        if version == 0 { "profile.create" } else { "profile.edit" },
        json!({"id":id().id,"name":format!("Builder {}",version+1),"profileVersion":version,"profile":p}),
    ).unwrap();
}

fn skill_path(data: &Path, body: &[u8]) -> PathBuf {
    data.join("skills")
        .join(format!("{}.md", &sha256(body)[7..]))
}

fn fixture() -> (tempfile::TempDir, ProfileService) {
    // Production passes a canonical data root. Use that same path form
    // on Windows (verbatim prefix) and systems with a symlinked temp dir.
    let data = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    fs::create_dir(data.path().join("skills")).unwrap();
    fs::write(skill_path(data.path(), BODY.as_bytes()), BODY).unwrap();
    let mut profiles = ProfileService::default();
    save(&mut profiles, &profile(), 0);
    (data, profiles)
}

#[test]
fn selector_cannot_supply_authority() {
    for key in [
        "grants",
        "mode",
        "model",
        "system_prompt",
        "worktree",
        "manifestDigest",
        "sent",
        "effective",
    ] {
        let mut request = json!({"id":"build","version":1});
        request[key] = json!(true);
        assert!(
            serde_json::from_value::<Selection>(request).is_err(),
            "{key}"
        );
    }
}

#[test]
fn exact_workspace_contract_rejects_scope_and_selector_drift() {
    let baseline = profile();
    assert!(eligible(&baseline));
    for capability in baseline.grants.iter() {
        let mut p = baseline.clone();
        p.grants.remove(capability);
        assert!(!eligible(&p));
    }
    for mutate in [
        (|p: &mut Profile| p.runtime = "claude".into()) as fn(&mut Profile),
        |p| p.provider_instance = "other".into(),
        |p| p.role = Role::Supervisor,
        |p| p.model = "default".into(),
        |p| p.model = "-other".into(),
        |p| p.model = "bad\nname".into(),
        |p| p.reasoning = Some("other".into()),
        |p| p.environment = "other".into(),
        |p| p.worktree = "mission".into(),
        |p| p.mode = Mode::FullAccess,
        |p| p.mode = Mode::Supervised,
        |p| p.supervisor_default = true,
        |p| {
            p.grants.insert(Grant {
                capability: Capability::Network,
                resource: "network".into(),
            });
        },
        |p| {
            p.grants.retain(|g| g.capability != Capability::Read);
            p.grants.insert(Grant {
                capability: Capability::Read,
                resource: "project".into(),
            });
        },
    ] {
        let mut p = baseline.clone();
        mutate(&mut p);
        assert!(!eligible(&p), "{p:?}");
    }
}

#[test]
fn loaded_bytes_are_exact_but_the_pin_contains_no_instruction_or_skill_text() {
    let (data, profiles) = fixture();
    let launch = prepare(&profiles, data.path(), "thread", Some(&id()), None).unwrap();
    let text: Value = serde_json::from_str(&launch.context).unwrap();
    assert_eq!(
        text,
        json!({"prompt": INSTRUCTIONS, "skills":[{"id":"test","version":"1","content":BODY}]})
    );
    assert_eq!(launch.pin.context_digest, sha256(launch.context.as_bytes()));
    assert_eq!(launch.pin.loaded_skills, 1);
    assert_eq!(launch.pin.omitted_optional, 1);
    assert_eq!(launch.pin.requested, workspace_grants());
    assert_eq!(launch.pin.requested, launch.pin.effective);
    let public = serde_json::to_value(&launch.pin).unwrap();
    assert_eq!(public["injection"], "additional_context");
    assert_eq!(public["sent"], false);
    for secret in ["Keep changes small", "Embedded text", "codex-fixture"] {
        assert!(!public.to_string().contains(secret));
    }
}

#[test]
fn edit_preserves_original_chat_archive_revokes_next_send() {
    let (data, mut profiles) = fixture();
    let mut launch = prepare(&profiles, data.path(), "thread", Some(&id()), None).unwrap();
    launch.pin.sent = true;
    let persisted: Pin = serde_json::from_slice(&serde_json::to_vec(&launch.pin).unwrap()).unwrap();
    let mut updated = profile();
    updated.system_prompt = "New instructions".into();
    updated.model = "other-model".into();
    updated.reasoning = None;
    save(&mut profiles, &updated, 1);
    assert!(prepare(&profiles, data.path(), "thread", Some(&id()), None).is_err());
    let next = Selection { version: 2, ..id() };
    assert!(prepare(
        &profiles,
        data.path(),
        "thread",
        Some(&next),
        Some(&persisted)
    )
    .is_err());
    let new_chat = prepare(&profiles, data.path(), "other", Some(&next), None).unwrap();
    assert_ne!(new_chat.context, launch.context);
    assert_eq!(new_chat.model, updated.model);
    let resumed = prepare(&profiles, data.path(), "thread", None, Some(&persisted)).unwrap();
    assert_eq!(resumed.context, launch.context);
    assert_eq!(resumed.model, launch.model);
    assert_eq!(resumed.effort, launch.effort);
    assert_eq!(resumed.pin.name, "Builder 1");
    assert!(!resumed.pin.sent);
    profiles
        .apply("profile.archive", json!({"id":id().id,"profileVersion":2}))
        .unwrap();
    assert!(prepare(&profiles, data.path(), "thread", None, Some(&persisted)).is_err());
}

#[test]
fn required_skill_change_or_removal_blocks_continuation_and_preflight() {
    let (data, profiles) = fixture();
    let launch = prepare(&profiles, data.path(), "thread", Some(&id()), None).unwrap();
    let file = skill_path(data.path(), BODY.as_bytes());
    fs::write(&file, "changed").unwrap();
    assert!(prepare(&profiles, data.path(), "thread", None, Some(&launch.pin)).is_err());
    fs::remove_file(file).unwrap();
    assert!(prepare(&profiles, data.path(), "thread", Some(&id()), None).is_err());
    assert!(prepare(&profiles, data.path(), "thread", None, Some(&launch.pin)).is_err());
}

#[test]
fn optional_skill_install_does_not_silently_mutate_running_context() {
    let (data, profiles) = fixture();
    let launch = prepare(&profiles, data.path(), "thread", Some(&id()), None).unwrap();
    fs::write(skill_path(data.path(), b"optional"), "optional").unwrap();
    assert!(prepare(&profiles, data.path(), "thread", None, Some(&launch.pin)).is_err());
    let fresh = prepare(&profiles, data.path(), "fresh", Some(&id()), None).unwrap();
    assert_eq!(fresh.pin.loaded_skills, 2);
    assert_eq!(fresh.pin.omitted_optional, 0);
}

#[test]
fn invalid_body_fails_even_if_digest_matches() {
    let (data, _) = fixture();
    for bytes in [
        b" \n".to_vec(),
        vec![0xff],
        b"nul\0body".to_vec(),
        vec![b'a'; 65_537],
    ] {
        let mut profiles = ProfileService::default();
        let mut p = profile();
        p.skills[0].digest = sha256(&bytes);
        fs::write(skill_path(data.path(), &bytes), bytes).unwrap();
        save(&mut profiles, &p, 0);
        assert!(prepare(&profiles, data.path(), "thread", Some(&id()), None).is_err());
    }
}

#[cfg(unix)]
#[test]
fn symlinked_skill_is_not_a_trusted_installation() {
    let (data, profiles) = fixture();
    let real = data.path().join("source");
    let file = skill_path(data.path(), BODY.as_bytes());
    fs::rename(&file, &real).unwrap();
    std::os::unix::fs::symlink(&real, &file).unwrap();
    assert!(prepare(&profiles, data.path(), "thread", Some(&id()), None).is_err());
}

fn project_host() -> (tempfile::TempDir, Host, Thread) {
    use crate::service::Service;
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let mut service = Service::open(&temp.path().join("state"), &repo).unwrap();
    fs::create_dir(service.data.join("skills")).unwrap();
    fs::write(skill_path(&service.data, BODY.as_bytes()), BODY).unwrap();
    let w = service
        .command(dreaming_ui_contract::Command {
            request_id: "create-workspace-profile".into(),
            project_id: service.id.clone(),
            expected_revision: Some(service.view().unwrap().revision),
            action: "profile.create".into(),
            payload: json!({"id":id().id,"name":"Builder","profileVersion":0,"profile":profile()}),
            generation: None,
            mission_id: None,
        })
        .unwrap();
    let rows = w
        .profiles
        .iter()
        .filter(|r| r.chat_writable)
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id().id);
    let host = crate::host(service, "local".into(), "local".into(), None, |_, _| {
        Ok(axum::body::Bytes::from_static(b"fixture"))
    })
    .unwrap();
    let thread: Thread = serde_json::from_value(json!({
      "id":"one","mode":"workspace-write","title":"fixture","turnId":"turn","provider":"codex",
      "status":"running","messages":[],"stopping":false
    }))
    .unwrap();
    (temp, host, thread)
}

#[test]
fn sqlite_to_prompt_keeps_original_transcript_and_checks_every_send() {
    let (_temp, host, mut thread) = project_host();
    let task = "Fix and run tests.";
    let prompt = bind(&host, &mut thread, Some(&id()), true, task).unwrap();
    assert!(prompt.ends_with(task));
    assert!(prompt.contains("Keep changes small") && prompt.contains("Embedded text"));
    assert_eq!(thread.model.as_deref(), Some("codex-fixture"));
    assert_eq!(thread.effort.as_deref(), Some("high"));
    thread.message("user", task.into());
    let mut history = super::super::History::default();
    history.threads.push(thread.clone());
    let view = host.native.snapshot(&history);
    assert_eq!(view["threads"][0]["messages"][0]["text"], task);
    assert!(!view.to_string().contains("Embedded text"));
    revalidate(&host, &thread).unwrap();
    sent(&mut thread);
    assert!(thread.profile.as_ref().unwrap().sent);
    assert!(revalidate(&host, &thread).is_err());
    thread.session = Some("native-session".into());
    let next = bind(&host, &mut thread, Some(&id()), true, "Continue").unwrap();
    assert!(next.ends_with("Continue") && next.contains("Embedded text"));
    assert!(!thread.profile.as_ref().unwrap().sent);
    revalidate(&host, &thread).unwrap();
    fs::remove_file(skill_path(&host.native.scratch, BODY.as_bytes())).unwrap();
    assert!(revalidate(&host, &thread).is_err());
}

#[test]
fn profile_cannot_upgrade_an_existing_chat_or_override_host_scope() {
    let (_temp, host, mut thread) = project_host();
    assert!(bind(&host, &mut thread, Some(&id()), false, "ask").is_err());
    let unchanged = bind(&host, &mut thread, None, false, "ask").unwrap();
    assert_eq!(unchanged, "ask");
    for mutate in [
        (|t: &mut Thread| t.model = Some("other".into())) as fn(&mut Thread),
        |t| t.effort = Some("high".into()),
        |t| t.session = Some("earlier".into()),
        |t| t.supervisor_for = Some("other".into()),
        |t| t.provider = Provider::Claude,
    ] {
        let mut changed = thread.clone();
        mutate(&mut changed);
        assert!(bind(&host, &mut changed, Some(&id()), true, "ask").is_err());
        assert!(changed.profile.is_none());
    }
}

#[cfg(feature = "desktop")]
#[test]
fn only_the_private_owner_sees_actual_archived_turns_without_history_rewrites() {
    let (temp, mut host, mut t) = project_host();
    bind(&host, &mut t, Some(&id()), true, "Task").unwrap();
    t.status = "completed".into();
    let pin = serde_json::to_value(&t.profile).unwrap();
    let rows = std::slice::from_ref(&t);
    host.origin = crate::embedded::ORIGIN.into();
    let change = |action: &str, version: u64, payload: Value| {
        let mut service = host.service.lock().unwrap();
        let project_id = service.id.clone();
        service
            .command(dreaming_ui_contract::Command {
                request_id: action.into(),
                project_id,
                expected_revision: Some(version),
                action: action.into(),
                payload,
                generation: None,
                mission_id: None,
            })
            .unwrap();
    };
    change(
        "profile.edit",
        1,
        json!({"id":"build","name":"Newer","profileVersion":1,"profile":profile()}),
    );
    assert!(archived_turns(&host, rows).is_empty());
    revalidate(&host, &t).unwrap();
    change(
        "profile.archive",
        2,
        json!({"id":"build","profileVersion":2}),
    );
    assert_eq!(archived_turns(&host, rows), vec!["turn"]);
    assert!(revalidate(&host, &t).is_err());
    assert_eq!(serde_json::to_value(&t.profile).unwrap(), pin);
    host.origin = "local".into();
    assert!(archived_turns(&host, rows).is_empty());
    drop(host);
    let service =
        crate::service::Service::open(&temp.path().join("state"), &temp.path().join("repo"))
            .unwrap();
    assert!(service.archived_profile("build", 1) && service.archived_profile("build", 2));
    assert!(!service.archived_profile("build", 0) && !service.archived_profile("build", 3));
    assert!(!service.archived_profile("missing", 1));
}
