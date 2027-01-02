use super::*;
use serde_json::{from_value, json, to_value};

fn key() -> ChatKey {
    ChatKey {
        owner_id: "operator".into(),
        project_id: "p".into(),
        thread_id: "原点%3A1".into(),
    }
}
fn target() -> Target {
    Target {
        thread_id: key().thread_id,
        agent_id: "engineer".into(),
        mission_id: None,
    }
}
fn peer() -> Target {
    Target {
        thread_id: "other".into(),
        agent_id: "engineer".into(),
        mission_id: Some("m".into()),
    }
}
fn grant(target: Target) -> Grant {
    Grant {
        target,
        observe: true,
        send: true,
    }
}
fn ctx(id: &str, generation: u64) -> Context {
    Context {
        owner_id: key().owner_id,
        project_id: key().project_id,
        request_id: id.to_owned(),
        generation,
        at_ms: 100,
        approved_profile: Some(ProfilePin {
            profile_id: "watch".into(),
            profile_version: 2,
            manifest_digest: "a".repeat(64),
        }),
        grant_ceiling: vec![grant(target()), grant(peer())],
    }
}
fn attach() -> Command {
    Command::Attach {
        thread_id: key().thread_id,
        profile_id: "watch".into(),
    }
}
fn ask() -> Command {
    Command::Ask {
        thread_id: key().thread_id,
        text: "Why did this pause?".into(),
    }
}
fn send() -> Command {
    Command::Send {
        thread_id: key().thread_id,
        recipient: peer(),
        text: "Any updates?".into(),
    }
}
fn config(grants: Vec<Grant>) -> Command {
    Command::Configure {
        thread_id: key().thread_id,
        grants,
        stall_ms: Some(500),
    }
}
fn disable() -> Command {
    Command::Disable {
        thread_id: key().thread_id,
    }
}
fn enable() -> Command {
    Command::Enable {
        thread_id: key().thread_id,
    }
}
fn init() -> Registry {
    let mut store = Registry::default();
    store.dispatch(&ctx("call", 0), attach()).unwrap();
    store
}
fn fact(cursor: u64, kind: Activity) -> Observation {
    Observation {
        target: target(),
        cursor,
        kind,
        source_id: format!("trace%3A{cursor}"),
        at_ms: cursor * 10,
    }
}
fn reply() -> Reply {
    Reply {
        message_id: "reply".into(),
        at_ms: 105,
        text: "A question is waiting".into(),
    }
}
fn reopen(store: &Registry) -> Registry {
    from_value(to_value(store).unwrap()).unwrap()
}

#[test]
fn chat_identity_and_replayed_open_are_independent_of_mission() {
    let mut r = init();
    let p = r.dispatch(&ctx("call", 0), attach()).unwrap();
    assert_eq!(p.thread_id, "原点%3A1");
    assert_ne!(p.conversation_id, p.thread_id);
    assert_eq!(
        p.grants,
        vec![Grant {
            target: target(),
            observe: true,
            send: false
        }]
    );
    assert_eq!(r.dispatch(&ctx("open", 1), attach()), Ok(p.clone()));
    assert_eq!(
        r.panel(&ChatKey {
            owner_id: "else".into(),
            ..key()
        }),
        None
    );
    assert_eq!(
        r.panel(&ChatKey {
            project_id: "else".into(),
            ..key()
        }),
        None
    );
    assert_eq!(r.dispatch(&ctx("call", 0), disable()), Err(Error::Conflict));
    assert_eq!(to_value(p).unwrap()["profile"]["profileVersion"], 2);
}

#[test]
fn forged_owner_telemetry_and_approval_are_not_operator_commands() {
    for value in [
        json!({"action":"supervisor.ask","payload":{"threadId":"t","text":"a","ownerId":"victim"}}),
        json!({"action":"supervisor.reply","payload":{"text":"x"}}),
        json!({"action":"supervisor.accept","payload":{"taskId":"t"}}),
        json!({"action":"supervisor.observe","payload":{"kind":"fileRead"}}),
        json!({"action":"supervisor.ask","payload":{"threadId":"t","text":"a"},"role":"Lead"}),
    ] {
        assert!(from_value::<Command>(value).is_err());
    }
    assert_eq!(from_value::<Command>(json!({"action":"supervisor.ask","payload":{"threadId":"原点%3A1","text":"Why did this pause?"}})).unwrap(),ask());
}

