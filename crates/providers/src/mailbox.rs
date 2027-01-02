pub mod bridge;
pub mod t3;
use crate::{protocol, valid, Binding, Dispatch, Provider, ProviderError as Error};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

/// The runtime resolves these pins from authority. Never take caller identity,
/// link origin or native session IDs from a received envelope.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Endpoint {
    pub actor: String,
    pub generation: u64,
    pub binding: Binding,
    pub link_origin: Option<String>,
}

impl Endpoint {
    fn valid(&self) -> bool {
        self.generation != 0
            && valid(&self.actor)
            && self.binding.valid()
            && self.link_origin.as_deref().is_none_or(valid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Route {
    pub sender: Endpoint,
    pub recipient: Endpoint,
    pub conversation: String,
    pub mission: Option<String>,
    pub task: Option<String>,
}

/// An effective directional grant, recreated for each operation. Both sides must
/// agree; the link cannot amplify either side's permissions.
pub struct Grant<'a> {
    pub route: &'a Route,
    pub can_send: bool,
    pub can_receive: bool,
    pub allowed_artifacts: &'a [String],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum Payload {
    Question(String),
    Information(String),
    Handoff { note: String, artifact_ref: String },
    Reply(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub message_id: String,
    pub idempotency_key: String,
    pub correlation_id: String,
    pub reply_to: Option<String>,
    pub causation_id: Option<String>,
    pub created_at_ms: u64,
    pub payload: Payload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Persisted,
    Sending,
    Unknown,
    Delivered,
    Consumed,
    Replied,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub seq: u64,
    pub stage: Stage,
    pub persisted_at_ms: u64,
    pub delivered_at_ms: Option<u64>,
    pub consumed_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    route: Route,
    message: Message,
    receipt: Receipt,
    epoch: u64,
    expected_turn: Option<String>,
    reply: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Fence {
    conversation: String,
    endpoint: Endpoint,
}

/// Serialize as part of the same authoritative runtime transaction as the send
/// intent. Sequence numbers are monotonic within one persisted mailbox.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Mailbox {
    entries: Vec<Entry>,
    fences: Vec<Fence>,
    // Derived only; old snapshots remain readable and peers cannot supply indexes.
    #[serde(skip)]
    lookup: Option<Box<Lookup>>,
}

#[derive(Debug, Default, Clone)]
struct Identities {
    message: HashMap<String, usize>,
    retry: HashMap<String, usize>,
}

type ByMission = HashMap<Option<String>, BTreeSet<usize>>;
type ByConversation = HashMap<String, ByMission>;

// Keep the exact recipient stream identity used by the former global
// pending scan. Separate nested keys let lookups borrow existing route
// fields; only a new key clones identity metadata, never a message body.
#[derive(Debug, Default, Clone)]
struct PendingByStream(HashMap<Endpoint, ByConversation>);

impl PendingByStream {
    fn get(&self, route: &Route) -> Option<&BTreeSet<usize>> {
        self.0
            .get(&route.recipient)?
            .get(route.conversation.as_str())?
            .get(&route.mission)
    }

    fn insert(&mut self, route: &Route, index: usize) {
        let conversations = match self.0.get_mut(&route.recipient) {
            Some(value) => value,
            None => self.0.entry(route.recipient.clone()).or_default(),
        };
        let missions = match conversations.get_mut(route.conversation.as_str()) {
            Some(value) => value,
            None => conversations.entry(route.conversation.clone()).or_default(),
        };
        let indices = match missions.get_mut(&route.mission) {
            Some(value) => value,
            None => missions.entry(route.mission.clone()).or_default(),
        };
        indices.insert(index);
    }

    fn remove(&mut self, route: &Route, index: usize) {
        let Some(conversations) = self.0.get_mut(&route.recipient) else {
            return;
        };
        let Some(missions) = conversations.get_mut(route.conversation.as_str()) else {
            return;
        };
        let Some(indices) = missions.get_mut(&route.mission) else {
            return;
        };
        indices.remove(&index);
        if indices.is_empty() {
            missions.remove(&route.mission);
        }
        if missions.is_empty() {
            conversations.remove(route.conversation.as_str());
        }
        if conversations.is_empty() {
            self.0.remove(&route.recipient);
        }
    }
}

#[derive(Debug, Default, Clone)]
struct Lookup {
    routes: HashMap<Route, Identities>,
    // Pressure and ordering are per recipient stream, not exact directed route.
    pending: PendingByStream,
}

impl Lookup {
    fn restore(entries: &[Entry]) -> Box<Self> {
        let mut index = Box::<Self>::default();
        for (i, entry) in entries.iter().enumerate() {
            index.record(i, entry);
        }
        index
    }

    fn record(&mut self, i: usize, entry: &Entry) {
        let keys = match self.routes.get_mut(&entry.route) {
            Some(keys) => keys,
            None => self.routes.entry(entry.route.clone()).or_default(),
        };
        keys.message
            .entry(entry.message.message_id.clone())
            .or_insert(i);
        keys.retry
            .entry(entry.message.idempotency_key.clone())
            .or_insert(i);
        if matches!(
            entry.receipt.stage,
            Stage::Persisted | Stage::Sending | Stage::Unknown | Stage::Delivered
        ) {
            self.pending.insert(&entry.route, i);
        }
    }
}

pub enum Activity<'a> {
    Idle,
    Busy,
    /// Only the runtime may supply this after observing real steering support.
    Steering {
        expected_turn: &'a str,
    },
}

/// Persist this with the claimed outbox effect. A crash after claim is ambiguous:
/// reconcile using a provider receipt before another delivery can be attempted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub seq: u64,
    pub route: Route,
    pub message: Message,
    pub expected_turn: Option<String>,
    epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    Consumed,
    Unknown,
    ProvenNotSent,
}

fn inverse(a: &Route, b: &Route) -> bool {
    a.sender == b.recipient
        && a.recipient == b.sender
        && a.conversation == b.conversation
        && a.mission == b.mission
        && a.task == b.task
}

#[cfg(test)]
fn same_stream(a: &Route, b: &Route) -> bool {
    a.recipient == b.recipient && a.conversation == b.conversation && a.mission == b.mission
}

fn valid_payload(message: &Message) -> bool {
    let body = match &message.payload {
        Payload::Question(s) | Payload::Information(s) | Payload::Reply(s) => s,
        Payload::Handoff { note, artifact_ref } => {
            if !valid(artifact_ref) {
                return false;
            }
            note
        }
    };
    valid(&message.message_id)
        && valid(&message.idempotency_key)
        && valid(&message.correlation_id)
        && message.reply_to.as_deref().is_none_or(valid)
        && message.causation_id.as_deref().is_none_or(valid)
        && !body.trim().is_empty()
        && !body.contains('\0')
        && body.len() <= 65536
}

impl Mailbox {
    /// Private owner projection. The host must never forward this iterator to a peer.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = (&Route, &Message, &Receipt)> {
        self.entries
            .iter()
            .map(|e| (&e.route, &e.message, &e.receipt))
    }

