//! Ordinary chat takes only a selector. The host reads the saved Profile,
//! resolves an exact capability set, and re-loads digest-pinned skill bytes
//! for every turn. Never give the browser a serialized LaunchContext.
use super::{Error, Host, Provider, Thread};
use dreaming_slp::{
    sha256, Capability, Grant, Injection, LaunchContext, LoadedSkill, ManifestPin, Mode, Profile,
    ProfileService, Role,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    id: String,
    version: u64,
}

/// Persist metadata only. 'sent' means the current turn was written to the
/// CLI, not that a model acknowledged or understood the instructions.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Pin {
    id: String,
    version: u64,
    name: String,
    manifest_digest: String,
    context_digest: String,
    injection: Injection,
    requested: BTreeSet<Grant>,
    effective: BTreeSet<Grant>,
    loaded_skills: usize,
    omitted_optional: usize,
    sent: bool,
}

impl Pin {
    fn manifest(&self) -> ManifestPin {
        ManifestPin {
            profile_id: self.id.clone(),
            profile_version: self.version,
            manifest_digest: self.manifest_digest.clone(),
        }
    }
}

/// Only expose already-visible, completed direct turn IDs. A stale or
/// unavailable index can never authorize a launch or suspend server checks.
#[cfg(feature = "desktop")]
pub(super) fn archived_turns(host: &Host, threads: &[Thread]) -> Vec<String> {
    if host.origin != crate::embedded::ORIGIN || !threads.iter().any(|t| t.profile.is_some()) {
        return Vec::new();
    }
    let Ok(service) = host.service.lock() else {
        return Vec::new();
    };
    if service.id != host.native.project {
        return Vec::new();
    }
    threads
        .iter()
        .filter(|t| {
            t.status == "completed"
                && t.mode == super::Mode::WorkspaceWrite
                && t.provider == Provider::Codex
                && t.supervisor_for.is_none()
                && t.cockpit_pin.is_none()
                && !t.turn_id.is_empty()
                && t.profile
                    .as_ref()
                    .is_some_and(|p| service.archived_profile(&p.id, p.version))
        })
        .map(|t| t.turn_id.clone())
        .collect()
}

// The local Codex workspace sandbox restricts writes, not all reads. Do
// not widen a tracked-file grant or a project-only read into this contract.
fn workspace_grants() -> BTreeSet<Grant> {
    [
        (Capability::Read, "host-readable"),
        (Capability::Write, "project"),
        (Capability::Shell, "sandbox"),
    ]
    .map(|(capability, resource)| Grant {
        capability,
        resource: resource.into(),
    })
    .into()
}

pub(crate) fn eligible(p: &Profile) -> bool {
    check_settings(p).is_ok()
}

// One policy for the list, the owner's explicit check, and every real send.
// A mismatch explains the first blocker without expanding any permission.
fn check_settings(p: &Profile) -> Result<(), Error> {
    let reason = if p.role != Role::Engineer {
        "Desktop coding uses an Engineer. Keep this profile for its original role."
    } else if p.runtime != "codex" || p.provider_instance != "codex" {
        "Desktop coding needs local Codex with provider instance codex, not a Cockpit route."
    } else if p.environment != "project" || p.worktree != "project" {
        "The environment and worktree must both be the open project."
    } else if p.mode != Mode::Ask {
        "Use Ask mode for the desktop project grant. It does not ask per command."
    } else if p.supervisor_default {
        "Automatic Supervisor attachment is not available in desktop chat."
    } else if p.skills.len() > 16 {
        "Desktop coding accepts up to 16 pinned skills."
    } else if p.grants != workspace_grants() {
        "Permissions differ from the workspace Engineer preset. Keep narrower permissions on a separate profile."
    } else if p.model.is_empty()
        || p.model.len() > 256
        || p.model.starts_with('-')
        || p.model.chars().any(char::is_control)
        || p.model.trim() != p.model
        || p.model.eq_ignore_ascii_case("default")
        || p.model.eq_ignore_ascii_case("unavailable")
    {
        "Choose an explicit local Codex model in Edit profile."
    } else if p
        .reasoning
        .as_deref()
        .is_some_and(|v| !matches!(v, "none" | "minimal" | "low" | "medium" | "high" | "xhigh"))
    {
        "Choose an available Codex reasoning level or leave it unset."
    } else {
        return Ok(());
    };
    Err(Error::Rejected(reason))
}

