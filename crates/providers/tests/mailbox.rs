use dreaming_providers::*;
use ProviderError::*;

fn endpoint(actor: &str, provider: Provider) -> Endpoint {
    Endpoint {
        actor: actor.into(),
        generation: 1,
        link_origin: None,
        binding: Binding {
            provider,
            instance_id: format!("{actor}-runtime"),
            thread_id: format!("{actor}%3Achat"),
            session_id: "12345678-9abc-43de-abcd-123456789000".into(),
        },
    }
}
fn route() -> Route {
    Route {
        sender: endpoint("author", Provider::Codex),
        recipient: endpoint("reviewer", Provider::Claude),
        conversation: "conversation".into(),
        mission: Some("mission".into()),
        task: Some("task".into()),
    }
}
fn reverse(r: &Route) -> Route {
    Route {
        sender: r.recipient.clone(),
        recipient: r.sender.clone(),
        ..r.clone()
    }
}
fn grant(r: &Route) -> Grant<'_> {
    Grant {
        route: r,
        can_send: true,
        can_receive: true,
        allowed_artifacts: &[],
    }
}
fn question(id: &str) -> Message {
    Message {
        message_id: id.into(),
        idempotency_key: format!("key:{id}"),
        correlation_id: id.into(),
        reply_to: None,
        causation_id: None,
        created_at_ms: 1,
        payload: Payload::Question("Ready?".into()),
    }
}
fn answer(id: &str) -> Message {
    Message {
        correlation_id: id.into(),
        reply_to: Some(id.into()),
        causation_id: Some(id.into()),
        payload: Payload::Reply("Not yet".into()),
        ..question("answer")
    }
}
fn restore(m: &Mailbox) -> Mailbox {
    let mut m: Mailbox = serde_json::from_slice(&serde_json::to_vec(m).unwrap()).unwrap();
    m.recover();
    m
}

#[test]
fn bidirectional_active_deferred_steer_and_reply_are_distinct() {
    let (mut m, r) = (Mailbox::default(), route());
    let outgoing = grant(&r);
    let seq = m.enqueue(&outgoing, question("id"), 10).unwrap().seq;
    assert_eq!(m.claim(&outgoing, seq, Activity::Busy), Ok(None));
    assert_eq!(
        m.claim(
            &outgoing,
            seq,
            Activity::Steering {
                expected_turn: "turn"
            }
        ),
        Ok(None)
    );
    let d = m.claim(&outgoing, seq, Activity::Idle).unwrap().unwrap();
    let Dispatch::Claude { stdin, .. } = m.prepare(&outgoing, &d, "app1", "claude-pin").unwrap()
    else {
        panic!()
    };
    let data: serde_json::Value =
        serde_json::from_str(stdin["message"]["content"].as_str().unwrap()).unwrap();
    assert_eq!(data["type"], "untrusted_peer_message");
    assert_eq!(data["sender"], "author");
    assert_eq!(data["payload"]["question"], "Ready?");
    let reverse = reverse(&r);
    let incoming = grant(&reverse);
    assert_eq!(m.acknowledge(&d, Outcome::Consumed, 11), Err(OutOfOrder));
    assert_eq!(
        m.acknowledge(&d, Outcome::Delivered, 11)
            .unwrap()
            .consumed_at_ms,
        None
    );
    assert_eq!(m.enqueue(&incoming, answer("id"), 12), Err(OutOfOrder));
    m.acknowledge(&d, Outcome::Consumed, 13).unwrap();
    let mut m = restore(&m);
    let reply = m.enqueue(&incoming, answer("id"), 14).unwrap();
    assert_eq!(m.enqueue(&incoming, answer("id"), 15).unwrap(), reply);
    let r1 = m.receipt(&r, seq).unwrap();
    assert_eq!(
        (
            r1.stage,
            r1.persisted_at_ms,
            r1.delivered_at_ms,
            r1.consumed_at_ms
        ),
        (Stage::Replied, 10, Some(11), Some(13))
    );
    let steer = m
        .claim(
            &incoming,
            reply.seq,
            Activity::Steering {
                expected_turn: "turn%3A3",
            },
        )
        .unwrap()
        .unwrap();
    let Dispatch::Codex { request } = m.prepare(&incoming, &steer, "app2", "codex-pin").unwrap()
    else {
        panic!()
    };
    assert_eq!(request["method"], "turn/steer");
    assert_eq!(request["params"]["expectedTurnId"], "turn%3A3");
    m.acknowledge(&steer, Outcome::Delivered, 16).unwrap();
    m.acknowledge(&steer, Outcome::Consumed, 17).unwrap();
    assert!(m.enqueue(&outgoing, answer("answer"), 18).is_err());
}

