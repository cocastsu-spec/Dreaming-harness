//! Workspace projection for the authorized owner. No I/O, provider launch,
//! credential resolution, scheduling or changes to the active run occur here.
use crate::{
    CredentialSlot, Error, Execution, Pin, Router, RouterSnapshot, RuntimeModel, Transport,
};
use serde::Serialize;

/// Re-resolve from host authority on every read. Never deserialize a browser
/// grant. The host must invalidate a grant on revocation or credential rotation.
pub struct ReadGrant<'a> {
    pub owner_id: &'a str,
    pub project_id: &'a str,
    pub instance_id: &'a str,
    pub slot: CredentialSlot,
    /// Exclusive Unix seconds, not the router's data refresh interval.
    pub expires_at: u64,
}

/// The host selects the current run from authorization-scoped run storage.
/// Keep its original identity alongside the immutable pin, not the latest catalog.
pub struct ActiveModel<'a> {
    pub owner_id: &'a str,
    pub project_id: &'a str,
    pub slot: CredentialSlot,
    pub pin: &'a Pin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewStatus {
    Unconfigured,
    Pending,
    Available,
    Partial,
    Offline,
    Stale,
    AuthorizationRequired,
    Forbidden,
    ServiceChanged,
    Disabled,
    QuotaExhausted,
    RateLimited,
    Incompatible,
    Unsupported,
}

impl ViewStatus {
    fn from_snapshot(view: &RouterSnapshot) -> Self {
        match view.catalog.error {
            Some(Error::Unauthorized) => Self::AuthorizationRequired,
            Some(Error::Forbidden) => Self::Forbidden,
            Some(Error::ServiceChanged) => Self::ServiceChanged,
            Some(Error::Disabled) => Self::Disabled,
            Some(Error::QuotaExhausted) => Self::QuotaExhausted,
            Some(Error::Offline) => Self::Offline,
            Some(Error::RateLimited) => Self::RateLimited,
            Some(Error::Unsupported) => Self::Unsupported,
            Some(Error::Stale) => Self::Stale,
            Some(_) => Self::Incompatible,
            None if view.catalog.data.is_none() => Self::Pending,
            None if view.catalog.stale => Self::Stale,
            None if view.quota.stale || view.usage.stale => Self::Partial,
            None => Self::Available,
        }
    }
}

/// Versioned Cockpit projection for Workspace.router. Only an admitted view
/// carries data. The source is a protocol identifier, not proof of a live service.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouterView {
    schema_version: u8,
    source: &'static str,
    status: ViewStatus,
    #[serde(flatten)]
    snapshot: Option<RouterSnapshot>,
    pin: Option<Pin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution: Option<Execution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    launch_error: Option<Error>,
    /// Maximum remaining display time at host readback. Not authority; the
    /// host rechecks every send. No endpoint, slot or credential on the wire.
    #[serde(skip_serializing_if = "Option::is_none")]
    display_for_ms: Option<u64>,
}

impl ActiveModel<'_> {
    pub(crate) fn matches(
        &self,
        owner: &str,
        project: &str,
        instance: &str,
        slot: CredentialSlot,
    ) -> bool {
        self.owner_id == owner
            && self.project_id == project
            && self.slot == slot
            && self.pin.instance_id == instance
    }
}
impl RouterView {
    pub fn authorization_required() -> Self {
        Self {
            status: ViewStatus::AuthorizationRequired,
            ..Self::unconfigured()
        }
    }
    pub(crate) fn age(&mut self, now: u64, ttl: u64, remaining_ms: u64) {
        if let Some(snapshot) = self.snapshot.as_mut() {
            snapshot.age(now, ttl);
            self.status = ViewStatus::from_snapshot(snapshot);
            // Unix 'now' has second precision. Subtract one full second
            // rather than letting an observation survive the next read.
            let until = |at: u64| {
                at.saturating_sub(now.saturating_add(1))
                    .saturating_mul(1000)
            };
            let mut bound = remaining_ms.min(3_600_000);
            if let Some(next) = snapshot.refresh_at {
                bound = bound.min(until(next));
            }
            if !snapshot.quota.stale {
                if let Some(updated) = snapshot.quota.data.as_ref().and_then(|q| q.updated_at) {
                    bound = bound.min(until(updated.saturating_add(901)));
                }
            }
            self.display_for_ms = Some(bound);
        }
    }

