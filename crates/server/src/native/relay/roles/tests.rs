use super::*;
use crate::orchestration::Mail;
use dreaming_ui_contract::{ExecutionRow, TaskRow};

fn setup() -> (History, MissionRow, Request) {
    let config:Config = serde_json::from_value(json!({
        "projectId":"p","requestId":"config","threadId":"mission:m","missionId":"m","provider":"codex",
        "systemPrompt":"private-instructions","enabled":true,"observeTranscript":false,"observeFiles":false,
        "observeTools":false,"allowSend":true,"generation":7,"actors":["lead-1","eng-2"],
        "roleAliasesV1":[
            {"name":"tech_lead","target":{"role":"lead"}},
            {"name":"ios-team","target":{"role":"peer","taskId":"task/β"}},
            {"name":"coach","target":{"role":"supervisor"}}]
    })).unwrap();
    let mut h = History::default();
    h.threads.push(
        serde_json::from_value(json!({
            "id":"observer","provider":"codex","title":"Private",
            "status":"completed","turnId":"turn-1","session":"private-session","messages":[],
            "stopping":false,"supervisorFor":"mission:m"
        }))
        .unwrap(),
    );
    h.relay.supervisors.push(Attachment {
        config,
        supervisor_thread_id: "observer".into(),
        history_start: 0,
        observations: vec![],
    });
    let row = MissionRow {
        id: "m".into(),
        lead: "lead-1".into(),
        status: "running".into(),
        generation: 3,
        execution: Some(ExecutionRow {
            phase: "engineer.run".into(),
            ..ExecutionRow::default()
        }),
        tasks: vec![TaskRow {
            id: "task/β".into(),
            owner: Some("eng-2".into()),
            status: "running".into(),
            ..TaskRow::default()
        }],
        ..MissionRow::default()
    };
    let q = serde_json::from_value(json!({
        "projectId":"p","requestId":"q","threadId":"mission:m","generation":7,
        "missionGeneration":3,"senderTurnId":"turn-1","recipientThreadId":"eng-2",
        "target":{"role":"alias","name":"ios-team"},"purpose":"help","prompt":"Which case changed?"
    }))
    .unwrap();
    (h, row, q)
}

fn route(h: &History, m: &MissionRow, q: &Request) -> Result<RequestEffect, Error> {
    resolve(h, q, attachment(h, q)?, Some(m))
}

#[test]
fn custom_peer_routes_exact_text_once_with_correlated_optional_reply() {
    let (mut h, m, q) = setup();
    validate_aliases(&h.relay.supervisors[0].config, Some(&m)).unwrap();
    let RequestEffect::Queue(e) = route(&h, &m, &q).unwrap() else {
        panic!()
    };
    h.relay.exchanges.push(*e);
    assert!(reserved(&h, "observer"));
    assert!(route(&h, &m, &q).is_err());
    assert_eq!(h.relay.inbox()[0]["stage"], "persisted");
    let (claimed, data) = mission::transition(&h, 0, Mail::Claim("worker")).unwrap();
    let note = data.unwrap();
    assert!(!note.contains("private-"));
    let wire: Value = serde_json::from_str(&note).unwrap();
    assert_eq!(wire["type"], "untrusted_peer_message");
    assert_eq!(
        wire["payload"]["question"],
        "[operator help] Which case changed?"
    );
    assert_eq!(
        claimed.relay.exchanges[0]
            .route
            .as_ref()
            .unwrap()
            .task
            .as_deref(),
        Some("task/β")
    );
    assert!(mission::transition(&claimed, 0, Mail::Claim("other")).is_none());
    assert!(mission::transition(&claimed, 0, Mail::Delivered("wrong")).is_none());
    let (sent, _) = mission::transition(&claimed, 0, Mail::Delivered("worker")).unwrap();
    let (done, _) =
        mission::transition(&sent, 0, Mail::Completed("worker", Some("Case 2."))).unwrap();
    let inbox = done.relay.inbox();
    assert_eq!(inbox[0]["stage"], "replied");
    assert_eq!(inbox[1]["replyTo"], wire["messageId"]);
    assert!(!reserved(&done, "observer"));
    assert!(mission::transition(&done, 0, Mail::Completed("worker", Some("Late."))).is_none());
}

#[test]
fn escalation_uses_lead_or_private_supervisor_never_a_peer_or_reviewer() {
    let (mut h, m, mut q) = setup();
    q.purpose = Purpose::Escalate;
    assert!(route(&h, &m, &q).is_err());
    q.target = Target::Alias {
        name: "tech_lead".into(),
    };
    assert!(route(&h, &m, &q).is_err());
    q.recipient_thread_id = "lead-1".into();
    let RequestEffect::Queue(e) = route(&h, &m, &q).unwrap() else {
        panic!()
    };
    assert_eq!(e.recipient, "lead-1");
    assert!(e.mission.unwrap().task.is_none());
    q.target = Target::Supervisor {};
    q.recipient_thread_id = "observer".into();
    assert!(route(&h, &m, &q).is_err());
    q.sender_turn_id = None;
    h.relay.supervisors[0].config.allow_send = false;
    let RequestEffect::Advice(s) = route(&h, &m, &q).unwrap() else {
        panic!()
    };
    assert!(s.starts_with("[operator escalation]"));
    assert!(h.relay.exchanges.is_empty());
    for target in [
        json!({"role":"reviewer"}),
        json!({"role":"lead","actor":"x"}),
        json!({"role":"peer"}),
    ] {
        assert!(serde_json::from_value::<Target>(target).is_err());
    }
}

