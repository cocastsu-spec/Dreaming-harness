//! A diagnostic for a proposed native Lead profile, never a permit or a launch.
//! Only the local host can supply the current approved operator + checkout
//! witness. A browser chooses an existing revision, not a capability snapshot.
use super::{decision, Project, Service, OWNER};
use dreaming_providers::{Binding, Connection, NativeClients, NativeWriter};
use dreaming_slp::{
    checkout::{Custody, CustodyError},
    LaunchContext, ManifestPin, PreflightLease, Role,
};
use dreaming_store::{Error, Snapshot};
use dreaming_ui_contract::{Command, PreflightRow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};

/// A shared reference keeps the one OS lease alive while the trusted host owns
/// teardown. A failed observation poisons this lease even after a detach, a
/// later clean snapshot or an attempt to reinstall it. Only a fresh grant can
/// replace it. The lease is deliberately not a serializable authority.
pub struct DiagnosticCheckout {
    guard: Custody,
    invalidated: AtomicBool,
}
impl DiagnosticCheckout {
    pub fn new(guard: Custody) -> Self {
        Self {
            guard,
            invalidated: AtomicBool::new(false),
        }
    }

    /// The host keeps an Arc, detaches, independently confirms quiescence and
    /// acquires exclusive access via Arc::get_mut before this explicit release.
    pub fn release(
        &mut self,
        owner: &str,
        project: &str,
        task: &str,
        generation: u64,
    ) -> Result<(), CustodyError> {
        self.guard.release(owner, project, task, generation)
    }

    fn check(&self, check: impl FnOnce(&Custody) -> bool) -> bool {
        if self.invalidated.load(Ordering::Acquire) {
            return false;
        }
        if !check(&self.guard) {
            self.invalidated.store(true, Ordering::Release);
            return false;
        }
        !self.invalidated.load(Ordering::Acquire)
    }
}

/// Host-only, never serialized or loaded from a profile. The caller must
/// independently authenticate the exact instance, session, model and operator,
/// hold the canonical exclusive checkout lease, and revoke before releasing it.
/// This witness and the writer are lost on restart. The local CLI never
/// installs one. Neither the selected profile nor a PATH hint can create it.
pub struct DiagnosticBinding {
    pub owner_id: String,
    pub project_id: String,
    pub approved: ManifestPin,
    pub expires: Instant,
    pub context: LaunchContext,
    pub lease: PreflightLease,
    pub checkout: Arc<DiagnosticCheckout>,
    pub task: String,
    pub generation: u64,
    pub executable: PathBuf,
    pub binding: Binding,
}

impl DiagnosticBinding {
    fn live_for(&self, project: &str, selected: &Selection) -> bool {
        self.owner_id == OWNER
            && self.project_id == project
            && self.approved.profile_id == selected.profile_id
            && self.approved.profile_version == selected.profile_version
            && Instant::now() < self.expires
    }

    fn checkout_live(&self) -> bool {
        self.checkout
            .check(|guard| guard.live(OWNER, &self.project_id, &self.task, self.generation))
    }

    fn verify_checkout(&self) -> bool {
        self.checkout.check(|guard| {
            guard
                .verify(OWNER, &self.project_id, &self.task, self.generation)
                .is_ok()
        })
    }

    fn connection(&self) -> Connection<'_> {
        Connection {
            executable: &self.executable,
            binding: &self.binding,
            model: &self.context.model,
        }
    }
}

impl Service {
    /// In-process diagnostic registration only. An expired, changed or
    /// unavailable approval must be explicitly cleared rather than replaced.
    pub fn install_diagnostic(
        &mut self,
        witness: DiagnosticBinding,
        writer: Box<dyn NativeWriter>,
    ) -> Result<(), Error> {
        let selected = Selection {
            profile_id: witness.approved.profile_id.clone(),
            profile_version: witness.approved.profile_version,
        };
        if self.probe.is_some() || !witness.live_for(&self.id, &selected) {
            return Err(Error::Rejected("invalid diagnostic binding"));
        }
        let current = self.store.read::<Project>()?;
        let manifest = current
            .state
            .profiles
            .preflight(
                &selected.profile_id,
                selected.profile_version,
                &self.id,
                Some(&witness.context),
                Some(&witness.lease),
            )
            .map_err(|_| Error::Rejected("profile not available for this binding"))?;
        if manifest.pin() != &witness.approved {
            return Err(Error::Rejected("incorrect diagnostic pin"));
        }
        let guard = &witness.checkout.guard;
        // These are registration errors, not an observation of a dirty tree.
        // A rejected, different owner/task must not invalidate another scope.
        if guard.repository().as_os_str() != Path::new(&self.path).as_os_str()
            || guard.worktree_id() != witness.lease.worktree
            || !guard.live(OWNER, &self.id, &witness.task, witness.generation)
            || !witness.verify_checkout()
        {
            return Err(Error::Rejected("invalid diagnostic checkout"));
        }
        self.clients
            .attach(witness.connection(), writer)
            .map_err(|_| Error::Rejected("transport not available"))?;
        if !self
            .clients
            .preflight(
                &witness.context.runtime,
                &witness.context.provider_instance,
                &witness.context.model,
                Some(&witness.connection()),
            )
            .ready()
            || !witness.live_for(&self.id, &selected)
            || !witness.checkout_live()
        {
            self.clients.detach(&witness.binding);
            return Err(Error::Rejected("invalid diagnostic transport"));
        }
        self.probe = Some(witness);
        Ok(())
    }

