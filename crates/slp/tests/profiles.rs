use dreaming_slp::*;
use std::collections::{BTreeMap as Map, BTreeSet as Set};
fn grant(c: Capability) -> Grant {
    Grant {
        capability: c,
        resource: "worktree-1".into(),
    }
}
fn fixture(mode: Mode) -> (Profiles, LaunchContext) {
    let grants: Set<_> = [grant(Capability::Read), grant(Capability::Write)].into();
    let p = Profile {
        role: Role::Engineer,
        provider_instance: "native%3A:Windows".into(),
        runtime: "codex".into(),
        model: "model-r".into(),
        reasoning: Some("high".into()),
        system_prompt: "Read scope and report the chosen revision".into(),
        skills: vec![
            Skill {
                id: "lint".into(),
                version: "1".into(),
                digest: sha256(b"fixture bytes"),
                required: true,
            },
            Skill {
                id: "design".into(),
                version: "2".into(),
                digest: sha256(b"optional"),
                required: false,
            },
        ],
        mode,
        grants: grants.clone(),
        environment: "host".into(),
        worktree: "worktree-1".into(),
        supervisor_default: false,
    };
    let h = LaunchContext {
        environment: p.environment.clone(),
        worktree: p.worktree.clone(),
        context_id: "ctx".into(),
        provider_instance: p.provider_instance.clone(),
        runtime: p.runtime.clone(),
        model: p.model.clone(),
        reasoning: p.reasoning.clone(),
        injection: Injection::AdditionalContext,
        system: grants.clone(),
        operator: grants.clone(),
        supported: grants.clone(),
        enforced: grants,
        approvals_supported: true,
        skill_bodies: Map::from([(("lint".into(), "1".into()), b"fixture bytes".to_vec())]),
    };
    let mut ps = Profiles::default();
    assert_eq!(ps.save("p", 0, p), Ok(1));
    (ps, h)
}
fn request() -> Request {
    Request {
        request_id: "req".into(),
        run: "Codex%3A:๑".into(),
        generation: 1,
        action_digest: sha256(b"exact edit"),
        target: grant(Capability::Write),
    }
}
#[test]
fn pinned_manifest_survives_edits_but_requires_correct_context_and_payload() {
    let (mut profiles, mut host) = fixture(Mode::Ask);
    let old = profiles.resolve("p", &host).unwrap();
    assert_eq!(old.snapshot().omitted_optional, ["design"]);
    assert_eq!(old.snapshot().injection, Injection::AdditionalContext);
    let mut receipt = Delivery {
        pin: old.pin().clone(),
        context_id: "ctx".into(),
        prompt_digest: old.snapshot().prompt_digest.clone(),
        skills: Map::from([("lint".into(), sha256(b"fixture bytes"))]),
        provider_acknowledged: None,
    };
    profiles.duplicate("p", "copy").unwrap();
    let mut changed = profiles.current("p").unwrap().1.clone();
    changed.system_prompt = "Different".into();
    assert_eq!(profiles.save("p", 0, changed.clone()), Err(Error::Conflict));
    assert_eq!(profiles.save("p", 1, changed), Ok(2));
    assert_ne!(profiles.resolve("p", &host).unwrap().pin(), old.pin());
    assert_eq!(profiles.current("copy").unwrap().0, 1);
    assert_eq!(
        profiles.validate_continuation(&old, &host, &receipt),
        Ok(())
    );
    host.context_id = "reset".into();
    assert_eq!(
        profiles.validate_continuation(&old, &host, &receipt),
        Err(Error::MissingReceipt)
    );
    receipt.context_id = host.context_id.clone();
    receipt.skills.clear();
    assert_eq!(
        profiles.validate_continuation(&old, &host, &receipt),
        Err(Error::MissingReceipt)
    );
    profiles.archive("p", 2).unwrap();
    assert!(profiles.current("p").is_none());
    assert_eq!(profiles.resolve("p", &host), Err(Error::Unavailable));
    assert!(profiles.revision("p", 1).is_some());
}
#[test]
fn fail_closed_on_missing_or_changed_skill_and_model_substitution() {
    let (ps, mut h) = fixture(Mode::Ask);
    h.model = "fallback".into();
    assert_eq!(ps.resolve("p", &h), Err(Error::Unavailable));
    h.model = "model-r".into();
    h.skill_bodies.clear();
    assert_eq!(ps.resolve("p", &h), Err(Error::MissingSkill));
    h.skill_bodies
        .insert(("lint".into(), "1".into()), b"changed".to_vec());
    assert_eq!(ps.resolve("p", &h), Err(Error::Stale));
}
#[test]
fn intersection_cannot_be_widened_by_full_access_or_operator_approval() {
    let (ps, mut h) = fixture(Mode::FullAccess);
    h.operator.remove(&grant(Capability::Write));
    assert_eq!(ps.resolve("p", &h), Err(Error::Unsupported));
    h.enforced = h.operator.clone();
    let m = ps.resolve("p", &h).unwrap();
    assert_eq!(m.snapshot().effective, h.operator);
    let r = request();
    let mut d = Decisions::new(r.run.clone(), r.generation, m.pin().clone()).unwrap();
    for cap in [
        Capability::Write,
        Capability::Shell,
        Capability::Network,
        Capability::Tool,
        Capability::Context,
        Capability::Browser,
    ] {
        let req = Request {
            target: grant(cap),
            ..r.clone()
        };
        assert_eq!(d.authorize(&m, req, &h.system, true), Err(Error::Denied));
    }
    let read = Request {
        target: grant(Capability::Read),
        ..r
    };
    assert_eq!(
        d.authorize(&m, read.clone(), &h.system, false),
        Ok(Outcome::Permit)
    );
    assert_eq!(
        d.authorize(&m, read, &h.system, false),
        Err(Error::Duplicate)
    );
}
#[test]
fn approval_is_single_use_and_bound_to_action_and_generation_even_across_restart() {
    let (ps, h) = fixture(Mode::Supervised);
    let m = ps.resolve("p", &h).unwrap();
    let r = request();
    let mut d = Decisions::new(r.run.clone(), r.generation, m.pin().clone()).unwrap();
    assert_eq!(
        d.authorize(&m, r.clone(), &h.system, false),
        Ok(Outcome::AwaitApproval)
    );
    let mut restored: Decisions = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
    for other in [
        Request {
            run: "other".into(),
            ..r.clone()
        },
        Request {
            generation: 2,
            ..r.clone()
        },
        Request {
            action_digest: sha256(b"other edit"),
            ..r.clone()
        },
    ] {
        assert_eq!(
            restored.decide(&m, &other, &h.system, true),
            Err(Error::Stale)
        );
    }
    assert_eq!(
        restored.decide(&m, &r, &Set::new(), true),
        Err(Error::Denied)
    );
    assert_eq!(
        restored.decide(&m, &r, &h.system, false),
        Ok(Outcome::Declined)
    );
    assert_eq!(
        restored.decide(&m, &r, &h.system, true),
        Err(Error::Duplicate)
    );
    d.revoke();
    assert_eq!(d.decide(&m, &r, &h.system, true), Err(Error::Stale));
}
#[test]
fn ask_permits_granted_edits_but_requires_operator_for_flagged_action() {
    let (ps, h) = fixture(Mode::Ask);
    let m = ps.resolve("p", &h).unwrap();
    let r = request();
    let mut d = Decisions::new(r.run.clone(), r.generation, m.pin().clone()).unwrap();
    assert_eq!(
        d.authorize(&m, r.clone(), &h.system, false),
        Ok(Outcome::Permit)
    );
    let other = Request {
        request_id: "ask".into(),
        ..r
    };
    assert_eq!(
        d.authorize(&m, other.clone(), &h.system, true),
        Ok(Outcome::AwaitApproval)
    );
    assert_eq!(d.decide(&m, &other, &h.system, true), Ok(Outcome::Permit));
}

