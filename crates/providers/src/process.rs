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
#[cfg(test)]
mod mcp_fixture;
#[cfg(all(test, target_os = "linux"))]
mod model_stdio_fixture;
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
        // Stop may have been committed after the host accepted a turn but
        // before this worker first ran. No native child exists yet, so
        // honour the same initial-control fence without starting a CLI.
        let early_stop = early_prelaunch_stop_eligible(&turn, route);
        if early_stop && prelaunch_interrupted(&mut controls) {
            return emit(NativeEvent::Interrupted);
        }
        let binary = self.launch_path(turn.provider).await;
        // A Stop queued during image verification also precedes any
        // native launch. Do not turn that local cancellation into a
        // provider launch or an unavailable-image failure.
        if early_stop && prelaunch_interrupted(&mut controls) {
            return emit(NativeEvent::Interrupted);
        }
        let binary = binary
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
        // This is a point-in-time check, not an atomic spawn fence. A Stop
        // racing after it still uses the adapter and owned-child reap.
        if prelaunch_interrupted(&mut controls) {
            return emit(NativeEvent::Interrupted);
        }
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

// The routed and writable adapters perform additional owner-controlled
// configuration checks before spawn. Do not replace those existing outcomes
// with an earlier resource-cancellation result. For ordinary Claude also
// retain malformed-resume errors: this reuses its exact pure binding check
// ONLY to decide when a Stop may be consumed, not to accept/reject a turn.
fn early_prelaunch_stop_eligible(turn: &NativeTurn, route: Option<&CodexRoute>) -> bool {
    route.is_none()
        && !turn.writable
        && (turn.provider != Provider::Claude
            || turn.resume.as_ref().is_none_or(|id| {
                crate::protocol::continuable(&crate::Binding {
                    provider: Provider::Claude,
                    instance_id: String::new(),
                    session_id: id.clone(),
                    thread_id: String::new(),
                })
            }))
}

// Mirror the adapters' initial pre-dispatch rule: any queued control
// (including an unexpected decision) or disconnected receiver stops setup.
// There is no child, approval, prompt delivery or provider receipt here.
fn prelaunch_interrupted(controls: &mut Receiver<NativeControl>) -> bool {
    !matches!(
        controls.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    )
}

// The owner can commit Stop while the Session or Sending callback holds its
// lock. Consume that fence before writing a byte, even if authorization failed.
// After a child starts, only the post-reap path emits Interrupted.
// A partial write stays uncertain.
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

