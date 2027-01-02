use super::*;
use dreaming_slp::checkout::mission::tracked;
use std::io::Read;

pub(super) const DENIED: &str =
    "SLP requires a native mission profile with explicit tracked file permissions.";
pub(super) type Team = BTreeMap<String, Manifest>;

// Keep native Mission admission in parity with Profile::native_selector
// and NativeRuntime::execute. A saved selector can be editable without
// being launchable; never trim, default, truncate or infer an effort.
const NATIVE_MODEL_SELECTOR: &str =
    "Choose a native model ID with exact whitespace and at most 256 UTF-8 bytes.";
const NATIVE_EFFORT_SELECTOR: &str =
    "Choose a supported native reasoning effort, or leave it unset.";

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
        if p.model.trim() != p.model.as_str() || p.model.len() > 256 {
            return Err(NATIVE_MODEL_SELECTOR);
        }
        if p.reasoning.as_deref().is_some_and(|effort| {
            !matches!(effort, "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")
        }) {
            return Err(NATIVE_EFFORT_SELECTOR);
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

// Manually named digest files must meet the exact same text admission as
// native imports and the installed-skills list. The embedded module is
// desktop-only; the standalone host uses the same predicate without it.
fn valid_skill_body(bytes: &[u8]) -> bool {
    #[cfg(feature = "desktop")]
    {
        crate::embedded::valid_skill_body(bytes)
    }
    #[cfg(not(feature = "desktop"))]
    {
        portable_skill_body(bytes)
    }
}

// Keep this in parity with embedded::valid_skill_body. Test both paths
// when the desktop feature is enabled.
#[cfg(any(not(feature = "desktop"), test))]
fn portable_skill_body(bytes: &[u8]) -> bool {
    (1..=65_536).contains(&bytes.len())
        && std::str::from_utf8(bytes).is_ok_and(|text| {
            !text
                .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                .is_empty()
                && !text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
        })
}

const SKILL_UNAVAILABLE: &str =
    "Pinned skill unavailable. For a matching file you trust, use Project → Install Markdown skill… in the desktop app.";

// Match the install/list ordinary-file custody contract. These are checks
// of the named entry and opened handle under a trusted OS account, not an
// atomic defense against a concurrent filesystem replacement.
fn ordinary_skill_metadata(meta: &std::fs::Metadata, directory: bool) -> bool {
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT (the existing native install/list rule).
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !directory && meta.nlink() != 1 {
            return false;
        }
    }
    true
}

// The service has already selected its canonical data root. A missing
// optional leaf is not authority to look elsewhere or silently accept a
// linked, replaced, unreadable, or wrong-kind skills directory.
fn installed_skill_directory(data: &Path, dir: &Path) -> Result<bool> {
    if !data
        .symlink_metadata()
        .is_ok_and(|meta| ordinary_skill_metadata(&meta, true))
        || !data.canonicalize().is_ok_and(|root| root == data)
    {
        return Err(SKILL_UNAVAILABLE);
    }
    match dir.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Ok(meta)
            if ordinary_skill_metadata(&meta, true)
                && dir.canonicalize().is_ok_and(|canonical| canonical == dir) =>
        {
            Ok(true)
        }
        _ => Err(SKILL_UNAVAILABLE),
    }
}

