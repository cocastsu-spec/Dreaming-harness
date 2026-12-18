#![forbid(unsafe_code)]
//! Offline status projection for L3-043. This is not an authority, transport,
//! credential store, or implementation of Settings.

use std::num::NonZeroU64;

/// Opaque host-assigned identities. A consumer must not accept values from a
/// paired browser or connector as proof of authorization.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    project: NonZeroU64,
    tab: NonZeroU64,
    server: NonZeroU64,
    generation: NonZeroU64,
}

impl Scope {
    pub fn new(project: u64, tab: u64, server: u64, generation: u64) -> Option<Self> {
        Some(Self {
            project: NonZeroU64::new(project)?,
            tab: NonZeroU64::new(tab)?,
            server: NonZeroU64::new(server)?,
            generation: NonZeroU64::new(generation)?,
        })
    }
}

#[derive(Clone, Copy)]
pub enum AccessState {
    Allowed,
    Denied,
    Revoked,
    Unknown,
}

/// Readback from a future trusted policy owner, never a grant decision here.
#[derive(Clone, Copy)]
pub struct PolicyReadback {
    pub scope: Scope,
    pub state: AccessState,
}

/// Upstream classification only: no credential, address, argv, diagnostic
/// string, config path, or tool payload can be carried to this boundary.
#[derive(Clone, Copy)]
pub enum Connectivity {
    Offline,
    Connecting,
    Ready,
    Failed,
    Unsupported,
}

#[derive(Clone, Copy)]
pub struct Observation {
    pub scope: Scope,
    pub state: Connectivity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibleStatus {
    Denied,
    Revoked,
    Unknown,
    Offline,
    Connecting,
    Ready,
    Failed,
    Unsupported,
}

impl VisibleStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Denied => "Access denied",
            Self::Revoked => "Access revoked",
            Self::Unknown => "Status unknown",
            Self::Offline => "Offline",
            Self::Connecting => "Connecting",
            Self::Ready => "Ready",
            Self::Failed => "Connection failed",
            Self::Unsupported => "Unsupported connection",
        }
    }
}

/// Reads only a supplied snapshot. No polling, automatic retries, activation,
/// or fallback to a different scope. For live use a trusted owner would have
/// to supply a fresh, atomic policy and observation pair at render time.
pub fn inspect(
    current: Scope,
    policy: Option<PolicyReadback>,
    observation: Option<Observation>,
) -> VisibleStatus {
    let Some(policy) = policy.filter(|p| p.scope == current) else {
        return VisibleStatus::Unknown;
    };
    match policy.state {
        AccessState::Denied => return VisibleStatus::Denied,
        AccessState::Revoked => return VisibleStatus::Revoked,
        AccessState::Unknown => return VisibleStatus::Unknown,
        AccessState::Allowed => {}
    }
    let Some(observation) = observation.filter(|o| o.scope == current) else {
        return VisibleStatus::Unknown;
    };
    match observation.state {
        Connectivity::Offline => VisibleStatus::Offline,
        Connectivity::Connecting => VisibleStatus::Connecting,
        Connectivity::Ready => VisibleStatus::Ready,
        Connectivity::Failed => VisibleStatus::Failed,
        Connectivity::Unsupported => VisibleStatus::Unsupported,
    }
}