/// Read through the same pin and skill resolution as a new conversation.
/// Never serialize the resulting context, manifest, digests or authorities.
/// Only static, owner-facing rejection messages can leave this boundary.
pub(crate) fn diagnose(
    profiles: &ProfileService,
    data: &Path,
    selection: &Selection,
    cli_configured: bool,
) -> Result<serde_json::Value, Error> {
    let (id, version) = (&selection.id, selection.version);
    match prepare(profiles, data, "desktop-check", Some(selection), None) {
        Ok(prepared) => Ok(serde_json::json!({
            "id":id,"version":version,"status":"matched","cliConfigured":cli_configured,
            "loadedSkills":prepared.pin.loaded_skills,"omittedOptional":prepared.pin.omitted_optional
        })),
        Err(Error::Rejected(reason)) => Ok(serde_json::json!({
            "id":id,"version":version,"status":"blocked","reason":reason
        })),
        Err(error) => Err(error),
    }
}

struct Prepared {
    pin: Pin,
    model: String,
    effort: Option<String>,
    context: String,
}

const UNSUPPORTED: Error = Error::Rejected(
    "Use a local Codex workspace Engineer profile with Ask permissions. No Cockpit or model overrides.",
);

fn prepare(
    profiles: &ProfileService,
    data: &Path,
    thread: &str,
    selection: Option<&Selection>,
    previous: Option<&Pin>,
) -> Result<Prepared, Error> {
    let prior = previous.map(Pin::manifest);
    let (id, version, name, p) = match (selection, previous) {
        (Some(s), None) => {
            let p = profiles
                .detail(&s.id, s.version)
                .map_err(|_| Error::Conflict)?;
            let name = profiles
                .rows()
                .into_iter()
                .find(|r| r.id == s.id && r.version == s.version)
                .ok_or(Error::Conflict)?
                .name;
            (&s.id, s.version, name, p)
        }
        (selection, Some(pin)) => {
            if selection.is_some_and(|s| s.id != pin.id || s.version != pin.version) {
                return Err(Error::Conflict);
            }
            let p = profiles
                .pinned_project(prior.as_ref().ok_or(Error::Invalid)?)
                .map_err(|_| {
                    Error::Rejected("Pinned profile unavailable. Start a new conversation.")
                })?;
            (&pin.id, pin.version, pin.name.clone(), p)
        }
        _ => return Err(Error::Invalid),
    };
    check_settings(p)?;
    let grants = workspace_grants();
    let host = LaunchContext {
        environment: "project".into(),
        worktree: "project".into(),
        context_id: thread.into(),
        provider_instance: "codex".into(),
        runtime: "codex".into(),
        model: p.model.clone(),
        reasoning: p.reasoning.clone(),
        injection: Injection::AdditionalContext,
        system: grants.clone(),
        operator: grants.clone(),
        supported: grants.clone(),
        enforced: grants,
        // Only the explicit workspace authorization applies. There is no
        // approval path to expand it or disable the sandbox.
        approvals_supported: true,
        skill_bodies: crate::orchestration::skill_bodies(p, data).map_err(Error::Rejected)?,
    };
    let manifest = match &prior {
        Some(pin) => profiles.rebind_project(pin, &host),
        None => profiles.resolve(id, version, Role::Engineer, &host),
    }
    .map_err(|_| {
        Error::Rejected("Profile or skill pin changed. Review the profile before sending.")
    })?;
    let snapshot = manifest.snapshot();
    let mut skills = Vec::new();
    for skill in &snapshot.skills {
        let body = host
            .skill_bodies
            .get(&(skill.id.clone(), skill.version.clone()))
            .ok_or(Error::Invalid)?;
        let text = std::str::from_utf8(body).map_err(|_| Error::Invalid)?;
        if text.trim().is_empty() || text.contains('\0') {
            return Err(Error::Rejected(
                "Pinned skill is blank or contains invalid text.",
            ));
        }
        skills.push(LoadedSkill {
            id: skill.id.clone(),
            version: skill.version.clone(),
            content: text.to_owned(),
        });
    }
    let context = serde_json::to_string(&serde_json::json!({
        "prompt": p.system_prompt, "skills": skills
    }))?;
    if context.len() > 1_900_000 {
        return Err(Error::Rejected(
            "Profile context exceeds the native turn limit.",
        ));
    }
    let pin = Pin {
        id: id.clone(),
        version,
        name,
        manifest_digest: manifest.pin().manifest_digest.clone(),
        context_digest: sha256(context.as_bytes()),
        injection: snapshot.injection,
        requested: snapshot.requested.clone(),
        effective: snapshot.effective.clone(),
        loaded_skills: skills.len(),
        omitted_optional: snapshot.omitted_optional.len(),
        sent: false,
    };
    if let Some(prior) = previous {
        let mut expected = prior.clone();
        expected.sent = false;
        if expected != pin {
            return Err(Error::Conflict);
        }
    }
    Ok(Prepared {
        pin,
        model: p.model.clone(),
        effort: p.reasoning.clone(),
        context,
    })
}

