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

/// A verified native manifest records whether a reasoning effort was requested.
/// Missing historical proof is represented by absence of the entire field.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "state", content = "effort", rename_all = "camelCase")]
enum RequestedReasoning {
    Unset,
    Selected(String),
}

/// Requested configuration of the exact saved Lead revision. The planning
/// sentinel and native settings are requests, never delivery confirmation.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunProfileView {
    pub profile_id: String,
    pub profile_version: u64,
    pub manifest_digest: String,
    pub runtime: String,
    pub provider: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    requested_reasoning: Option<RequestedReasoning>,
    pub permission_mode: String,
    /// The revision remains selectable now. False never alters historical pins.
    pub current: bool,
}

impl RunProfileView {
    /// This is read-only projection metadata: absent proof, verified unset,
    /// or the exact requested effort. The nested option is not the wire format.
    pub fn requested_reasoning(&self) -> Option<Option<&str>> {
        self.requested_reasoning.as_ref().map(|request| match request {
            RequestedReasoning::Unset => None,
            RequestedReasoning::Selected(effort) => Some(effort.as_str()),
        })
    }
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
        // Optional metadata only. A historical record that cannot prove
        // its own canonical native snapshot (including a nullable reason)
        // remains a usable Lead view under the prior pin contract. Do not
        // consult the latest profile, change the pin, or affect Stop.
        let requested_reasoning = mission
            .native_lead()
            .filter(|manifest| {
                let snapshot = manifest.snapshot();
                p.runtime != "planning"
                    && snapshot.role == Role::Lead
                    && snapshot.runtime == p.runtime
                    && snapshot.provider_instance == p.provider_instance
                    && snapshot.requested_model == p.model
                    && snapshot.effective_model == p.model
                    && snapshot.mode == p.mode
                    && snapshot.reasoning == p.reasoning
                    && snapshot.reasoning.as_ref().is_none_or(|effort| text(effort))
                    && serde_json::to_vec(&(id, version, snapshot))
                        .is_ok_and(|encoded| sha256(&encoded) == pin.manifest_digest)
            })
            .map(|manifest| match manifest.snapshot().reasoning.clone() {
                None => RequestedReasoning::Unset,
                Some(effort) => RequestedReasoning::Selected(effort),
            });
        Some(RunProfileView {
            profile_id: exact.profile_id,
            profile_version: version,
            manifest_digest: exact.manifest_digest,
            runtime: p.runtime.clone(),
            provider: p.provider_instance.clone(),
            model: p.model.clone(),
            requested_reasoning,
            permission_mode: permission_mode(p.mode).into(),
            current: self.detail(id, version).is_ok(),
        })
    }

    /// Read-only planning Lead projection memo for one immutable ProfileService
    /// snapshot. A cache hit must still match the entire verified ManifestPin.
    /// Unverified, missing and native views never populate this memo; creation
    /// of a new projection starts empty, and it cannot authorize a launch.
    pub fn lead_projection(&self) -> impl FnMut(&Mission) -> Option<RunProfileView> + '_ {
        let mut planning: BTreeMap<String, BTreeMap<u64, (ManifestPin, RunProfileView)>> =
            BTreeMap::new();
        move |mission| {
            let pin = mission.lead_pin()?;
            if let Some((verified, view)) = planning
                .get(&pin.profile_id)
                .and_then(|versions| versions.get(&pin.profile_version))
            {
                return (verified == pin).then(|| view.clone());
            }
            let view = self.lead_view(mission)?;
            if view.runtime == "planning" {
                planning
                    .entry(pin.profile_id.clone())
                    .or_default()
                    .insert(pin.profile_version, (pin.clone(), view.clone()));
            }
            Some(view)
        }
    }
}