    fn fenced(&self, r: &Route) -> bool {
        self.fences.iter().any(|f| {
            f.conversation == r.conversation
                && (f.endpoint == r.sender || f.endpoint == r.recipient)
        })
    }

    fn authorize(&self, grant: &Grant<'_>, message: &Message) -> Result<(), Error> {
        let r = grant.route;
        if !grant.can_send
            || !grant.can_receive
            || !valid(&r.conversation)
            || !r.sender.valid()
            || !r.recipient.valid()
            || r.sender == r.recipient
            || (r.sender.link_origin.is_some() && r.recipient.link_origin.is_some())
            || r.mission.as_deref().is_some_and(|m| !valid(m))
            || r.task
                .as_deref()
                .is_some_and(|t| !valid(t) || r.mission.is_none())
        {
            return Err(Error::Denied);
        }
        if self.fenced(r) {
            return Err(Error::Stale);
        }
        if let Payload::Handoff { artifact_ref, .. } = &message.payload {
            if !grant.allowed_artifacts.contains(artifact_ref) {
                return Err(Error::Denied);
            }
        }
        Ok(())
    }

    /// Idempotent per directed, scoped stream. Retries with altered payload, ID,
    /// correlation or key are conflicts even if the original already completed.
    pub fn enqueue(
        &mut self,
        grant: &Grant<'_>,
        message: Message,
        now_ms: u64,
    ) -> Result<Receipt, Error> {
        self.authorize(grant, &message)?;
        if !valid_payload(&message) {
            return Err(Error::Invalid);
        }
        let route = grant.route;
        let lookup = self
            .lookup
            .get_or_insert_with(|| Lookup::restore(&self.entries));
        if let Some(index) = lookup.routes.get(route).and_then(|keys| {
            keys.message
                .get(&message.message_id)
                .or_else(|| keys.retry.get(&message.idempotency_key))
        }) {
            let old = &self.entries[*index];
            return if old.message == message {
                Ok(old.receipt.clone())
            } else {
                Err(Error::DuplicateConflict)
            };
        }
        if lookup.pending.get(route).is_some_and(|indices| indices.len() >= 128)
        {
            return Err(Error::Backpressure);
        }
        let seq = self.entries.len() as u64 + 1;
        match (&message.payload, &message.reply_to, &message.causation_id) {
            (Payload::Reply(_), Some(parent_id), Some(cause)) if parent_id == cause => {
                let mut reverse = route.clone();
                std::mem::swap(&mut reverse.sender, &mut reverse.recipient);
                let parent = lookup
                    .routes
                    .get(&reverse)
                    .and_then(|keys| keys.message.get(parent_id))
                    .map(|&i| &mut self.entries[i])
                    .filter(|e| e.message.correlation_id == message.correlation_id)
                    .ok_or(Error::Denied)?;
                if parent.receipt.stage != Stage::Consumed
                    || parent.reply.is_some()
                    || !matches!(
                        parent.message.payload,
                        Payload::Question(_) | Payload::Handoff { .. }
                    )
                {
                    return Err(Error::OutOfOrder);
                }
                parent.reply = Some(seq);
                parent.receipt.stage = Stage::Replied;
            }
            (Payload::Reply(_), _, _) => return Err(Error::Invalid),
            (_, None, None) if message.correlation_id == message.message_id => {}
            _ => return Err(Error::Invalid),
        }
        let receipt = Receipt {
            seq,
            stage: Stage::Persisted,
            persisted_at_ms: now_ms,
            delivered_at_ms: None,
            consumed_at_ms: None,
        };
        let entry = Entry {
            message,
            route: route.clone(),
            receipt: receipt.clone(),
            epoch: 0,
            expected_turn: None,
            reply: None,
        };
        lookup.record(self.entries.len(), &entry);
        self.entries.push(entry);
        Ok(receipt)
    }

