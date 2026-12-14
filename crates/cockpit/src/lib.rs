//! Read-only Cockpit adapter. Each instance owns its own cache and credential slot.
//! A catalog answers what the router advertises, never what a native CLI can launch.

use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

mod feed;
#[cfg(feature = "https")]
pub mod https;
mod view;
mod wire;
pub use feed::{RouterFeed, RouterReader};
pub use view::{ActiveModel, ReadGrant, RouterView, ViewStatus};

/// Opaque handle from the server's credential store. Never serialized to clients.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CredentialSlot(pub NonZeroU64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Connection,
    Models,
    Quota,
    WeeklyUsage,
}

impl Resource {
    pub fn path(self) -> &'static str {
        match self {
            Self::Connection => "/v1/cockpit/connection",
            Self::Models => "/v1/models",
            Self::Quota => "/v1/cockpit/quota",
            Self::WeeklyUsage => "/v1/cockpit/usage?range=week",
        }
    }
}

pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// A host-bounded, authenticated GET on one configured and approved router.
/// Stream at most MAX_BODY_BYTES; never forward credentials on redirects.
/// Only the host resolves the slot. No arbitrary URL, account ID or session API.
pub trait Transport {
    fn get(
        &mut self,
        credential: CredentialSlot,
        resource: Resource,
    ) -> Result<(u16, Vec<u8>), Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    InvalidConfiguration,
    ServiceChanged,
    Offline,
    Unauthorized,
    Forbidden,
    Unsupported,
    Incompatible,
    Disabled,
    QuotaExhausted,
    RateLimited,
    Stale,
    ModelUnavailable,
    RuntimeUnavailable,
    UnsupportedReasoning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub display_name: Option<String>,
    pub owned_by: Option<String>,
    pub capabilities: Vec<String>,
    pub reasoning_efforts: Vec<String>,
    pub context_length: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub remaining_percent: Option<u64>,
    pub capacity_percent: Option<u64>,
    /// Basis points relative to THIS window's capacity, not the face value of the pool.
    pub remaining_basis_points: Option<u16>,
}

