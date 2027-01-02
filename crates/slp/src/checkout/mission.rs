//! Operations for private, host-generated branches. Git reads immutable blobs,
//! never a path supplied by the agent. Only pre-authorized text may be patched.
use super::*;
use crate::{Criterion, Evidence};
use std::io::Write;

pub struct Repository<'a> {
    pub executable: &'a Path,
    pub root: &'a Path,
    pub data: &'a Path,
}

pub struct Tree {
    pub path: PathBuf,
    pub branch: String,
    registered_head: String,
}

fn git<'a>(executable: &'a Path, dir: &'a Path) -> Git<'a> {
    Git {
        executable,
        dir,
        deadline: Instant::now() + Duration::from_secs(45),
    }
}

pub fn tracked(resource: &str) -> Option<&str> {
    let path = resource.strip_prefix("tracked:")?;
    if path.len() > 240
        || path.split('/').any(|part| {
            part.is_empty()
                || part.starts_with(['.', '-'])
                || part.ends_with(['.', ' '])
                || !part
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_-. ".contains(c))
        })
    {
        return None;
    }
    let name = path.to_ascii_lowercase();
    let ext = name.rsplit('.').next()?;
    if [
        "secret",
        "credential",
        "private_key",
        "password",
        "token",
        "id_rsa",
        "passwd",
    ]
    .iter()
    .any(|s| name.contains(s))
        || !matches!(
            ext,
            "rs" | "md"
                | "txt"
                | "py"
                | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "html"
                | "css"
                | "go"
                | "c"
                | "h"
                | "cpp"
                | "java"
                | "cs"
                | "rb"
                | "swift"
                | "kt"
                | "vue"
                | "svelte"
        )
    {
        return None;
    }
    Some(path)
}

fn permitted_text(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    body.len() <= METADATA
        && !body.contains('\0')
        && !body.replace("\r\n", "\n").contains('\r')
        && ![
            "private key-----",
            "authorization: bearer ",
            "ghp_",
            "github_pat_",
            "sk-proj-",
            "akia",
            "api_key=",
            "password=",
            "access_token=",
        ]
        .iter()
        .any(|s| lower.contains(s))
}