#[test]
fn no_blind_replay_or_stale_ack_on_restart() {
    let (mut m, r) = (Mailbox::default(), route());
    let g = grant(&r);
    let s1 = m.enqueue(&g, question("a"), 1).unwrap().seq;
    let s2 = m.enqueue(&g, question("b"), 2).unwrap().seq;
    let old = m.claim(&g, s1, Activity::Idle).unwrap().unwrap();
    let mut m = restore(&m);
    assert_eq!(
        m.enqueue(&g, question("a"), 3).unwrap().stage,
        Stage::Unknown
    );
    assert_eq!(m.prepare(&g, &old, "r", "model"), Err(Stale));
    assert_eq!(m.claim(&g, s1, Activity::Idle), Err(Stale));
    assert_eq!(m.claim(&g, s2, Activity::Idle), Err(OutOfOrder));
    m.acknowledge(&old, Outcome::ProvenNotSent, 5).unwrap();
    let d = m.claim(&g, s1, Activity::Idle).unwrap().unwrap();
    assert_eq!(m.acknowledge(&old, Outcome::Delivered, 6), Err(Stale));
    let first = m.acknowledge(&d, Outcome::Delivered, 7).unwrap();
    assert_eq!(m.acknowledge(&d, Outcome::Delivered, 8).unwrap(), first);
    m.claim(&g, s2, Activity::Idle).unwrap().unwrap();
}

#[test]
fn scoped_grants_are_checked_on_enqueue_claim_and_prepare() {
    let (mut m, r) = (Mailbox::default(), route());
    let reference = String::from("artifact%3Aok");
    let message = Message {
        payload: Payload::Handoff {
            note: "Take this".into(),
            artifact_ref: reference.clone(),
        },
        ..question("a")
    };
    let g = Grant {
        allowed_artifacts: std::slice::from_ref(&reference),
        ..grant(&r)
    };
    assert_eq!(m.enqueue(&grant(&r), message.clone(), 3), Err(Denied));
    let seq = m.enqueue(&g, message, 4).unwrap().seq;
    assert_eq!(m.claim(&grant(&r), seq, Activity::Idle), Err(Denied));
    let d = m.claim(&g, seq, Activity::Idle).unwrap().unwrap();
    assert_eq!(
        m.prepare(
            &Grant {
                can_send: false,
                ..g
            },
            &d,
            "id",
            "pin"
        ),
        Err(Denied)
    );
    assert_eq!(
        m.prepare(
            &Grant {
                can_receive: false,
                ..g
            },
            &d,
            "id",
            "pin"
        ),
        Err(Denied)
    );
    let mut other = r.clone();
    other.sender.generation += 1;
    assert_eq!(m.receipt(&other, seq), Err(Denied));
    assert_eq!(m.prepare(&grant(&other), &d, "id", "pin"), Err(Denied));
    m.stop(&r.conversation, &r.sender);
    let mut m = restore(&m);
    assert_eq!(m.prepare(&g, &d, "id", "pin"), Err(Stale));
    assert_eq!(
        m.acknowledge(&d, Outcome::ProvenNotSent, 7).unwrap().stage,
        Stage::Cancelled
    );
    assert_eq!(m.enqueue(&g, question("b"), 8), Err(Stale));
    assert_eq!(
        m.enqueue(&grant(&other), question("b"), 9).unwrap().stage,
        Stage::Persisted
    );
}

