//! Controlled, in-process Peer envelope for the coordination example.
//!
//! The caller supplies the live snapshot under its own fence. This is a
//! precondition, not authentication, durable delivery, or non-local authority.
//! Only a first admitted request yields a frame. There is no provider, shared
//! relay, project store, history forwarding, or decision in this module.
//!
//! Design references inspected: LangGraph Supervisor (MIT), 88859b3,
//! langgraph_supervisor/handoff.py, for fixed destinations and call correlation;
//! OpenAI Agents Python (MIT), fc262f6, src/agents/handoffs/__init__.py and
//! src/agents/extensions/handoff_filters.py, for explicit input boundaries.
//! No source was copied and no dependency is added.
use std::collections::BTreeMap;

use dreaming_slp::sha256;
use serde_json::{json, Value};

const MAX_ID: usize = 256;
const MAX_TEXT: usize = 4096;
const MAX_ADMISSIONS: usize = 64;

/// Exact host-observed task route. No alias or provider session text is used
/// to select a recipient. This example does not authenticate its caller.
#[derive(Clone, Eq, PartialEq)]
pub(super) struct Snapshot {
    actor: String,
    task: String,
    attempt: String,
    intent: String,
    revision: u64,
}

impl Snapshot {
    pub(super) fn new(actor: &str, task: &str, attempt: &str, intent: &str, revision: u64) -> Self {
        Self {
            actor: actor.into(),
            task: task.into(),
            attempt: attempt.into(),
            intent: intent.into(),
            revision,
        }
    }

    pub(super) fn actor(&self) -> &str {
        &self.actor
    }

    pub(super) fn task(&self) -> &str {
        &self.task
    }

    pub(super) fn attempt(&self) -> &str {
        &self.attempt
    }

    pub(super) fn intent(&self) -> &str {
        &self.intent
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    fn valid(&self) -> bool {
        self.revision() > 0
            && [self.actor(), self.task(), self.attempt(), self.intent()]
                .into_iter()
                .all(valid_id)
    }
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_ID && s == s.trim() && !s.chars().any(char::is_control)
}

/// Untrusted work text, passed only on a successful first admission.
/// Deliberately not serializable or Debug.
pub(super) struct Request {
    request_id: String,
    target: Snapshot,
    text: String,
}

impl Request {
    pub(super) fn new(request_id: &str, target: Snapshot, text: &str) -> Self {
        Self {
            request_id: request_id.into(),
            target,
            text: text.into(),
        }
    }

    fn valid(&self) -> bool {
        valid_id(&self.request_id)
            && self.target.valid()
            && !self.text.trim().is_empty()
            && self.text.len() <= MAX_TEXT
            && !self.text.contains('\0')
    }
}

struct Admission {
    target: Snapshot,
    digest: String,
}

/// The local, non-durable, single-owner ledger for one controlled experiment.
/// Replays never produce the text again. Do not restore it across restarts or
/// use it as an outbox for external sends.
#[derive(Default)]
pub(super) struct Mailbox {
    accepted: BTreeMap<String, Admission>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Reject {
    Missing,
    RecipientMismatch,
    Stale,
    Conflict,
    Invalid,
    Capacity,
}

pub(super) enum Disposition {
    Accepted(Delivery),
    Replay,
}

/// A frame handed to the local experiment, not evidence of network delivery
/// or model consumption. Deliberately neither Clone, Serialize nor Debug.
pub(super) struct Delivery {
    request_id: String,
    target: Snapshot,
    digest: String,
    text: String,
}

impl Delivery {
    pub(super) fn request_id(&self) -> &str {
        &self.request_id
    }

    pub(super) fn target(&self) -> &Snapshot {
        &self.target
    }