pub(crate) fn skill_bodies(
    p: &Profile,
    data: &Path,
) -> Result<BTreeMap<(String, String), Vec<u8>>> {
    let mut skills = BTreeMap::new();
    let dir = data.join("skills");
    let mut directory_present = None;
    for skill in &p.skills {
        let digest = skill
            .digest
            .strip_prefix("sha256:")
            .ok_or("Invalid skill pin.")?;
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid skill pin.");
        }
        let present = match directory_present {
            Some(present) => present,
            None => {
                let present = installed_skill_directory(data, &dir)?;
                directory_present = Some(present);
                present
            }
        };
        if !present {
            if skill.required {
                return Err(SKILL_UNAVAILABLE);
            }
            continue;
        }
        let path = dir.join(format!("{digest}.md"));
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !skill.required => continue,
            Ok(meta)
                if ordinary_skill_metadata(&meta, false)
                    && path.canonicalize().ok().as_ref() == Some(&path) => {}
            _ => return Err(SKILL_UNAVAILABLE),
        }
        let file = std::fs::File::open(path).map_err(|_| "Pinned skill unreadable.")?;
        let opened = file.metadata().map_err(|_| "Pinned skill unreadable.")?;
        if !ordinary_skill_metadata(&opened, false) {
            return Err(SKILL_UNAVAILABLE);
        }
        let mut bytes = vec![];
        file.take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| "Pinned skill unreadable.")?;
        if bytes.len() > 65536 || sha256(&bytes) != skill.digest {
            return Err("Skill contents do not match the pinned SHA-256 or size limit.");
        }
        if !valid_skill_body(&bytes) {
            return Err("Pinned skill is blank or contains invalid text.");
        }
        skills.insert((skill.id.clone(), skill.version.clone()), bytes);
    }
    Ok(skills)
}