#[test]
fn dedup_conflicts_and_backpressure_are_scoped() {
    let (mut m, r) = (Mailbox::default(), route());
    let g = grant(&r);
    for i in 0..128 {
        m.enqueue(&g, question(&i.to_string()), 1).unwrap();
    }
    assert_eq!(m.enqueue(&g, question("new"), 2), Err(Backpressure));
    assert_eq!(m.enqueue(&g, question("0"), 3).unwrap().seq, 1);
    let changed = Message {
        payload: Payload::Information("changed".into()),
        ..question("0")
    };
    assert_eq!(m.enqueue(&g, changed, 4), Err(DuplicateConflict));
    let other = Route {
        conversation: "independent".into(),
        ..r.clone()
    };
    assert_eq!(
        m.enqueue(&grant(&other), question("0"), 5).unwrap().seq,
        129
    );
}

use dreaming_providers::bridge::*;
fn linked() -> (PeerAccess, Vec<u8>) {
    let mut inbound = route();
    inbound.sender.link_origin = Some("trusted-link".into());
    let allowed = Capabilities {
        publish: true,
        receive: true,
        report_consumption: false,
    };
    let access = PeerAccess {
        owner_id: "owner".into(),
        channel_id: "channel".into(),
        origin: "trusted-link".into(),
        inbound,
        expires_at_ms: 50,
        allowed,
    };
    let hello=br#"{"protocol":"dreaming-peer/1","capabilities":{"publish":true,"receive":true,"report_consumption":true}}"#;
    (access, hello.to_vec())
}

#[test]
fn no_peer_can_supply_a_grant_change_thread_or_use_stale_launch() {
    let (a, h) = linked();
    let g = grant(&a.inbound);
    let (bridge, _) = PeerBridge::open(&a, &h, 1).unwrap();
    let mut m = Mailbox::default();
    let mut submission = serde_json::json!({"message":question("q")});
    let data = serde_json::to_vec(&submission).unwrap();
    submission["grant"] = serde_json::json!("all");
    assert_eq!(
        bridge.submit(&a, &g, &mut m, &serde_json::to_vec(&submission).unwrap(), 2),
        Err(Invalid)
    );
    let mut wrong = a.clone();
    wrong.owner_id = "foreign".into();
    assert_eq!(bridge.submit(&wrong, &g, &mut m, &data, 2), Err(Denied));
    wrong = a.clone();
    wrong.inbound.recipient.binding.thread_id = "foreign".into();
    assert_eq!(bridge.submit(&wrong, &g, &mut m, &data, 2), Err(Denied));
    assert_eq!(bridge.submit(&a, &g, &mut m, &data, 50), Err(Denied));
    let (receipt, _) = bridge.submit(&a, &g, &mut m, &data, 2).unwrap();
    let d = m.claim(&g, receipt.seq, Activity::Idle).unwrap().unwrap();
    assert_eq!(m.prepare(&g, &d, "local", "m"), Err(Denied));
    let target = || LocalTarget {
        request_id: "local",
        model: "m",
    };
    wrong = a.clone();
    wrong.inbound.recipient.generation += 1;
    assert_eq!(
        bridge.prepare_local(&wrong, &g, &m, &d, target(), 5),
        Err(Denied)
    );
    wrong = a.clone();
    wrong.allowed.publish = false;
    assert_eq!(
        bridge.prepare_local(&wrong, &g, &m, &d, target(), 5),
        Err(Denied)
    );
    wrong = a.clone();
    wrong.channel_id = "reconnected".into();
    assert_eq!(
        bridge.prepare_local(&wrong, &g, &m, &d, target(), 5),
        Err(Denied)
    );
    m.stop(&a.inbound.conversation, &a.inbound.sender);
    assert_eq!(
        bridge.prepare_local(&a, &g, &m, &d, target(), 5),
        Err(Stale)
    );
}

