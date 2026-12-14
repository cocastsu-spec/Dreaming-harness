use super::*;
use dreaming_slp::checkout::mission::tracked;
use std::io::Read;

pub(super) const DENIED: &str =
    "SLP requires a native mission profile with explicit tracked file permissions.";
pub(super) type Team = BTreeMap<String, Manifest>;

pub(super) fn provider(p: &Profile) -> Result<Provider> {
    match (p.runtime.as_str(), p.provider_instance.as_str()) {
        ("codex", "codex") => Ok(Provider::Codex),
        ("claude", "claude") => {
            Err("Claude cannot bind its SLP session before delivery. Choose Codex.")
        }
        _ => Err("Choose an approved native CLI instance for this runtime."),
    }
}

pub(super) fn members<'a>(
    profiles: &'a ProfileService,
    lead_id: &str,
    version: u64,
) -> Result<Vec<(String, u64, &'a Profile)>> {
    let lead = profiles.detail(lead_id, version).map_err(|_| DENIED)?;
    if lead.role != Role::Lead {
        return Err(DENIED);
    }
    let mut members = vec![(lead_id.into(), version, lead)];
    for role in [Role::Engineer, Role::Reviewer] {
        let mut matches = profiles.rows().into_iter().filter_map(|row| {
            let p = profiles.detail(&row.id, row.version).ok()?;
            (p.role == role && p.worktree == "mission").then_some((row.id, row.version, p))
        });
        let Some(single) = matches.next() else {
            return Err("Create one mission Engineer and one mission Reviewer profile.");
        };
        if matches.next().is_some() {
            return Err("Choose a single mission profile per worker role.");
        }
        members.push(single);
    }
    let mut expected = None;
    for (_, _, p) in &members {
        provider(p)?;
        if p.worktree != "mission"
            || p.environment != "project"
            || p.supervisor_default
            || p.model.is_empty()
            || p.model.starts_with('-')
            || p.model.eq_ignore_ascii_case("default")
            || p.model.eq_ignore_ascii_case("unavailable")
            || p.model.chars().any(char::is_control)
            || p.grants.len() > 48
            || p.skills.len() > 16
        {
            return Err(DENIED);
        }
        let mut read = std::collections::BTreeSet::new();
        let mut write = std::collections::BTreeSet::new();
        for grant in &p.grants {
            let path = tracked(&grant.resource).ok_or(DENIED)?;
            match grant.capability {
                Capability::Read => {
                    read.insert(path);
                }
                Capability::Write if p.role == Role::Engineer => {
                    write.insert(path);
                }
                _ => return Err(DENIED),
            }
        }
        if p.role == Role::Engineer && p.mode == Mode::Supervised {
            return Err("Supervised writes require per-edit approval. Choose Ask with exact file grants to run.");
        }
        if read.is_empty()
            || read.len() > 24
            || expected.as_ref().is_some_and(|set| *set != read)
            || !write.is_subset(&read)
            || (p.role == Role::Engineer && write.is_empty())
        {
            return Err("Give every role matching tracked file reads and the Engineer a matching write grant.");
        }
        expected = Some(read);
    }
    Ok(members)
}

pub(super) fn context(p: &Profile, tree: &str, data: &Path) -> Result<LaunchContext> {
    let mut skills = BTreeMap::new();
    for skill in &p.skills {
        let digest = skill
            .digest
            .strip_prefix("sha256:")
            .ok_or("Invalid skill pin.")?;
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid skill pin.");
        }
        let path = data.join("skills").join(format!("{digest}.md"));
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !skill.required => continue,
            Ok(meta) if meta.is_file() && path.canonicalize().ok().as_ref() == Some(&path) => {}
            _ => return Err(
                "Pinned skill unavailable. Install its SHA-256 file in the host skills directory.",
            ),
        }
        let mut bytes = vec![];
        std::fs::File::open(path)
            .and_then(|f| f.take(65537).read_to_end(&mut bytes))
            .map_err(|_| "Pinned skill unreadable.")?;
        if bytes.len() > 65536
            || sha256(&bytes) != skill.digest
            || std::str::from_utf8(&bytes).is_err()
        {
            return Err("Skill contents do not match the pinned SHA-256 or size limit.");
        }
        skills.insert((skill.id.clone(), skill.version.clone()), bytes);
    }
    // Only the exact broker operations admitted by members() reach this point.
    // The CLI has neither a project cwd nor native tool access.
    Ok(LaunchContext {
        environment: "project".into(),
        worktree: tree.into(),
        context_id: "resolve".into(),
        provider_instance: p.provider_instance.clone(),
        runtime: p.runtime.clone(),
        model: p.model.clone(),
        reasoning: p.reasoning.clone(),
        injection: Injection::AdditionalContext,
        system: p.grants.clone(),
        operator: p.grants.clone(),
        supported: p.grants.clone(),
        enforced: p.grants.clone(),
        approvals_supported: true,
        skill_bodies: skills,
    })
}

pub(super) fn tree_id(mission: &Mission, actor: &str) -> String {
    format!(
        "slp-{}",
        &sha256(format!("{}\0{actor}", mission.id()).as_bytes())[7..]
    )
}

pub(super) fn files(
    repo: &Repository<'_>,
    head: &str,
    manifest: &Manifest,
) -> Result<BTreeMap<String, String>> {
    repo.files(head,manifest.snapshot().effective.iter().filter(|g|g.capability==Capability::Read).map(|g|g.resource.as_str()))
        .map_err(|_|"File grant must reference a tracked plain text source file without secrets, links or unsupported encoding.")
}

pub(super) fn role_key(role: Role) -> &'static str {
    match role {
        Role::Lead => "lead",
        Role::Engineer => "engineer",
        Role::Reviewer => "reviewer",
        Role::Supervisor => "supervisor",
    }
}
