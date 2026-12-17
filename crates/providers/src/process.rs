//! One stdio child per turn. Only the server chooses the executable, working
//! directory, tool policy and prior session. Disconnects are never replayed.
mod claude;
mod image;
pub use image::LocalImage;
mod codex;
pub mod local_probe;
pub use codex::{
    catalog::LocalCatalog,
    plan::ReportedPlan,
    tip::DirectTip,
    usage::{codex_model_label, TokenUsage},
};
pub mod peer;
mod scratch;
pub use scratch::with_inspection_directory;
mod tree;
use crate::{
    readiness::{executable, ExecutableStamp},
    valid, Provider,
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::mpsc::Receiver,
    time::timeout,
};

/// Ephemeral server-only route. This is never serialized into a thread, transcript or argv.
pub struct CodexRoute {
    pub base_url: String,
    pub bearer: String,
    pub data_root: PathBuf,
    pub instance_hex: String,
}

pub struct NativeTurn {
    pub provider: Provider,
    pub cwd: PathBuf,
    pub resume: Option<String>,
    pub prompt: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub writable: bool,
    pub no_tools: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NativeEvent {
    Session(String),
    Sending,
    Sent,
    Started(String),
    ConfirmedTip(DirectTip),
    Text(String),
    /// Only extends the current visible answer; the host rechecks stop
    /// and ownership under its thread lock before appending this text.
    AnswerTail(String),
    Tool(String),
    StartModel(String),
    /// At least one confirmed provider compaction in this turn. No summary
    /// or token count is implied by the notification.
    ContextCompacted,
    Usage(TokenUsage),
    /// Ephemeral direct-turn display. None withdraws an obsolete list.
    ReportedPlan(Option<ReportedPlan>),
    /// Temporary retry intention reported by the provider, never a resend.
    RetryReported(bool),
    Approval {
        id: String,
        description: String,
    },
    ApprovalResolved(String),
    Completed,
    Interrupted,
}
pub enum NativeControl {
    Interrupt,
    Decide { id: String, allow: bool },
}

type Result<T> = std::result::Result<T, String>;
pub type Question<'a> = dyn FnMut(&str) -> Option<String> + Send + 'a;
type Emit<'a> = dyn FnMut(NativeEvent) -> Result<()> + Send + 'a;
const DISCONNECTED: &str =
    "Native provider disconnected. Delivery is uncertain. No automatic retry.";
const PROBE_FRAME_LIMIT: &str = "Native frame exceeds the probe limit.";
const INVALID: &str = "Invalid or uncorrelated native provider response.";
const IO_LIMIT: Duration = Duration::from_secs(15);

enum Purpose<'a, 'b> {
    Standard,
    Direct(Option<DirectTip>),
    Mission(&'a mut Question<'b>),
}

struct Pin {
    path: PathBuf,
    stamp: ExecutableStamp,
    verification: Option<image::Verification>,
}

#[derive(Clone)]
pub struct NativeRuntime {
    pins: [Option<Arc<Pin>>; 2],
}

impl NativeRuntime {
    pub fn from_env() -> Self {
        let pins = ["DREAMING_CODEX_BIN", "DREAMING_CLAUDE_BIN"].map(|key| {
            let path = PathBuf::from(std::env::var_os(key)?);
            if !path.is_absolute() || path.symlink_metadata().ok()?.file_type().is_symlink() {
                return None;
            }
            let path = path.canonicalize().ok()?;
            let stamp = executable(&path)?;
            Some(Arc::new(Pin {
                path,
                stamp,
                verification: None,
            }))
        });
        Self { pins }
    }
    fn binary(&self, provider: Provider) -> Option<&Path> {
        let pin = self.pins[usize::from(provider == Provider::Claude)].as_ref()?;
        pin.valid().then_some(&pin.path)
    }
    pub fn available(&self, provider: Provider) -> bool {
        self.binary(provider).is_some()
    }

    pub async fn run(
        &self,
        turn: NativeTurn,
        controls: Receiver<NativeControl>,
        emit: impl FnMut(NativeEvent) -> Result<()> + Send,
    ) -> Result<()> {
        self.run_scoped(turn, controls, emit, None).await
    }

    /// Only an isolated tools-disabled turn may take owner-supplied instructions.
    pub async fn run_scoped(
        &self,
        turn: NativeTurn,
        controls: Receiver<NativeControl>,
        emit: impl FnMut(NativeEvent) -> Result<()> + Send,
        system: Option<&str>,
    ) -> Result<()> {
        self.run_routed(turn, controls, emit, system, None).await
    }

    pub async fn run_routed(
        &self,
        turn: NativeTurn,
        controls: Receiver<NativeControl>,
        emit: impl FnMut(NativeEvent) -> Result<()> + Send,
        system: Option<&str>,
        route: Option<&CodexRoute>,
    ) -> Result<()> {
        self.execute(turn, controls, emit, system, route, Purpose::Standard)
            .await
    }