#[test]
fn accepted_digest_must_match_its_own_bytes() {
    let (mut ps, h) = fixture(Mode::Ask);
    let mut copy = ps.current("p").unwrap().1.clone();
    copy.skills[0].digest = sha256(b"fixture bytes")[7..].to_string();
    assert_eq!(ps.save("plain", 0, copy), Ok(1));
    {
        assert!(
            ps.resolve("plain", &h).is_ok(),
            "valid raw SHA256 accepted on save fails on resolve"
        );
    }
}

use serde_json::{json, Value};

#[test]
fn profile_commands_use_workspace_owner_revision_and_never_project_private_bodies() {
    let mut svc = ProfileService::default();
    let rows = svc.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].role, "lead");
    assert_eq!(rows[0].model, "unavailable");
    let pin = svc.pin(LOCAL_PLANNING, 1).unwrap();
    let mut body = svc.detail(LOCAL_PLANNING, 1).unwrap().clone();
    body.system_prompt = "Private profile body".into();
    let edit = json!({"id":LOCAL_PLANNING,"name":"My planner","profileVersion":1,"profile":body});
    svc.apply("profile.edit", edit.clone()).unwrap();
    assert_eq!(svc.apply("profile.edit", edit), Err(Error::Conflict));
    assert_eq!(svc.pin(LOCAL_PLANNING, 1), Err(Error::Conflict));
    assert_ne!(svc.pin(LOCAL_PLANNING, 2).unwrap(), pin);
    assert!(!serde_json::to_string(&svc.rows())
        .unwrap()
        .contains("Private profile body"));
    let copy = json!({"id":LOCAL_PLANNING,"destination":"copy","name":"Copy","profileVersion":2});
    svc.apply("profile.duplicate", copy.clone()).unwrap();
    assert_eq!(svc.apply("profile.duplicate", copy), Err(Error::Conflict));
    assert_eq!(svc.detail("copy", 1), Ok(&body));
    let archive = json!({"id":LOCAL_PLANNING,"profileVersion":2});
    svc.apply("profile.archive", archive).unwrap();
    let restored: ProfileService =
        serde_json::from_value(serde_json::to_value(svc).unwrap()).unwrap();
    assert_eq!(restored.rows().len(), 2);
    assert_eq!(restored.pin(LOCAL_PLANNING, 2), Err(Error::Unavailable));
    assert_eq!(restored.pin("copy", 1).unwrap().profile_id, "copy");
}
#[test]
fn invalid_profile_commands_cannot_grant_a_planning_profile_native_execution() {
    let mut svc = ProfileService::default();
    let mut p = svc.detail(LOCAL_PLANNING, 1).unwrap().clone();
    p.grants.insert(grant(Capability::Network));
    let mut create = json!({"id":"other","name":"Planner","profileVersion":0,"profile":p});
    let before = serde_json::to_value(&svc).unwrap();
    assert_eq!(
        svc.apply("profile.edit", create.clone()),
        Err(Error::Invalid)
    );
    create["owner"] = json!("spoof");
    assert_eq!(
        svc.apply("profile.create", create.clone()),
        Err(Error::Invalid)
    );
    assert_eq!(serde_json::to_value(&svc).unwrap(), before);
    create.as_object_mut().unwrap().remove("owner");
    svc.apply("profile.create", create).unwrap();
    assert_eq!(svc.pin("other", 1), Err(Error::Unsupported));
    let (_, host) = fixture(Mode::Ask);
    assert_eq!(
        svc.resolve("other", 1, Role::Lead, &host),
        Err(Error::Unsupported)
    );
    assert_eq!(
        svc.apply("profile.replace_registry", Value::Null),
        Err(Error::Unsupported)
    );
}
fn launch_setup() -> (ProfileService, LaunchContext, LaunchScope, ManifestPin) {
    let (ps, mut host) = fixture(Mode::Ask);
    let mut profile = ps.current("p").unwrap().1.clone();
    profile.system_prompt = "Named: \r\nĐúng scope \"only\".".into();
    let mut svc = ProfileService::default();
    svc.apply(
        "profile.create",
        json!({"id":"worker","name":"Worker","profileVersion":0,"profile":profile}),
    )
    .unwrap();
    let scope = LaunchScope {
        actor: "eng%3A1".into(),
        role: Role::Engineer,
        mission_id: Some("m1".into()),
        provider: host.runtime.clone(),
        instance_id: host.provider_instance.clone(),
        thread_id: "thread%3Aid".into(),
        session_id: "session:1".into(),
        generation: 1,
        context_epoch: 1,
        model: host.model.clone(),
        injection: host.injection,
    };
    host.context_id = scope.context_id();
    assert_eq!(
        svc.resolve("worker", 1, Role::Lead, &host),
        Err(Error::Denied)
    );
    assert_eq!(svc.pin("worker", 1), Err(Error::Denied));
    let manifest = svc.resolve("worker", 1, Role::Engineer, &host).unwrap();
    (svc, host, scope, manifest.pin().clone())
}

#[test]
fn continuation_reloads_immutable_context_but_rejects_wrong_receipts() {
    let (mut svc, mut host, mut scope, pin) = launch_setup();
    let payload = svc.prepare_launch(&pin, scope.clone(), &host).unwrap();
    let body = payload.additional_context().unwrap();
    let wire: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(wire["prompt"], "Named: \r\nĐúng scope \"only\".");
    assert_eq!(
        wire["skills"],
        json!([{"id":"lint","version":"1","content":"fixture bytes"}])
    );
    assert_eq!(payload.receipt("truncated", None), Err(Error::Stale));
    let receipt = payload.receipt(&body, None).unwrap();
    assert!(receipt.provider_acknowledged.is_none());
    let summary = serde_json::to_string(&receipt).unwrap();
    assert!(!summary.contains("fixture bytes") && !summary.contains("Named:"));
    assert_eq!(
        payload.check_continuation(&payload.receipt(&body, Some(false)).unwrap()),
        Err(Error::MissingReceipt)
    );
    let mut changed = svc.detail("worker", 1).unwrap().clone();
    changed.system_prompt = "New launch only".into();
    svc.apply(
        "profile.edit",
        json!({"id":"worker","name":"Next","profileVersion":1,"profile":changed}),
    )
    .unwrap();
    assert_eq!(
        svc.resolve("worker", 1, Role::Engineer, &host),
        Err(Error::Conflict)
    );
    assert_ne!(
        svc.resolve("worker", 2, Role::Engineer, &host)
            .unwrap()
            .pin(),
        &pin
    );
    svc.apply("profile.archive", json!({"id":"worker","profileVersion":2}))
        .unwrap();
    let restored: ProfileService =
        serde_json::from_value(serde_json::to_value(svc).unwrap()).unwrap();
    let continuation = restored.prepare_launch(&pin, scope.clone(), &host).unwrap();
    assert_eq!(continuation.additional_context(), Ok(body.clone()));
    assert_eq!(continuation.check_continuation(&receipt), Ok(()));
    scope.context_epoch += 1;
    assert_eq!(
        restored.prepare_launch(&pin, scope.clone(), &host).err(),
        Some(Error::Denied)
    );
    host.context_id = scope.context_id();
    let reset = restored.prepare_launch(&pin, scope, &host).unwrap();
    assert_eq!(
        reset.check_continuation(&receipt),
        Err(Error::MissingReceipt)
    );
    assert_eq!(
        reset.check_continuation(&reset.receipt(&body, Some(true)).unwrap()),
        Ok(())
    );
}

