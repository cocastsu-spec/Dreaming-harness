//! Modeled original-child custody, not a process launcher, OS handle, PID
//! attestation, job containment or proof of tree emptiness. The future native
//! actor must obtain these observations from its held original process/pipes.
use super::{lease::random_id, Fault, Result};

#[derive(PartialEq, Eq)]
pub struct ChildTicket {
    generation: u64,
    nonce: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChildObservation {
    Created,
    NotCreated,
    StdoutEof,
    StderrEofEmpty,
    StderrBytes,
    NaturalExit(i32),
    // Original held wait completed after local Stop/kill AND actor closed
    // its owned pipes; this is not natural exit or a process-tree proof.
    ReapedAfterStopAndPipesClosed,
    OwnedPipesClosed,
    WaitUnconfirmed,
    PipeFault,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Stage { NotStarted, Launching, Spawned, Absent, Reaped }

pub(super) struct Custody {
    stage: Stage,
    ticket: Option<ChildTicket>,
    stdout_eof: bool,
    stderr_eof_empty: bool,
    exit: Option<i32>,
    owned_pipes_closed:bool,
    poison: bool,
}
impl Custody {
    pub(super) fn new() -> Self {
        Self { stage:Stage::NotStarted,ticket:None,stdout_eof:false,
            stderr_eof_empty:false,exit:None,owned_pipes_closed:false,poison:false }
    }

    pub(super) fn begin(&mut self, generation: u64) -> Result<ChildTicket> {
        if self.stage != Stage::NotStarted { return Err(Fault::Phase); }
        let nonce = random_id()?;
        self.stage = Stage::Launching;
        self.ticket = Some(ChildTicket { generation, nonce:nonce.clone() });
        Ok(ChildTicket { generation, nonce })
    }

    pub(super) fn observe(&mut self, ticket: &ChildTicket, event: ChildObservation) -> Result<()> {
        if self.ticket.as_ref() != Some(ticket) { return Err(Fault::Stale); }
        match event {
            ChildObservation::Created if self.stage == Stage::Launching => self.stage = Stage::Spawned,
            ChildObservation::NotCreated if self.stage == Stage::Launching => {
                self.stage = Stage::Absent;
                self.poison = true;
            }
            ChildObservation::StdoutEof if matches!(self.stage,Stage::Spawned|Stage::Reaped) && !self.stdout_eof && !self.owned_pipes_closed => {
                self.stdout_eof = true;
            }
            ChildObservation::StderrEofEmpty if matches!(self.stage,Stage::Spawned|Stage::Reaped) && !self.stderr_eof_empty && !self.owned_pipes_closed => {
                self.stderr_eof_empty = true;
            }
            ChildObservation::NaturalExit(code) if self.stage == Stage::Spawned => {
                self.stage = Stage::Reaped;
                self.exit = Some(code);
                self.poison |= code != 0;
            }
            ChildObservation::ReapedAfterStopAndPipesClosed if self.stage == Stage::Spawned => {
                self.stage = Stage::Reaped;
                self.owned_pipes_closed = true;
                self.poison = true;
            }
            ChildObservation::OwnedPipesClosed if matches!(self.stage,Stage::Spawned|Stage::Reaped)
                && !self.owned_pipes_closed => {
                self.owned_pipes_closed=true;
                self.poison |= !(self.stdout_eof && self.stderr_eof_empty);
            }
            ChildObservation::StderrBytes | ChildObservation::PipeFault
                if matches!(self.stage,Stage::Launching|Stage::Spawned|Stage::Reaped) => self.poison = true,
            ChildObservation::WaitUnconfirmed if matches!(self.stage,Stage::Launching|Stage::Spawned) => self.poison = true,
            _ => {
                self.poison = true;
                return Err(Fault::Child);
            }
        }
        Ok(())
    }

    pub(super) fn can_write(&self) -> bool {
        self.stage==Stage::Spawned && !self.stdout_eof && !self.poison && !self.owned_pipes_closed
    }
    pub(super) fn pipe_open(&self) -> bool {
        matches!(self.stage,Stage::Spawned|Stage::Reaped) && !self.stdout_eof && !self.owned_pipes_closed
    }
    pub(super) fn safe_release(&self) -> bool {
        matches!(self.stage, Stage::NotStarted | Stage::Absent)
            || (self.stage==Stage::Reaped
                && (self.owned_pipes_closed || (self.stdout_eof && self.stderr_eof_empty)))
    }
    pub(super) fn clean_eof(&self)->bool { self.stdout_eof && self.stderr_eof_empty }
    pub(super) fn clean_terminal(&self) -> bool {
        self.stage == Stage::Reaped && self.exit == Some(0)
            && self.stdout_eof && self.stderr_eof_empty && !self.poison
    }
}
