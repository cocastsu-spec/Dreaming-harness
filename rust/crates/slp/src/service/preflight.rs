//! Read-only profile diagnostics. Never deserialize the host snapshot, checkout
//! or grants from a command. The owner must verify lease lifetime, exclusive
//! registration, account binding and transport independently in the same scope.
use super::{text, Error, LaunchContext, Manifest, ProfileService, Role};
use crate::{launch::skill_content, Injection, Profile};

/// Trusted canonical identifiers, not caller-controlled checkout paths.
pub struct PreflightLease {
    pub project_id: String,
    pub worktree: String,
    pub environment: String,
    pub exclusive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreflightDenial {
    ProfileUnavailable,
    StaleProfile,
    NotLead,
    UnsupportedRuntime,
    OperatorUnbound,
    CheckoutUnbound,
    CheckoutMismatch,
    UnsupportedContext,
    RuntimeMismatch,
    ModelUnavailable,
    GrantsUnenforced,
    GrantsReduced,
    MissingSkill,
    StaleSkill,
    InvalidProfile,
}

impl PreflightDenial {
    /// Deliberately omit resource names, paths, instructions and provider data.
    pub fn code(&self) -> &'static str {
        match self {
            Self::ProfileUnavailable => "profile_unavailable",
            Self::StaleProfile => "stale_profile",
            Self::NotLead => "not_lead",
            Self::UnsupportedRuntime => "unsupported_runtime",
            Self::OperatorUnbound => "operator_unbound",
            Self::CheckoutUnbound => "checkout_unbound",
            Self::CheckoutMismatch => "checkout_mismatch",
            Self::UnsupportedContext => "unsupported_context",
            Self::RuntimeMismatch => "runtime_mismatch",
            Self::ModelUnavailable => "model_unavailable",
            Self::GrantsUnenforced => "grants_unenforced",
            Self::GrantsReduced => "grants_reduced",
            Self::MissingSkill => "missing_skill",
            Self::StaleSkill => "stale_skill",
            Self::InvalidProfile => "invalid_profile",
        }
    }
}

// Match the host transport selection policy. Never normalize opaque names,
// infer a default model or trust an ambiguous label just because both agree.
fn exact_label(value: &str) -> bool {
    text(value) && value.trim() == value && !value.chars().any(char::is_control)
}

impl Profile {
    fn native_runtime(&self) -> bool {
        matches!(self.runtime.as_str(), "codex" | "claude")
    }

    fn explicit_model(&self) -> bool {
        exact_label(&self.model)
            && !self.model.starts_with('-')
            && !self.model.eq_ignore_ascii_case("default")
            && !self.model.eq_ignore_ascii_case("unavailable")
    }

    /// Keep unsupported configurations editable without pinning or delivering
    /// them merely because a matching host snapshot or old digest exists.
    pub(crate) fn native_selector(&self) -> Result<(), Error> {
        crate::require(
            self.native_runtime() && exact_label(&self.provider_instance) && self.explicit_model(),
            Error::Unsupported,
        )
    }
}

impl ProfileService {
    /// Verify one current native Lead configuration, before mission creation.
    /// A matching manifest is private input to further host checks, not a
    /// dispatch permit or a substitute for scoped launch and delivery receipts.
    pub fn preflight(
        &self,
        id: &str,
        version: u64,
        project_id: &str,
        host: Option<&LaunchContext>,
        lease: Option<&PreflightLease>,
    ) -> Result<Manifest, PreflightDenial> {
        use PreflightDenial::*;
        let p = self.detail(id, version).map_err(|e| match e {
            Error::Conflict => StaleProfile,
            _ => ProfileUnavailable,
        })?;
        if p.role != Role::Lead {
            return Err(NotLead);
        }
        if !p.native_runtime() {
            return Err(UnsupportedRuntime);
        }
        let host = host
            .filter(|h| text(&h.context_id))
            .ok_or(OperatorUnbound)?;
        if p.runtime != host.runtime
            || !exact_label(&p.provider_instance)
            || p.provider_instance != host.provider_instance
        {
            return Err(RuntimeMismatch);
        }
        if !p.explicit_model() || p.model != host.model || p.reasoning != host.reasoning {
            return Err(ModelUnavailable);
        }
        if host.injection != Injection::AdditionalContext {
            return Err(UnsupportedContext);
        }
        let lease = lease.filter(|l| l.exclusive).ok_or(CheckoutUnbound)?;
        if !text(project_id)
            || lease.project_id != project_id
            || lease.worktree == "none"
            || p.worktree != lease.worktree
            || p.environment != lease.environment
            || host.worktree != lease.worktree
            || host.environment != lease.environment
        {
            return Err(CheckoutMismatch);
        }
        // Use the launch resolver, including its exact enforced intersection and skill hashes.
        let manifest = self
            .resolve(id, version, Role::Lead, host)
            .map_err(|e| match e {
                Error::MissingSkill => MissingSkill,
                Error::Stale => StaleSkill,
                Error::Unsupported => GrantsUnenforced,
                _ => InvalidProfile,
            })?;
        let snapshot = manifest.snapshot();
        if snapshot.requested != snapshot.effective {
            return Err(GrantsReduced);
        }
        for skill in &snapshot.skills {
            let bytes = host
                .skill_bodies
                .get(&(skill.id.clone(), skill.version.clone()))
                .ok_or(MissingSkill)?;
            skill_content(bytes).map_err(|_| UnsupportedContext)?;
        }
        Ok(manifest)
    }
}
