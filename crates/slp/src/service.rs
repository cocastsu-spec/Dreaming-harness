//! Owner-only profile commands. The host authenticates the user and does revision CAS
//! on the containing workspace transaction, in addition to this per-profile check.
use crate::{
    require, sha256, text, Error, LaunchContext, Manifest, ManifestPin, Mode, Profile, Profiles,
    Role,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

mod preflight;
mod selection;
pub use preflight::{PreflightDenial, PreflightLease};
pub use selection::{Eligibility, RunProfileView};

fn permission_mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Supervised => "supervised",
        Mode::Ask => "ask",
        Mode::FullAccess => "full_access",
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileService {
    pub(super) profiles: Profiles,
    names: BTreeMap<String, String>,
}

pub const LOCAL_PLANNING: &str = "local-planning";
pub const LOCAL_SUPERVISOR: &str = "local-supervisor";

impl Default for ProfileService {
    fn default() -> Self {
        let mut profiles = Profiles::default();
        profiles
            .save(
                LOCAL_PLANNING,
                0,
                Profile {
                    role: Role::Lead,
                    provider_instance: "local".into(),
                    runtime: "planning".into(),
                    model: "unavailable".into(),
                    reasoning: None,
                    system_prompt: "Plan only. No provider or tool execution.".into(),
                    skills: vec![],
                    mode: Mode::Supervised,
                    grants: Default::default(),
                    environment: "project".into(),
                    worktree: "none".into(),
                    supervisor_default: false,
                },
            )
            .expect("valid local planning template");
        let mut supervisor = profiles
            .current(LOCAL_PLANNING)
            .expect("template")
            .1
            .clone();
        supervisor.role = Role::Supervisor;
        supervisor.system_prompt = "Advisory only. No provider or tool execution.".into();
        profiles
            .save(LOCAL_SUPERVISOR, 0, supervisor)
            .expect("valid local advisory template");
        Self {
            profiles,
            names: BTreeMap::from([
                (
                    LOCAL_PLANNING.into(),
                    "Local planning (no native execution)".into(),
                ),
                (
                    LOCAL_SUPERVISOR.into(),
                    "Local advisory (no native execution)".into(),
                ),
            ]),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub version: u64,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub permission_mode: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Edit {
    id: String,
    name: String,
    profile_version: u64,
    profile: Profile,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Duplicate {
    id: String,
    name: String,
    destination: String,
    profile_version: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Archive {
    id: String,
    profile_version: u64,
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|_| Error::Invalid)
}

impl ProfileService {
    /// Host-only archive evidence, independent of the current selectable rows.
    /// An absent selector is never evidence of archival. Versions start at 1
    /// and archived IDs cannot be reused.
    pub fn archived_versions(&self) -> BTreeMap<String, u64> {
        self.profiles.archived_versions()
    }

    /// Safe index for the selector. No instruction bodies or grant resources.
    pub fn rows(&self) -> Vec<ProfileSummary> {
        self.names
            .iter()
            .filter_map(|(id, name)| {
                let (version, p) = self.profiles.current(id)?;
                Some(ProfileSummary {
                    id: id.clone(),
                    name: name.clone(),
                    version,
                    provider: p.provider_instance.clone(),
                    role: match p.role {
                        Role::Lead => "lead",
                        Role::Engineer => "engineer",
                        Role::Supervisor => "supervisor",
                        Role::Reviewer => "reviewer",
                    }
                    .into(),
                    model: p.model.clone(),
                    permission_mode: permission_mode(p.mode).into(),
                })
            })
            .collect()
    }
    pub fn current_worktree_claims(&self) -> impl Iterator<Item = &str> {
        self.profiles.current_worktree_claims()
    }

    /// Only an authenticated owner editing the current version may read the body.
    pub fn detail(&self, id: &str, version: u64) -> Result<&Profile, Error> {
        let (current, p) = self.profiles.current(id).ok_or(Error::Unavailable)?;
        require(current == version, Error::Conflict)?;
        Ok(p)
    }
    pub fn apply(&mut self, action: &str, payload: Value) -> Result<(), Error> {
        match action {
            "profile.create" | "profile.edit" => {
                let Edit {
                    id,
                    name,
                    profile_version,
                    profile,
                } = decode(payload)?;
                require(
                    text(&name) && (action == "profile.create") == (profile_version == 0),
                    Error::Invalid,
                )?;
                self.profiles.save(&id, profile_version, profile)?;
                self.names.insert(id, name);
            }
            "profile.duplicate" => {
                let Duplicate {
                    id,
                    name,
                    destination,
                    profile_version,
                } = decode(payload)?;
                require(text(&name), Error::Invalid)?;
                self.detail(&id, profile_version)?;
                self.profiles.duplicate(&id, &destination)?;
                self.names.insert(destination, name);
            }
            "profile.archive" => {
                let Archive {
                    id,
                    profile_version,
                } = decode(payload)?;
                self.profiles.archive(&id, profile_version)?;
                self.names.remove(&id);
            }
            _ => return Err(Error::Unsupported),
        }
        Ok(())
    }

    /// Planning-only pin. This is NOT evidence of a provider or a tool grant.
    /// Its domain-separated digest cannot be used by prepare_launch.
    pub fn pin(&self, id: &str, version: u64) -> Result<ManifestPin, Error> {
        self.pin_local(id, version, Role::Lead)
    }
    /// Advisory local identity for an authorized chat attachment; grants nothing.
    pub fn pin_supervisor(&self, id: &str, version: u64) -> Result<ManifestPin, Error> {
        self.pin_local(id, version, Role::Supervisor)
    }
    fn pin_local(&self, id: &str, version: u64, role: Role) -> Result<ManifestPin, Error> {
        Self::local_pin_for(id, version, role, self.detail(id, version)?)
    }

    fn check_local(role: Role, p: &Profile) -> Result<(), Error> {
        require(p.role == role, Error::Denied)?;
        require(
            p.runtime == "planning"
                && p.provider_instance == "local"
                && p.model == "unavailable"
                && p.reasoning.is_none()
                && p.mode == Mode::Supervised
                && p.grants.is_empty()
                && p.skills.is_empty()
                && p.worktree == "none"
                && p.environment == "project"
                && !p.supervisor_default,
            Error::Unsupported,
        )
    }

    fn local_pin_for(
        id: &str,
        version: u64,
        role: Role,
        p: &Profile,
    ) -> Result<ManifestPin, Error> {
        Self::check_local(role, p)?;
        let encoded = serde_json::to_vec(&("dreaming:planning:v1", id, version, p))
            .map_err(|_| Error::Invalid)?;
        Ok(ManifestPin {
            profile_id: id.into(),
            profile_version: version,
            manifest_digest: sha256(&encoded),
        })
    }

    /// A new native run can only start from a current profile. Host is an independently
    /// established capability/environment snapshot, never part of a GUI command.
    pub fn resolve(
        &self,
        id: &str,
        version: u64,
        role: Role,
        host: &LaunchContext,
    ) -> Result<Manifest, Error> {
        let p = self.detail(id, version)?;
        require(p.role == role, Error::Denied)?;
        p.native_selector()?;
        self.profiles.resolve(id, host)
    }
}

impl ProfileService {
    /// Resume only an existing, host-stored direct project pin. Edits create a
    /// new revision for future conversations; archiving revokes all sends.
    pub fn pinned_project(&self, pin: &ManifestPin) -> Result<&Profile, Error> {
        self.profiles
            .current(&pin.profile_id)
            .ok_or(Error::Denied)?;
        let p = self
            .profiles
            .revision(&pin.profile_id, pin.profile_version)
            .ok_or(Error::Unavailable)?;
        require(
            p.worktree == "project" && p.environment == "project",
            Error::Denied,
        )?;
        p.native_selector()?;
        Ok(p)
    }

    pub fn rebind_project(
        &self,
        pin: &ManifestPin,
        host: &LaunchContext,
    ) -> Result<Manifest, Error> {
        self.pinned_project(pin)?;
        let manifest = self
            .profiles
            .resolve_version(&pin.profile_id, pin.profile_version, host)?;
        require(manifest.pin() == pin, Error::Stale)?;
        Ok(manifest)
    }

    /// Mission snapshots survive ordinary edits. Archiving revokes future sends.
    pub fn mission_profile(&self, pin: &ManifestPin) -> Result<&Profile, Error> {
        let id = &pin.profile_id;
        self.profiles.current(id).ok_or(Error::Denied)?;
        let p = self
            .profiles
            .revision(id, pin.profile_version)
            .ok_or(Error::Unavailable)?;
        require(p.worktree == "mission", Error::Denied)?;
        p.native_selector()?;
        Ok(p)
    }

    /// A template can allocate another host-generated checkout. Nothing else in
    /// the admitted role, model, skills or effective grants may change.
    pub fn resolve_role_tree(
        &self,
        seed: &Manifest,
        host: &LaunchContext,
    ) -> Result<Manifest, Error> {
        let pin = seed.pin();
        self.mission_profile(pin)?;
        let result = self
            .profiles
            .resolve_version(&pin.profile_id, pin.profile_version, host)?;
        let mut expected = seed.snapshot().clone();
        expected.worktree.clone_from(&host.worktree);
        require(result.snapshot() == &expected, Error::Stale)?;
        Ok(result)
    }
}
