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