    /// Same native policy and send fence, with direct-chat answer
    /// reconciliation. Relay, Supervisor, Mission and Cockpit stay separate.
    pub async fn run_direct_codex(
        &self,
        turn: NativeTurn,
        controls: Receiver<NativeControl>,
        emit: impl FnMut(NativeEvent) -> Result<()> + Send,
        previous: Option<DirectTip>,
    ) -> Result<()> {
        if turn.provider != Provider::Codex || turn.no_tools {
            return Err(INVALID.into());
        }
        // No launch and no implicit new conversation when history was
        // created by an older build or lacks an authenticated previous tip.
        if turn.resume.is_some() != previous.is_some() {
            return Err(codex::tip::UNKNOWN.into());
        }
        self.execute(turn, controls, emit, None, None, Purpose::Direct(previous))
            .await
    }

    /// Only an isolated Mission may receive one owner-authorized question,
    /// selected after session negotiation at the native send fence.
    pub async fn run_mission(
        &self,
        turn: NativeTurn,
        controls: Receiver<NativeControl>,
        emit: impl FnMut(NativeEvent) -> Result<()> + Send,
        question: &mut Question<'_>,
    ) -> Result<()> {
        if turn.provider != Provider::Codex || !turn.no_tools || turn.resume.is_some() {
            return Err(INVALID.into());
        }
        self.execute(turn, controls, emit, None, None, Purpose::Mission(question))
            .await
    }

