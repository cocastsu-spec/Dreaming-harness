use crate::{ipc::{Configure, ReadResult, Start}, responses::{self, ReadCall},
    route::{Route, Secret}, text_valid, Failure, Result, MAX_BODY, MAX_ROUNDS, MAX_SNAPSHOT};
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::BTreeSet, time::{Duration, Instant}};
use zeroize::Zeroizing;

const WHOLE_BUDGET: Duration = Duration::from_secs(90);

#[derive(Serialize)]
pub(crate) struct Batch {
    lease_id: String,
    generation: u64,
    pub(crate) round: u8,
    response_id: String,
    resource_id: String,
    pub(crate) calls: Vec<ReadCall>,
}

#[derive(Serialize)]
pub(crate) struct Final {
    lease_id: String,
    generation: u64,
    round: u8,
    response_id: String,
    model: String,
    resource_id: String,
    read_bytes: u32,
    text: String,
}

pub(crate) enum Progress {
    Batch(Batch),
    Finished(Final),
}

enum State {
    Ready,
    Awaiting(Vec<ReadCall>),
    Terminal,
}

pub(crate) struct Session {
    route: Route,
    secret: Secret,
    lease_id: String,
    generation: u64,
    model: String,
    resource: String,
    resource_len: u32,
    began: Instant,
    round: u8,
    state: State,
    history: Vec<Value>,
    response_ids: BTreeSet<String>,
    item_ids: BTreeSet<String>,
    call_ids: BTreeSet<String>,
    read_bytes: u32,
}

impl Session {
    pub(crate) fn new(cfg: &Configure, start: Start, route: Route, secret: Secret) -> Self {
        let history = vec![json!({"role":"user","content":[{"type":"input_text","text":start.question}]})];
        Self {
            route, secret, lease_id: cfg.lease_id.clone(), generation: cfg.generation,
            model: cfg.model.clone(), resource: start.resource_id, resource_len: start.byte_len,
            began: Instant::now(), round: 0, state: State::Ready, history,
            response_ids: BTreeSet::new(), item_ids: BTreeSet::new(), call_ids: BTreeSet::new(), read_bytes: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn expire_fixture(&mut self) {
        self.began = Instant::now() - WHOLE_BUDGET - Duration::from_secs(1);
    }

    fn remaining(&self) -> Result<Duration> {
        WHOLE_BUDGET.checked_sub(self.began.elapsed()).filter(|d| !d.is_zero()).ok_or(Failure::Deadline)
    }

    pub(crate) fn next_round(&mut self) -> Result<Progress> {
        // Any attempt, including ambiguous I/O, is terminal unless the entire
        // next response was validated; no retries or second candidate routes.
        if !matches!(self.state, State::Ready) || self.round >= MAX_ROUNDS {
            self.state = State::Terminal;
            return Err(Failure::Protocol);
        }
        self.state = State::Terminal;
        self.round += 1;
        self.remaining()?;
        let request = responses::request(&self.model, &self.resource, self.resource_len, &self.history);
        let body = Zeroizing::new(serde_json::to_vec(&request).map_err(|_| Failure::Protocol)?);
        if body.len() > MAX_BODY { return Err(Failure::Limit); }
        let raw = self.route.post(&self.secret, &body, self.remaining()?)?;
        let parsed = responses::parse(&raw, &self.model, &self.resource, self.resource_len, &self.secret)?;
        self.remaining()?;
        if self.response_ids.contains(&parsed.response_id)
            || parsed.item_ids.iter().any(|id| self.item_ids.contains(id))
            || parsed.calls.iter().any(|call| self.call_ids.contains(&call.call_id))
        {
            return Err(Failure::Response);
        }
        let total = parsed.calls.iter().try_fold(self.read_bytes, |sum, call| {
            sum.checked_add(call.length).filter(|n| *n <= MAX_SNAPSHOT).ok_or(Failure::Limit)
        })?;
        if !parsed.calls.is_empty() && self.round == MAX_ROUNDS {
            return Err(Failure::Limit);
        }
        // Commit only after validating the complete response/batch. No partial
        // dispatch, provisional text publication or automatic tool execution.
        self.response_ids.insert(parsed.response_id.clone());
        self.item_ids.extend(parsed.item_ids);
        self.call_ids.extend(parsed.calls.iter().map(|c| c.call_id.clone()));
        self.read_bytes = total;
        if parsed.calls.is_empty() {
            return Ok(Progress::Finished(Final {
                lease_id: self.lease_id.clone(), generation: self.generation, round: self.round,
                response_id: parsed.response_id, model: self.model.clone(), resource_id: self.resource.clone(),
                read_bytes: self.read_bytes, text: parsed.text,
            }));
        }
        self.history.extend(parsed.items);
        self.state = State::Awaiting(parsed.calls.clone());
        Ok(Progress::Batch(Batch {
            lease_id: self.lease_id.clone(), generation: self.generation, round: self.round,
            response_id: parsed.response_id, resource_id: self.resource.clone(), calls: parsed.calls,
        }))
    }

    pub(crate) fn accept_results(&mut self, round: u8, entries: Vec<ReadResult>) -> Result<()> {
        // An invalid/out-of-order/partial result consumes the local attempt.
        // The future trusted host owns the exact snapshot and grant/liveness
        // checks before each read and before publishing this ordered result.
        let previous = std::mem::replace(&mut self.state, State::Terminal);
        self.remaining()?;
        let State::Awaiting(calls) = previous else { return Err(Failure::Results); };
        if round != self.round || calls.len() != entries.len() { return Err(Failure::Results); }
        let mut output = Vec::with_capacity(calls.len());
        for (call, entry) in calls.iter().zip(entries) {
            if entry.call_id != call.call_id || entry.text.len() != call.length as usize
                || !text_valid(&entry.text, call.length as usize) || self.secret.contains(entry.text.as_bytes())
            {
                return Err(Failure::Results);
            }
            output.push(json!({"type":"function_call_output","call_id":entry.call_id,"output":entry.text}));
        }
        self.remaining()?;
        self.history.extend(output);
        self.state = State::Ready;
        Ok(())
    }
}