#[test]
fn peer_cannot_confirm_consumption_without_capability_or_override_claim() {
    let (a, h) = linked();
    let (bridge, accepted) = PeerBridge::open(&a, &h, 1).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&accepted).unwrap()["capabilities"]
            ["report_consumption"],
        false
    );
    let mut m = Mailbox::default();
    let r = reverse(&a.inbound);
    let g = grant(&r);
    m.enqueue(&g, question("q"), 2).unwrap();
    assert_eq!(
        m.claim(
            &g,
            1,
            Activity::Steering {
                expected_turn: "turn"
            }
        ),
        Ok(None)
    );
    let d = m.claim(&g, 1, Activity::Idle).unwrap().unwrap();
    assert_eq!(m.prepare(&g, &d, "req", "pin"), Err(Unsupported));
    let observe = |m: &mut Mailbox, attempt, stage| {
        bridge.observe(
            &a,
            &g,
            m,
            &d,
            &serde_json::to_vec(
                &serde_json::json!({"message_id":"q","attempt":attempt,"stage":stage}),
            )
            .unwrap(),
            9,
        )
    };
    assert_eq!(observe(&mut m, 2, "delivered"), Err(Stale));
    assert_eq!(observe(&mut m, 1, "cancelled"), Err(Unsupported));
    assert_eq!(
        observe(&mut m, 1, "delivered").unwrap().stage,
        Stage::Delivered
    );
    assert_eq!(observe(&mut m, 1, "consumed"), Err(Unsupported));
    assert_eq!(bridge.offer(&a, &g, &m, &d, 10), Err(Stale));
}
#[test]
fn oversized_incomplete_and_unknown_peer_frames_fail_closed() {
    let (a, h) = linked();
    let mut frame = &h[..];
    assert!(read_peer_frame(&mut frame).is_err());
    let mut large = vec![b'x'; 524288];
    large.push(b'\n');
    assert!(read_peer_frame(&mut large.as_slice()).is_err());
    let other = String::from_utf8(h).unwrap().replace("peer/1", "peer/2");
    assert!(matches!(
        PeerBridge::open(&a, other.as_bytes(), 1),
        Err(Unsupported)
    ));
}

#[test]
fn restored_backlog_counts_only_pending_on_recipient_stream_not_exact_route() {
    let r = route();
    let mut other = r.clone();
    other.sender.actor = "other".into();
    other.task = Some("another".into());
    let g = grant(&r);
    let h = grant(&other);
    let mut m = Mailbox::default();
    m.enqueue(&g, question("same"), 1).unwrap();
    let delivered = m.claim(&g, 1, Activity::Idle).unwrap().unwrap();
    m.acknowledge(&delivered, Outcome::Delivered, 2).unwrap();
    let second = m.enqueue(&h, question("same"), 3).unwrap();
    for n in 2..128 {
        m.enqueue(&g, question(&format!("q{n}")), 4).unwrap();
    }
    let mut m = restore(&m);
    assert_eq!(m.enqueue(&h, question("same"), 5), Ok(second));
    let key_collision = Message {
        idempotency_key: "key:same".into(),
        ..question("different")
    };
    assert_eq!(m.enqueue(&h, key_collision, 5), Err(DuplicateConflict));
    let id_collision = Message {
        idempotency_key: "new".into(),
        ..question("same")
    };
    assert_eq!(m.enqueue(&h, id_collision, 5), Err(DuplicateConflict));
    assert_eq!(m.enqueue(&h, question("free"), 5), Err(Backpressure));
    assert_eq!(m.claim(&g, 3, Activity::Idle), Err(OutOfOrder));
    m.acknowledge(&delivered, Outcome::Consumed, 6).unwrap();
    m.enqueue(&g, question("free"), 7).unwrap();
    assert_eq!(m.enqueue(&h, question("next"), 8), Err(Backpressure));
    m.stop(&r.conversation, &r.sender);
    assert_eq!(m.receipt(&r, 3).unwrap().stage, Stage::Cancelled);
    m.enqueue(&h, question("next"), 9).unwrap();
    assert!(m.claim(&h, 2, Activity::Idle).unwrap().is_some());
    assert_eq!(m.enqueue(&g, question("same"), 10), Err(Stale));
    let wire = serde_json::to_value(&m).unwrap();
    assert_eq!(wire.as_object().unwrap().len(), 2);
    assert!(wire["entries"].is_array() && wire["fences"].is_array());
}