#[test]
fn aliases_cannot_shadow_duplicate_chain_or_reach_an_unselected_task() {
    let (h, m, _) = setup();
    let mut c = h.relay.supervisors[0].config.clone();
    for invalid in [
        "",
        "Lead",
        "lead",
        "peer",
        "supervisor",
        "reviewer",
        "external",
        "a b",
        "ios-team",
        "alias\n",
        &"a".repeat(49),
    ] {
        c.role_aliases_v1[0].name = invalid.into();
        assert!(validate_aliases(&c, Some(&m)).is_err(), "{invalid}");
    }
    c.role_aliases_v1[0].name = "alpha".into();
    c.role_aliases_v1[0].target = Target::Alias {
        name: "coach".into(),
    };
    assert!(validate_aliases(&c, Some(&m)).is_err());
    c.role_aliases_v1[0].target = Target::Lead {};
    c.actors.pop();
    assert!(validate_aliases(&c, Some(&m)).is_err());
    assert!(validate_aliases(&c, None).is_err());
    c.role_aliases_v1.clear();
    assert!(serde_json::to_value(c)
        .unwrap()
        .get("roleAliasesV1")
        .is_none());
}

#[test]
fn rejects_stale_attachment_mission_turn_and_ambiguous_or_closed_task() {
    let (h, m, mut q) = setup();
    for (key, value) in [
        ("projectId", json!("other")),
        ("generation", json!(6)),
        ("missionGeneration", json!(2)),
        ("threadId", json!("elsewhere")),
        ("senderTurnId", json!("turn-2")),
        ("recipientThreadId", json!("lead-1")),
        ("prompt", json!("  ")),
        ("prompt", json!("password=123")),
        ("prompt", json!("abc\0def")),
        ("prompt", json!("a".repeat(4096))),
    ] {
        let mut wire = serde_json::to_value(&q).unwrap();
        wire[key] = value;
        assert!(
            route(&h, &m, &serde_json::from_value(wire).unwrap()).is_err(),
            "{key}"
        );
    }
    for status in ["stopping", "stopped", "completed", "draft"] {
        let mut row = m.clone();
        row.status = status.into();
        assert!(route(&h, &row, &q).is_err(), "{status}");
    }
    for status in ["accepted", "blocked", "stopped"] {
        let mut row = m.clone();
        row.tasks[0].status = status.into();
        assert!(route(&h, &row, &q).is_err(), "{status}");
    }
    let mut row = m.clone();
    row.tasks.push(m.tasks[0].clone());
    assert!(route(&h, &row, &q).is_err());
    row.tasks[0].owner = Some("different".into());
    row.tasks.pop();
    assert!(route(&h, &row, &q).is_err());
    row = m.clone();
    row.execution = None;
    assert!(route(&h, &row, &q).is_err());
    q.target = Target::Peer {
        task_id: "unassigned".into(),
    };
    assert!(route(&h, &m, &q).is_err());
}

#[test]
fn delivery_rechecks_sender_session_generation_and_revoke_and_restart() {
    let (mut h, m, q) = setup();
    let RequestEffect::Queue(e) = route(&h, &m, &q).unwrap() else {
        panic!()
    };
    h.relay.exchanges.push(*e);
    let (claimed, _) = mission::transition(&h, 0, Mail::Claim("role")).unwrap();
    let (sent, _) = mission::transition(&claimed, 0, Mail::Delivered("role")).unwrap();
    for mutate in [
        (|r: &mut History| r.threads[0].session = Some("new".into())) as fn(&mut History),
        |r| r.threads[0].turn_id = "new".into(),
        |r| r.threads[0].supervisor_for = None,
        |r| r.relay.supervisors[0].config.allow_send = false,
        |r| r.relay.supervisors[0].config.generation += 1,
        |r| r.relay.supervisors[0].config.actors.clear(),
        |r| r.relay.supervisors[0].config.enabled = false,
        |r| r.relay.supervisors.push(r.relay.supervisors[0].clone()),
    ] {
        let mut stale = h.clone();
        mutate(&mut stale);
        assert!(mission::transition(&stale, 0, Mail::Claim("role")).is_none());
        let mut old = sent.clone();
        mutate(&mut old);
        assert!(mission::transition(&old, 0, Mail::Completed("role", Some("no"))).is_none());
        assert!(old.threads[0].messages.is_empty());
    }
    let mut restored: History = serde_json::from_slice(&serde_json::to_vec(&h).unwrap()).unwrap();
    restored.relay.recover();
    assert_eq!(restored.relay.inbox()[0]["stage"], "cancelled");
    assert!(!reserved(&restored, "observer"));
    assert!(mission::transition(&restored, 0, Mail::Claim("role")).is_none());
}

#[test]
fn operator_queue_cannot_follow_reassigned_ambiguous_or_blocked_work() {
    let (h, m, q) = setup();
    assert!(current_recipient(&m, Some("task/β"), "eng-2"));
    assert!(!current_recipient(&m, None, "eng-2"));
    assert!(current_recipient(&m, None, "lead-1"));
    for phase in [
        "blocked",
        "blocked.review_limit",
        "stopping",
        "declined",
        "recovery",
        "completed",
        "",
    ] {
        let mut closed = m.clone();
        closed.execution.as_mut().unwrap().phase = phase.into();
        assert!(route(&h, &closed, &q).is_err());
        assert!(!current_recipient(&closed, Some("task/β"), "eng-2"));
    }
    let mut changed = m.clone();
    changed.tasks[0].owner = Some("another".into());
    assert!(!current_recipient(&changed, Some("task/β"), "eng-2"));
    let mut ambiguous = m.clone();
    let mut extra = m.tasks[0].clone();
    extra.id = "different-task".into();
    ambiguous.tasks.push(extra);
    assert!(route(&h, &ambiguous, &q).is_err());
    assert!(!current_recipient(&ambiguous, Some("task/β"), "eng-2"));
}