#[test]
fn changing_default_does_not_repin_an_existing_attachment() {
    let mut r = init();
    let mut other = ctx("edit", 1);
    other.approved_profile.as_mut().unwrap().profile_version += 1;
    assert_eq!(r.dispatch(&other, ask()), Err(Error::ProfileMismatch));
    assert_eq!(r.dispatch(&other, attach()), Err(Error::ProfileMismatch));
    let p = r.dispatch(&ctx("edit", 1), ask()).unwrap();
    assert_eq!(p.profile.profile_version, 2);
    assert_eq!(
        r.admit(&other, &key().thread_id, "edit"),
        Err(Error::ProfileMismatch)
    );
    let mut bad = ctx("call", 0);
    bad.approved_profile.as_mut().unwrap().manifest_digest = "bad".into();
    assert_eq!(
        Registry::default().dispatch(&bad, attach()),
        Err(Error::ProfileMismatch)
    );
}

#[test]
fn observation_requires_exact_target_and_monotonic_cursor() {
    let mut r = init();
    for forbidden in [
        peer(),
        Target {
            mission_id: Some("m".into()),
            ..target()
        },
        Target {
            agent_id: "new".into(),
            ..target()
        },
    ] {
        let event = Observation {
            target: forbidden,
            ..fact(5, Activity::FileWrite)
        };
        assert_eq!(r.observe(&key(), 1, event), Err(Error::Denied));
    }
    assert_eq!(r.cursor(&key(), 1, &target()), Ok(0));
    assert_eq!(r.observe(&key(), 1, fact(4, Activity::FileRead)), Ok(true));
    assert_eq!(r.observe(&key(), 1, fact(4, Activity::FileRead)), Ok(false));
    assert_eq!(
        r.observe(&key(), 1, fact(4, Activity::FileWrite)),
        Err(Error::StaleCursor)
    );
    assert_eq!(
        r.observe(&key(), 1, fact(1, Activity::ToolCall)),
        Err(Error::StaleCursor)
    );
    assert_eq!(
        r.panel(&key()).unwrap().observations,
        vec![fact(4, Activity::FileRead)]
    );
    let mut r = reopen(&r);
    r.dispatch(&ctx("off", 1), disable()).unwrap();
    assert_eq!(
        r.observe(&key(), 2, fact(5, Activity::Chat)),
        Err(Error::Disabled)
    );
    r.dispatch(&ctx("on", 2), enable()).unwrap();
    assert_eq!(r.cursor(&key(), 3, &target()), Ok(4));
    assert_eq!(
        r.observe(&key(), 1, fact(5, Activity::Chat)),
        Err(Error::StaleGeneration)
    );
    assert_eq!(r.observe(&key(), 3, fact(5, Activity::Chat)), Ok(true));
}

#[test]
fn send_permission_is_not_observation_and_receipt_is_not_acceptance() {
    let mut r = init();
    assert_eq!(r.dispatch(&ctx("s", 1), send()), Err(Error::Denied));
    let send_only = Grant {
        target: peer(),
        observe: false,
        send: true,
    };
    let mut narrow = ctx("g", 1);
    narrow.grant_ceiling = vec![send_only.clone()];
    assert_eq!(
        r.dispatch(&narrow, config(vec![grant(peer())])),
        Err(Error::Denied)
    );
    r.dispatch(&narrow, config(vec![send_only])).unwrap();
    assert_eq!(r.cursor(&key(), 2, &peer()), Err(Error::Denied));
    let s = ctx("s", 2);
    let p = r.dispatch(&s, send()).unwrap();
    assert_eq!(p.history[0].state, Delivery::Queued);
    assert_eq!(r.dispatch(&s, send()), Ok(p));
    let mut revoked = ctx("x", 2);
    revoked.grant_ceiling.clear();
    assert_eq!(r.admit(&revoked, &key().thread_id, "s"), Err(Error::Denied));
    r.admit(&s, &key().thread_id, "s").unwrap();
    let mut r = reopen(&r);
    assert_eq!(
        r.admit(&s, &key().thread_id, "s"),
        Err(Error::InvalidTransition)
    );
    assert_eq!(
        r.receipt(&key(), 2, "s", Some(&target()), Delivery::Delivered),
        Err(Error::Denied)
    );
    assert_eq!(
        r.reply(&key(), 2, "s", Some(&peer()), reply()),
        Err(Error::InvalidTransition)
    );
    r.receipt(&key(), 2, "s", Some(&peer()), Delivery::Delivered)
        .unwrap();
    r.receipt(&key(), 2, "s", Some(&peer()), Delivery::Consumed)
        .unwrap();
    assert_eq!(
        r.reply(&key(), 2, "s", Some(&target()), reply()),
        Err(Error::Denied)
    );
    r.reply(&key(), 2, "s", Some(&peer()), reply()).unwrap();
    let p = r.panel(&key()).unwrap();
    assert_eq!(p.history[0].state, Delivery::Replied);
    assert_eq!(p.history[1].reply_to.as_deref(), Some("s"));
    assert_eq!(p.history[1].author, Author::Agent);
}