    fn index(&self, route: &Route, seq: u64) -> Result<usize, Error> {
        let idx = usize::try_from(seq.checked_sub(1).ok_or(Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
        let e = self.entries.get(idx).ok_or(Error::Denied)?;
        if &e.route != route || e.receipt.seq != seq {
            return Err(Error::Denied);
        }
        Ok(idx)
    }

    /// Trusted inspection, return receipts only, not arbitrary transcript content.
    pub fn receipt(&self, route: &Route, seq: u64) -> Result<&Receipt, Error> {
        Ok(&self.entries[self.index(route, seq)?].receipt)
    }

    /// None means deferred until the next safe continuation; no waiting model
    /// slot is required. Unknown work blocks later sends on the same stream.
    pub fn claim(
        &mut self,
        grant: &Grant<'_>,
        seq: u64,
        activity: Activity<'_>,
    ) -> Result<Option<Delivery>, Error> {
        let idx = self.index(grant.route, seq)?;
        let e = &self.entries[idx];
        self.authorize(grant, &e.message)?;
        if e.receipt.stage != Stage::Persisted {
            return Err(Error::Stale);
        }
        let lookup = self
            .lookup
            .get_or_insert_with(|| Lookup::restore(&self.entries));
        if lookup.pending.get(grant.route).is_some_and(|indices| {
            indices.range(..idx).any(|&i| self.entries[i].receipt.stage != Stage::Delivered)
        }) {
            return Err(Error::OutOfOrder);
        }
        let expected_turn = match activity {
            Activity::Idle => None,
            Activity::Steering { expected_turn }
                if valid(expected_turn)
                    && e.route.recipient.link_origin.is_none()
                    && e.route.recipient.binding.provider == Provider::Codex =>
            {
                Some(expected_turn.to_owned())
            }
            _ => return Ok(None),
        };
        let e = &mut self.entries[idx];
        e.epoch = e.epoch.checked_add(1).ok_or(Error::Invalid)?;
        e.receipt.stage = Stage::Sending;
        e.expected_turn = expected_turn.clone();
        Ok(Some(Delivery {
            seq,
            epoch: e.epoch,
            route: e.route.clone(),
            message: e.message.clone(),
            expected_turn,
        }))
    }

    fn verify(&self, delivery: &Delivery) -> Result<usize, Error> {
        let idx = self.index(&delivery.route, delivery.seq)?;
        let e = &self.entries[idx];
        if e.epoch == 0
            || e.epoch != delivery.epoch
            || e.message != delivery.message
            || e.expected_turn != delivery.expected_turn
            || e.receipt.stage == Stage::Cancelled
        {
            return Err(Error::Stale);
        }
        Ok(idx)
    }

    /// Call at the send fence, with *current* grants, pinned model and an
    /// application-owned request ID. Only local endpoints get native commands.
    /// Data never enters the argv, identity, system prompt or a tool policy.
    pub fn prepare(
        &self,
        grant: &Grant<'_>,
        delivery: &Delivery,
        request_id: &str,
        model: &str,
    ) -> Result<Dispatch, Error> {
        if grant.route.sender.link_origin.is_some() {
            // A remote sender requires a current authenticated link, not just a historic grant.
            return Err(Error::Denied);
        }
        self.prepare_verified(grant, delivery, request_id, model)
    }
    fn prepare_verified(
        &self,
        grant: &Grant<'_>,
        delivery: &Delivery,
        request_id: &str,
        model: &str,
    ) -> Result<Dispatch, Error> {
        let e = &self.entries[self.verify(delivery)?];
        if &e.route != grant.route {
            return Err(Error::Denied);
        }
        self.authorize(grant, &e.message)?;
        if e.receipt.stage != Stage::Sending {
            return Err(Error::Stale);
        }
        if e.route.recipient.link_origin.is_some() {
            return Err(Error::Unsupported);
        }
        let data = serde_json::json!({
            "type":"untrusted_peer_message","sender":e.route.sender.actor,
            "origin":e.route.sender.link_origin,"conversation":e.route.conversation,
            "mission":e.route.mission,"task":e.route.task,"message_id":e.message.message_id,
            "correlation_id":e.message.correlation_id,"reply_to":e.message.reply_to,
            "payload":e.message.payload
        });
        protocol::continuation(
            &e.route.recipient.binding,
            request_id,
            &data.to_string(),
            model,
            e.expected_turn.as_deref(),
        )
    }

    /// Never infer consumption from successful transport alone.
    pub fn acknowledge(
        &mut self,
        delivery: &Delivery,
        outcome: Outcome,
        now_ms: u64,
    ) -> Result<Receipt, Error> {
        let idx = self.verify(delivery)?;
        let fenced = self.fenced(&delivery.route);
        let e = &mut self.entries[idx];
        let r = &mut e.receipt;
        if now_ms < r.delivered_at_ms.unwrap_or(r.persisted_at_ms) {
            return Err(Error::Stale);
        }
        match (r.stage, outcome) {
            (Stage::Sending | Stage::Unknown, Outcome::Unknown) => r.stage = Stage::Unknown,
            (Stage::Sending | Stage::Unknown, Outcome::ProvenNotSent) => {
                r.stage = if fenced {
                    Stage::Cancelled
                } else {
                    Stage::Persisted
                }
            }
            (Stage::Sending | Stage::Unknown, Outcome::Delivered) => {
                r.stage = Stage::Delivered;
                r.delivered_at_ms = Some(now_ms);
            }
            (Stage::Delivered, Outcome::Consumed) => {
                r.stage = Stage::Consumed;
                r.consumed_at_ms = Some(now_ms);
            }
            (Stage::Delivered | Stage::Consumed | Stage::Replied, Outcome::Delivered)
            | (Stage::Consumed | Stage::Replied, Outcome::Consumed) => {}
            _ => return Err(Error::OutOfOrder),
        }
        if matches!(r.stage, Stage::Consumed | Stage::Cancelled) {
            if let Some(lookup) = &mut self.lookup {
                lookup.pending.remove(&e.route, idx);
            }
        }
        Ok(r.clone())
    }

    /// Recovery reclassifies only lost claims. It never assumes the provider
    /// failed to receive a frame merely because the local process disappeared.
    pub fn recover(&mut self) {
        for e in &mut self.entries {
            if e.receipt.stage == Stage::Sending {
                e.receipt.stage = Stage::Unknown;
            }
        }
    }

    /// Fence a single observed binding, not another agent sharing the Mission.
    /// A claimed effect remains ambiguous until owner reconciliation.
    pub fn stop(&mut self, conversation: &str, endpoint: &Endpoint) {
        if self
            .fences
            .iter()
            .any(|f| f.conversation == conversation && &f.endpoint == endpoint)
        {
            return;
        }
        self.fences.push(Fence {
            conversation: conversation.into(),
            endpoint: endpoint.clone(),
        });
        for (i, e) in self.entries.iter_mut().enumerate() {
            if e.route.conversation == conversation
                && (&e.route.sender == endpoint || &e.route.recipient == endpoint)
            {
                e.receipt.stage = match e.receipt.stage {
                    Stage::Persisted => {
                        if let Some(lookup) = &mut self.lookup {
                            lookup.pending.remove(&e.route, i);
                        }
                        Stage::Cancelled
                    }
                    Stage::Sending => Stage::Unknown,
                    prior => prior,
                };
            }
        }
    }
}

#[cfg(test)]
mod pending_stream_tests {
    use super::*;

    fn endpoint(id: &str) -> Endpoint {
        Endpoint {
            actor: id.into(),
            generation: 1,
            binding: Binding {
                provider: Provider::Codex,
                instance_id: format!("instance-{id}"),
                session_id: format!("session-{id}"),
                thread_id: format!("thread-{id}"),
            },
            link_origin: None,
        }
    }

    fn route(i: usize) -> Route {
        Route {
            sender: endpoint("sender"),
            recipient: endpoint(&format!("recipient-{i}")),
            conversation: "conversation".into(),
            mission: Some("mission".into()),
            task: Some("task".into()),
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

    fn question(id: &str) -> Message {
        Message {
            message_id: id.into(),
            idempotency_key: format!("retry-{id}"),
            correlation_id: id.into(),
            reply_to: None,
            causation_id: None,
            created_at_ms: 1,
            payload: Payload::Question("fixture question".into()),
        }
    }

    fn entry(index: usize, route: Route, stage: Stage) -> Entry {
        Entry {
            route,
            message: question(&format!("q{index}")),
            receipt: Receipt {
                seq: index as u64 + 1,
                stage,
                persisted_at_ms: 1,
                delivered_at_ms: None,
                consumed_at_ms: None,
            },
            epoch: 0,
            expected_turn: None,
            reply: None,
        }
    }

    // Literal former global-scan reference, independent of the new index.
    fn old_pending(entries: &[Entry], route: &Route) -> Vec<usize> {
        entries.iter().enumerate().filter_map(|(i, e)| {
            (matches!(e.receipt.stage, Stage::Persisted | Stage::Sending |
                Stage::Unknown | Stage::Delivered) && same_stream(&e.route, route)).then_some(i)
        }).collect()
    }

    fn assert_index(entries: &[Entry], lookup: &Lookup) {
        let mut total = 0;
        for conversations in lookup.pending.0.values() {
            assert!(!conversations.is_empty());
            for missions in conversations.values() {
                assert!(!missions.is_empty());
                for indices in missions.values() {
                    assert!(!indices.is_empty());
                    total += indices.len();
                }
            }
        }
        assert_eq!(total, entries.iter().filter(|e|
            matches!(e.receipt.stage, Stage::Persisted | Stage::Sending |
                Stage::Unknown | Stage::Delivered)).count());
        for e in entries {
            let wanted = old_pending(entries, &e.route);
            let got: Vec<_> = lookup.pending.get(&e.route).into_iter()
                .flat_map(|indices| indices.iter().copied()).collect();
            assert_eq!(wanted, got);
        }
    }

    #[test]
    fn recipient_stream_index_preserves_all_route_identity_fields_and_pending_states() {
        let base = route(0);
        let mut same = base.clone();
        same.sender = endpoint("other-sender");
        same.task = Some("other-task".into());
        let mut variants = vec![base.clone(), same];
        for field in 0..9 {
            let mut r = base.clone();
            match field {
                0 => r.recipient.actor = "other-actor".into(),
                1 => r.recipient.generation += 1,
                2 => r.recipient.binding.provider = Provider::Claude,
                3 => r.recipient.binding.instance_id = "other-instance".into(),
                4 => r.recipient.binding.session_id = "other-session".into(),
                5 => r.recipient.binding.thread_id = "other-thread".into(),
                6 => r.recipient.link_origin = Some("invited-origin".into()),
                7 => r.conversation = "other-conversation".into(),
                _ => { r.mission = None; r.task = None; }
            }
            assert!(!same_stream(&base, &r));
            variants.push(r);
        }
        let stages = [Stage::Persisted, Stage::Sending, Stage::Unknown,
            Stage::Delivered, Stage::Consumed, Stage::Replied, Stage::Cancelled];
        let mut entries = Vec::new();
        for stage in stages {
            for r in &variants {
                entries.push(entry(entries.len(), r.clone(), stage));
            }
        }
        let lookup = Lookup::restore(&entries);
        assert_index(&entries, &lookup);
        assert_eq!(lookup.pending.get(&base).unwrap().len(), 8);
        for r in variants.iter().skip(2) {
            assert_eq!(lookup.pending.get(r).unwrap().len(), 4);
        }
        for r in &variants {
            for before in 0..=entries.len() {
                let old = old_pending(&entries, r).iter().any(|&i|
                    i < before && entries[i].receipt.stage != Stage::Delivered);
                let new = lookup.pending.get(r).is_some_and(|indices|
                    indices.range(..before).any(|&i| entries[i].receipt.stage != Stage::Delivered));
                assert_eq!(old, new);
            }
        }
        let absent = route(99);
        assert!(lookup.pending.get(&absent).is_none());
    }

    #[test]
    fn recipient_stream_index_stays_exact_through_claim_recover_consume_reply_and_stop() {
        let a = route(0);
        let mut b = a.clone();
        b.sender = endpoint("other-sender");
        b.task = Some("other-task".into());
        let x = route(1);
        let (ga, gb, gx) = (grant(&a), grant(&b), grant(&x));
        let mut m = Mailbox::default();
        let check = |m: &Mailbox| assert_index(&m.entries, m.lookup.as_ref().unwrap());
        let (sa, sb, sx) = (
            m.enqueue(&ga, question("a"), 1).unwrap().seq,
            m.enqueue(&gb, question("b"), 1).unwrap().seq,
            m.enqueue(&gx, question("x"), 1).unwrap().seq,
        );
        check(&m);
        assert_eq!(m.claim(&gb, sb, Activity::Idle), Err(Error::OutOfOrder));
        assert_eq!(m.claim(&ga, sa, Activity::Busy), Ok(None));
        let da = m.claim(&ga, sa, Activity::Idle).unwrap().unwrap();
        let dx = m.claim(&gx, sx, Activity::Idle).unwrap().unwrap();
        check(&m);
        m.recover();
        assert_eq!(m.receipt(&a, sa).unwrap().stage, Stage::Unknown);
        assert_eq!(m.receipt(&x, sx).unwrap().stage, Stage::Unknown);
        assert_eq!(m.claim(&gb, sb, Activity::Idle), Err(Error::OutOfOrder));
        check(&m);
        m.acknowledge(&da, Outcome::ProvenNotSent, 2).unwrap();
        check(&m);
        let da = m.claim(&ga, sa, Activity::Idle).unwrap().unwrap();
        m.acknowledge(&da, Outcome::Delivered, 3).unwrap();
        // Delivered counts toward pressure but no longer blocks the same stream.
        let db = m.claim(&gb, sb, Activity::Idle).unwrap().unwrap();
        check(&m);
        m.acknowledge(&da, Outcome::Consumed, 4).unwrap();
        check(&m);
        let mut reply_route = a.clone();
        std::mem::swap(&mut reply_route.sender, &mut reply_route.recipient);
        let gr = grant(&reply_route);
        let reply = Message {
            correlation_id: "a".into(),
            reply_to: Some("a".into()),
            causation_id: Some("a".into()),
            payload: Payload::Reply("fixture reply".into()),
            ..question("reply")
        };
        let rr = m.enqueue(&gr, reply.clone(), 5).unwrap();
        assert_eq!(m.receipt(&a, sa).unwrap().stage, Stage::Replied);
        m.stop(&b.conversation, &b.sender);
        assert_eq!(m.receipt(&b, sb).unwrap().stage, Stage::Unknown);
        m.acknowledge(&db, Outcome::ProvenNotSent, 6).unwrap();
        assert_eq!(m.receipt(&b, sb).unwrap().stage, Stage::Cancelled);
        assert!(m.lookup.as_ref().unwrap().pending.get(&a).is_none());
        check(&m);
        m.acknowledge(&dx, Outcome::Delivered, 7).unwrap();
        m.acknowledge(&dx, Outcome::Consumed, 8).unwrap();
        check(&m);
        let wire = serde_json::to_value(&m).unwrap();
        assert_eq!(wire.as_object().unwrap().len(), 2);
        let cloned = m.clone();
        check(&cloned);
        assert_eq!(serde_json::to_value(&cloned).unwrap(), wire);
        let mut restored: Mailbox = serde_json::from_value(wire.clone()).unwrap();
        assert!(restored.lookup.is_none());
        restored.recover();
        assert_eq!(restored.enqueue(&gr, reply, 9).unwrap(), rr);
        check(&restored);
        assert_eq!(serde_json::to_value(&restored).unwrap(), wire);
        restored.stop(&reply_route.conversation, &reply_route.sender);
        check(&restored);
        assert!(restored.lookup.as_ref().unwrap().pending.0.is_empty());
    }

    #[test]
    fn recipient_stream_pressure_and_order_do_not_visit_unrelated_pending_indices() {
        const STREAMS: usize = 1000;
        let entries: Vec<_> = (0..STREAMS)
            .map(|i| entry(i, route(i), Stage::Persisted)).collect();
        let lookup = Lookup::restore(&entries);
        let mut old_visits = 0;
        let mut new_visits = 0;
        for (i, e) in entries.iter().enumerate() {
            // Old ordered range scans every preceding unrelated pending row.
            assert!(!entries[..i].iter().any(|prior| {
                old_visits += 1;
                same_stream(&prior.route, &e.route)
            }));
            assert_eq!(lookup.pending.get(&e.route).unwrap().len(), 1);
            assert!(!lookup.pending.get(&e.route).unwrap().range(..i).any(|_| {
                new_visits += 1;
                true
            }));
        }
        assert_eq!(old_visits, STREAMS * (STREAMS - 1) / 2);
        assert_eq!(new_visits, 0);
        // Logical visit count, not elapsed time, heap usage or real agents.
        let mut restored = Mailbox {
            entries: (0..130).map(|i| entry(i, route(0), Stage::Persisted)).collect(),
            fences: Vec::new(),
            lookup: None,
        };
        let one = route(0);
        let g = grant(&one);
        assert_eq!(restored.enqueue(&g, question("over-cap"), 2), Err(Error::Backpressure));
        assert_eq!(restored.lookup.as_ref().unwrap().pending.get(&one).unwrap().len(), 130);
        assert_eq!(restored.claim(&g, 130, Activity::Idle), Err(Error::OutOfOrder));
        assert_index(&restored.entries, restored.lookup.as_ref().unwrap());
        restored.stop(&one.conversation, &one.sender);
        assert_index(&restored.entries, restored.lookup.as_ref().unwrap());
        assert!(restored.lookup.as_ref().unwrap().pending.0.is_empty());
    }
}