impl Window {
    fn new(remaining: Option<u64>, capacity: Option<u64>) -> Self {
        let remaining_basis_points = remaining
            .zip(capacity)
            .filter(|(n, d)| *d > 0 && n <= d)
            .map(|(n, d)| (u128::from(n) * 10_000 / u128::from(d)) as u16);
        Self {
            remaining_percent: remaining,
            capacity_percent: capacity,
            remaining_basis_points,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    pub scope: &'static str,
    pub account_count: Option<u64>,
    pub missing_account_count: Option<u64>,
    pub available_account_count: Option<u64>,
    pub updated_at: Option<u64>,
    pub weekly: Window,
    pub five_hour: Window,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub scope: &'static str,
    pub range: &'static str,
    pub updated_at_ms: Option<u64>,
    pub request_count: Option<u64>,
    pub total_tokens: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub estimated_cost_usd: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation<T> {
    pub data: Option<T>,
    /// Unix seconds of the last successful read. Failure never moves this timestamp.
    pub observed_at: Option<u64>,
    pub stale: bool,
    pub error: Option<Error>,
}

impl<T> Observation<T> {
    fn unavailable() -> Self {
        Self {
            data: None,
            observed_at: None,
            stale: true,
            error: None,
        }
    }

    fn record(&mut self, at: u64, result: Result<T, Error>) {
        match result {
            Ok(data) => {
                *self = Self {
                    data: Some(data),
                    observed_at: Some(at),
                    stale: false,
                    error: None,
                }
            }
            Err(error) => {
                // Do not expose an old authorized response after denial or scope changes.
                if !matches!(error, Error::Offline | Error::RateLimited) {
                    *self = Self::unavailable();
                }
                self.stale = true;
                self.error = Some(error);
            }
        }
    }

    fn expire(&mut self, now: u64, ttl: u64) {
        self.stale |= self
            .observed_at
            .and_then(|at| now.checked_sub(at))
            .is_none_or(|age| age >= ttl);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouterSnapshot {
    pub instance_id: String,
    pub catalog: Observation<Vec<Model>>,
    pub quota: Observation<Quota>,
    pub usage: Observation<Usage>,
    pub refresh_at: Option<u64>,
    pub responses: bool,
}

impl RouterSnapshot {
    fn age(&mut self, now: u64, ttl: u64) {
        self.catalog.expire(now, ttl);
        self.quota.expire(now, ttl);
        self.usage.expire(now, ttl);
        // Cockpit marks a pool stale if any contributing measurement is stale;
        // updatedAt is the most recent row and cannot override an upstream stale flag.
        self.quota.stale |= self
            .quota
            .data
            .as_ref()
            .and_then(|q| q.updated_at)
            .and_then(|time| now.checked_sub(time))
            .is_none_or(|age| age > 900);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Execution {
    RouterApi,
    NativeCodex,
    NativeClaude,
}

/// Supplied by the trusted adapter registry, not the caller selecting a model.
pub struct RuntimeModel<'a> {
    pub instance_id: &'a str,
    pub execution: Execution,
    pub model_id: &'a str,
    pub reasoning_efforts: &'a [&'a str],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pin {
    pub instance_id: String,
    pub execution: Execution,
    pub requested: String,
    pub effective: String,
    pub reasoning: Option<String>,
    pub observed_at: u64,
}

pub struct Router<T> {
    transport: T,
    slot: CredentialSlot,
    ttl: u64,
    cache: RouterSnapshot,
    last_attempt: Option<u64>,
    source_stale: bool,
    service_id: Option<String>,
}

impl<T: Transport> Router<T> {
    pub fn new(
        instance_id: String,
        slot: CredentialSlot,
        ttl_seconds: u64,
        transport: T,
    ) -> Result<Self, Error> {
        if instance_id.trim().is_empty() || !(1..=86_400).contains(&ttl_seconds) {
            return Err(Error::InvalidConfiguration);
        }
        Ok(Self {
            transport,
            slot,
            ttl: ttl_seconds,
            last_attempt: None,
            source_stale: false,
            service_id: None,
            cache: RouterSnapshot {
                instance_id,
                catalog: Observation::unavailable(),
                quota: Observation::unavailable(),
                usage: Observation::unavailable(),
                refresh_at: None,
                responses: false,
            },
        })
    }

    /// Call on the host worker, outside any database transaction. One bounded pass per TTL;
    /// a failed pass is eligible for retry within 15 seconds, never a tight polling loop.
    pub fn refresh(&mut self, now: u64) -> RouterSnapshot {
        if self.last_attempt.is_some_and(|time| now >= time)
            && self.cache.refresh_at.is_some_and(|next| now < next)
        {
            return self.snapshot(now);
        }
        self.last_attempt = Some(now);
        if let Err(error) = self.refresh_once(now) {
            self.cache.catalog.record(now, Err(error));
            self.cache.quota.record(now, Err(error));
            self.cache.usage.record(now, Err(error));
        }
        let failed = [
            self.cache.catalog.error,
            self.cache.quota.error,
            self.cache.usage.error,
        ]
        .into_iter()
        .flatten()
        .any(|error| error != Error::Unsupported);
        let delay = if failed { self.ttl.min(15) } else { self.ttl };
        self.cache.refresh_at = Some(now.saturating_add(delay));
        self.snapshot(now)
    }

    fn refresh_once(&mut self, now: u64) -> Result<(), Error> {
        let mut read = |route| self.transport.get(self.slot, route).and_then(wire::body);
        let connection = read(Resource::Connection).and_then(wire::connection)?;
        // A replacement service must not inherit the previous instance's cache or pins.
        if self.service_id.get_or_insert(connection.service_id.clone()) != &connection.service_id {
            return Err(Error::ServiceChanged);
        }
        self.cache.responses = connection.responses;
        // A transient failure reading /models cannot restore revoked usage access.
        if !connection.usage {
            self.cache.usage.record(now, Err(Error::Unsupported));
        }
        if let Some(previous) = &mut self.cache.catalog.data {
            previous.retain(|model| connection.models.contains(&model.id));
        }
        let models = read(Resource::Models).and_then(|bytes| wire::models(bytes, &connection))?;
        self.cache.catalog.record(now, Ok(models));

        // Optional read permission is separate; expired authentication revokes the entire view.
        let quota = read(Resource::Quota).and_then(wire::quota);
        if matches!(quota, Err(Error::Unauthorized)) {
            return Err(Error::Unauthorized);
        }
        self.source_stale = quota.as_ref().map(|(_, stale)| *stale).unwrap_or(true);
        self.cache.quota.record(now, quota.map(|(value, _)| value));
        let usage = if connection.usage {
            read(Resource::WeeklyUsage).and_then(wire::usage)
        } else {
            Err(Error::Unsupported)
        };
        if matches!(usage, Err(Error::Unauthorized)) {
            return Err(Error::Unauthorized);
        }
        self.cache.usage.record(now, usage);
        Ok(())
    }

    pub fn snapshot(&self, now: u64) -> RouterSnapshot {
        let mut view = self.cache.clone();
        view.quota.stale |= self.source_stale;
        view.age(now, self.ttl);
        view
    }

    /// Pin by value. Refresh/removal affects later launches, never an admitted run.
    pub fn pin(
        &self,
        now: u64,
        model: &str,
        effort: Option<&str>,
        capability: &RuntimeModel<'_>,
    ) -> Result<Pin, Error> {
        self.snapshot(now).pin(model, effort, capability)
    }
}

impl RouterSnapshot {
    fn pin(
        &self,
        model: &str,
        effort: Option<&str>,
        capability: &RuntimeModel<'_>,
    ) -> Result<Pin, Error> {
        let catalog = &self.catalog;
        if let Some(error) = catalog.error {
            return Err(error);
        }
        let observed_at = catalog.observed_at.ok_or(Error::Stale)?;
        if catalog.stale {
            return Err(Error::Stale);
        }
        let advertised = catalog
            .data
            .iter()
            .flatten()
            .find(|item| item.id == model)
            .ok_or(Error::ModelUnavailable)?;
        if self.instance_id != capability.instance_id || capability.model_id != model {
            return Err(Error::RuntimeUnavailable);
        }
        if let Some(requested) = effort {
            if !advertised
                .reasoning_efforts
                .iter()
                .any(|item| item == requested)
                || !capability.reasoning_efforts.contains(&requested)
            {
                return Err(Error::UnsupportedReasoning);
            }
        }
        Ok(Pin {
            instance_id: self.instance_id.clone(),
            execution: capability.execution,
            requested: model.to_owned(),
            effective: advertised.id.clone(),
            reasoning: effort.map(str::to_owned),
            observed_at,
        })
    }
}
