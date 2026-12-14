//! Read-only owner projections for the planning-only host. These types cannot
//! authorize a launch. Commands still check workspace revision and use pin().
use super::*;
use crate::Mission;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Eligibility {
    pub can_start: bool,
    pub reason: String,
    pub runtime: String,
    pub requested_grants: usize,
    pub requested_skills: usize,
}

/// Requested configuration of an exact, verified local planning revision.
/// Its only effective capability is storing a plan request. The model field
/// is the requested sentinel, never a native model or delivery confirmation.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunProfileView {
    pub profile_id: String,
    pub profile_version: u64,
    pub manifest_digest: String,
    pub runtime: String,
    pub provider: String,
    pub model: String,
    pub permission_mode: String,
    /// The revision remains selectable now. False never alters historical pins.
    pub current: bool,
}

impl ProfileService {
    /// Start eligibility, not Supervisor attachment or provider readiness.
    pub fn eligibility(&self, id: &str, version: u64) -> Eligibility {
        let Ok(p) = self.detail(id, version) else {
            return Eligibility {
                can_start: false,
                reason: "unavailable".into(),
                runtime: String::new(),
                requested_grants: 0,
                requested_skills: 0,
            };
        };
        let check = Self::check_local(Role::Lead, p);
        let reason = match check {
            Ok(()) => "planning_only",
            Err(Error::Denied) => "not_lead",
            Err(_) if p.runtime != "planning" => "native_unbound",
            Err(_) => "unsupported_planning",
        };
        Eligibility {
            can_start: check.is_ok(),
            reason: reason.into(),
            runtime: p.runtime.clone(),
            requested_grants: p.grants.len(),
            requested_skills: p.skills.len(),
        }
    }

    /// Resolve the saved revision, never the latest profile or name. A missing
    /// or unsupported snapshot does not disable Stop, or fall back to a default.
    pub fn lead_view(&self, mission: &Mission) -> Option<RunProfileView> {
        let pin = mission.lead_pin()?;
        let id = &pin.profile_id;
        let version = pin.profile_version;
        let p = self.profiles.revision(id, version)?;
        let exact = if p.runtime == "planning" {
            Self::local_pin_for(id, version, Role::Lead, p).ok()?
        } else {
            if mission.native_lead()?.pin() != pin
                || p.role != Role::Lead
                || p.native_selector().is_err()
            {
                return None;
            }
            pin.clone()
        };
        if &exact != pin {
            return None;
        }
        Some(RunProfileView {
            profile_id: exact.profile_id,
            profile_version: version,
            manifest_digest: exact.manifest_digest,
            runtime: p.runtime.clone(),
            provider: p.provider_instance.clone(),
            model: p.model.clone(),
            permission_mode: permission_mode(p.mode).into(),
            current: self.detail(id, version).is_ok(),
        })
    }
}