#[test]
fn disable_fences_turns_without_cancelling_recipient_or_hiding_owner_history() {
    let mut r = init();
    r.dispatch(&ctx("setup", 1), config(vec![grant(peer())]))
        .unwrap();
    r.dispatch(&ctx("a", 2), ask()).unwrap();
    r.dispatch(&ctx("b", 2), ask()).unwrap();
    r.dispatch(&ctx("s", 2), send()).unwrap();
    for id in ["a", "s"] {
        r.admit(&ctx(id, 2), &key().thread_id, id).unwrap();
    }
    r.receipt(&key(), 2, "a", None, Delivery::Uncertain)
        .unwrap();
    let p = r.dispatch(&ctx("off", 2), disable()).unwrap();
    assert!(!p.enabled);
    assert_eq!(p.pending_cancellation, 1);
    assert_eq!(p.history[1].state, Delivery::Cancelled);
    assert_eq!(p.history[2].state, Delivery::Uncertain);
    assert_eq!(
        r.pending_cancellation(&key()).unwrap(),
        vec![(2, "a".to_string())]
    );
    let mut r = reopen(&r);
    assert_eq!(r.dispatch(&ctx("on", 3), enable()), Err(Error::Draining));
    assert_eq!(
        r.confirm_cancelled(&key(), 2, "s"),
        Err(Error::InvalidTransition)
    );
    assert_eq!(
        r.reply(&key(), 2, "a", None, reply()),
        Err(Error::StaleGeneration)
    );
    r.confirm_cancelled(&key(), 2, "a").unwrap();
    let p = r.dispatch(&ctx("on", 3), enable()).unwrap();
    assert_eq!(p.history.len(), 3);
    assert_eq!(p.generation, 4);
    // Replayed old command returns current projection and does not toggle back.
    assert_eq!(r.dispatch(&ctx("off", 2), disable()), Ok(p));
}

#[test]
fn waits_suppress_stall_and_reconnect_does_not_duplicate_incidents() {
    let mut r = init();
    r.dispatch(&ctx("watch", 1), config(vec![grant(target())]))
        .unwrap();
    let mut cursor = 0;
    for idle in [
        Activity::Approval,
        Activity::WaitingForHuman,
        Activity::WaitingForReview,
        Activity::WaitingForResource,
        Activity::Idle,
    ] {
        cursor += 1;
        r.observe(&key(), 2, fact(cursor, Activity::Active))
            .unwrap();
        cursor += 1;
        r.observe(&key(), 2, fact(cursor, idle)).unwrap();
        assert!(r.due(&key(), 2, 10000).unwrap().is_empty());
    }
    r.observe(&key(), 2, fact(11, Activity::Progress)).unwrap();
    assert!(r.due(&key(), 2, 609).unwrap().is_empty());
    assert_eq!(
        r.due(&key(), 2, 610).unwrap(),
        vec![fact(11, Activity::Progress)]
    );
    let mut r = reopen(&r);
    assert!(r.due(&key(), 2, 10000).unwrap().is_empty());
    r.observe(&key(), 2, fact(12, Activity::StaleDependency))
        .unwrap();
    r.dispatch(&ctx("disable", 2), disable()).unwrap();
    r.dispatch(&ctx("enable", 3), enable()).unwrap();
    assert!(r.due(&key(), 4, 10000).unwrap().is_empty());
    r.observe(&key(), 4, fact(13, Activity::ConflictingAssignment))
        .unwrap();
    assert_eq!(r.due(&key(), 4, 130).unwrap().len(), 1);
    assert!(r.due(&key(), 4, 131).unwrap().is_empty());
}

