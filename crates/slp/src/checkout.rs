//! Bounded Git operations on trusted host-owned checkouts.
//! Observations never mutate. The linked and mission brokers can write private trees.
//! Hold the host's exclusive repository lease throughout capture + admission.
mod custody;
mod linked;
pub mod mission;
pub use custody::{Custody, CustodyError, Registration};
#[cfg(target_os = "linux")]
pub use linked::LocalWorktreeSelection;
pub use linked::{Inventory, LinkedCheckout, LinkedOptions, OwnershipReceipt};

use crate::{hex, sha256, text, Artifact};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    Scope,
    Unsupported,
    Git,
    Limit,
    Dirty,
    Changed,
    MissingInput,
}
type Result<T> = std::result::Result<T, ReadError>;
const MAX_PATCH: usize = 8 * 1024 * 1024;
const METADATA: usize = 65536;

/// Trusted operator-owned repository registration. Not deserialized from a request.
pub struct Checkout<'a> {
    pub executable: &'a Path,
    pub repository: &'a Path,
    pub worktree: &'a Path,
    /// None explicitly means a detached review worktree.
    pub branch: Option<&'a str>,
    pub mission_id: &'a str,
    pub generation: u64,
    pub actor: &'a str,
    pub intent_id: &'a str,
}
pub struct Accepted<'a> {
    pub base_commit: &'a str,
    pub artifact: &'a Artifact,
}

/// Field order and UTF-8 encoding follow SlpGitArtifact.ts / slpProofDigest.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactManifest {
    pub schema_version: u8,
    pub base_commit: String,
    pub commit: String,
    pub tree: String,
    pub patch_digest: String,
}

/// Binary patch data is private evidence. Never serialize it as a log or UI field.
pub struct Readback {
    pub manifest: ArtifactManifest,
    pub artifact: Artifact,
    pub parents: Vec<String>,
    pub receipt: String,
    patch: Vec<u8>,
}
impl Readback {
    pub fn patch(&self) -> &[u8] {
        &self.patch
    }
}
fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && hex(s)
}
fn canonical(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path).map_err(|_| ReadError::Scope)
}

/// Render a host-generated worktree destination for Git. Keep canonical paths
/// for identity, custody and I/O. Git for Windows misparses verbatim arguments.
pub fn git_worktree_arg(target: &Path) -> Result<String> {
    let path = target.to_str().ok_or(ReadError::Scope)?;
    if !target.is_absolute() || target.file_name().is_none() {
        return Err(ReadError::Scope);
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = target.components().next() else {
            return Err(ReadError::Scope);
        };
        let arg = match prefix.kind() {
            Prefix::VerbatimDisk(_) => path[4..].to_owned(),
            Prefix::VerbatimUNC(_, _) => format!(r"\\{}", &path[8..]),
            Prefix::Disk(_) | Prefix::UNC(_, _) => path.to_owned(),
            _ => return Err(ReadError::Scope),
        };
        // Refuse Win32 normalization that could redirect the write.
        let parent = target.parent().ok_or(ReadError::Scope)?;
        let os_path = Path::new(&arg);
        if arg.ends_with([' ', '.'])
            || os_path.file_name() != target.file_name()
            || canonical(os_path.parent().ok_or(ReadError::Scope)?)? != parent
        {
            return Err(ReadError::Scope);
        }
        Ok(arg)
    }
    #[cfg(not(windows))]
    Ok(path.to_owned())
}