#[test]
fn context_rechecks_actual_model_enforcement_and_skill_before_dispatch() {
    let (svc, mut host, scope, pin) = launch_setup();
    for bad in [
        LaunchScope {
            session_id: "elsewhere".into(),
            ..scope.clone()
        },
        LaunchScope {
            generation: 2,
            ..scope.clone()
        },
        LaunchScope {
            thread_id: "t".into(),
            ..scope.clone()
        },
        LaunchScope {
            model: "fallback".into(),
            ..scope.clone()
        },
        LaunchScope {
            role: Role::Supervisor,
            ..scope.clone()
        },
    ] {
        assert_eq!(
            svc.prepare_launch(&pin, bad, &host).err(),
            Some(Error::Denied)
        );
    }
    let privileged = LaunchScope {
        injection: Injection::System,
        ..scope.clone()
    };
    assert_eq!(
        svc.prepare_launch(&pin, privileged, &host).err(),
        Some(Error::Unsupported)
    );
    host.enforced.clear();
    assert_eq!(
        svc.prepare_launch(&pin, scope.clone(), &host).err(),
        Some(Error::Unsupported)
    );
    host.enforced = host.operator.clone();
    host.skill_bodies.clear();
    assert_eq!(
        svc.prepare_launch(&pin, scope, &host).err(),
        Some(Error::MissingSkill)
    );
}

#[test]
fn supervisor_profile_can_attach_without_a_synthetic_mission() {
    let (mut svc, mut host, scope, _) = launch_setup();
    let mut profile = svc.detail("worker", 1).unwrap().clone();
    profile.role = Role::Supervisor;
    svc.apply(
        "profile.create",
        json!({"id":"watch","name":"Supervisor","profileVersion":0,"profile":profile}),
    )
    .unwrap();
    let mut wire = serde_json::to_value(&scope).unwrap();
    wire["role"] = json!("supervisor");
    wire["mission_id"] = Value::Null;
    let chat: LaunchScope =
        serde_json::from_value(wire).expect("A regular chat has no mission ID.");
    host.context_id = chat.context_id();
    let manifest = svc.resolve("watch", 1, Role::Supervisor, &host).unwrap();
    let start = svc
        .prepare_launch(manifest.pin(), chat.clone(), &host)
        .unwrap();
    let sent = start
        .receipt(&start.additional_context().unwrap(), None)
        .unwrap();
    let mut attached = chat.clone();
    attached.mission_id = Some("m1".to_owned());
    assert_ne!(attached.context_id(), chat.context_id());
    host.context_id = attached.context_id();
    let scoped = svc.prepare_launch(manifest.pin(), attached, &host).unwrap();
    assert_eq!(scoped.check_continuation(&sent), Err(Error::MissingReceipt));
    let mut old_chat = chat.clone();
    old_chat.thread_id = "changed".into();
    host.context_id = old_chat.context_id();
    let changed = svc.prepare_launch(manifest.pin(), old_chat, &host).unwrap();
    assert_eq!(
        changed.check_continuation(&sent),
        Err(Error::MissingReceipt)
    );
}

#[test]
fn must_revalidate_receipt_on_session_change_even_if_all_content_matches() {
    let (svc, mut h, mut scope, pin) = launch_setup();
    let before = svc.prepare_launch(&pin, scope.clone(), &h).unwrap();
    let sent = before
        .receipt(&before.additional_context().unwrap(), None)
        .unwrap();
    scope.session_id = "different".into();
    h.context_id = scope.context_id();
    let after = svc.prepare_launch(&pin, scope, &h).unwrap();
    assert_eq!(before.additional_context(), after.additional_context());
    assert_eq!(after.check_continuation(&sent), Err(Error::MissingReceipt));
}
#[test]
fn local_attachment_pins_are_role_scoped_and_never_native() {
    let (mut svc, mut host, mut scope, pin) = launch_setup();
    assert_eq!(svc.pin_supervisor(LOCAL_PLANNING, 1), Err(Error::Denied));
    assert_eq!(svc.pin(LOCAL_SUPERVISOR, 1), Err(Error::Denied));
    let local = svc.pin_supervisor(LOCAL_SUPERVISOR, 1).unwrap();
    assert_eq!(local.profile_id, LOCAL_SUPERVISOR);
    let mut p = svc.detail(LOCAL_SUPERVISOR, 1).unwrap().clone();
    assert!(p.grants.is_empty());
    p.grants.insert(grant(Capability::Observe));
    svc.apply(
        "profile.edit",
        json!({"id":LOCAL_SUPERVISOR,"name":"Expanded","profileVersion":1,"profile":p}),
    )
    .unwrap();
    assert_eq!(
        svc.pin_supervisor(LOCAL_SUPERVISOR, 2),
        Err(Error::Unsupported)
    );
    for mission_id in [None, Some(" ".into())] {
        scope.mission_id = mission_id;
        host.context_id = scope.context_id();
        assert_eq!(
            svc.prepare_launch(&pin, scope.clone(), &host).err(),
            Some(Error::Invalid)
        );
    }
}