#[test]
fn grant_revocation_removes_timeline_and_prevents_stale_delivery() {
    let mut r = init();
    r.observe(&key(), 1, fact(1, Activity::Chat)).unwrap();
    r.dispatch(&ctx("q", 1), ask()).unwrap();
    r.dispatch(&ctx("revoke", 1), config(vec![])).unwrap();
    assert!(r.panel(&key()).unwrap().observations.is_empty());
    assert_eq!(r.cursor(&key(), 2, &target()), Err(Error::Denied));
    assert_eq!(
        r.admit(&ctx("q", 1), &key().thread_id, "q"),
        Err(Error::StaleGeneration)
    );
    assert_eq!(
        r.admit(&ctx("q", 2), &key().thread_id, "q"),
        Err(Error::UnknownMessage)
    );
}

#[test]
fn private_chat_retains_real_reply_and_bounded_timeline() {
    let mut r = init();
    r.dispatch(&ctx("q", 1), ask()).unwrap();
    r.admit(&ctx("q", 1), &key().thread_id, "q").unwrap();
    r.receipt(&key(), 1, "q", None, Delivery::Delivered)
        .unwrap();
    r.reply(&key(), 1, "q", None, reply()).unwrap();
    for i in 1..=300 {
        r.observe(&key(), 1, fact(i, Activity::Task)).unwrap();
    }
    let mut r = reopen(&r);
    let panel = r.dispatch(&ctx("disable", 1), disable()).unwrap();
    assert_eq!(panel.observations.len(), 256);
    assert_eq!(panel.history.len(), 2);
    assert_eq!(panel.history[1].author, Author::Supervisor);
    assert_eq!(panel.pending_cancellation, 0);
}

#[test]
fn active_heartbeats_neither_delay_nor_rearm_a_stall_after_restart() {
    let mut r = init();
    r.dispatch(&ctx("watch", 1), config(vec![grant(target())]))
        .unwrap();
    let active = fact(10, Activity::Active);
    r.observe(&key(), 2, active.clone()).unwrap();
    r.observe(&key(), 2, fact(50, Activity::Active)).unwrap();
    let mut r = reopen(&r);
    assert_eq!(r.cursor(&key(), 2, &target()), Ok(50));
    assert!(r.due(&key(), 2, 599).unwrap().is_empty());
    assert_eq!(r.due(&key(), 2, 601).unwrap(), vec![active]);
    let mut r = reopen(&r);
    r.observe(&key(), 2, fact(65, Activity::Active)).unwrap();
    assert!(r.due(&key(), 2, 1150).unwrap().is_empty());

    // Real progress starts a new clock. Catch-up heartbeats do not reset it.
    let progress = fact(120, Activity::Progress);
    r.observe(&key(), 2, progress.clone()).unwrap();
    r.observe(&key(), 2, fact(165, Activity::Active)).unwrap();
    assert!(r.due(&key(), 2, 1699).unwrap().is_empty());
    assert_eq!(r.due(&key(), 2, 1700).unwrap(), vec![progress]);
    r.observe(&key(), 2, fact(180, Activity::WaitingForHuman))
        .unwrap();
    let resumed = fact(190, Activity::Active);
    r.observe(&key(), 2, resumed.clone()).unwrap();
    assert_eq!(r.due(&key(), 2, 2400).unwrap(), vec![resumed]);

    r.observe(&key(), 2, fact(250, Activity::Progress)).unwrap();
    r.dispatch(&ctx("off", 2), disable()).unwrap();
    r.dispatch(&ctx("on", 3), enable()).unwrap();
    assert_eq!(r.cursor(&key(), 4, &target()), Ok(250));
    assert!(r.due(&key(), 4, 3000).unwrap().is_empty());
}

fn scope(c: &Context) -> Scope<'_> {
    Scope {
        context: c,
        thread_id: "原点%3A1",
    }
}