    pub(super) fn payload_digest(&self) -> &str {
        &self.digest
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }
}

impl Mailbox {
    pub(super) fn submit(
        &mut self,
        request: &Request,
        live: Option<&Snapshot>,
    ) -> Result<Disposition, Reject> {
        let live = live.ok_or(Reject::Missing)?;
        if !request.valid() || !live.valid() {
            return Err(Reject::Invalid);
        }
        if request.target.actor() != live.actor() {
            return Err(Reject::RecipientMismatch);
        }
        if &request.target != live {
            return Err(Reject::Stale);
        }

        // Consult the ledger only after checking the current authority proxy.
        // Neither a stale retry nor reusing an ID for different work emits data.
        let digest = sha256(request.text.as_bytes());
        if let Some(previous) = self.accepted.get(&request.request_id) {
            return if &previous.target == live && previous.digest == digest {
                Ok(Disposition::Replay)
            } else {
                Err(Reject::Conflict)
            };
        }
        if self.accepted.len() >= MAX_ADMISSIONS {
            return Err(Reject::Capacity);
        }
        self.accepted.insert(
            request.request_id.clone(),
            Admission {
                target: live.clone(),
                digest: digest.clone(),
            },
        );
        Ok(Disposition::Accepted(Delivery {
            request_id: request.request_id.clone(),
            target: live.clone(),
            digest,
            text: request.text.clone(),
        }))
    }
}

/// Small independent smoke run. Output carries classifications, not actor
/// IDs, requirements, payload digests, or private context.
pub(super) fn controlled_preview() -> Result<Value, &'static str> {
    let live = Snapshot::new("demo-peer", "demo-task", "attempt", "intent", 2);
    let req = Request::new("demo-request", live.clone(), "Controlled requirement.");
    let mut mailbox = Mailbox::default();
    let Disposition::Accepted(frame) = mailbox
        .submit(&req, Some(&live))
        .map_err(|_| "fresh_peer_envelope")?
    else {
        return Err("fresh_peer_envelope");
    };
    if frame.request_id() != "demo-request"
        || frame.target() != &live
        || frame.text() != "Controlled requirement."
        || frame.payload_digest() != sha256(b"Controlled requirement.")
    {
        return Err("incorrect_controlled_peer_frame");
    }
    let stale = Snapshot::new("demo-peer", "demo-task", "attempt", "intent", 3);
    let other = Snapshot::new("sibling-peer", "demo-task", "attempt", "intent", 2);
    for (result, expected) in [
        (mailbox.submit(&req, None), Reject::Missing),
        (mailbox.submit(&req, Some(&stale)), Reject::Stale),
        (
            mailbox.submit(&req, Some(&other)),
            Reject::RecipientMismatch,
        ),
    ] {
        if !matches!(result, Err(actual) if actual == expected) {
            return Err("peer_negative_control_produced_wrong_disposition");
        }
    }
    if !matches!(mailbox.submit(&req, Some(&live)), Ok(Disposition::Replay)) {
        return Err("duplicate_peer_envelope");
    }
    Ok(json!({
        "classification": "controlled_local",
        "fresh": "accepted",
        "replay": "no_new_frame",
        "withheld": "missing",
        "stale": "rejected",
        "wrong_recipient": "rejected",
        "accepted_frames": mailbox.accepted.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> Snapshot {
        Snapshot::new("peer", "task/β", "attempt-1", "intent-1", 2)
    }

    fn rejected(
        mailbox: &mut Mailbox,
        request: &Request,
        live: Option<&Snapshot>,
        expected: Reject,
    ) {
        assert!(matches!(mailbox.submit(request, live), Err(actual) if actual == expected));
    }

    #[test]
    fn current_operation_emits_exact_payload_only_once() {
        let live = live();
        let req = Request::new("rid", live.clone(), " Keep order.\nUse β.");
        let mut mailbox = Mailbox::default();
        let Ok(Disposition::Accepted(frame)) = mailbox.submit(&req, Some(&live)) else {
            panic!("current operation must produce one frame");
        };
        assert_eq!(frame.request_id(), "rid");
        assert!(frame.target() == &live);
        assert_eq!(frame.text(), " Keep order.\nUse β.");
        assert_eq!(
            frame.payload_digest(),
            sha256(b" Keep order.\nUse \xce\xb2.")
        );
        assert!(matches!(
            mailbox.submit(&req, Some(&live)),
            Ok(Disposition::Replay)
        ));
        assert_eq!(mailbox.accepted.len(), 1);
    }

    #[test]
    fn stale_or_missing_scope_cannot_claim_an_id_or_emit_a_frame() {
        let live = live();
        let req = Request::new("rid", live.clone(), "Change requirement.");
        let mut mailbox = Mailbox::default();
        rejected(&mut mailbox, &req, None, Reject::Missing);
        rejected(
            &mut mailbox,
            &req,
            Some(&Snapshot::new(
                "sibling",
                "task/β",
                "attempt-1",
                "intent-1",
                2,
            )),
            Reject::RecipientMismatch,
        );
        for stale in [
            Snapshot::new("peer", "other-task", "attempt-1", "intent-1", 2),
            Snapshot::new("peer", "task/β", "attempt-2", "intent-1", 2),
            Snapshot::new("peer", "task/β", "attempt-1", "intent-2", 2),
            Snapshot::new("peer", "task/β", "attempt-1", "intent-1", 3),
        ] {
            rejected(&mut mailbox, &req, Some(&stale), Reject::Stale);
        }
        assert!(mailbox.accepted.is_empty());
        assert!(matches!(
            mailbox.submit(&req, Some(&live)),
            Ok(Disposition::Accepted(_))
        ));
        rejected(&mut mailbox, &req, None, Reject::Missing);
    }

    #[test]
    fn accepted_id_cannot_be_rebound_to_new_attempt_or_payload() {
        let live = live();
        let req = Request::new("rid", live.clone(), "Original.");
        let mut mailbox = Mailbox::default();
        assert!(matches!(
            mailbox.submit(&req, Some(&live)),
            Ok(Disposition::Accepted(_))
        ));
        rejected(
            &mut mailbox,
            &Request::new("rid", live.clone(), "Amended."),
            Some(&live),
            Reject::Conflict,
        );
        let next = Snapshot::new("peer", "task/β", "attempt-1", "intent-2", 3);
        rejected(
            &mut mailbox,
            &Request::new("rid", next.clone(), "Original."),
            Some(&next),
            Reject::Conflict,
        );
        // The new intent can be addressed only via a new explicit operation.
        assert!(matches!(
            mailbox.submit(
                &Request::new("rid-2", next.clone(), "Original."),
                Some(&next)
            ),
            Ok(Disposition::Accepted(_))
        ));
        assert_eq!(mailbox.accepted.len(), 2);
    }

    #[test]
    fn invalid_and_over_cap_operations_leave_the_ledger_unchanged() {
        let live = live();
        let mut mailbox = Mailbox::default();
        for invalid in [
            Request::new("", live.clone(), "Valid."),
            Request::new("trim ", live.clone(), "Valid."),
            Request::new("id\0", live.clone(), "Valid."),
            Request::new(&"x".repeat(MAX_ID + 1), live.clone(), "Valid."),
            Request::new("rid", live.clone(), " "),
            Request::new("rid", live.clone(), "no\0frame"),
            Request::new("rid", live.clone(), &"x".repeat(MAX_TEXT + 1)),
        ] {
            rejected(&mut mailbox, &invalid, Some(&live), Reject::Invalid);
        }
        assert!(mailbox.accepted.is_empty());
        for n in 0..MAX_ADMISSIONS {
            assert!(matches!(
                mailbox.submit(
                    &Request::new(&n.to_string(), live.clone(), "Bounded."),
                    Some(&live),
                ),
                Ok(Disposition::Accepted(_))
            ));
        }
        let req = Request::new("new", live.clone(), "Bounded.");
        rejected(&mut mailbox, &req, Some(&live), Reject::Capacity);
        assert!(matches!(
            mailbox.submit(&Request::new("0", live.clone(), "Bounded."), Some(&live)),
            Ok(Disposition::Replay)
        ));
        assert_eq!(mailbox.accepted.len(), MAX_ADMISSIONS);
    }

    #[test]
    fn preview_reports_controlled_status_without_serializing_a_frame() {
        let summary = controlled_preview().unwrap();
        assert_eq!(summary["classification"], "controlled_local");
        assert_eq!(summary["accepted_frames"], 1);
        let public = summary.to_string();
        assert!(!public.contains("demo-"));
        assert!(!public.contains("Controlled requirement."));
        assert!(!public.contains("sha256:"));
    }
}