struct Git<'a> {
    executable: &'a Path,
    dir: &'a Path,
    deadline: Instant,
}
impl Git<'_> {
    fn read(&self, args: &[&str], limit: usize) -> Result<Vec<u8>> {
        self.run(args, limit)
    }
    fn run(&self, args: &[&str], limit: usize) -> Result<Vec<u8>> {
        self.run_guarded(args, limit, None)
    }
    fn run_guarded(
        &self,
        args: &[&str],
        limit: usize,
        isolated: Option<(&Path, &Path)>,
    ) -> Result<Vec<u8>> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(ReadError::Limit);
        }
        let deadline = self.deadline.min(now + Duration::from_secs(10));
        let mut cmd = Command::new(self.executable);
        cmd.current_dir(self.dir)
            .env_clear()
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "--no-pager",
                "--no-lazy-fetch",
                "--no-optional-locks",
                "--no-replace-objects",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
                "-c",
                "core.quotePath=true",
                "-c",
                if cfg!(windows) {
                    "core.hooksPath=NUL"
                } else {
                    "core.hooksPath=/dev/null"
                },
            ])
            .args(args)
            .stdin(Stdio::null())
            .stderr(if isolated.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped());
        if let Some((worktree, objects)) = isolated {
            // This entry point is only used with a new, controlled Git dir.
            // The source worktree is never allowed to supply Git configuration.
            cmd.env("GIT_DIR", git_worktree_arg(self.dir)?)
                .env("GIT_WORK_TREE", git_worktree_arg(worktree)?)
                .env("GIT_OBJECT_DIRECTORY", git_worktree_arg(objects)?)
                .env("GIT_ATTR_NOSYSTEM", "1");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
            if let Some(root) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", root);
            }
        }
        let mut child = cmd.spawn().map_err(|_| ReadError::Git)?;
        let pipe = child.stdout.take().expect("piped stdout");
        // A Git warning about unreadable paths is an unknown observation,
        // not a clean result. Do not forward raw stderr to the UI.
        let warnings = child
            .stderr
            .take()
            .map(|mut pipe| thread::spawn(move || pipe.read(&mut [0]).map_or(true, |n| n != 0)));
        let read = thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.take((limit + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|_| ReadError::Git)?;
            if bytes.len() > limit {
                Err(ReadError::Limit)
            } else {
                Ok(bytes)
            }
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(4)),
                result => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(if result.is_err() {
                        ReadError::Git
                    } else {
                        ReadError::Limit
                    });
                }
            }
        };
        let bytes = read.join().map_err(|_| ReadError::Git)??;
        let quiet = warnings.is_none_or(|w| w.join().is_ok_and(|has_warning| !has_warning));
        if !status?.success() || !quiet {
            return Err(ReadError::Git);
        }
        Ok(bytes)
    }
    fn lines(&self, args: &[&str]) -> Result<String> {
        let bytes = self.read(args, METADATA)?;
        String::from_utf8(bytes).map_err(|_| ReadError::Unsupported)
    }

    fn common(&self) -> Result<PathBuf> {
        let paths = self.lines(&[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ])?;
        let mut lines = paths.lines();
        let root = lines.next().ok_or(ReadError::Scope)?;
        let common = lines.next().ok_or(ReadError::Scope)?;
        if canonical(Path::new(root))? != self.dir || lines.next().is_some() {
            return Err(ReadError::Scope);
        }
        canonical(Path::new(common))
    }
    fn registered(&self, checkout: &Git<'_>, branch: Option<&str>, expected: &str) -> Result<()> {
        if self.common()? != checkout.common()? {
            return Err(ReadError::Scope);
        }
        let records = self.read(&["worktree", "list", "--porcelain", "-z"], METADATA)?;
        let records = std::str::from_utf8(&records).map_err(|_| ReadError::Unsupported)?;
        let branch = branch.map_or_else(
            || "detached".to_string(),
            |b| format!("branch refs/heads/{b}"),
        );
        let head = format!("HEAD {expected}");
        let mut matching = records.split("\0\0").filter_map(|entry| {
            let mut fields = entry.split('\0');
            let path = fields.next()?.strip_prefix("worktree ")?;
            (canonical(Path::new(path)).as_deref() == Ok(checkout.dir)).then_some(fields)
        });
        let mut fields = matching.next().ok_or(ReadError::Changed)?;
        if matching.next().is_some()
            || !fields.clone().any(|f| f == head)
            || !fields.clone().any(|f| f == branch)
            || fields.any(|f| f.starts_with("prunable"))
        {
            return Err(ReadError::Changed);
        }
        checkout.clean()?;
        if checkout
            .lines(&["rev-parse", "--verify", "HEAD"])?
            .trim_end()
            != expected
        {
            return Err(ReadError::Changed);
        }
        Ok(())
    }
    fn clean(&self) -> Result<()> {
        // Do not ask Git to refresh through configured content filters. Reject
        // ambiguous sparse/assume-unchanged or submodule views instead of claiming clean.
        let keys = self.lines(&["config", "--name-only", "--list"])?;
        if keys.lines().any(|key| key.starts_with("filter.")) {
            return Err(ReadError::Unsupported);
        }
        let index = self.read(&["ls-files", "-v", "--stage", "-z"], MAX_PATCH)?;
        if index
            .split(|c| *c == 0)
            .any(|f| !f.is_empty() && (!f.starts_with(b"H ") || f.starts_with(b"H 160000 ")))
        {
            return Err(ReadError::Unsupported);
        }
        if !self
            .read(
                &[
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=normal",
                    "--ignore-submodules=all",
                    "-z",
                ],
                METADATA,
            )?
            .is_empty()
        {
            return Err(ReadError::Dirty);
        }
        Ok(())
    }
    fn object(&self, id: &str, kind: &str) -> Result<String> {
        if !oid(id) {
            return Err(ReadError::Scope);
        }
        let spec = format!("{id}^{{{kind}}}");
        let out = self.lines(&["rev-parse", "--verify", "--end-of-options", &spec])?;
        let resolved = out.trim_end();
        if !oid(resolved) || (kind == "commit" && resolved != id) {
            return Err(ReadError::Changed);
        }
        Ok(resolved.to_owned())
    }

    fn artifact(&self, base: &str, commit: &str) -> Result<Readback> {
        self.object(base, "commit")?;
        self.object(commit, "commit")?;
        self.read(&["merge-base", "--is-ancestor", base, commit], METADATA)
            .map_err(|_| ReadError::MissingInput)?;
        let tree = self.object(commit, "tree")?;
        let patch = self.read(
            &[
                "diff",
                "--binary",
                "--full-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-renames",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                base,
                commit,
                "--",
            ],
            MAX_PATCH,
        )?;
        let manifest = ArtifactManifest {
            schema_version: 1,
            base_commit: base.into(),
            commit: commit.into(),
            tree,
            patch_digest: sha256(&patch),
        };
        let digest = sha256(&serde_json::to_vec(&manifest).map_err(|_| ReadError::Git)?);
        let graph = self.lines(&["rev-list", "--parents", "--max-count=1", commit, "--"])?;
        let mut ids = graph.split_ascii_whitespace();
        if ids.next() != Some(commit) {
            return Err(ReadError::Changed);
        }
        let parents: Vec<String> = ids.map(String::from).collect();
        if !parents.iter().all(|p| oid(p)) {
            return Err(ReadError::Changed);
        }
        Ok(Readback {
            manifest,
            artifact: Artifact {
                commit: commit.into(),
                digest,
            },
            parents,
            patch,
            receipt: String::new(),
        })
    }
}