#[test]
fn attachment_metadata_borrows_exact_chat_and_preserves_capped_pages() {
    let mut r = init();
    for i in 1..=300 {
        r.observe(&key(), 1, fact(i, Activity::Task)).unwrap();
    }

    // Distinct real registry slots sharing the thread ID, not just missing keys.
    let mut owner = ctx("other-owner", 0);
    owner.owner_id = "other".into();
    owner.approved_profile.as_mut().unwrap().profile_version = 3;
    owner.grant_ceiling.clear();
    r.execute(scope(&owner), attach()).unwrap();
    let mut project = ctx("other-project", 0);
    project.project_id = "other".into();
    project.approved_profile.as_mut().unwrap().profile_version = 4;
    project.grant_ceiling.clear();
    r.execute(scope(&project), attach()).unwrap();
    r.execute(scope(&ctx("ordinary-local-question", 1)), ask())
        .unwrap();

    let c = ctx("read", 1);
    let before = to_value(&r).unwrap();
    assert_eq!(r.panel(&key()).unwrap().observations.len(), 256);
    let first = r.read(scope(&c), None, 25).unwrap();
    assert_eq!(
        first.panel.observations,
        (276..=300)
            .map(|i| fact(i, Activity::Task))
            .collect::<Vec<_>>()
    );
    let mark = first.next.as_ref().unwrap();
    let next = r.read(scope(&c), Some(mark), 25).unwrap();
    assert_eq!(
        next.panel.observations,
        (251..=275)
            .map(|i| fact(i, Activity::Task))
            .collect::<Vec<_>>()
    );

    for k in [
        key(),
        ChatKey {
            owner_id: owner.owner_id,
            ..key()
        },
        ChatKey {
            project_id: project.project_id,
            ..key()
        },
    ] {
        let chat = r.chats.iter().find(|chat| chat.key == k).unwrap();
        let panel = r.panel(&k).unwrap();
        let AttachmentMetadata {
            profile,
            grants,
            generation,
            enabled,
        } = r.attachment_metadata(&k).unwrap();
        assert!(std::ptr::eq(profile, &chat.profile));
        assert!(std::ptr::eq(grants, chat.grants.as_slice()));
        assert_eq!(profile, &panel.profile);
        assert_eq!(grants, panel.grants.as_slice());
        assert_eq!(generation, panel.generation);
        assert_eq!(enabled, panel.enabled);
    }
    assert!(r
        .attachment_metadata(&ChatKey {
            owner_id: "other".into(),
            project_id: "other".into(),
            ..key()
        })
        .is_none());
    assert_eq!(to_value(&r).unwrap(), before);
    assert_eq!(r.read(scope(&c), None, 25).unwrap(), first);
    assert_eq!(r.read(scope(&c), Some(mark), 25).unwrap(), next);
}

#[test]
fn workspace_attach_uses_server_chat_and_round_trips_in_one_registry() {
    let mut r = Registry::default();
    let c = ctx("call", 0);
    let detached = to_value(r.workspace(scope(&c), None, 25).unwrap()).unwrap();
    assert_eq!(detached["attached"], false);
    assert_eq!(detached["threadId"], key().thread_id);
    assert_eq!(detached["ceiling"], to_value(&c.grant_ceiling).unwrap());
    let wrong = Scope {
        thread_id: "different",
        ..scope(&c)
    };
    assert_eq!(r.execute(wrong, attach()), Err(Error::Denied));
    assert!(r.panel(&key()).is_none());
    r.execute(scope(&c), attach()).unwrap();
    let mut r = reopen(&r);
    r.execute(scope(&c), attach()).unwrap();
    let attached = to_value(r.workspace(scope(&c), None, 25).unwrap()).unwrap();
    assert_eq!(attached["attached"], true);
    assert_eq!(attached["threadId"], key().thread_id);
    assert_eq!(attached["generation"], 1);
    assert_eq!(attached["profile"]["profileVersion"], 2);
    assert_eq!(attached["history"], json!([]));
    assert_eq!(attached["next"], json!(null));
    assert_eq!(r.read(wrong, None, 25), Err(Error::NotAttached));
    assert_eq!(r.read(scope(&c), None, 101), Err(Error::Invalid));
}