    pub fn unconfigured() -> Self {
        Self {
            schema_version: 1,
            source: "cockpit-tools",
            status: ViewStatus::Unconfigured,
            snapshot: None,
            pin: None,
            execution: None,
            launch_error: None,
            display_for_ms: None,
        }
    }

    /// A host grant and a Responses-capable deployment are both required.
    /// Unknown or expired pool observations never authorize a turn.
    pub fn with_codex_grant(mut self, enabled: bool) -> Self {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return self;
        };
        let available = (|| {
            if let Some(err) = snapshot.catalog.error.or(snapshot.quota.error) {
                return Err(err);
            }
            if !enabled || !snapshot.responses {
                return Err(Error::RuntimeUnavailable);
            }
            if snapshot.catalog.stale || snapshot.quota.stale {
                return Err(Error::Stale);
            }
            let quota = snapshot.quota.data.as_ref().ok_or(Error::Stale)?;
            if quota.available_account_count == Some(0)
                || [&quota.weekly, &quota.five_hour].iter().any(|w| {
                    w.remaining_percent == Some(0) && w.capacity_percent.is_some_and(|n| n > 0)
                })
            {
                return Err(Error::QuotaExhausted);
            }
            if quota.available_account_count.is_none()
                || [&quota.weekly, &quota.five_hour]
                    .iter()
                    .all(|w| w.remaining_basis_points.is_none())
            {
                return Err(Error::Stale);
            }
            Ok(Execution::NativeCodex)
        })();
        self.execution = available.ok();
        self.launch_error = available.err();
        if self.launch_error == Some(Error::QuotaExhausted) {
            self.status = ViewStatus::QuotaExhausted;
        }
        self
    }

    pub fn codex_pin(
        &self,
        instance: &str,
        model: &str,
        effort: Option<&str>,
    ) -> Result<Pin, Error> {
        let snapshot = self.snapshot.as_ref().ok_or(Error::Unauthorized)?;
        if self.execution != Some(Execution::NativeCodex) {
            return Err(self.launch_error.unwrap_or(Error::RuntimeUnavailable));
        }
        let capability = RuntimeModel {
            instance_id: instance,
            model_id: model,
            execution: Execution::NativeCodex,
            reasoning_efforts: &["none", "minimal", "low", "medium", "high", "xhigh"],
        };
        let pin = snapshot.pin(model, effort, &capability)?;
        let entry = snapshot
            .catalog
            .data
            .iter()
            .flatten()
            .find(|m| m.id == model)
            .ok_or(Error::ModelUnavailable)?;
        if !["completion", "tools"]
            .iter()
            .all(|cap| entry.capabilities.iter().any(|c| c == cap))
        {
            return Err(Error::RuntimeUnavailable);
        }
        Ok(pin)
    }

    /// Reads a point-in-time snapshot, never polling while building the workspace.
    /// Caller and project come from the authenticated request context. On error
    /// return access denied; do not substitute another router or a previous view.
    pub fn for_actor(
        caller: &str,
        project: &str,
        grant: &ReadGrant<'_>,
        router: &Router<impl Transport>,
        active: Option<ActiveModel<'_>>,
        now: u64,
    ) -> Result<Self, Error> {
        if caller.trim().is_empty()
            || project.trim().is_empty()
            || grant.owner_id != caller
            || grant.project_id != project
            || grant.slot != router.slot
            || grant.instance_id != router.cache.instance_id
            || grant.expires_at <= now
            || active
                .as_ref()
                .is_some_and(|run| !run.matches(caller, project, grant.instance_id, router.slot))
        {
            return Err(Error::Forbidden);
        }
        let snapshot = router.snapshot(now);
        let status = ViewStatus::from_snapshot(&snapshot);
        // A denial or changed service clears the authorized observation. Later
        // transport failures cannot restore that authorization; a successful read can.
        // The active run stays pinned even when its model disappears from a fresh list.
        let pin = snapshot
            .catalog
            .observed_at
            .and_then(|_| active.map(|run| run.pin.clone()));
        Ok(Self {
            status,
            snapshot: Some(snapshot),
            pin,
            ..Self::unconfigured()
        })
    }
}