    async fn execute(
        &self,
        mut turn: NativeTurn,
        mut controls: Receiver<NativeControl>,
        mut emit: impl FnMut(NativeEvent) -> Result<()> + Send,
        system: Option<&str>,
        route: Option<&CodexRoute>,
        purpose: Purpose<'_, '_>,
    ) -> Result<()> {
        if route.is_some()
            && (turn.provider != Provider::Codex
                || turn.model.is_none()
                || turn.writable
                || system.is_some())
        {
            return Err("Unsupported Cockpit route.".into());
        }
        if system.is_some_and(|s| {
            !turn.no_tools
                || turn.resume.is_some()
                || s.trim().is_empty()
                || s.len() > 16384
                || s.contains('\0')
        }) || turn.prompt.trim().is_empty()
            || turn.prompt.len() > 2_097_152
            || turn.prompt.contains('\0')
            || !turn.cwd.is_absolute()
            || !turn.cwd.is_dir()
            || turn
                .model
                .as_ref()
                .is_some_and(|v| !valid(v) || v.trim() != v || v.starts_with('-') || v.len() > 256)
            || turn.resume.as_ref().is_some_and(|v| !valid(v))
            || turn.effort.as_deref().is_some_and(|v| {
                !matches!(
                    v,
                    "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                )
            })
            || turn.writable && (turn.no_tools || turn.provider == Provider::Claude)
            || turn.no_tools && turn.resume.is_some() && turn.provider == Provider::Codex
        {
            return Err("Unsupported native turn or permissions.".into());
        }
        let binary = self
            .launch_path(turn.provider)
            .await
            .ok_or("Native executable unavailable or changed. Check the host configuration.")?;
        let canonical = turn
            .cwd
            .canonicalize()
            .map_err(|_| "Working directory unavailable.")?;
        // Service::open already pins canonical project paths. Never follow
        // a later symlink/junction replacement to a different writable root.
        if (turn.writable || route.is_some())
            && (canonical != turn.cwd || canonical.parent().is_none())
        {
            return Err("The Codex project path changed or is a filesystem root.".into());
        }
        turn.cwd = canonical;
        if binary.starts_with(&turn.cwd) {
            return Err("Native executable must be outside the working directory.".into());
        }
        let mut command = owned_command(binary, &turn.cwd, turn.provider);
        if system.is_some() {
            // Supervisor child temporaries may not spill into the service
            // store, even if a CLI chooses the OS temp path over its cwd.
            for key in ["TMPDIR", "TMP", "TEMP"] {
                command.env(key, &turn.cwd);
            }
        }
        match turn.provider {
            Provider::Codex => codex::configure(&mut command, &turn, route, binary)?,
            Provider::Claude => claude::configure(&mut command, &turn)?,
        }
        // Claude reads private instructions from the isolated working directory.
        // No prompt text, peer data or session credential enters process arguments.
        let _instructions = if turn.provider == Provider::Claude {
            if let Some(text) = system {
                let file = turn.cwd.join(format!(".system-{}", random_id()?));
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut output = options
                    .open(&file)
                    .map_err(|_| "Cannot create private prompt.")?;
                let cleanup = PromptFile(file);
                std::io::Write::write_all(&mut output, text.as_bytes())
                    .map_err(|_| "Cannot write private prompt.")?;
                command.arg("--system-prompt-file").arg(&cleanup.0);
                Some(cleanup)
            } else {
                None
            }
        } else {
            None
        };
        tree::configure(&mut command);
        let mut child = command
            .spawn()
            .map_err(|_| "Native executable could not be started.")?;
        let tree = match tree::attach(&child) {
            Ok(tree) => tree,
            Err(_) => {
                reap(&mut child).await?;
                return Err("Could not establish native process ownership.".into());
            }
        };
        let mut pipe = Pipe {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().ok_or(DISCONNECTED)?),
            partial: vec![],
        };
        let exchange = async {
            match turn.provider {
                Provider::Codex => {
                    codex::run(
                        &turn,
                        &mut pipe,
                        &mut controls,
                        &mut emit,
                        system,
                        route,
                        purpose,
                    )
                    .await
                }
                Provider::Claude => claude::run(&turn, &mut pipe, &mut controls, &mut emit).await,
            }
        };
        let outcome = timeout(Duration::from_secs(3600), exchange).await;
        drop(pipe);
        drop(tree);
        reap(&mut child).await?;
        let event = outcome.map_err(|_| "Native turn deadline expired. No automatic retry.")??;
        emit(event)
    }
}

fn owned_command(binary: &Path, cwd: &Path, provider: Provider) -> Command {
    let mut command = Command::new(binary);
    command
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Do not forward host tokens, connection strings, inherited agent IDs
    // or untrusted loader/preload settings. Each CLI uses its own login.
    for key in [
        "PATH",
        "HOME",
        "USER",
        "USERPROFILE",
        "USERNAME",
        "LOCALAPPDATA",
        "APPDATA",
        "SystemRoot",
        "WINDIR",
        "COMSPEC",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "PATHEXT",
        "PROGRAMFILES",
        "PROGRAMDATA",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
    ] {
        if let Some(v) = std::env::var_os(key) {
            command.env(key, v);
        }
    }
    let home = match provider {
        Provider::Codex => "CODEX_HOME",
        Provider::Claude => "CLAUDE_CONFIG_DIR",
    };
    if let Some(value) = std::env::var_os(home).filter(|v| Path::new(v).is_absolute()) {
        command.env(home, value);
    }
    command
}

// The owner can commit Stop while the Session or Sending callback holds its
// lock. Consume that fence before writing a byte, even if authorization failed.
// Only the post-reap path emits Interrupted. A partial write stays uncertain.
fn ready_to_send(controls: &mut Receiver<NativeControl>, emit: &mut Emit<'_>) -> Result<bool> {
    let decision = emit(NativeEvent::Sending);
    match controls.try_recv() {
        Ok(NativeControl::Interrupt)
        | Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => Ok(false),
        Ok(NativeControl::Decide { .. }) => Err(INVALID.into()),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => decision.map(|_| true),
    }
}

async fn reap(child: &mut tokio::process::Child) -> Result<()> {
    let _ = child.start_kill();
    timeout(Duration::from_secs(5), child.wait())
        .await
        .map_err(|_| "Native process shutdown unconfirmed.")?
        .map_err(|_| "Native process shutdown unconfirmed.")?;
    Ok(())
}

struct Pipe {
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    partial: Vec<u8>,
}

impl Pipe {
    async fn write(&mut self, frame: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&frame).map_err(|_| INVALID)?;
        bytes.push(b'\n');
        let input = self.input.as_mut().ok_or(DISCONNECTED)?;
        timeout(IO_LIMIT, async {
            input.write_all(&bytes).await?;
            input.flush().await
        })
        .await
        .map_err(|_| DISCONNECTED)?
        .map_err(|_| DISCONNECTED.into())
    }
    // Keep the incomplete line across select! cancellations. Don't allocate
    // an unbounded string if a provider writes garbage without a newline.
    async fn read(&mut self) -> Result<Value> {
        self.read_bounded(4 * 1024 * 1024).await
    }

    async fn read_bounded(&mut self, limit: usize) -> Result<Value> {
        loop {
            let chunk = self.output.fill_buf().await.map_err(|_| DISCONNECTED)?;
            if chunk.is_empty() {
                return Err(DISCONNECTED.into());
            }
            let newline = chunk.iter().position(|&v| v == b'\n');
            let size = newline.unwrap_or(chunk.len());
            if self.partial.len() + size > limit {
                return Err(if limit == 4 * 1024 * 1024 {
                    "Native frame exceeds 4 MiB."
                } else {
                    PROBE_FRAME_LIMIT
                }
                .into());
            }
            self.partial.extend_from_slice(&chunk[..size]);
            self.output.consume(size + usize::from(newline.is_some()));
            if newline.is_some() {
                let result = serde_json::from_slice(&self.partial).map_err(|_| INVALID.to_owned());
                self.partial.clear();
                return result;
            }
        }
    }
}

fn identity(value: &Value) -> Result<String> {
    value
        .as_str()
        .filter(|s| valid(s))
        .map(ToOwned::to_owned)
        .ok_or_else(|| INVALID.into())
}
fn random_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Could not create native request identity.")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

struct PromptFile(PathBuf);
impl Drop for PromptFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
