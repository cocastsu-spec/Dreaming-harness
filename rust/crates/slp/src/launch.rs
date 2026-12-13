//! A single transport boundary. Only the host may bind session identity, scope and
//! enforcement. No command accepts a LaunchPayload, receipt or LaunchContext.
use crate::{
    require, sha256, text, Error, Injection, LaunchContext, ManifestPin, ProfileService, Role,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchScope {
    pub actor: String,
    pub role: Role,
    /// Ordinary chat Supervisors have a thread, not a synthetic Mission.
    pub mission_id: Option<String>,
    pub provider: String,
    pub instance_id: String,
    pub thread_id: String,
    pub session_id: String,
    pub generation: u64,
    pub context_epoch: u64,
    pub model: String,
    pub injection: Injection,
}
impl LaunchScope {
    pub fn context_id(&self) -> String {
        sha256(&serde_json::to_vec(self).expect("string and integer identity fields"))
    }
}

#[derive(Serialize)]
pub struct LoadedSkill {
    pub id: String,
    pub version: String,
    pub content: String,
}

/// Non-serializable, not Debug: keep the content out of events, logs and argv.
pub struct LaunchPayload {
    scope: LaunchScope,
    pin: ManifestPin,
    prompt: String,
    skills: Vec<LoadedSkill>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LaunchReceipt {
    pub scope: LaunchScope,
    pub pin: ManifestPin,
    pub context_digest: String,
    pub prompt_digest: String,
    pub skill_digests: BTreeMap<String, String>,
    pub provider_acknowledged: Option<bool>,
}

impl LaunchPayload {
    pub fn scope(&self) -> &LaunchScope {
        &self.scope
    }
    pub fn pin(&self) -> &ManifestPin {
        &self.pin
    }
    pub fn prompt(&self) -> &str {
        &self.prompt
    }
    pub fn skills(&self) -> &[LoadedSkill] {
        &self.skills
    }
    /// Preserve instruction and named skills exactly, even with embedded delimiters.
    pub fn additional_context(&self) -> Result<String, Error> {
        require(
            self.scope.injection == Injection::AdditionalContext,
            Error::Unsupported,
        )?;
        #[derive(Serialize)]
        struct Context<'a> {
            prompt: &'a str,
            skills: &'a [LoadedSkill],
        }
        serde_json::to_string(&Context {
            prompt: self.prompt(),
            skills: self.skills(),
        })
        .map_err(|_| Error::Invalid)
    }
    /// Call only on transport-confirmed write of sent_context. A receipt records
    /// delivery, including explicit rejection or unknown acknowledgment, not cognition.
    pub fn receipt(
        &self,
        sent_context: &str,
        provider_acknowledged: Option<bool>,
    ) -> Result<LaunchReceipt, Error> {
        require(sent_context == self.additional_context()?, Error::Stale)?;
        Ok(LaunchReceipt {
            scope: self.scope.clone(),
            pin: self.pin.clone(),
            context_digest: sha256(sent_context.as_bytes()),
            prompt_digest: sha256(self.prompt.as_bytes()),
            skill_digests: self
                .skills
                .iter()
                .map(|s| (s.id.clone(), sha256(s.content.as_bytes())))
                .collect(),
            provider_acknowledged,
        })
    }
    /// Recompute this payload from a live host snapshot before every continuation.
    /// New session/context identities require redelivery, even if the model is unchanged.
    pub fn check_continuation(&self, previous: &LaunchReceipt) -> Result<(), Error> {
        require(
            previous.provider_acknowledged != Some(false)
                && *previous
                    == self.receipt(&self.additional_context()?, previous.provider_acknowledged)?,
            Error::MissingReceipt,
        )
    }
}

pub(crate) fn skill_content(body: &[u8]) -> Result<&str, Error> {
    let content = std::str::from_utf8(body).map_err(|_| Error::Unsupported)?;
    require(
        !content.trim().is_empty() && !content.contains('\0'),
        Error::Invalid,
    )?;
    Ok(content)
}

impl ProfileService {
    /// Used only for a previously pinned intent from trusted storage. A new launch
    /// must resolve the current revision first. Old runs never read the latest body.
    pub fn prepare_launch(
        &self,
        pin: &ManifestPin,
        scope: LaunchScope,
        host: &LaunchContext,
    ) -> Result<LaunchPayload, Error> {
        require(
            [
                &scope.actor,
                &scope.thread_id,
                &scope.session_id,
                &scope.provider,
                &scope.instance_id,
            ]
            .into_iter()
            .all(|s| text(s))
                && match scope.mission_id.as_deref() {
                    Some(mission) => text(mission),
                    None => scope.role == Role::Supervisor,
                }
                && scope.generation > 0,
            Error::Invalid,
        )?;
        require(
            scope.injection == Injection::AdditionalContext,
            Error::Unsupported,
        )?;
        require(
            scope.context_id() == host.context_id
                && scope.provider == host.runtime
                && scope.instance_id == host.provider_instance
                && scope.model == host.model
                && scope.injection == host.injection,
            Error::Denied,
        )?;
        let profile = self
            .profiles
            .revision(&pin.profile_id, pin.profile_version)
            .ok_or(Error::Unavailable)?;
        require(scope.role == profile.role, Error::Denied)?;
        require(
            profile.runtime != "planning" && profile.model != "unavailable",
            Error::Unsupported,
        )?;
        let current = self
            .profiles
            .resolve_version(&pin.profile_id, pin.profile_version, host)?;
        require(current.pin() == pin, Error::Stale)?;
        let mut skills = Vec::new();
        for s in &current.snapshot().skills {
            let body = host
                .skill_bodies
                .get(&(s.id.clone(), s.version.clone()))
                .ok_or(Error::MissingSkill)?;
            let content = skill_content(body)?;
            skills.push(LoadedSkill {
                id: s.id.clone(),
                version: s.version.clone(),
                content: content.to_owned(),
            });
        }
        Ok(LaunchPayload {
            scope,
            pin: pin.clone(),
            prompt: profile.system_prompt.clone(),
            skills,
        })
    }
}
