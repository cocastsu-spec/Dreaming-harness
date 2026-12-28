//! In-memory attempt correlation, cancellation and metadata-only receipt.
//! IDs do not prove a native caller, project, endpoint, process or grant.
use super::{Fault, Result};
use sha2::{Digest, Sha256};
use std::sync::{Arc, atomic::{AtomicU8, Ordering}};

#[derive(Clone, PartialEq, Eq)]
pub struct Ticket {
    pub(super) lease_id: String,
    pub(super) generation: u64,
    pub(super) resource_id: String,
    pub(super) route_generation: u64,
}
impl Ticket {
    pub fn lease_id(&self) -> &str { &self.lease_id }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn resource_id(&self) -> &str { &self.resource_id }
    pub fn route_generation(&self) -> u64 { self.route_generation }
}

pub(super) fn random_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Fault::Random)?;
    if bytes.iter().all(|b| *b == 0) { return Err(Fault::Random); }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub(super) fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[derive(Clone)]
pub struct StopSignal(Arc<AtomicU8>);
impl StopSignal {
    // 0 live, 1 stopped, 2 local final handoff claimed. No transition back.
    pub(super) fn new() -> Self { Self(Arc::new(AtomicU8::new(0))) }
    /// Cancellation only. A local final handoff that already won the atomic
    /// claim is not retroactively revoked by this old signal.
    pub fn request_stop(&self) {
        let _=self.0.compare_exchange(0,1,Ordering::AcqRel,Ordering::Acquire);
    }
    pub fn stopped(&self) -> bool { self.0.load(Ordering::Acquire)==1 }
    pub(super) fn claim_final(&self)->bool {
        self.0.compare_exchange(0,2,Ordering::AcqRel,Ordering::Acquire).is_ok()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Prepared,
    LaunchPending,
    Running,
    CandidateHeld,
    StoppedLocally,
    Unconfirmed,
    Quarantined,
    Completed,
}

/// Process-memory receipt only. No raw question, snapshot, result, key, URL,
/// provider acknowledgement, durable effect or restart recovery claim.
pub struct Receipt {
    pub(super) ticket: Ticket,
    pub(super) status: Status,
    pub(super) fault: Option<Fault>,
    pub(super) snapshot_digest: [u8; 32],
    pub(super) question_digest: [u8; 32],
    pub(super) model_digest: [u8; 32],
    pub(super) read_count: u32,
    pub(super) read_bytes: u32,
    pub(super) outbound_started: u32,
    pub(super) outbound_completed: u32,
    pub(super) result_writes_started: u32,
    pub(super) result_writes_completed: u32,
    pub(super) start_write_started: bool,
}
impl Receipt {
    pub fn ticket(&self) -> &Ticket { &self.ticket }
    pub fn status(&self) -> Status { self.status }
    pub fn fault(&self) -> Option<Fault> { self.fault }
    pub fn snapshot_digest(&self) -> &[u8;32] { &self.snapshot_digest }
    pub fn question_digest(&self) -> &[u8;32] { &self.question_digest }
    pub fn model_digest(&self) -> &[u8;32] { &self.model_digest }
    pub fn read_count(&self) -> u32 { self.read_count }
    pub fn read_bytes(&self) -> u32 { self.read_bytes }
    pub fn outbound_started(&self) -> u32 { self.outbound_started }
    pub fn outbound_completed(&self) -> u32 { self.outbound_completed }
    pub fn result_writes_started(&self) -> u32 { self.result_writes_started }
    pub fn result_writes_completed(&self) -> u32 { self.result_writes_completed }
    /// Once Start writing began, bytes might have reached the peer. A completed
    /// local pipe write still is not delivery, model execution or provider ACK.
    pub fn possibly_sent_model_input(&self) -> bool { self.start_write_started }
}
