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