    pub(super) fn inspect_checkout(&self, cmd: &Command) -> Result<bool, Error> {
        let (Some(witness), Some(expected)) = (self.probe.as_ref(), cmd.expected_revision) else {
            return Ok(false);
        };
        if cmd.action != "profile.preflight" || cmd.mission_id.is_some() || cmd.generation.is_some()
        {
            return Ok(false);
        }
        let Ok(selected) = serde_json::from_value::<Selection>(cmd.payload.clone()) else {
            return Ok(false);
        };
        if !witness.live_for(&self.id, &selected)
            || !self.store.fresh_request(OWNER, &cmd.request_id, expected)?
        {
            return Ok(false);
        }
        let snapshot = self.store.read::<Project>()?;
        Ok(snapshot.revision == expected
            && snapshot
                .state
                .profiles
                .detail(&selected.profile_id, selected.profile_version)
                .is_ok()
            && witness.verify_checkout())
    }

    pub fn clear_diagnostic(&mut self) {
        if let Some(binding) = self.probe.take() {
            self.clients.detach(&binding.binding);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    profile_id: String,
    profile_version: u64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(transparent)]
pub(super) struct Checks(BTreeMap<String, Check>);

/// Carry no body, grant resource, checkout, model usage or transport identity
/// into the result. Even a historic success cannot enable Start or reauthorise.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    version: u64,
    checked_revision: u64,
    ready: bool,
    scope: String,
    transport: String,
    manifest_digest: Option<String>,
    effective_grants: Option<usize>,
    loaded_skills: Option<usize>,
}
impl Checks {
    pub(super) fn row(&self, id: &str, version: u64) -> Option<PreflightRow> {
        let item = self.0.get(id).filter(|item| item.version == version)?;
        Some(PreflightRow {
            profile_id: id.into(),
            profile_version: item.version,
            checked_revision: item.checked_revision,
            decision: if item.ready {
                "ready_for_recheck"
            } else {
                "blocked"
            }
            .into(),
            scope: item.scope.clone(),
            transport: item.transport.clone(),
            manifest_digest: item.manifest_digest.clone(),
            effective_grants: item.effective_grants,
            loaded_skills: item.loaded_skills,
        })
    }

    /// Keep only the last diagnostic per exact current profile. A duplicate,
    /// edit or archive never inherits another identity's diagnostic.
    pub(super) fn retain_current(&mut self, profiles: &dreaming_slp::ProfileService) {
        self.0
            .retain(|id, item| profiles.detail(id, item.version).is_ok());
    }
}

pub(super) fn record(
    snap: &mut Snapshot<Project>,
    project: &str,
    payload: Value,
    authority: Option<&DiagnosticBinding>,
    inspected: bool,
    clients: &NativeClients,
) -> Result<(), Error> {
    let selected: Selection = serde_json::from_value(payload)
        .map_err(|_| Error::Rejected("invalid preflight selection"))?;
    let (id, version) = (&selected.profile_id, selected.profile_version);
    let profile = snap.state.profiles.detail(id, version).map_err(decision)?;
    if profile.role != Role::Lead || !matches!(profile.runtime.as_str(), "codex" | "claude") {
        return Err(Error::Rejected("native Lead profile required"));
    }
    let live = authority.filter(|a| a.live_for(project, &selected));
    let held = live.filter(|a| inspected && a.checkout_live());
    let diagnostic = snap.state.profiles.preflight(
        id,
        version,
        project,
        live.map(|a| &a.context),
        held.map(|a| &a.lease),
    );
    let transport = clients.preflight(
        &profile.runtime,
        &profile.provider_instance,
        &profile.model,
        held.map(DiagnosticBinding::connection).as_ref(),
    );
    let (scope, verified) = match diagnostic {
        Err(why) => (why.code(), None),
        Ok(manifest) => match held {
            Some(a) if !a.checkout_live() => ("checkout_unbound", None),
            Some(a) if a.live_for(project, &selected) && &a.approved == manifest.pin() => {
                ("ready", Some(manifest))
            }
            Some(a) if a.live_for(project, &selected) => ("stale_manifest", None),
            _ => ("operator_unbound", None),
        },
    };
    let checked_revision = snap.revision.checked_add(1).ok_or(Error::Conflict)?;
    let item = Check {
        version,
        checked_revision,
        ready: verified.is_some() && transport.ready(),
        scope: scope.to_owned(),
        transport: transport.code().to_owned(),
        manifest_digest: verified.as_ref().map(|m| m.pin().manifest_digest.clone()),
        effective_grants: verified.as_ref().map(|m| m.snapshot().effective.len()),
        loaded_skills: verified.as_ref().map(|m| m.snapshot().skills.len()),
    };
    snap.state.checks.0.insert(id.clone(), item);
    Ok(())
}