#[test]
fn server_revoke_narrows_each_right_and_fences_pending_delivery_across_restarts() {
    let mut r = init();
    r.execute(scope(&ctx("open", 1)), config(vec![grant(peer())]))
        .unwrap();
    let event = Observation {
        target: peer(),
        ..fact(4, Activity::Progress)
    };
    r.observe(&key(), 2, event.clone()).unwrap();
    r.execute(scope(&ctx("s", 2)), send()).unwrap();
    r.execute(scope(&ctx("q", 2)), ask()).unwrap();
    r.admit(&ctx("q", 2), &key().thread_id, "q").unwrap();
    let mut change = ctx("policy", 2);
    change.grant_ceiling[1].send = false;
    assert_eq!(r.read(scope(&change), None, 10), Err(Error::Denied));
    assert_eq!(r.narrow(scope(&change)), Ok(true));
    let mut r = reopen(&r);
    assert_eq!(r.narrow(scope(&change)), Err(Error::StaleGeneration));
    change.generation = 3;
    assert_eq!(r.narrow(scope(&change)), Ok(false));
    let panel = r.read(scope(&change), None, 10).unwrap().panel;
    assert_eq!(panel.pending_cancellation, 1);
    assert_eq!(panel.observations, vec![event]);
    assert_eq!(panel.history.len(), 1);
    assert_eq!(panel.history[0].state, Delivery::Cancelling);
    assert_eq!(
        r.admit(&ctx("s", 2), &key().thread_id, "s"),
        Err(Error::StaleGeneration)
    );
    assert_eq!(r.narrow(scope(&ctx("expanded", 3))), Ok(false));
    assert_eq!(
        r.execute(scope(&ctx("sendagain", 3)), send()),
        Err(Error::Denied)
    );
    r.confirm_cancelled(&key(), 2, "q").unwrap();

    // Losing profile authority disables and clears all observation sources.
    change.approved_profile = None;
    assert_eq!(r.narrow(scope(&change)), Ok(true));
    let panel = r.read(scope(&change), None, 10).unwrap().panel;
    assert!(!panel.enabled);
    assert_eq!(panel.generation, 4);
    assert!(panel.observations.is_empty() && panel.grants.is_empty());
    assert_eq!(panel.history[0].state, Delivery::Cancelled);
    assert_eq!(
        r.execute(scope(&change), enable()),
        Err(Error::ProfileMismatch)
    );
    assert_eq!(r.due(&key(), 4, 5000), Err(Error::Disabled));
}

#[test]
fn pages_are_anchored_across_appends_and_invalidate_after_scope_changes() {
    let mut r = init();
    let c = ctx("read", 1);
    for i in 1..=5 {
        r.execute(scope(&ctx(&format!("q{i}"), 1)), ask()).unwrap();
        if i <= 3 {
            r.observe(&key(), 1, fact(i, Activity::Chat)).unwrap();
        }
    }
    let p = r.read(scope(&c), None, 2).unwrap();
    assert_eq!(p.panel.history[0].message_id, "q4");
    assert_eq!(p.panel.observations[0].cursor, 2);
    let mark: PageCursor = from_value(to_value(p.next.unwrap()).unwrap()).unwrap();
    let mut r = reopen(&r);
    r.execute(scope(&ctx("q6", 1)), ask()).unwrap();
    r.observe(&key(), 1, fact(4, Activity::Chat)).unwrap();
    let p = r.read(scope(&c), Some(&mark), 2).unwrap();
    assert_eq!(p.panel.history[0].message_id, "q2");
    assert_eq!(p.panel.history[1].message_id, "q3");
    assert_eq!(p.panel.observations, vec![fact(1, Activity::Chat)]);
    let end = r.read(scope(&c), p.next.as_ref(), 2).unwrap();
    assert_eq!(end.panel.history[0].message_id, "q1");
    assert!(end.panel.observations.is_empty());
    assert!(end.next.is_none());
    r.execute(scope(&ctx("policy", 1)), config(vec![])).unwrap();
    assert_eq!(
        r.read(scope(&ctx("read", 2)), Some(&mark), 2),
        Err(Error::StaleCursor)
    );
}

#[test]
fn observation_page_fails_explicitly_when_the_requested_source_window_was_evicted() {
    let mut r = init();
    let c = ctx("read", 1);
    for i in 1..=5 {
        r.observe(&key(), 1, fact(i, Activity::Chat)).unwrap();
    }
    let mark = r.read(scope(&c), None, 2).unwrap().next.unwrap();
    for i in 6..=270 {
        r.observe(&key(), 1, fact(i, Activity::Chat)).unwrap();
    }
    assert_eq!(r.read(scope(&c), Some(&mark), 2), Err(Error::StaleCursor));
}