use dreaming_slp::document::{Caller, DispatchError, HeldFile, Operation};
use std::{
    env, fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct PrivateDocument(PathBuf);
impl Drop for PrivateDocument {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn document(mode: Mode) -> (HeldFile, PrivateDocument, Set<Grant>) {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let path = env::temp_dir().join(format!(
        "dreaming held %3A 文档 {} {}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = fs::OpenOptions::new();
    options.read(true).append(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).unwrap();
    let doc = PrivateDocument(path);
    let (ps, h) = fixture(mode);
    let manifest = ps.resolve("p", &h).unwrap();
    let file = HeldFile::bind("owner", "eng", "run", 1, "worktree-1", file, manifest).unwrap();
    (file, doc, h.enforced)
}
fn caller(live: &Set<Grant>) -> Caller<'_> {
    Caller {
        owner: "owner",
        actor: "eng",
        run: "run",
        generation: 1,
        live,
    }
}
#[test]
fn held_document_requires_exact_action_owner_and_live_session_before_write() {
    let (mut broker, doc, grants) = document(Mode::Supervised);
    let actor = caller(&grants);
    let append = Operation::Append(b"private-fixture");
    let (request, result) = broker.propose(&actor, "one", append, false).unwrap();
    assert_eq!(result, Outcome::AwaitApproval);
    assert_eq!(
        broker.dispatch(&actor, &request, append).err(),
        Some(DispatchError::Refused(Error::Stale))
    );
    assert_eq!(
        broker.decide("other", &request, &grants, true),
        Err(Error::Denied)
    );
    assert!(fs::read(&doc.0).unwrap().is_empty());
    assert_eq!(
        broker.decide("owner", &request, &grants, true),
        Ok(Outcome::Permit)
    );
    let read_only = Set::from([grant(Capability::Read)]);
    for other in [
        Caller {
            owner: "other",
            ..caller(&grants)
        },
        Caller {
            actor: "peer",
            ..caller(&grants)
        },
        Caller {
            run: "different",
            ..caller(&grants)
        },
        Caller {
            generation: 2,
            ..caller(&grants)
        },
        caller(&read_only),
    ] {
        assert!(broker.dispatch(&other, &request, append).is_err());
    }
    assert!(broker
        .dispatch(&actor, &request, Operation::Append(b"changed"))
        .is_err());
    assert!(fs::read(&doc.0).unwrap().is_empty());
    let receipt = broker.dispatch(&actor, &request, append).unwrap();
    assert_eq!(receipt.digest, sha256(b"private-fixture"));
    assert_eq!(fs::read(&doc.0).unwrap(), b"private-fixture");
    assert!(broker.dispatch(&actor, &request, append).is_err());
    let (read, result) = broker
        .propose(&actor, "read", Operation::Read, false)
        .unwrap();
    assert_eq!(result, Outcome::Permit);
    let observed = broker.dispatch(&actor, &read, Operation::Read).unwrap();
    assert_eq!(observed.content.unwrap(), b"private-fixture");
    assert_eq!(observed.count, receipt.count);
    let (denied, _) = broker.propose(&actor, "decline", append, false).unwrap();
    assert_eq!(
        broker.decide("owner", &denied, &grants, false),
        Ok(Outcome::Declined)
    );
    assert!(broker.dispatch(&actor, &denied, append).is_err());
    assert_eq!(fs::read(&doc.0).unwrap(), b"private-fixture");
}
#[test]
fn append_is_bound_to_the_delegated_handle_length_and_not_replayed_after_revocation() {
    for mode in [Mode::Ask, Mode::FullAccess] {
        let (mut broker, doc, grants) = document(mode);
        let actor = caller(&grants);
        let append = Operation::Append(b"x");
        let (a, result) = broker.propose(&actor, "a", append, false).unwrap();
        assert_eq!(result, Outcome::Permit);
        let (b, _) = broker.propose(&actor, "b", append, false).unwrap();
        broker.dispatch(&actor, &b, append).unwrap();
        assert!(broker.dispatch(&actor, &a, append).is_err());
        let (pending, decision) = broker.propose(&actor, "decision", append, true).unwrap();
        assert_eq!(decision, Outcome::AwaitApproval);
        let (ready, _) = broker.propose(&actor, "ready", append, false).unwrap();
        broker.revoke();
        assert!(broker.decide("owner", &pending, &grants, true).is_err());
        assert!(broker.dispatch(&actor, &ready, append).is_err());
        assert!(broker
            .propose(&actor, "late", Operation::Read, false)
            .is_err());
        assert_eq!(fs::read(&doc.0).unwrap(), b"x");
    }
}
#[test]
fn read_only_file_authority_is_not_a_mixed_runtime_sandbox() {
    let (_, doc, _) = document(Mode::Ask);
    let (mut profiles, mut h) = fixture(Mode::FullAccess);
    h.operator = Set::from([grant(Capability::Read)]);
    h.enforced = h.operator.clone();
    let m = profiles.resolve("p", &h).unwrap();
    let open = || {
        fs::OpenOptions::new()
            .read(true)
            .append(true)
            .open(&doc.0)
            .unwrap()
    };
    assert_eq!(
        HeldFile::bind("owner", "eng", "run", 1, "other", open(), m.clone()).err(),
        Some(Error::Unsupported)
    );
    let mut broker = HeldFile::bind("owner", "eng", "run", 1, "worktree-1", open(), m).unwrap();
    assert_eq!(
        broker.propose(&caller(&h.system), "a", Operation::Append(b"x"), false),
        Err(Error::Denied)
    );
    assert!(fs::read(&doc.0).unwrap().is_empty());
    drop(broker);
    let mut mixed = profiles.current("p").unwrap().1.clone();
    mixed.grants.insert(grant(Capability::Shell));
    h.operator = mixed.grants.clone();
    h.enforced = mixed.grants.clone();
    h.supported = mixed.grants.clone();
    h.system = mixed.grants.clone();
    profiles.save("p", 1, mixed).unwrap();
    let m = profiles.resolve("p", &h).unwrap();
    assert_eq!(
        HeldFile::bind("owner", "eng", "run", 1, "worktree-1", open(), m).err(),
        Some(Error::Unsupported)
    );
}

#[test]
fn failed_io_fences_the_descriptor_instead_of_redriving() {
    let (_, doc, grants) = document(Mode::Ask);
    let (profiles, host) = fixture(Mode::Ask);
    let manifest = profiles.resolve("p", &host).unwrap();
    let read_handle = fs::File::open(&doc.0).unwrap();
    let mut broker = HeldFile::bind(
        "owner",
        "eng",
        "run",
        1,
        "worktree-1",
        read_handle,
        manifest,
    )
    .unwrap();
    let actor = caller(&grants);
    let operation = Operation::Append(b"bounded");
    let (request, _) = broker.propose(&actor, "attempt", operation, false).unwrap();
    assert_eq!(
        broker.dispatch(&actor, &request, operation).err(),
        Some(DispatchError::Unknown)
    );
    assert!(broker.propose(&actor, "retry", operation, false).is_err());
    assert!(fs::read(&doc.0).unwrap().is_empty());
}

fn planning_mission(manifest: ManifestPin) -> Mission {
    let mut mission = Mission::new(
        "review%3A:project".into(),
        "private objective".into(),
        "local-lead".into(),
        1,
    )
    .unwrap();
    mission
        .apply_as(Principal::Operator, 0, Action::Start { manifest })
        .unwrap();
    mission
}

#[test]
fn selector_and_start_agree_and_never_substitute_native_models_or_disclose_policy() {
    let mut svc = ProfileService::default();
    assert_eq!(
        serde_json::to_value(svc.eligibility(LOCAL_PLANNING, 1)).unwrap(),
        json!({"canStart":true,"reason":"planning_only","runtime":"planning",
        "requestedGrants":0,"requestedSkills":0})
    );
    assert_eq!(svc.eligibility(LOCAL_SUPERVISOR, 1).reason, "not_lead");
    let (profiles, host) = fixture(Mode::FullAccess);
    let mut native = profiles.current("p").unwrap().1.clone();
    native.role = Role::Lead;
    svc.apply(
        "profile.create",
        json!({"id":"native","name":"Native",
        "profileVersion":0, "profile":native}),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(svc.eligibility("native", 1)).unwrap(),
        json!({"canStart":false,"reason":"native_unbound","runtime":"codex",
        "requestedGrants":2,"requestedSkills":2})
    );
    let native_pin = svc.resolve("native", 1, Role::Lead, &host).unwrap();
    assert!(svc
        .lead_view(&planning_mission(native_pin.pin().clone()))
        .is_none());

    let mut incompatible = svc.detail(LOCAL_PLANNING, 1).unwrap().clone();
    incompatible.grants.insert(grant(Capability::Network));
    svc.apply(
        "profile.create",
        json!({"id":"local-access","name":"Incompatible",
        "profileVersion":0, "profile":incompatible}),
    )
    .unwrap();
    assert_eq!(
        svc.eligibility("local-access", 1).reason,
        "unsupported_planning"
    );
    svc.apply(
        "profile.duplicate",
        json!({"id":LOCAL_PLANNING,"destination":"known-copy",
        "name":"Copied plan","profileVersion":1}),
    )
    .unwrap();
    for row in svc.rows() {
        assert_eq!(
            svc.eligibility(&row.id, row.version).can_start,
            svc.pin(&row.id, row.version).is_ok()
        );
    }
    for (id, version) in [
        ("unknown", 1),
        ("native", 0),
        ("native", 2),
        (LOCAL_PLANNING, u64::MAX),
    ] {
        assert_eq!(
            serde_json::to_value(svc.eligibility(id, version)).unwrap(),
            json!({"canStart":false,"reason":"unavailable","runtime":"",
            "requestedGrants":0,"requestedSkills":0})
        );
    }
}

#[test]
fn exact_pinned_revision_remains_distinct_from_the_current_profile_even_after_archival() {
    let mut svc = ProfileService::default();
    let pin = svc.pin(LOCAL_PLANNING, 1).unwrap();
    assert_eq!(
        pin.manifest_digest,
        "sha256:c4205b9b44a14137c8a1646f07e05649b7aa8cc94d35b9f87c298f1fabd737ec"
    );
    let mission = planning_mission(pin.clone());
    let mut expected = json!({"profileId":LOCAL_PLANNING,"profileVersion":1,
        "manifestDigest":pin.manifest_digest,"runtime":"planning","provider":"local",
        "model":"unavailable","permissionMode":"supervised","current":true});
    assert_eq!(
        serde_json::to_value(svc.lead_view(&mission)).unwrap(),
        expected
    );
    let (profiles, _) = fixture(Mode::Ask);
    let mut native = profiles.current("p").unwrap().1.clone();
    native.role = Role::Lead;
    svc.apply(
        "profile.edit",
        json!({"id":LOCAL_PLANNING,"name":"New private name",
        "profileVersion":1,"profile":native}),
    )
    .unwrap();
    expected["current"] = json!(false);
    assert_eq!(
        serde_json::to_value(svc.lead_view(&mission)).unwrap(),
        expected
    );
    assert_eq!(svc.eligibility(LOCAL_PLANNING, 1).reason, "unavailable");
    assert_eq!(svc.eligibility(LOCAL_PLANNING, 2).reason, "native_unbound");
    svc.apply(
        "profile.archive",
        json!({"id":LOCAL_PLANNING,"profileVersion":2}),
    )
    .unwrap();
    let bytes = serde_json::to_vec(&(svc, mission)).unwrap();
    let (svc, mission): (ProfileService, Mission) = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        serde_json::to_value(svc.lead_view(&mission)).unwrap(),
        expected
    );
    assert_eq!(svc.eligibility(LOCAL_PLANNING, 2).reason, "unavailable");
    assert_eq!(serde_json::to_vec(&(svc, mission)).unwrap(), bytes);
}

fn native_reasoning_mission(effort: Option<&str>) -> (ProfileService, Mission) {
    let (base, mut host) = fixture(Mode::Ask);
    let mut profile = base.current("p").unwrap().1.clone();
    profile.role = Role::Lead;
    profile.reasoning = effort.map(str::to_owned);
    host.reasoning = profile.reasoning.clone();
    let mut profiles = ProfileService::default();
    profiles.apply("profile.create", json!({"id":"native-reason","name":"Native",
        "profileVersion":0,"profile":profile})).unwrap();
    let manifest = profiles.resolve("native-reason", 1, Role::Lead, &host).unwrap();
    let mut mission = Mission::new(
        "reasoning-mission".into(), "Private objective".into(), "native-lead".into(), 1,
    ).unwrap();
    mission.start_native(manifest).unwrap();
    (profiles, mission)
}

#[test]
fn native_lead_requested_reasoning_is_historical_and_verified_unset_is_distinct() {
    for effort in [Some("high"), None] {
        let (mut profiles, mission) = native_reasoning_mission(effort);
        let pin = profiles.lead_view(&mission).unwrap();
        assert_eq!(pin.requested_reasoning(), Some(effort));
        let mut expected = serde_json::to_value(&pin).unwrap();
        assert_eq!(expected["requestedReasoning"], match effort {
            Some(effort) => json!({"state":"selected","effort":effort}),
            None => json!({"state":"unset"}),
        });
        assert_eq!(expected["current"], true);
        let mut latest = profiles.detail("native-reason", 1).unwrap().clone();
        latest.reasoning = Some("low".into());
        profiles.apply("profile.edit", json!({"id":"native-reason","name":"Later",
            "profileVersion":1,"profile":latest})).unwrap();
        assert_eq!(profiles.detail("native-reason", 2).unwrap().reasoning.as_deref(), Some("low"));
        expected["current"] = json!(false);
        assert_eq!(serde_json::to_value(profiles.lead_view(&mission)).unwrap(), expected);
        profiles.apply("profile.archive", json!({"id":"native-reason","profileVersion":2})).unwrap();

        let bytes = serde_json::to_vec(&(profiles, mission)).unwrap();
        let (profiles, mission): (ProfileService, Mission) = serde_json::from_slice(&bytes).unwrap();
        let pin = profiles.lead_view(&mission).unwrap();
        assert_eq!(pin.requested_reasoning(), Some(effort));
        assert_eq!(serde_json::to_value(pin).unwrap(), expected);
        assert_eq!(serde_json::to_vec(&(profiles, mission)).unwrap(), bytes);
    }
}

#[test]
fn native_lead_requested_reasoning_omits_only_new_field_when_evidence_is_inconsistent() {
    let (profiles, mission) = native_reasoning_mission(Some("high"));
    let profile_wire = serde_json::to_value(&profiles).unwrap();
    let mission_wire = serde_json::to_value(&mission).unwrap();
    let mut expected = serde_json::to_value(profiles.lead_view(&mission)).unwrap();
    assert_eq!(expected.as_object_mut().unwrap().remove("requestedReasoning"),
        Some(json!({"state":"selected","effort":"high"})));

    let mut wrong_history = profile_wire.clone();
    wrong_history["profiles"]["versions"]["native-reason"][0]["reasoning"] = json!("low");
    let mut wrong_snapshot = mission_wire.clone();
    wrong_snapshot["native_lead"]["snapshot"]["reasoning"] = json!("low");
    // Both optional values deserialize to None. The original native digest
    // still binds high; absent legacy members cannot prove verified unset.
    let mut missing_history = profile_wire.clone();
    missing_history["profiles"]["versions"]["native-reason"][0].as_object_mut().unwrap().remove("reasoning");
    let mut missing_snapshot = mission_wire.clone();
    missing_snapshot["native_lead"]["snapshot"].as_object_mut().unwrap().remove("reasoning");
    // Both original pins match the new opaque digest, as accepted under the
    // existing native Lead projection contract; only new metadata is withheld.
    let mut unproven_digest = mission_wire.clone();
    let wrong_digest = sha256(b"older or malformed native snapshot evidence");
    unproven_digest["lead_manifest"]["manifest_digest"] = json!(wrong_digest);
    unproven_digest["native_lead"]["pin"]["manifest_digest"] = json!(wrong_digest);
    let mut changed_expected = expected.clone();
    changed_expected["manifestDigest"] = json!(wrong_digest);

    // Recompute the exact canonical typed digest for each independently
    // mismatched native identity. A self-consistent hash and both matching
    // stored pins must not establish requested-reasoning provenance for a
    // different role, runtime, provider, model, or permission mode.
    let original: Resolved = serde_json::from_value(mission_wire["native_lead"]["snapshot"].clone()).unwrap();
    let canonical = |snapshot: &Resolved| {
        sha256(&serde_json::to_vec(&("native-reason", 1u64, snapshot)).unwrap())
    };
    let original_digest = canonical(&original);
    assert_eq!(mission_wire["lead_manifest"]["manifest_digest"].as_str(), Some(original_digest.as_str()));
    assert_eq!(mission_wire["native_lead"]["pin"]["manifest_digest"].as_str(), Some(original_digest.as_str()));
    for (field, altered) in [
        ("role", json!("reviewer")),
        ("runtime", json!("claude")),
        ("provider_instance", json!("other-provider")),
        ("requested_model", json!("other-model")),
        ("effective_model", json!("other-model")),
        ("mode", json!("full_access")),
    ] {
        let mut forged = mission_wire.clone();
        assert_ne!(forged["native_lead"]["snapshot"][field], altered);
        forged["native_lead"]["snapshot"][field] = altered;
        let snapshot: Resolved = serde_json::from_value(forged["native_lead"]["snapshot"].clone()).unwrap();
        assert_eq!(snapshot.reasoning.as_deref(), Some("high"));
        let digest = canonical(&snapshot);
        assert_ne!(digest, original_digest);
        forged["lead_manifest"]["manifest_digest"] = json!(digest);
        forged["native_lead"]["pin"]["manifest_digest"] = json!(digest);
        let mut expected = expected.clone();
        expected["manifestDigest"] = json!(digest);
        let ps: ProfileService = serde_json::from_value(profile_wire.clone()).unwrap();
        let mut mission: Mission = serde_json::from_value(forged).unwrap();
        let pin = ps.lead_view(&mission).unwrap();
        assert!(pin.requested_reasoning().is_none(), "mismatched {field}");
        assert_eq!(serde_json::to_value(pin).unwrap(), expected);
        mission.apply_as(Principal::Operator, mission.revision(), Action::Stop).unwrap();
        assert_eq!(mission.status(), Status::Stopping);
    }

    for (ps, m, response) in [
        (wrong_history, mission_wire.clone(), expected.clone()),
        (profile_wire.clone(), wrong_snapshot, expected.clone()),
        (missing_history, missing_snapshot, expected.clone()),
        (profile_wire, unproven_digest, changed_expected),
    ] {
        let ps: ProfileService = serde_json::from_value(ps).unwrap();
        let mut mission: Mission = serde_json::from_value(m).unwrap();
        let pin = ps.lead_view(&mission).unwrap();
        assert!(pin.requested_reasoning().is_none());
        assert_eq!(serde_json::to_value(pin).unwrap(), response);
        mission.apply_as(Principal::Operator, mission.revision(), Action::Stop).unwrap();
        assert_eq!(mission.status(), Status::Stopping);
    }
}

#[test]
fn an_unverified_pin_has_no_view_and_does_not_prevent_stop() {
    let svc = ProfileService::default();
    let draft = Mission::new("m".into(), "objective".into(), "lead".into(), 1).unwrap();
    assert!(svc.lead_view(&draft).is_none());
    let mut pin = svc.pin(LOCAL_PLANNING, 1).unwrap();
    pin.manifest_digest = sha256(b"not a planning snapshot");
    let mut unknown = pin.clone();
    unknown.profile_id = "absent".into();
    for bad in [
        pin,
        unknown,
        svc.pin_supervisor(LOCAL_SUPERVISOR, 1).unwrap(),
    ] {
        let mut mission = planning_mission(bad);
        assert!(svc.lead_view(&mission).is_none());
        mission
            .apply_as(Principal::Operator, mission.revision(), Action::Stop)
            .unwrap();
        assert_eq!(mission.status(), Status::Stopping);
    }
}

const PROJECT: &str = "project%3A:độc lập";

fn diagnostic(mode: Mode, runtime: &str) -> (ProfileService, LaunchContext, PreflightLease) {
    let (base, mut host) = fixture(mode);
    let mut profile = base.current("p").unwrap().1.clone();
    profile.role = Role::Lead;
    profile.runtime = runtime.to_string();
    host.runtime = runtime.to_string();
    let mut svc = ProfileService::default();
    svc.apply(
        "profile.create",
        json!({"id":"lead", "name":"Lead", "profileVersion":0,"profile":profile}),
    )
    .unwrap();
    let lease = PreflightLease {
        project_id: PROJECT.into(),
        worktree: host.worktree.clone(),
        environment: host.environment.clone(),
        exclusive: true,
    };
    (svc, host, lease)
}

fn inspect(
    svc: &ProfileService,
    host: &LaunchContext,
    lease: &PreflightLease,
) -> Result<Manifest, PreflightDenial> {
    svc.preflight("lead", 1, PROJECT, Some(host), Some(lease))
}

#[test]
fn diagnostic_is_exact_and_does_not_grant_start_even_after_a_successful_check() {
    for runtime in ["codex", "claude"] {
        let (mut svc, host, lease) = diagnostic(Mode::Ask, runtime);
        let before = serde_json::to_vec(&svc).unwrap();
        let resolved = svc.resolve("lead", 1, Role::Lead, &host).unwrap();
        let checked = inspect(&svc, &host, &lease).unwrap();
        assert_eq!(checked, resolved);
        assert_eq!(checked.snapshot().omitted_optional, ["design"]);
        assert_eq!(checked.snapshot().requested, checked.snapshot().effective);
        assert_eq!(checked.snapshot().runtime, runtime);
        assert!(!svc.eligibility("lead", 1).can_start);
        assert_eq!(svc.pin("lead", 1), Err(Error::Unsupported));
        assert!(svc.pin(LOCAL_PLANNING, 1).is_ok());
        assert_eq!(serde_json::to_vec(&svc).unwrap(), before);

        let mut p = svc.detail("lead", 1).unwrap().clone();
        p.system_prompt = "Different instructions".into();
        svc.apply(
            "profile.edit",
            json!({"id":"lead","name":"Edited","profileVersion":1,"profile":p}),
        )
        .unwrap();
        assert_eq!(
            inspect(&svc, &host, &lease),
            Err(PreflightDenial::StaleProfile)
        );
        let new = svc
            .preflight("lead", 2, PROJECT, Some(&host), Some(&lease))
            .unwrap();
        assert_ne!(new.pin().manifest_digest, checked.pin().manifest_digest);
        svc.apply("profile.archive", json!({"id":"lead","profileVersion":2}))
            .unwrap();
        assert_eq!(
            svc.preflight("lead", 2, PROJECT, Some(&host), Some(&lease)),
            Err(PreflightDenial::ProfileUnavailable)
        );
    }
}

#[test]
fn diagnostic_requires_current_authority_native_lead_and_exact_runtime() {
    use PreflightDenial::*;
    let (svc, mut h, l) = diagnostic(Mode::Supervised, "codex");
    assert_eq!(
        svc.preflight(LOCAL_PLANNING, 1, PROJECT, None, None),
        Err(UnsupportedRuntime)
    );
    assert_eq!(
        svc.preflight(LOCAL_SUPERVISOR, 1, PROJECT, None, None),
        Err(NotLead)
    );
    let (worker, wh, _, _) = launch_setup();
    assert_eq!(
        worker.preflight("worker", 1, PROJECT, Some(&wh), Some(&l)),
        Err(NotLead)
    );
    let (unknown, uh, ul) = diagnostic(Mode::Ask, "unknown");
    assert_eq!(inspect(&unknown, &uh, &ul), Err(UnsupportedRuntime));
    assert_eq!(
        svc.preflight("lead", 1, PROJECT, None, Some(&l)),
        Err(OperatorUnbound)
    );
    h.runtime = "claude".into();
    assert_eq!(inspect(&svc, &h, &l), Err(RuntimeMismatch));
    h.runtime = "codex".into();
    let old = h.provider_instance.clone();
    h.provider_instance = "other".into();
    assert_eq!(inspect(&svc, &h, &l), Err(RuntimeMismatch));
    h.provider_instance = old;
    h.reasoning = None;
    assert_eq!(inspect(&svc, &h, &l), Err(ModelUnavailable));
    h.reasoning = Some("high".into());
    h.model = "replacement".into();
    assert_eq!(inspect(&svc, &h, &l), Err(ModelUnavailable));
    h.model = "model-r".into();
    h.injection = Injection::System;
    assert_eq!(inspect(&svc, &h, &l), Err(UnsupportedContext));
    h.context_id.clear();
    assert_eq!(
        inspect(&svc, &h, &l).unwrap_err().code(),
        "operator_unbound"
    );
}

#[test]
fn diagnostic_cannot_reuse_a_lease_for_another_checkout_or_downgrade_requested_access() {
    use PreflightDenial::*;
    let (svc, mut h, mut l) = diagnostic(Mode::Ask, "codex");
    assert_eq!(
        svc.preflight("lead", 1, PROJECT, Some(&h), None),
        Err(CheckoutUnbound)
    );
    l.exclusive = false;
    assert_eq!(inspect(&svc, &h, &l), Err(CheckoutUnbound));
    l.exclusive = true;
    assert_eq!(
        svc.preflight("lead", 1, "other-project", Some(&h), Some(&l)),
        Err(CheckoutMismatch)
    );
    l.worktree = "elsewhere".into();
    assert_eq!(inspect(&svc, &h, &l), Err(CheckoutMismatch));
    h.worktree = l.worktree.clone();
    assert_eq!(inspect(&svc, &h, &l), Err(CheckoutMismatch));
    h.worktree = "worktree-1".into();
    l.worktree = h.worktree.clone();
    h.environment = "other".into();
    assert_eq!(inspect(&svc, &h, &l), Err(CheckoutMismatch));
    h.environment = l.environment.clone();
    h.approvals_supported = false;
    assert_eq!(inspect(&svc, &h, &l), Err(GrantsUnenforced));
    h.approvals_supported = true;
    h.operator.remove(&grant(Capability::Write));
    assert_eq!(inspect(&svc, &h, &l), Err(GrantsUnenforced));
    h.enforced.remove(&grant(Capability::Write));
    assert!(svc.resolve("lead", 1, Role::Lead, &h).is_ok());
    assert_eq!(inspect(&svc, &h, &l).unwrap_err().code(), "grants_reduced");
}

#[test]
fn diagnostic_checks_skill_bytes_and_never_reports_private_bodies() {
    let (mut svc, mut h, l) = diagnostic(Mode::FullAccess, "claude");
    let key = ("lint".into(), "1".into());
    h.skill_bodies.clear();
    assert_eq!(inspect(&svc, &h, &l).unwrap_err().code(), "missing_skill");
    h.skill_bodies
        .insert(key.clone(), b"private changed bytes".to_vec());
    assert_eq!(inspect(&svc, &h, &l).unwrap_err().code(), "stale_skill");
    let invalid = vec![0xff, 0];
    let mut p = svc.detail("lead", 1).unwrap().clone();
    p.skills[0].digest = sha256(&invalid);
    svc.apply(
        "profile.edit",
        json!({"id":"lead","name":"Lead","profileVersion":1,"profile":p}),
    )
    .unwrap();
    h.skill_bodies.insert(key, invalid);
    assert!(svc.resolve("lead", 2, Role::Lead, &h).is_ok());
    assert_eq!(
        svc.preflight("lead", 2, PROJECT, Some(&h), Some(&l))
            .unwrap_err()
            .code(),
        "unsupported_context"
    );
}

#[test]
fn matching_host_labels_do_not_make_placeholders_or_ambiguous_selections_valid() {
    for (instance, model, result) in [
        ("instance", "Default", "model_unavailable"),
        ("instance", "UNAVAILABLE", "model_unavailable"),
        ("instance", "padded ", "model_unavailable"),
        ("instance", "-option", "model_unavailable"),
        ("instance", "line\nbreak", "model_unavailable"),
        (" leading", "exact", "runtime_mismatch"),
        ("inner\tcontrol", "exact", "runtime_mismatch"),
        ("native%3A:💡", "model%3A:東京", "exact"),
    ] {
        let (mut svc, mut host, lease) = diagnostic(Mode::Ask, "codex");
        let mut p = svc.detail("lead", 1).unwrap().clone();
        host.provider_instance = instance.into();
        p.provider_instance = instance.into();
        host.model = model.into();
        p.model = model.into();
        svc.apply(
            "profile.edit",
            json!({"id":"lead","name":"New version","profileVersion":1,"profile":p}),
        )
        .unwrap();
        let checked = svc.preflight("lead", 2, PROJECT, Some(&host), Some(&lease));
        let code = match checked {
            Ok(manifest) => {
                assert_eq!(manifest.snapshot().effective_model, model);
                assert_eq!(manifest.snapshot().provider_instance, instance);
                "exact"
            }
            Err(reason) => reason.code(),
        };
        assert_eq!(code, result);
    }
}

fn selector_fixture(
    runtime: &str,
    instance: &str,
    model: &str,
) -> (ProfileService, LaunchContext, LaunchScope, ManifestPin) {
    let (mut svc, mut host, mut scope, _) = launch_setup();
    let mut profile = svc.detail("worker", 1).unwrap().clone();
    profile.runtime = runtime.into();
    profile.provider_instance = instance.into();
    profile.model = model.into();
    host.runtime = profile.runtime.clone();
    host.provider_instance = profile.provider_instance.clone();
    host.model = profile.model.clone();
    scope.provider = host.runtime.clone();
    scope.instance_id = host.provider_instance.clone();
    scope.model = host.model.clone();
    host.context_id = scope.context_id();
    // The historical policy resolver can still read saved records. A
    // coherent old digest is not permission to select an invalid runtime.
    let mut historical = Profiles::default();
    historical.save("legacy", 0, profile.clone()).unwrap();
    let saved = historical.resolve("legacy", &host).unwrap();
    svc.apply(
        "profile.create",
        json!({"id":"legacy","name":"Legacy","profileVersion":0,"profile":profile}),
    )
    .unwrap();
    (svc, host, scope, saved.pin().clone())
}

#[test]
fn unsupported_native_selectors_cannot_launch_or_resume_from_a_matching_old_pin() {
    let mut accepted = Vec::new();
    for (runtime, instance, model) in [
        ("router_api", "native", "exact"),
        ("codex", "native", "dEfAuLt"),
        ("claude", "native", "UNAVAILABLE"),
        ("codex", "native", "-option"),
        ("claude", "native", "padded "),
        ("codex", "native", "line\nbreak"),
        ("claude", " leading", "exact"),
        ("codex", "control\tinside", "exact"),
    ] {
        let (mut svc, host, scope, pin) = selector_fixture(runtime, instance, model);
        let admission = svc.resolve("legacy", 1, Role::Engineer, &host).err();
        svc.apply("profile.archive", json!({"id":"legacy","profileVersion":1}))
            .unwrap();
        let restored: ProfileService =
            serde_json::from_slice(&serde_json::to_vec(&svc).unwrap()).unwrap();
        let recovery = restored.prepare_launch(&pin, scope, &host).err();
        if admission != Some(Error::Unsupported) || recovery != Some(Error::Unsupported) {
            accepted.push((runtime, instance, model, admission, recovery));
        }
    }
    assert!(
        accepted.is_empty(),
        "unexpected selector decisions: {accepted:?}"
    );
}

#[test]
fn explicit_native_binding_keeps_literal_opaque_labels_through_delivery() {
    for runtime in ["codex", "claude"] {
        let (svc, host, scope, pin) = selector_fixture(runtime, "Windows%3A:β", "model%3A:東京");
        assert_eq!(
            svc.resolve("legacy", 1, Role::Engineer, &host)
                .unwrap()
                .pin(),
            &pin
        );
        let launch = svc.prepare_launch(&pin, scope.clone(), &host).unwrap();
        let receipt = launch
            .receipt(&launch.additional_context().unwrap(), None)
            .unwrap();
        assert_eq!(receipt.scope, scope);
        assert_eq!(receipt.scope.instance_id, "Windows%3A:β");
        assert_eq!(receipt.scope.model, "model%3A:東京");
        launch.check_continuation(&receipt).unwrap();
    }
}


#[test]
fn snapshot_lead_projection_matches_exact_old_planning_views_in_any_order() {
    let mut svc = ProfileService::default();
    let first_pin = svc.pin(LOCAL_PLANNING, 1).unwrap();
    let first = planning_mission(first_pin.clone());
    let mut forged_pin = first_pin.clone();
    forged_pin.manifest_digest = sha256(b"unverified planning digest");
    let forged = planning_mission(forged_pin);
    let mut foreign_pin = first_pin.clone();
    foreign_pin.profile_id = "missing-profile".into();
    let foreign = planning_mission(foreign_pin);
    let draft = Mission::new("draft".into(), "objective".into(), "lead".into(), 1).unwrap();
    let supervisor = planning_mission(svc.pin_supervisor(LOCAL_SUPERVISOR, 1).unwrap());
    let mut stopped = planning_mission(first_pin.clone());
    stopped
        .apply_as(Principal::Operator, stopped.revision(), Action::Stop)
        .unwrap();

    {
        let mut project = svc.lead_projection();
        for mission in [&forged, &draft, &foreign, &supervisor, &first, &forged, &stopped, &first] {
            assert_eq!(
                serde_json::to_vec(&project(mission)).unwrap(),
                serde_json::to_vec(&svc.lead_view(mission)).unwrap()
            );
        }
        assert!(project(&forged).is_none());
        assert!(project(&first).unwrap().current);
    }

    // A profile edit creates a new immutable snapshot: the old exact pin
    // remains historical, a new exact version is independently validated.
    let mut revised = svc.detail(LOCAL_PLANNING, 1).unwrap().clone();
    revised.system_prompt = "Revised local planning objective".into();
    svc.apply(
        "profile.edit",
        json!({"id":LOCAL_PLANNING,"name":"Local planning v2",
            "profileVersion":1,"profile":revised}),
    )
    .unwrap();
    let second_pin = svc.pin(LOCAL_PLANNING, 2).unwrap();
    let second = planning_mission(second_pin.clone());
    let mut mismatched_version = second_pin;
    mismatched_version.profile_version = 1;
    let mismatched = planning_mission(mismatched_version);
    {
        let mut project = svc.lead_projection();
        for mission in [&mismatched, &second, &first, &mismatched, &forged, &second, &first] {
            assert_eq!(
                serde_json::to_vec(&project(mission)).unwrap(),
                serde_json::to_vec(&svc.lead_view(mission)).unwrap()
            );
        }
        assert!(!project(&first).unwrap().current);
        assert!(project(&second).unwrap().current);
        assert!(project(&mismatched).is_none());
    }

    svc.apply(
        "profile.archive",
        json!({"id":LOCAL_PLANNING,"profileVersion":2}),
    )
    .unwrap();
    let serialized = serde_json::to_vec(&svc).unwrap();
    let reopened: ProfileService = serde_json::from_slice(&serialized).unwrap();
    let mut project = reopened.lead_projection();
    for mission in [&second, &first, &forged, &mismatched, &second] {
        assert_eq!(
            serde_json::to_vec(&project(mission)).unwrap(),
            serde_json::to_vec(&reopened.lead_view(mission)).unwrap()
        );
    }
    assert!(!project(&first).unwrap().current);
    assert!(!project(&second).unwrap().current);
    assert_eq!(serde_json::to_vec(&reopened).unwrap(), serialized);
}

#[test]
fn snapshot_lead_projection_never_reuses_planning_metadata_for_native_reasoning() {
    for effort in [Some("high"), None] {
        let (mut profiles, native) = native_reasoning_mission(effort);
        let planning = planning_mission(profiles.pin(LOCAL_PLANNING, 1).unwrap());
        {
            let mut project = profiles.lead_projection();
            for mission in [&planning, &native, &planning, &native] {
                assert_eq!(
                    serde_json::to_vec(&project(mission)).unwrap(),
                    serde_json::to_vec(&profiles.lead_view(mission)).unwrap()
                );
            }
            assert_eq!(project(&native).unwrap().requested_reasoning(), Some(effort));
            assert!(project(&planning).unwrap().requested_reasoning().is_none());
        }
        profiles.apply(
            "profile.archive",
            json!({"id":"native-reason","profileVersion":1}),
        ).unwrap();
        let mut project = profiles.lead_projection();
        let historical = project(&native).unwrap();
        assert!(!historical.current);
        assert_eq!(historical.requested_reasoning(), Some(effort));
        assert_eq!(
            serde_json::to_vec(&Some(historical)).unwrap(),
            serde_json::to_vec(&profiles.lead_view(&native)).unwrap()
        );
    }
}
