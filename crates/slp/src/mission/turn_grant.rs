//! Host-only v1 handoff for an opted-in native Engineer. No client DTO, provider
//! adapter, executable path or broker fallback. The owner keeps the durable
//! claim and the grant/Stop fence through handoff, rechecks every tool effect,
//! and reconciles uncertain delivery. Admission is not evidence of execution.
//!
//! Run reservation on a blocking worker: it checks the registered Git tree.
//! At dispatch supply a fresh authenticated snapshot under the owner fence;
//! the host must exclude ref or checkout changes between verification and send.
//! Existing JSON/no-tools turns use neither this grant nor this entry point.
use super::{Mission, TaskStatus};
use crate::{
    checkout::Custody, require, sha256, text, Capability, Error, Grant, LaunchContext,
    LaunchPayload, LaunchScope, ProfileService, Role,
};
use std::collections::BTreeSet;

/// Team 2: explicitly native authority, distinct from the broker's file grants.
/// The lease's Registration.task must be the pending, mission-scoped intent ID.
/// An old permit must never be reconstructed from a profile or prompt.
pub enum AuthorityV1<'a> {
    Withheld,
    Revoked,
    Native(WorkspaceGrantV1<'a>),
}

pub struct WorkspaceGrantV1<'a> {
    pub owner: &'a str,
    pub project: &'a str,
    pub epoch: u64,
    pub scope_id: &'a str,
    pub turn_id: &'a str,
    pub custody: &'a Custody,
    pub capabilities: &'a BTreeSet<Grant>,
}

/// Team 4: the private, approved work envelope, not profile/skill injection.
/// Rehydration must repeat provenance checks; a digest alone is not authority.
pub struct ContextV1<'a> {
    pub scope_id: &'a str,
    pub intent_id: &'a str,
    pub turn_id: &'a str,
    pub grant_epoch: u64,
    pub custody_receipt: &'a str,
    pub digest: &'a str,
    pub content: &'a str,
}

/// Team 1's local turn ID precedes any provider-assigned response ID.
/// Scope is bound after session negotiation, before sending user data.
pub struct LiveTurnV1<'a> {
    pub turn_id: &'a str,
    pub scope: &'a LaunchScope,
    pub profiles: &'a ProfileService,
    pub host: &'a LaunchContext,
    pub authority: AuthorityV1<'a>,
    pub context: ContextV1<'a>,
}

/// Revalidate both before the durable claim and immediately before use. No
/// Clone, serialization, or public constructor. A ticket is consumed on error.
#[must_use]
pub struct TicketV1 {
    task: String,
    intent: String,
    binding: String,
}

/// A borrowed handoff for a trusted adapter, not a general tool permission.
/// Keep provider context separate from untrusted work data. Only the host
/// can mint a delivery receipt, after confirming the actual transport write.
#[non_exhaustive]
pub struct HandoffV1<'a> {
    pub task_id: &'a str,
    pub intent_id: &'a str,
    pub turn_id: &'a str,
    pub launch: &'a LaunchPayload,
    pub content: &'a str,
    pub workspace: &'a WorkspaceGrantV1<'a>,
}

impl Mission {
    pub fn reserve_engineer_turn_v1(
        &self,
        task: &str,
        intent: &str,
        live: &LiveTurnV1<'_>,
    ) -> Result<TicketV1, Error> {
        let checked = self.check_turn(task, intent, live)?;
        let grant = checked.workspace;
        grant
            .custody
            .verify(grant.owner, grant.project, intent, self.generation())
            .map_err(|_| Error::Stale)?;
        Ok(TicketV1 {
            task: task.into(),
            intent: intent.into(),
            binding: checked.binding,
        })
    }

