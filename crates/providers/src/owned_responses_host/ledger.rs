//! Independent host-side validation of complete untrusted call batches.
//! Reads only caller-supplied immutable UTF-8 text, never files or tools.
use super::{lease::{StopSignal,Ticket}, wire::{self,Batch,Final}, Fault, Result,
    MAX_CALLS, MAX_READ, MAX_ROUNDS, MAX_SNAPSHOT, MAX_TEXT};
use serde::Serialize;
use std::{collections::BTreeSet,time::Instant};

pub(super) fn model_id(s: &str) -> bool {
    !s.is_empty() && s.len()<=128 && s.bytes().all(|b| b.is_ascii_alphanumeric()
        || matches!(b,b'-'|b'_'|b'.'|b'/'|b':'|b'@'))
}
fn ident(s: &str) -> bool {
    !s.is_empty() && s.len()<=128 && s.bytes().all(|b| b.is_ascii_alphanumeric()
        || matches!(b,b'-'|b'_'|b'.'))
}
pub(super) fn text(s: &str, limit: usize) -> bool {
    s.len()<=limit && !s.contains('\0')
}
fn scope(ticket: &Ticket, lease: &str, generation: u64, resource: &str) -> bool {
    lease==ticket.lease_id && generation==ticket.generation && resource==ticket.resource_id
}

#[derive(Serialize)]
struct Entry<'a> {
    call_id: &'a str,
    text: String,
}
#[derive(Serialize)]
struct Results<'a> {
    lease_id: &'a str,
    generation: u64,
    round: u8,
    entries: Vec<Entry<'a>>,
}

pub(super) struct Ledger {
    responses: BTreeSet<String>,
    calls: BTreeSet<String>,
    pub(super) read_bytes: u32,
    pub(super) read_count: u32,
}
impl Ledger {
    pub(super) fn new() -> Self {
        Self { responses:BTreeSet::new(),calls:BTreeSet::new(),read_bytes:0,read_count:0 }
    }

    pub(super) fn read_batch(
        &mut self, ticket: &Ticket, expected_round: u8, batch: Batch,
        snapshot: &str, stop: &StopSignal, deadline:Instant, cancel_if: &mut impl FnMut()->bool,
    ) -> Result<Vec<u8>> {
        if !scope(ticket,&batch.lease_id,batch.generation,&batch.resource_id)
            || batch.round!=expected_round || batch.round==0 || batch.round>=MAX_ROUNDS
            || !ident(&batch.response_id) || self.responses.contains(&batch.response_id)
            || !(1..=MAX_CALLS).contains(&batch.calls.len())
        { return Err(Fault::Batch); }

        // Validate every call, all identities, exact UTF-8 boundaries and the
        // complete cumulative budget before copying even one byte.
        let mut local = BTreeSet::new();
        let mut ranges = Vec::with_capacity(batch.calls.len());
        let mut total = self.read_bytes;
        for call in &batch.calls {
            if !ident(&call.call_id) || self.calls.contains(&call.call_id)
                || !local.insert(call.call_id.clone()) || call.length==0 || call.length>MAX_READ
            { return Err(Fault::Batch); }
            let end=call.offset.checked_add(call.length).ok_or(Fault::Batch)? as usize;
            let begin=call.offset as usize;
            if end>snapshot.len() || !snapshot.is_char_boundary(begin) || !snapshot.is_char_boundary(end) {
                return Err(Fault::Batch);
            }
            total=total.checked_add(call.length).filter(|n|*n<=MAX_SNAPSHOT).ok_or(Fault::Limit)?;
            ranges.push((begin,end));
        }

        let mut entries=Vec::with_capacity(batch.calls.len());
        for (call,(begin,end)) in batch.calls.iter().zip(ranges) {
            if cancel_if() { stop.request_stop(); }
            if stop.stopped() { return Err(Fault::Cancelled); }
            if Instant::now()>=deadline { return Err(Fault::Deadline); }
            let value=snapshot.get(begin..end).ok_or(Fault::Batch)?.to_owned();
            self.read_count+=1;
            self.read_bytes+=call.length;
            entries.push(Entry{call_id:&call.call_id,text:value});
        }
        // A cancellation after any local copy discards every result frame,
        // while the receipt honestly keeps actual copied bytes/count.
        if cancel_if() { stop.request_stop(); }
        if stop.stopped() { return Err(Fault::Cancelled); }
        if Instant::now()>=deadline { return Err(Fault::Deadline); }
        let frame=wire::encode(wire::RESULTS,&Results {
            lease_id:&ticket.lease_id,generation:ticket.generation,round:batch.round,entries,
        })?;
        self.responses.insert(batch.response_id);
        self.calls.extend(local);
        Ok(frame)
    }

    pub(super) fn final_valid(&self, ticket: &Ticket, expected_round:u8, model:&str, value:&Final) -> bool {
        scope(ticket,&value.lease_id,value.generation,&value.resource_id)
            && value.round==expected_round && (1..=MAX_ROUNDS).contains(&value.round)
            && ident(&value.response_id) && !self.responses.contains(&value.response_id)
            && value.model==model && value.read_bytes==self.read_bytes
            && text(&value.text,MAX_TEXT) && !value.text.trim().is_empty()
    }
}