impl Repository<'_> {
    pub fn head(&self) -> Result<String> {
        if canonical(self.root)? != self.root
            || canonical(self.executable)? != self.executable
            || canonical(self.data)? != self.data
            || self.data.starts_with(self.root)
            || self.executable.starts_with(self.root)
            || !self
                .root
                .join(".git")
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir())
        {
            return Err(ReadError::Scope);
        }
        let repo = git(self.executable, self.root);
        Self::check_config(&repo)?;
        let head = repo.lines(&["rev-parse", "--verify", "HEAD"])?;
        repo.object(head.trim_end(), "commit")
    }

    // Neither content filters nor custom merge drivers are safe to run.
    fn check_config(repo: &Git<'_>) -> Result<()> {
        if repo
            .lines(&["config", "--list", "--name-only"])?
            .lines()
            .any(|k| {
                let k = k.to_ascii_lowercase();
                k.starts_with("filter.")
                    || k.starts_with("merge.")
                    || k.starts_with("diff.")
                    || k.starts_with("gpg.")
                    || k.starts_with("core.sshcommand")
            })
        {
            return Err(ReadError::Unsupported);
        }
        Ok(())
    }

    /// This function never resets or takes ownership of an existing unrelated tree.
    pub fn tree(&self, id: &str, head: &str, create: bool) -> Result<Tree> {
        let hash = id
            .strip_prefix("slp-")
            .filter(|s| s.len() == 64 && hex(s))
            .ok_or(ReadError::Scope)?;
        if !oid(head) {
            return Err(ReadError::Scope);
        }
        let path = self
            .data
            .parent()
            .ok_or(ReadError::Scope)?
            .join(format!("dreaming-slp-{}", &hash[..32]));
        let branch = format!("dreaming/slp-{}", &hash[..32]);
        let repo = git(self.executable, self.root);
        if create {
            if !matches!(path.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound) {
                return Err(ReadError::Changed);
            }
            let target = git_worktree_arg(&path)?;
            // Admission checked the configuration before this work was
            // planned. Checkout must not use prohibited configuration that
            // was added since then, even if registration would reject it.
            Self::check_config(&repo)?;
            repo.run(
                &[
                    "-c",
                    "submodule.recurse=false",
                    "-c",
                    "branch.autoSetupMerge=false",
                    "worktree",
                    "add",
                    "--quiet",
                    "--no-track",
                    "-b",
                    &branch,
                    &target,
                    head,
                ],
                METADATA,
            )?;
        }
        if canonical(&path)? != path
            || !path
                .join(".git")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file())
        {
            return Err(ReadError::Scope);
        }
        repo.registered(&git(self.executable, &path), Some(&branch), head)?;
        Ok(Tree {
            path,
            branch,
            registered_head: head.to_owned(),
        })
    }

    pub fn files<'a>(
        &self,
        commit: &str,
        resources: impl Iterator<Item = &'a str>,
    ) -> Result<BTreeMap<String, String>> {
        if !oid(commit) {
            return Err(ReadError::Scope);
        }
        let repo = git(self.executable, self.root);
        let mut files = BTreeMap::new();
        let mut total = 0;
        for resource in resources {
            let path = tracked(resource).ok_or(ReadError::Scope)?;
            let entry =
                repo.lines(&["--literal-pathspecs", "ls-tree", "-z", commit, "--", path])?;
            let (details, name) = entry.split_once('\t').ok_or(ReadError::Scope)?;
            let blob = details
                .strip_prefix("100644 blob ")
                .or_else(|| details.strip_prefix("100755 blob "))
                .filter(|s| oid(s))
                .ok_or(ReadError::Scope)?;
            if name.strip_suffix('\0') != Some(path) {
                return Err(ReadError::Scope);
            }
            let body = repo.lines(&["cat-file", "blob", blob])?;
            total += body.len();
            if !permitted_text(&body) || total > METADATA * 2 || files.len() >= 24 {
                return Err(ReadError::Unsupported);
            }
            files.insert(path.to_owned(), body);
        }
        if files.is_empty() {
            return Err(ReadError::Scope);
        }
        Ok(files)
    }

    /// No interpreter, project script, hooks or model-provided executable.
    pub fn check(
        &self,
        base: &str,
        subject: &Artifact,
        c: &Criterion,
        files: &BTreeMap<String, String>,
    ) -> Result<Evidence> {
        let path = tracked(&c.oracle).ok_or(ReadError::Scope)?;
        if !oid(base)
            || !oid(&subject.commit)
            || !files.contains_key(path)
            || c.expected.trim().is_empty()
            || c.expected.contains(['\r', '\n', '\0'])
            || c.expected.len() > 1024
        {
            return Err(ReadError::Scope);
        }
        let repo = git(self.executable, self.root);
        let diff = [
            "-c",
            "core.whitespace=cr-at-eol",
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--check",
            base,
            &subject.commit,
            "--",
            path,
        ];
        let grep = [
            "--literal-pathspecs",
            "grep",
            "--no-textconv",
            "-F",
            "-q",
            "-e",
            &c.expected,
            &subject.commit,
            "--",
            path,
        ];
        repo.run(&diff, METADATA)?;
        repo.run(&grep, METADATA)?;
        let bytes = serde_json::to_vec(&("slp:check:v1", subject, c, diff, grep))
            .map_err(|_| ReadError::Git)?;
        Ok(Evidence {
            criterion: c.id.clone(),
            artifact: subject.clone(),
            receipt: sha256(&bytes),
        })
    }

    /// Build the complete ordered merge as unreferenced objects. A conflict
    /// (even in the last input) cannot leave a partial merge in the checkout.
    /// The host must retain the writer lease through the final fast-forward.
    pub fn merge(&self, tree: &Tree, heads: &[String]) -> Result<String> {
        let repo = git(self.executable, self.root);
        let work = git(self.executable, &tree.path);
        let verify = |expected: &str| {
            Self::check_config(&work)?;
            repo.registered(&work, Some(&tree.branch), expected)
        };
        verify(&tree.registered_head)?;
        let mut candidate = tree.registered_head.clone();
        for head in heads {
            work.object(head, "commit")?;
            // Like merge --no-ff, ignore an already integrated dependency.
            if work.lines(&["merge-base", &candidate, head])?.trim_end() == head {
                continue;
            }
            // A conflicting merge also prints a tree id. Require exit 0, as
            // enforced by Git::lines, before treating stdout as a tree.
            let merged = work.lines(&[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                &candidate,
                head,
            ])?;
            if !oid(merged.trim_end()) {
                return Err(ReadError::Git);
            }
            let commit = work.lines(&[
                "-c",
                "user.name=Dreaming SLP",
                "-c",
                "user.email=slp@localhost",
                "-c",
                "commit.gpgSign=false",
                "commit-tree",
                merged.trim_end(),
                "-p",
                &candidate,
                "-p",
                head,
                "--no-gpg-sign",
                "-m",
                "Integrate verified SLP input",
            ])?;
            candidate = work.object(commit.trim_end(), "commit")?;
        }
        verify(&tree.registered_head)?;
        if candidate != tree.registered_head {
            // Fast-forward can update index and files *before* locking HEAD
            // and its referent. Refuse pre-existing locks, never remove them.
            // This is not a replacement for the host's exclusive writer lease.
            for name in [
                "HEAD.lock",
                "index.lock",
                &format!("refs/heads/{}.lock", tree.branch),
            ] {
                let path =
                    work.lines(&["rev-parse", "--path-format=absolute", "--git-path", name])?;
                let path = Path::new(path.trim_end_matches(['\r', '\n']));
                if !path.is_absolute()
                    || !matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                {
                    return Err(ReadError::Git);
                }
            }
            work.run(
                &[
                    "-c",
                    "user.name=Dreaming SLP",
                    "-c",
                    "user.email=slp@localhost",
                    "-c",
                    "commit.gpgSign=false",
                    "-c",
                    "merge.autoStash=false",
                    "-c",
                    "submodule.recurse=false",
                    "merge",
                    "--ff-only",
                    "--no-overwrite-ignore",
                    "--no-edit",
                    "--no-gpg-sign",
                    "--no-stat",
                    &candidate,
                ],
                METADATA,
            )?;
            verify(&candidate)?;
        }
        Ok(candidate)
    }

    /// Preview and execution share the same byte-exact patch encoder.
    pub fn patch(
        before: &BTreeMap<String, String>,
        edits: &BTreeMap<String, String>,
    ) -> Result<String> {
        if edits.is_empty() {
            return Err(ReadError::Scope);
        }
        let mut patch = String::new();
        for (path, after) in edits {
            let old = before.get(path).ok_or(ReadError::Scope)?;
            let normalized;
            let after = if old.contains("\r\n") && !old.replace("\r\n", "").contains('\n') {
                normalized = after.replace("\r\n", "\n").replace('\n', "\r\n");
                &normalized
            } else {
                after
            };
            if tracked(&format!("tracked:{path}")) != Some(path)
                || !permitted_text(after)
                || after == old
                || after.is_empty()
            {
                return Err(ReadError::Scope);
            }
            let n = old.lines().count();
            patch.push_str(&format!(
                "--- a/{path}\t\n+++ b/{path}\t\n@@ -{},{n} +1,{} @@\n",
                usize::from(n > 0),
                after.lines().count()
            ));
            for (prefix, body) in [('-', old), ('+', after)] {
                for line in body.split_terminator('\n') {
                    patch.push(prefix);
                    patch.push_str(line);
                    patch.push('\n');
                }
                if !body.is_empty() && !body.ends_with('\n') {
                    patch.push_str("\\ No newline at end of file\n");
                }
            }
        }
        Ok(patch)
    }

    /// Construct the patch from exact, host-read preimages. No patch header,
    /// pathspec, ref, commit message or command line is accepted from a turn.
    pub fn edit(
        &self,
        tree: &Tree,
        expected: &str,
        before: &BTreeMap<String, String>,
        edits: &BTreeMap<String, String>,
    ) -> Result<String> {
        if edits.is_empty() || !oid(expected) {
            return Err(ReadError::Scope);
        }
        let work = git(self.executable, &tree.path);
        git(self.executable, self.root).registered(&work, Some(&tree.branch), expected)?;
        let patch = Self::patch(before, edits)?;
        let digest = sha256(patch.as_bytes());
        let temp = self.data.parent().ok_or(ReadError::Scope)?.join(format!(
            "{}-{}.patch",
            tree.path
                .file_name()
                .and_then(|x| x.to_str())
                .ok_or(ReadError::Scope)?,
            &digest[7..23]
        ));
        let mut file = fs::File::create_new(&temp).map_err(|_| ReadError::Changed)?;
        file.write_all(patch.as_bytes())
            .map_err(|_| ReadError::Git)?;
        drop(file);
        let apply = work.run(
            &[
                "apply",
                "--index",
                "--whitespace=nowarn",
                "--",
                &git_worktree_arg(&temp)?,
            ],
            METADATA,
        );
        fs::remove_file(&temp).map_err(|_| ReadError::Git)?;
        apply?;
        work.run(
            &[
                "-c",
                "user.name=Dreaming SLP",
                "-c",
                "user.email=slp@localhost",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "--no-gpg-sign",
                "-m",
                "Apply SLP Engineer handback",
            ],
            METADATA,
        )?;
        work.clean()?;
        let head = work.lines(&["rev-parse", "--verify", "HEAD"])?;
        let head = work.object(head.trim_end(), "commit")?;
        let changed = work.lines(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
            expected,
            &head,
            "--",
        ])?;
        if changed
            .split_terminator('\0')
            .collect::<std::collections::BTreeSet<_>>()
            != edits.keys().map(String::as_str).collect()
        {
            return Err(ReadError::Changed);
        }
        Ok(head)
    }
}
