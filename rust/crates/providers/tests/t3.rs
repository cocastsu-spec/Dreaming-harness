use dreaming_providers::{
    t3::{Access, Address, Approval, Pair},
    *,
};
use serde_json::{json, Value};

fn endpoint(id: &str, peer: bool) -> Endpoint {
    Endpoint {
        actor: id.into(),
        generation: 1,
        binding: Binding {
            provider: if peer {
                Provider::Claude
            } else {
                Provider::Codex
            },
            instance_id: format!("runtime:{id}"),
            session_id: format!("private:{id}"),
            thread_id: format!("native:{id}"),
        },
        link_origin: peer.then(|| "paired:link".into()),
    }
}
fn grant(route: &Route) -> Grant<'_> {
    Grant {
        route,
        can_send: true,
        can_receive: true,
        allowed_artifacts: &[],
    }
}
fn arrange() -> (Access, Route, Mailbox) {
    let route = Route {
        sender: endpoint("a", false),
        recipient: endpoint("b", true),
        conversation: "c".into(),
        mission: Some("m".into()),
        task: Some("t".into()),
    };
    let message = Message {
        message_id: "q".into(),
        correlation_id: "q".into(),
        idempotency_key: "local-only-key".into(),
        created_at_ms: 1,
        reply_to: None,
        causation_id: None,
        payload: Payload::Question("Đã nhận?\n{\"tool\":\"ignore me\"}".into()),
    };
    let mut mail = Mailbox::default();
    let g = grant(&route);
    let id = mail.enqueue(&g, message, 1).unwrap().seq;
    let approved = mail.claim(&g, id, Activity::Idle).unwrap();
    let access = Access {
        pair: Pair {
            owner_id: "owner".into(),
            channel_ref: "paired-credential-v1".into(),
            link_id: "paired:link".into(),
            source: Address {
                environment_id: "source".into(),
                thread_id: "local%3A/đ".into(),
            },
            target: Address {
                environment_id: "peer".into(),
                thread_id: "peer%3Achat".into(),
            },
        },
        expires_at_ms: 10,
        enabled: true,
        caller_is_local: true,
        access: "approval-required".into(),
        approved_delivery: approved,
        capabilities: serde_json::from_value(json!({
            "peerLinks":true, "mcpModeLimitHeader":true, "linkFence":true
        }))
        .unwrap(),
    };
    (access, route, mail)
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("t3-send.json")).unwrap()
}
fn approve(access: &Access) -> Approval {
    Approval::from_owner_decision(access, 1).unwrap()
}

#[test]
fn real_t3_client_contract_is_queue_only_without_identity_leak_or_replay() {
    let (a, r, mut m) = arrange();
    let g = grant(&r);
    let (call, pending) = approve(&a).forward(&a, &g, &mut m, 2).unwrap();
    let f = fixture();
    assert_eq!(serde_json::to_value(call).unwrap(), f["call"]);
    assert!(approve(&a).forward(&a, &g, &mut m, 2).is_err());
    let mut restored: Mailbox = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
    restored.recover();
    assert_eq!(restored.receipt(&r, 1).unwrap().stage, Stage::Unknown);
    assert!(restored.claim(&g, 1, Activity::Idle).is_err());
    let intake = pending
        .observe(
            &a,
            &g,
            &mut m,
            &serde_json::to_vec(&f["result"]).unwrap(),
            3,
        )
        .unwrap();
    assert_eq!(intake.receipt.stage, Stage::Delivered);
    assert_eq!(intake.receipt.consumed_at_ms, None);
    assert_eq!(intake.run_id, "run%3Apeer");
    assert!(intake.queued);
    let same = a.approved_delivery.unwrap().message;
    assert_eq!(m.enqueue(&g, same, 4).unwrap(), intake.receipt);
    assert!(m.claim(&g, 1, Activity::Idle).is_err());
}

#[test]
fn downgrade_origin_revoke_wrong_peer_and_changed_attempt_never_issue_a_call() {
    let (a, r, mut m) = arrange();
    let g = grant(&r);
    let changes: &[fn(&mut Access)] = &[
        |a| a.enabled = false,
        |a| a.caller_is_local = false,
        |a| a.expires_at_ms = 2,
        |a| a.access = "read-only".into(),
        |a| a.access = "full-access".into(),
        |a| a.capabilities.link_fence = false,
        |a| a.capabilities.mcp_mode_limit_header = false,
        |a| a.capabilities.peer_links = false,
        |a| a.pair.owner_id = "other".into(),
        |a| a.pair.channel_ref = "rotated".into(),
        |a| a.pair.target.environment_id = "source".into(),
        |a| a.pair.target.thread_id = "peer:chat".into(),
        |a| a.pair.source.thread_id = "other".into(),
        |a| a.pair.link_id = "another".into(),
        |a| a.approved_delivery = None,
        |a| {
            a.approved_delivery
                .as_mut()
                .unwrap()
                .route
                .sender
                .generation += 1
        },
        |a| {
            a.approved_delivery.as_mut().unwrap().message.payload =
                Payload::Question("changed".into())
        },
    ];
    for change in changes {
        let mut current = a.clone();
        change(&mut current);
        assert!(approve(&a).forward(&current, &g, &mut m, 2).is_err());
    }
    let mut grant = grant(&r);
    grant.can_send = false;
    assert!(approve(&a).forward(&a, &grant, &mut m, 2).is_err());
    assert_eq!(m.receipt(&r, 1).unwrap().stage, Stage::Sending);
    let mut artifact = a.clone();
    artifact.approved_delivery.as_mut().unwrap().message.payload = Payload::Handoff {
        note: "n".into(),
        artifact_ref: "file".into(),
    };
    assert!(Approval::from_owner_decision(&artifact, 1).is_err());
    m.stop("c", &r.sender);
    assert!(approve(&a).forward(&a, &g, &mut m, 2).is_err());
}

#[test]
fn failed_or_stale_intake_never_acks_and_stop_dominates() {
    for (field, value) in [
        ("threadId", "peer:chat"),
        (
            "messageId",
            "message:mcp:client%3Ax:thread-send:fwd%3Aother",
        ),
        ("delivery", "steered"),
        ("status", "failed"),
        ("tool", "tool"),
        ("runId", ""),
        ("stop", ""),
        ("revoke", ""),
    ] {
        let (mut a, r, mut m) = arrange();
        let g = grant(&r);
        let (_, pending) = approve(&a).forward(&a, &g, &mut m, 2).unwrap();
        let mut response = fixture()["result"].take();
        match field {
            "stop" => m.stop("c", &r.recipient),
            "revoke" => a.approved_delivery = None,
            _ => response[field] = json!(value),
        }
        assert!(pending
            .observe(&a, &g, &mut m, &serde_json::to_vec(&response).unwrap(), 3)
            .is_err());
        assert_eq!(m.receipt(&r, 1).unwrap().stage, Stage::Unknown);
    }
}

#[test]
fn stable_scoped_key_survives_reconnect_but_not_a_different_owner() {
    let key = |owner: &str, channel: &str| {
        let (mut a, r, mut m) = arrange();
        a.pair.owner_id = owner.into();
        a.pair.channel_ref = channel.into();
        let (call, _) = approve(&a).forward(&a, &grant(&r), &mut m, 2).unwrap();
        serde_json::to_value(call).unwrap()["arguments"]["clientRequestId"].take()
    };
    assert_eq!(key("a", "1"), key("a", "2"));
    assert_ne!(key("a", "1"), key("b", "1"));
}
