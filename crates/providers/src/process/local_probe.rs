//! Opt-in local Codex stdio diagnostics; not a provider session or sandbox.

use super::{reap, tree, Pipe, PROBE_FRAME_LIMIT};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::BufReader, process::Command, time::timeout};

const DEADLINE: Duration = Duration::from_secs(3);
const INITIALIZE_ID: &str = "dreaming-local-probe-v1";
const MAX_INITIALIZE_OUTPUT: usize = 8 * 1024;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    InitializeObserved,
    UnsupportedPlatform,
    InvalidExecutable,
    InvalidScratch,
    LaunchFailed,
    ProcessOwnershipUnavailable,
    TimedOut,
    UnreadableOutput,
    OutputTooLarge,
    InitializeRejected,
    UnrecognizedInitialize,
    CleanupUnconfirmed,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Shutdown {
    NotStarted,
    ChildReaped,
    Unconfirmed,
}

#[derive(Serialize)]
pub struct Report {
    schema_version: u8,
    provider: &'static str,
    check: &'static str,
    status: Status,
    child_exit: &'static str,
    shutdown: Shutdown,
    account: &'static str,
    capabilities: &'static str,
    inference: &'static str,
}

impl Report {
    pub fn succeeded(&self) -> bool {
        matches!(self.status, Status::InitializeObserved)
    }
}

fn private_scratch(path: &Path) -> Option<PathBuf> {
    // Explicit, empty scratch only. No default home discovery or deletion.
    if !path.is_absolute() || !path.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let path = path.canonicalize().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = path.metadata().ok()?;
        // SAFETY: geteuid takes no arguments and has no preconditions.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return None;
        }
    }
    fs::read_dir(&path).ok()?.next().is_none().then_some(path)
}

fn explicit_executable(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let path = path.canonicalize().ok()?;
    super::executable(&path)?;
    Some(path)
}

fn parse_initialize(reply: &Value, home: &Path) -> Status {
    if reply["id"] != INITIALIZE_ID || reply.get("method").is_some() {
        return Status::UnrecognizedInitialize;
    }
    if !reply["error"].is_null() {
        return if reply.get("result").is_some() {
            Status::UnrecognizedInitialize
        } else {
            Status::InitializeRejected
        };
    }
    let result = &reply["result"];
    let valid = result["codexHome"]
        .as_str()
        .is_some_and(|s| Path::new(s) == home)
        && result["userAgent"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
        && result["platformFamily"] == env::consts::FAMILY
        && result["platformOs"] == env::consts::OS;
    if valid {
        Status::InitializeObserved
    } else {
        Status::UnrecognizedInitialize
    }
}

/// Caller must select a trusted installation and own the empty directory.
/// A local protocol observation makes no claim about login or inference.
pub async fn inspect(supplied: &Path, scratch: &Path) -> Report {
    let mut report = Report {
        schema_version: 1,
        provider: "codex",
        check: "local_stdio_initialize_only",
        status: Status::InvalidExecutable,
        child_exit: "not_observed",
        shutdown: Shutdown::NotStarted,
        account: "not_checked",
        capabilities: "not_checked",
        inference: "not_checked",
    };
    if !cfg!(target_os = "linux") {
        report.status = Status::UnsupportedPlatform;
        return report;
    }
    let Some(path) = explicit_executable(supplied) else {
        return report;
    };
    let Some(home) = private_scratch(scratch) else {
        report.status = Status::InvalidScratch;
        return report;
    };
    let mut command = Command::new(path);
    command
        .args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            r#"cli_auth_credentials_store="file""#,
            "-c",
            "analytics.enabled=false",
            "-c",
            "mcp_servers={}",
            "-c",
            r#"web_search="disabled""#,
            "-c",
            "features.apps=false",
            "-c",
            "features.hooks=false",
            "-c",
            "features.multi_agent=false",
        ])
        .current_dir(&home)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    for name in [
        "HOME",
        "CODEX_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "TMPDIR",
        "TMP",
        "TEMP",
    ] {
        command.env(name, &home);
    }
    tree::configure(&mut command);
    let Ok(mut child) = command.spawn() else {
        report.status = Status::LaunchFailed;
        return report;
    };
    let status = match tree::attach(&child) {
        Ok(tree) => {
            let status = if let Some(stdout) = child.stdout.take() {
                let mut pipe = Pipe {
                    input: child.stdin.take(),
                    output: BufReader::new(stdout),
                    partial: Vec::new(),
                };
                match timeout(DEADLINE, initialize(&mut pipe, &home)).await {
                    Ok(status) => status,
                    Err(_) => Status::TimedOut,
                }
            } else {
                Status::UnreadableOutput
            };
            // Do not wait before closing our group, whose PID needs to remain
            // reserved. We report cleanup separately from any natural exit.
            drop(tree);
            status
        }
        Err(_) => Status::ProcessOwnershipUnavailable,
    };
    if reap(&mut child).await.is_ok() {
        report.shutdown = Shutdown::ChildReaped;
        report.status = status;
    } else {
        report.shutdown = Shutdown::Unconfirmed;
        report.status = Status::CleanupUnconfirmed;
    }
    report
}

async fn initialize(pipe: &mut Pipe, home: &Path) -> Status {
    if pipe
        .write(json!({
            "id": INITIALIZE_ID,
            "method": "initialize",
            "params": {
                "clientInfo": { "name": "dreaming-provider-check", "version": "1" },
                "capabilities": { "experimentalApi": false }
            }
        }))
        .await
        .is_err()
    {
        return Status::UnreadableOutput;
    }
    let reply = match pipe.read_bounded(MAX_INITIALIZE_OUTPUT).await {
        Ok(reply) => reply,
        Err(error) if error == PROBE_FRAME_LIMIT => return Status::OutputTooLarge,
        Err(_) => return Status::UnrecognizedInitialize,
    };
    let status = parse_initialize(&reply, home);
    if matches!(status, Status::InitializeObserved)
        && pipe
            .write(json!({ "method": "initialized" }))
            .await
            .is_err()
    {
        return Status::UnreadableOutput;
    }
    status
}