#[cfg(all(test, unix))]
mod prelaunch_stop_tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, PermissionsExt},
    };

    #[tokio::test]
    async fn queued_control_interrupts_before_native_launch_or_image_failure() {
        // The approved inert file is inside the first canonical working
        // directory, so even without the early gate the existing location
        // fence prevents launch. The bytes are only an ASCII comment, not
        // executable commands even if interpreted as shell text.
        struct FixtureDir(PathBuf);
        impl Drop for FixtureDir {
            fn drop(&mut self) {
                let _ = fs::remove_file(self.0.join("fixture-image"));
                let _ = fs::remove_dir(self.0.join("validation-cwd"));
                let _ = fs::remove_dir(&self.0);
            }
        }
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!(".dreaming-prelaunch-stop-{}", random_id().unwrap()));
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&root).unwrap();
        let guard = FixtureDir(root);
        let image = guard.0.join("fixture-image");
        let raw = b"# Inert fixture; no executable commands.\n";
        fs::write(&image, raw).unwrap();
        fs::set_permissions(&image, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(image.canonicalize().unwrap(), image);
        let empty = || NativeRuntime { pins: [None, None] };
        for provider in [Provider::Codex, Provider::Claude] {
            let approved =
                empty().with_image(provider, Some(LocalImage::inspect(&image).unwrap()));
            assert!(approved.available(provider));
            let no_pin = empty();
            assert!(!no_pin.available(provider));
            let turn = || NativeTurn {
                provider,
                cwd: guard.0.clone(),
                resume: None,
                prompt: "Never dispatched fixture prompt.".into(),
                model: None,
                effort: None,
                writable: false,
                no_tools: false,
            };
            for runtime in [&approved, &no_pin] {
                // Before any Session or approval, even an unexpected queued
                // decision follows the existing initial adapter stop rule.
                for control in [
                    Some(NativeControl::Interrupt),
                    None,
                    Some(NativeControl::Decide {
                        id: "no-approval".into(),
                        allow: false,
                    }),
                ] {
                    let (tx, rx) = tokio::sync::mpsc::channel(1);
                    let keep_sender = match control {
                        Some(control) => {
                            assert!(tx.try_send(control).is_ok());
                            Some(tx)
                        }
                        None => {
                            drop(tx);
                            None
                        }
                    };
                    let mut events = Vec::new();
                    let outcome = runtime
                        .run(turn(), rx, |event| {
                            events.push(event);
                            Ok(())
                        })
                        .await;
                    drop(keep_sender);
                    assert_eq!(outcome, Ok(()));
                    assert_eq!(events, [NativeEvent::Interrupted]);
                }
            }
            // Empty, still-open control channel: the exact existing
            // prelaunch errors remain, with no fabricated provider event.
            for (runtime, expected) in [
                (&approved, "Native executable must be outside the working directory."),
                (&no_pin, "Native executable unavailable or changed. Check the host configuration."),
            ] {
                let (tx, rx) = tokio::sync::mpsc::channel(1);
                let mut events = Vec::new();
                let outcome = runtime
                    .run(turn(), rx, |event| {
                        events.push(event);
                        Ok(())
                    })
                    .await;
                drop(tx);
                assert_eq!(outcome, Err(expected.to_owned()));
                assert!(events.is_empty());
            }
            // Generic request validation remains before the control gate.
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            assert!(tx.try_send(NativeControl::Interrupt).is_ok());
            let mut invalid = turn();
            invalid.prompt.clear();
            let mut events = Vec::new();
            let outcome = approved
                .run(invalid, rx, |event| {
                    events.push(event);
                    Ok(())
                })
                .await;
            drop(tx);
            assert_eq!(outcome, Err("Unsupported native turn or permissions.".into()));
            assert!(events.is_empty());
        }

        // The separate canonical cwd permits the existing provider-specific
        // configure checks to be reached; exact malformed inputs still fail
        // before spawn. If a shape check alone regresses, the queued control
        // remains for the final gate. These are not child-ownership tests.
        let validation_cwd = guard.0.join("validation-cwd");
        fs::create_dir(&validation_cwd).unwrap();
        assert_eq!(validation_cwd.canonicalize().unwrap(), validation_cwd);
        assert!(!image.starts_with(&validation_cwd));
        let make = |provider| NativeTurn {
            provider,
            cwd: validation_cwd.clone(),
            resume: None,
            prompt: "Never dispatched fixture prompt.".into(),
            model: Some("fixture-model".into()),
            effort: None,
            writable: false,
            no_tools: false,
        };
        let claude =
            empty().with_image(Provider::Claude, Some(LocalImage::inspect(&image).unwrap()));
        let mut valid_resume = make(Provider::Claude);
        valid_resume.resume = Some("123e4567-e89b-12d3-a456-426614174000".into());
        assert!(early_prelaunch_stop_eligible(&valid_resume, None));
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        assert!(tx.try_send(NativeControl::Interrupt).is_ok());
        let mut events = Vec::new();
        let outcome = empty()
            .run(valid_resume, rx, |event| {
                events.push(event);
                Ok(())
            })
            .await;
        drop(tx);
        assert_eq!(outcome, Ok(()));
        assert_eq!(events, [NativeEvent::Interrupted]);

        let mut malformed = make(Provider::Claude);
        malformed.resume = Some("not-a-uuid".into());
        assert!(!early_prelaunch_stop_eligible(&malformed, None));
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        assert!(tx.try_send(NativeControl::Interrupt).is_ok());
        let mut events = Vec::new();
        let outcome = claude
            .run(malformed, rx, |event| {
                events.push(event);
                Ok(())
            })
            .await;
        drop(tx);
        assert_eq!(outcome, Err("Claude requires a verified session UUID.".into()));
        assert!(events.is_empty());

        let codex =
            empty().with_image(Provider::Codex, Some(LocalImage::inspect(&image).unwrap()));
        for (data_root, instance_hex) in [
            (PathBuf::from("relative-invalid"), "a".repeat(64)),
            (guard.0.join("missing-private-data"), "not-a-digest".into()),
        ] {
            let route = CodexRoute {
                data_root,
                instance_hex,
                base_url: "http://127.0.0.1:9".into(),
                bearer: "inert-fixture-value".into(),
            };
            let turn = make(Provider::Codex);
            assert!(!early_prelaunch_stop_eligible(&turn, Some(&route)));
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            assert!(tx.try_send(NativeControl::Interrupt).is_ok());
            let mut events = Vec::new();
            let outcome = codex
                .run_routed(
                    turn,
                    rx,
                    |event| {
                        events.push(event);
                        Ok(())
                    },
                    None,
                    Some(&route),
                )
                .await;
            drop(tx);
            assert_eq!(
                outcome,
                Err("Cockpit session folder unavailable. Check the private data location or start a new chat.".into())
            );
            assert!(events.is_empty());
        }
        // Writable work still reaches its existing owner-controlled setup.
        // Check eligibility only; do not inspect real login directories.
        let mut writable = make(Provider::Codex);
        writable.writable = true;
        assert!(!early_prelaunch_stop_eligible(&writable, None));
        assert_eq!(fs::read(&image).unwrap().as_slice(), raw);
        assert_eq!(fs::read_dir(&validation_cwd).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&guard.0).unwrap().count(), 2);
        assert!(!guard.0.join("missing-private-data").exists());
    }
}