pub(super) fn bind(
    host: &Host,
    t: &mut Thread,
    selection: Option<&Selection>,
    writable: bool,
    prompt: &str,
) -> Result<String, Error> {
    if selection.is_none() && t.profile.is_none() {
        return Ok(prompt.into());
    }
    if !writable
        || t.provider != Provider::Codex
        || t.cockpit_pin.is_some()
        || t.supervisor_for.is_some()
        || (t.profile.is_none() && (t.session.is_some() || t.model.is_some() || t.effort.is_some()))
    {
        return Err(UNSUPPORTED);
    }
    let profiles = host
        .service
        .lock()
        .map_err(|_| Error::Invalid)?
        .chat_profiles()?;
    let prepared = prepare(
        &profiles,
        &host.native.scratch,
        &t.id,
        selection,
        t.profile.as_ref(),
    )?;
    if t.profile.is_some()
        && (t.model.as_ref() != Some(&prepared.model) || t.effort != prepared.effort)
    {
        return Err(Error::Conflict);
    }
    t.model = Some(prepared.model);
    t.effort = prepared.effort;
    t.profile = Some(prepared.pin);
    Ok(format!("Additional context (owner profile instructions and pinned skills):\n{}\nUser request:\n{prompt}", prepared.context))
}

pub(super) fn revalidate(host: &Host, t: &Thread) -> Result<(), Error> {
    if let Some(pin) = &t.profile {
        if t.provider != Provider::Codex
            || t.cockpit_pin.is_some()
            || t.supervisor_for.is_some()
            || !matches!(t.mode, super::Mode::WorkspaceWrite)
        {
            return Err(UNSUPPORTED);
        }
        let profiles = host
            .service
            .lock()
            .map_err(|_| Error::Invalid)?
            .chat_profiles()?;
        let current = prepare(&profiles, &host.native.scratch, &t.id, None, Some(pin))?;
        if pin.sent || t.model.as_ref() != Some(&current.model) || t.effort != current.effort {
            return Err(Error::Conflict);
        }
    }
    Ok(())
}

pub(super) fn sent(t: &mut Thread) {
    if let Some(pin) = &mut t.profile {
        pin.sent = true;
    }
}

#[cfg(test)]
mod tests;