    fn check_turn<'a>(
        &self,
        task_id: &str,
        intent: &str,
        live: &'a LiveTurnV1<'a>,
    ) -> Result<Checked<'a>, Error> {
        let AuthorityV1::Native(grant) = &live.authority else {
            return Err(Error::Denied);
        };
        let lead = self.native_lead().ok_or(Error::Denied)?;
        live.profiles.mission_profile(lead.pin())?;
        let task = self.current(task_id)?;
        let engineer = task.assignment.as_ref().ok_or(Error::Denied)?;
        let scope = live.scope;
        let host = live.host;
        let context = &live.context;
        require(
            task.status == TaskStatus::Running
                && self.pending.get(task_id).map(String::as_str) == Some(intent)
                && scope.mission_id.as_deref() == Some(self.id())
                && scope.generation == self.generation()
                && scope.context_epoch > 0
                && scope.context_id() == host.context_id
                && context.scope_id == host.context_id
                && grant.scope_id == host.context_id
                && grant.turn_id == live.turn_id
                && text(live.turn_id)
                && context.intent_id == intent
                && context.turn_id == live.turn_id
                && context.grant_epoch == grant.epoch
                && context.custody_receipt == grant.custody.receipt(),
            Error::Stale,
        )?;
        require(
            scope.role == Role::Engineer
                && scope.actor == engineer.actor
                && host.worktree != "mission"
                && engineer.worktree == host.worktree
                && engineer.worktree == grant.custody.worktree_id()
                && grant.epoch > 0
                && grant.capabilities == &host.enforced
                && grant
                    .capabilities
                    .iter()
                    .any(|g| g.capability == Capability::Read),
            Error::Denied,
        )?;
        let profile = live.profiles.mission_profile(&engineer.manifest)?;
        require(profile.grants == host.enforced, Error::Denied)?;
        let launch = live
            .profiles
            .prepare_launch(&engineer.manifest, scope.clone(), host)?;
        require(
            !context.content.trim().is_empty()
                && !context.content.contains('\0')
                && sha256(context.content.as_bytes()) == context.digest,
            Error::MissingReceipt,
        )?;
        // The custody receipt binds owner, project, registration, intent,
        // lease identity, generation and original HEAD. Launch binds the
        // original profile, skill digests, role, model and enforced grants.
        let binding = sha256(
            &serde_json::to_vec(&(
                "slp:engineer-turn:v1",
                self.revision(),
                task_id,
                &task.assignment_id,
                &task.attempt_id,
                intent,
                live.turn_id,
                &host.context_id,
                launch.pin(),
                context.digest,
                grant.epoch,
                grant.custody.receipt(),
            ))
            .map_err(|_| Error::Invalid)?,
        );
        require(
            grant
                .custody
                .live(grant.owner, grant.project, intent, self.generation()),
            Error::Stale,
        )?;
        Ok(Checked {
            binding,
            launch,
            workspace: grant,
        })
    }
}

struct Checked<'a> {
    binding: String,
    launch: LaunchPayload,
    workspace: &'a WorkspaceGrantV1<'a>,
}

impl TicketV1 {
    /// The owner deduplicates using the pending intent, not this digest. Never
    /// mint a second ticket to retry an uncertain transport write.
    pub fn binding(&self) -> &str {
        &self.binding
    }

    /// No send on stale claim, mode change, revoked workspace or lost custody.
    /// Run on a blocking worker: this rechecks the Git worktree. The hook
    /// must hand off synchronously, not retain an unguarded permit.
    pub fn dispatch<R>(
        self,
        mission: &Mission,
        live: &LiveTurnV1<'_>,
        send: impl FnOnce(HandoffV1<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let checked = mission.check_turn(&self.task, &self.intent, live)?;
        require(checked.binding == self.binding, Error::Stale)?;
        // A live lease alone cannot detect unstaged edits or moved refs.
        // Recheck the registered tree while the host holds its write fence.
        let grant = checked.workspace;
        grant
            .custody
            .verify(
                grant.owner,
                grant.project,
                &self.intent,
                mission.generation(),
            )
            .map_err(|_| Error::Stale)?;
        send(HandoffV1 {
            task_id: &self.task,
            intent_id: &self.intent,
            turn_id: live.turn_id,
            launch: &checked.launch,
            content: live.context.content,
            workspace: checked.workspace,
        })
    }
}
