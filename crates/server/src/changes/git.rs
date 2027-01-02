use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) fn program(project: &Path, data: &Path) -> Option<PathBuf> {
    // Do not resolve an executable from PATH or from the project.
    #[cfg(windows)]
    let candidate = PathBuf::from(std::env::var_os("ProgramFiles")?).join("Git/cmd/git.exe");
    #[cfg(not(windows))]
    let candidate = PathBuf::from("/usr/bin/git");
    let exe = candidate
        .is_absolute()
        .then(|| candidate.canonicalize().ok())??;
    (exe.is_file() && !exe.starts_with(project) && !exe.starts_with(data)).then_some(exe)
}

pub(super) fn rows(bytes: &[u8]) -> Option<impl Iterator<Item = &[u8]>> {
    if !bytes.is_empty()
        && (!bytes.ends_with(&[0]) || bytes[0] == 0 || bytes.windows(2).any(|w| w == [0, 0]))
    {
        return None;
    }
    Some(bytes.split(|&b| b == 0).take_while(|x| !x.is_empty()))
}

pub(super) struct Git<'a> {
    pub program: &'a Path,
    pub scratch: &'a Path,
    pub project: &'a Path,
    pub deadline: Instant,
}

impl Git<'_> {
    // Keep canonical paths for all filesystem checks. Git for Windows expects
    // ordinary disk paths rather than verbatim Win32 syntax.
    fn arg(path: &Path) -> Option<&str> {
        let s = path.to_str()?;
        #[cfg(windows)]
        let s = s
            .strip_prefix(r"\\?\")
            .filter(|p| p.as_bytes().get(1) == Some(&b':'))?;
        Some(s)
    }

    pub(super) fn config(&self, path: &Path) -> Option<Vec<u8>> {
        self.read(
            &[
                "config",
                "--no-includes",
                "--file",
                Self::arg(path)?,
                "--list",
                "-z",
            ],
            128 * 1024,
        )
    }

    pub(super) fn read(&self, args: &[&str], cap: usize) -> Option<Vec<u8>> {
        if Instant::now() >= self.deadline {
            return None;
        }
        let empty = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let mut cmd = Command::new(self.program);
        cmd.current_dir(self.scratch)
            .env_clear()
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", empty)
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_DIR", Self::arg(self.scratch)?)
            .env("GIT_WORK_TREE", Self::arg(self.project)?)
            .env(
                "GIT_OBJECT_DIRECTORY",
                Self::arg(&self.project.join(".git/objects"))?,
            )
            .args([
                "--no-lazy-fetch",
                "--no-pager",
                "--no-replace-objects",
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
                "-c",
                "core.splitIndex=false",
                "-c",
                "core.preloadIndex=false",
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000)
                .env("SystemRoot", std::env::var_os("SystemRoot")?);
        }
        let mut child = cmd.spawn().ok()?;
        let pipe = child.stdout.take()?;
        // Git may still return success after skipping an unreadable directory.
        // Accept no warnings, and never log raw stderr or send it to the page.
        let mut errors = child.stderr.take()?;
        let silent = thread::spawn(move || errors.read(&mut [0]).ok() == Some(0));
        let drain = thread::spawn(move || {
            let mut buf = Vec::new();
            pipe.take((cap + 1) as u64).read_to_end(&mut buf).ok()?;
            (buf.len() <= cap).then_some(buf)
        });
        let ok = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if Instant::now() < self.deadline => {
                    thread::sleep(Duration::from_millis(4))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        let quiet = silent.join().ok()?;
        let bytes = drain.join().ok()??;
        (ok && quiet && Instant::now() < self.deadline).then_some(bytes)
    }

    pub(super) fn policy(&self) -> Option<String> {
        let config = self.project.join(".git/config");
        Self::policy_text(&self.config(&config)?)
    }

    pub(super) fn policy_text(raw: &[u8]) -> Option<String> {
        let mut text = String::from("[core]\n bare = false\n");
        for pair in rows(raw)? {
            let mut parts = pair.splitn(2, |b| *b == b'\n');
            let key = std::str::from_utf8(parts.next()?).ok()?;
            let v = parts.next().unwrap_or(b"true");
            if key.starts_with("include")
                || key.starts_with("filter.")
                || key.starts_with("extensions.")
                || key.starts_with("submodule.")
                || matches!(
                    key,
                    "core.worktree"
                        | "core.hookspath"
                        | "core.fsmonitor"
                        | "core.attributesfile"
                        | "core.excludesfile"
                        | "core.sparsecheckout"
                        | "core.splitindex"
                )
                || key == "core.bare" && v != b"false"
                || key == "core.repositoryformatversion" && v != b"0"
            {
                return None;
            }
            if matches!(
                key,
                "core.autocrlf" | "core.filemode" | "core.ignorecase" | "core.symlinks"
            ) {
                // Emit only canonical literals, not bytes from the source config.
                let value = if v.eq_ignore_ascii_case(b"true")
                    || v.eq_ignore_ascii_case(b"yes")
                    || v.eq_ignore_ascii_case(b"on")
                    || v == b"1"
                {
                    "true"
                } else if v.eq_ignore_ascii_case(b"false")
                    || v.eq_ignore_ascii_case(b"no")
                    || v.eq_ignore_ascii_case(b"off")
                    || v == b"0"
                {
                    "false"
                } else if key == "core.autocrlf" && v == b"input" {
                    "input"
                } else {
                    return None;
                };
                text.push_str(&format!(" {} = {}\n", &key[5..], value));
            }
        }
        // Never copy the owner's config, authentication details or any executable setting.
        Some(text)
    }
}