pub(super) fn context(p: &Profile, tree: &str, data: &Path) -> Result<LaunchContext> {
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
        skill_bodies: skill_bodies(p, data)?,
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

#[cfg(test)]
mod skill_body_tests {
    use super::*;
    use std::fs;

    fn profile(body: &[u8], required: bool) -> Profile {
        Profile {
            role: Role::Lead,
            provider_instance: "codex".into(),
            runtime: "codex".into(),
            model: "fixture-model".into(),
            reasoning: None,
            system_prompt: "Fixture instructions".into(),
            skills: vec![dreaming_slp::Skill {
                id: "fixture-skill".into(),
                version: "1".into(),
                digest: sha256(body),
                required,
            }],
            mode: Mode::Ask,
            grants: Default::default(),
            environment: "project".into(),
            worktree: "mission".into(),
            supervisor_default: false,
        }
    }

    fn data() -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir(root.join("skills")).unwrap();
        (temp, root)
    }

    fn path(data: &Path, p: &Profile) -> std::path::PathBuf {
        data.join("skills")
            .join(format!("{}.md", &p.skills[0].digest[7..]))
    }

    fn valid_bodies() -> Vec<Vec<u8>> {
        vec![
            "Kiểm thử\t中文\r\n🦀\n".as_bytes().to_vec(),
            "\u{feff} \nMarkdown hợp lệ\t\r\n".as_bytes().to_vec(),
            "a\u{feff}b".as_bytes().to_vec(),
            vec![b'a'; 65_536],
        ]
    }

    fn invalid_bodies() -> Vec<Vec<u8>> {
        vec![
            Vec::new(),
            b" \t\r\n".to_vec(),
            "\u{feff}".as_bytes().to_vec(),
            "\t\u{feff}\u{2003}\r\n".as_bytes().to_vec(),
            b"Good\0text".to_vec(),
            b"Good\x1btext".to_vec(),
            "Good\u{0085}text".as_bytes().to_vec(),
            b"Good\x7ftext".to_vec(),
            vec![0xff],
            vec![b'a'; 65_537],
        ]
    }

    #[test]
    fn native_skill_text_predicate_matches_installed_import_contract() {
        for (bodies, expected) in [(valid_bodies(), true), (invalid_bodies(), false)] {
            for body in bodies {
                assert_eq!(portable_skill_body(&body), expected);
                assert_eq!(valid_skill_body(&body), expected);
                #[cfg(feature = "desktop")]
                assert_eq!(
                    portable_skill_body(&body),
                    crate::embedded::valid_skill_body(&body)
                );
            }
        }
    }

    #[test]
    fn digest_matched_invalid_present_skill_blocks_required_and_optional() {
        let (_temp, data) = data();
        for body in invalid_bodies() {
            for required in [true, false] {
                let p = profile(&body, required);
                fs::write(path(&data, &p), &body).unwrap();
                assert!(skill_bodies(&p, &data).is_err());
                assert!(context(&p, "fixture-tree", &data).is_err());
            }
        }
    }

    #[test]
    fn valid_installed_skill_bytes_stay_exact_in_shared_launch_context() {
        let (_temp, data) = data();
        let key = ("fixture-skill".to_owned(), "1".to_owned());
        for body in valid_bodies() {
            for required in [true, false] {
                let p = profile(&body, required);
                fs::write(path(&data, &p), &body).unwrap();
                let loaded = skill_bodies(&p, &data).unwrap();
                assert_eq!(loaded.len(), 1);
                assert_eq!(loaded.get(&key), Some(&body));
                let ready = context(&p, "fixture-tree", &data).unwrap();
                assert_eq!(ready.skill_bodies, loaded);
            }
        }
    }

    #[test]
    fn native_skill_admission_retains_required_optional_and_exact_digest_fences() {
        let (_temp, data) = data();
        let body = b"Expected skill";
        let mut p = profile(body, false);
        assert!(skill_bodies(&p, &data).unwrap().is_empty());
        assert!(context(&p, "fixture-tree", &data)
            .unwrap()
            .skill_bodies
            .is_empty());
        p.skills[0].required = true;
        assert!(skill_bodies(&p, &data).is_err());
        fs::write(path(&data, &p), "Different valid text").unwrap();
        assert!(skill_bodies(&p, &data).is_err());
        p.skills[0].required = false;
        assert!(skill_bodies(&p, &data).is_err());
        fs::write(path(&data, &p), body).unwrap();
        assert_eq!(
            skill_bodies(&p, &data).unwrap().into_values().next(),
            Some(body.to_vec())
        );
    }

    #[test]
    fn native_skill_optional_omission_requires_an_ordinary_existing_store_root() {
        let (_temp, data) = data();
        let dir = data.join("skills");
        let body = b"Reviewed Markdown";
        let mut p = profile(body, false);
        // A genuinely absent folder or leaf retains the original optional
        // omission semantics. Required pins and invalid digest syntax fail.
        fs::remove_dir(&dir).unwrap();
        assert!(skill_bodies(&p, &data).unwrap().is_empty());
        assert!(context(&p, "fixture-tree", &data).unwrap().skill_bodies.is_empty());
        p.skills[0].required = true;
        assert!(skill_bodies(&p, &data).is_err());
        p.skills[0].required = false;
        let mut malformed = p.clone();
        malformed.skills[0].digest = "sha256:bad".into();
        assert!(skill_bodies(&malformed, &data).is_err());

        // A present non-directory must not be mistaken for an absent pin.
        fs::write(&dir, "not a skills directory").unwrap();
        assert!(skill_bodies(&p, &data).is_err());
        assert!(context(&p, "fixture-tree", &data).is_err());
        fs::remove_file(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        assert!(skill_bodies(&p, &data).unwrap().is_empty());

        // The selected store root is not permitted to have disappeared.
        let absent_root = data.join("absent-store");
        assert!(skill_bodies(&p, &absent_root).is_err());
        // Profiles with no skills never touch these paths.
        p.skills.clear();
        assert!(skill_bodies(&p, &absent_root).unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn native_skill_exact_digest_with_multiple_hard_links_is_not_admitted() {
        let (_temp, data) = data();
        let body = b"Reviewed Markdown with exact digest";
        let alias = data.join("reviewed-source.md");
        fs::write(&alias, body).unwrap();
        let mut p = profile(body, false);
        let target = path(&data, &p);
        fs::hard_link(&alias, &target).unwrap();
        for required in [false, true] {
            p.skills[0].required = required;
            assert!(skill_bodies(&p, &data).is_err());
            assert!(context(&p, "fixture-tree", &data).is_err());
        }
        // Removing the other name leaves one ordinary digest file with
        // unchanged bytes. Both optional and required pins now work.
        fs::remove_file(alias).unwrap();
        for required in [false, true] {
            p.skills[0].required = required;
            assert_eq!(
                skill_bodies(&p, &data).unwrap().into_values().next(),
                Some(body.to_vec())
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn native_skill_linked_directory_and_leaf_are_never_optional_absence() {
        use std::os::unix::fs::symlink;
        let (_temp, data) = data();
        let body = b"Reviewed Markdown with exact digest";
        let mut p = profile(body, false);
        let dir = data.join("skills");
        let other = data.join("other-directory");
        fs::create_dir(&other).unwrap();
        fs::remove_dir(&dir).unwrap();
        symlink(&other, &dir).unwrap();
        // Even with no leaf, this is a linked skills directory, not
        // legitimate optional omission. A matching digest changes nothing.
        assert!(skill_bodies(&p, &data).is_err());
        fs::write(other.join(path(&data, &p).file_name().unwrap()), body).unwrap();
        for required in [false, true] {
            p.skills[0].required = required;
            assert!(skill_bodies(&p, &data).is_err());
            assert!(context(&p, "fixture-tree", &data).is_err());
        }
        fs::remove_file(&dir).unwrap();
        symlink(data.join("missing-directory"), &dir).unwrap();
        p.skills[0].required = false;
        assert!(skill_bodies(&p, &data).is_err());
        fs::remove_file(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        let target = path(&data, &p);
        let source = data.join("reviewed-source.md");
        fs::write(&source, body).unwrap();
        symlink(&source, &target).unwrap();
        for required in [false, true] {
            p.skills[0].required = required;
            assert!(skill_bodies(&p, &data).is_err());
            assert!(context(&p, "fixture-tree", &data).is_err());
        }
        fs::remove_file(&source).unwrap();
        p.skills[0].required = false;
        assert!(skill_bodies(&p, &data).is_err(), "dangling digest link is not absence");
        fs::remove_file(&target).unwrap();
        assert!(skill_bodies(&p, &data).unwrap().is_empty());
    }
}

// Native mission readiness must reflect the exact selector the already
// admitted transport accepts. Saved unsupported profiles stay repairable.
#[cfg(test)]
mod native_member_selector_tests {
    use super::*;

    const ROLES: [&str; 3] = ["lead", "engineer", "reviewer"];

    fn profiles_for(target: &str, model: &str, effort: Option<&str>) -> ProfileService {
        let mut svc = ProfileService::default();
        for role in ROLES {
            let mut grants = vec![json!({"capability":"read","resource":"tracked:sample.txt"})];
            if role == "engineer" {
                grants.push(json!({"capability":"write","resource":"tracked:sample.txt"}));
            }
            svc.apply("profile.create", json!({
                "id":role,"name":role,"profileVersion":0,
                "profile":{
                    "role":role,"runtime":"codex","provider_instance":"codex",
                    "model":if role == target { model } else { "fixture-model" },
                    "reasoning":if role == target { effort } else { None },
                    "mode":"ask","system_prompt":"Fixture only","skills":[],"grants":grants,
                    "worktree":"mission","environment":"project","supervisor_default":false
                }
            })).unwrap();
        }
        svc
    }

    fn assert_refusal(svc: &ProfileService, version: u64, reason: &'static str) {
        // Both eligibility and Start consume members() before any member
        // filesystem checks, executable selection or Mission transition.
        assert_eq!(members(svc,"lead",version).err(),Some(reason));
        let mut m = Mission::new("selector-fixture".into(),"Fixture objective".into(),
                                 "fixture-lead".into(),2).unwrap();
        let initial = serde_json::to_vec(&m).unwrap();
        let unused = Path::new("unused-selector-fixture-root");
        assert_eq!(super::super::start(&mut m,svc,"lead",version,unused,unused).err(),Some(reason));
        assert_eq!(serde_json::to_vec(&m).unwrap(), initial);
        assert_eq!(m.status(),Status::Draft);
        assert_eq!(m.generation(),1);
        assert_eq!(m.revision(),0);
        assert!(m.pending().is_empty() && m.tasks().is_empty());
    }

    #[test]
    fn native_mission_members_reject_unlaunchable_models_for_every_role() {
        let unicode_over = format!("{}xy","ệ".repeat(85));
        assert_eq!(unicode_over.len(),257);
        for role in ROLES {
            for model in [" padded", "padded ", "\u{2003}model", "model\u{00a0}", unicode_over.as_str()] {
                let svc=profiles_for(role,model,None);
                assert_eq!(svc.detail(role,1).unwrap().model,model);
                assert_refusal(&svc,1,NATIVE_MODEL_SELECTOR);
            }
            // Older admission restrictions remain denied independently.
            for model in ["-flag", "DEFAULT", "Unavailable", "model\tname", "model\u{007f}"] {
                let svc=profiles_for(role,model,None);
                assert_refusal(&svc,1,DENIED);
            }
        }
    }

    #[test]
    fn native_mission_members_reject_unlaunchable_efforts_for_every_role() {
        for role in ROLES {
            for effort in ["HIGH", " high", "high ", "ultra", "unknown", "max\n"] {
                let svc=profiles_for(role,"fixture-model",Some(effort));
                assert_eq!(svc.detail(role,1).unwrap().reasoning.as_deref(),Some(effort));
                assert_refusal(&svc,1,NATIVE_EFFORT_SELECTOR);
            }
        }
    }

    #[test]
    fn native_mission_members_preserve_exact_model_byte_boundary_and_allowed_efforts() {
        let model=format!("{}x","ệ".repeat(85));
        assert_eq!(model.len(),256);
        let efforts = [None,Some("none"),Some("minimal"),Some("low"),Some("medium"),
                       Some("high"),Some("xhigh"),Some("max")];
        for role in ROLES {
            for effort in efforts {
                let svc=profiles_for(role,&model,effort);
                let admitted=members(&svc,"lead",1).unwrap();
                assert_eq!(admitted.len(),3);
                let p=admitted.iter().find(|(id,_,_)|id==role).unwrap().2;
                assert_eq!(p.model,model);
                assert_eq!(p.reasoning.as_deref(),effort);
                let mut mission=Mission::new("selector-fixture".into(),"Fixture objective".into(),
                                             "fixture-lead".into(),2).unwrap();
                let unused=Path::new("unused-selector-fixture-root");
                // Pure Start constructs the actual pinned Plan only; no
                // skills, provider, Git, worker launch or filesystem read.
                let plan=super::super::start(&mut mission,&svc,"lead",1,unused,unused).unwrap();
                let pin=plan.team.get(role).unwrap();
                assert_eq!(pin.snapshot().requested_model,model);
                assert_eq!(pin.snapshot().effective_model,model);
                assert_eq!(pin.snapshot().reasoning.as_deref(),effort);
                assert_eq!(plan.team.len(),3);
                assert!(mission.revision()>0);
                assert_eq!(mission.generation(),1);
            }
        }
    }

    #[test]
    fn unsupported_native_mission_selectors_remain_editable_and_archivable() {
        let mut svc=profiles_for("lead"," fixture",Some("unknown"));
        assert_refusal(&svc,1,NATIVE_MODEL_SELECTOR);
        let mut repaired=svc.detail("lead",1).unwrap().clone();
        repaired.model="fixture".into();
        svc.apply("profile.edit",json!({"id":"lead","name":"Lead","profileVersion":1,"profile":repaired})).unwrap();
        assert_refusal(&svc,2,NATIVE_EFFORT_SELECTOR);
        repaired.reasoning=None;
        svc.apply("profile.edit",json!({"id":"lead","name":"Lead","profileVersion":2,"profile":repaired})).unwrap();
        assert!(members(&svc,"lead",3).is_ok());
        let mut worker=svc.detail("engineer",1).unwrap().clone();
        worker.reasoning=Some("unsupported".into());
        svc.apply("profile.edit",json!({"id":"engineer","name":"Engineer","profileVersion":1,"profile":worker})).unwrap();
        assert_refusal(&svc,3,NATIVE_EFFORT_SELECTOR);
        svc.apply("profile.archive",json!({"id":"engineer","profileVersion":2})).unwrap();
        assert_eq!(svc.archived_versions().get("engineer"),Some(&2));
        assert!(!svc.rows().iter().any(|row|row.id=="engineer"));
    }
}