impl Checkout<'_> {
    /// Capture a task/review subject, independently of a model's reported digest.
    pub fn capture(&self, base: &str, expected: &str) -> Result<Readback> {
        self.verify(base, expected, &BTreeMap::new())
    }
    /// Recompute every accepted artifact and require its exact commit as an
    /// ancestor of the merged subject. Does not itself write or merge anything.
    pub fn staging(
        &self,
        base: &str,
        expected: &str,
        inputs: &BTreeMap<String, Accepted<'_>>,
    ) -> Result<Readback> {
        if inputs.is_empty() || self.branch.is_none() {
            return Err(ReadError::MissingInput);
        }
        self.verify(base, expected, inputs)
    }

    fn verify(
        &self,
        base: &str,
        expected: &str,
        inputs: &BTreeMap<String, Accepted<'_>>,
    ) -> Result<Readback> {
        if !oid(base)
            || !oid(expected)
            || base.len() != expected.len()
            || ![self.mission_id, self.actor, self.intent_id]
                .into_iter()
                .all(text)
            || self.generation == 0
            || self.branch.is_some_and(|b| !text(b))
            || !self.executable.is_absolute()
            || !self.executable.is_file()
            || canonical(self.repository)? != self.repository
            || canonical(self.worktree)? != self.worktree
            || self.repository == self.worktree
        {
            return Err(ReadError::Scope);
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        let repo = Git {
            executable: self.executable,
            dir: self.repository,
            deadline,
        };
        let checkout = Git {
            dir: self.worktree,
            ..repo
        };
        let identity = || repo.registered(&checkout, self.branch, expected);
        identity()?;
        let mut captured = checkout.artifact(base, expected)?;
        let mut verified = BTreeMap::new();
        for (task, pin) in inputs {
            if !text(task) || pin.artifact.commit == expected {
                return Err(ReadError::MissingInput);
            }
            let observed = checkout.artifact(pin.base_commit, &pin.artifact.commit)?;
            if observed.artifact != *pin.artifact {
                return Err(ReadError::Changed);
            }
            checkout
                .read(
                    &[
                        "merge-base",
                        "--is-ancestor",
                        &pin.artifact.commit,
                        expected,
                    ],
                    METADATA,
                )
                .map_err(|_| ReadError::MissingInput)?;
            verified.insert(task, pin.artifact);
        }
        identity()?;
        let receipt = serde_json::to_vec(&(
            "slp:git-readback:v1",
            self.mission_id,
            self.generation,
            self.actor,
            self.intent_id,
            self.repository,
            self.worktree,
            self.branch,
            &captured.artifact,
            &captured.parents,
            verified,
        ))
        .map_err(|_| ReadError::Unsupported)?;
        captured.receipt = sha256(&receipt);
        Ok(captured)
    }
}
