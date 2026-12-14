//! One explicitly pinned external harness, authenticated by an inherited private
//! pipe. There is no socket, shell, discovery or client-supplied executable.
use super::*;
use crate::{Binding, Endpoint};

#[derive(Clone)]
pub struct Peer {
    pin: Arc<Pin>,
    endpoint: Endpoint,
}
impl Peer {
    pub fn from_env(project: &str, data: &Path) -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("DREAMING_PEER_BIN")?);
        if !path.is_absolute() || path.symlink_metadata().ok()?.file_type().is_symlink() {
            return None;
        }
        let path = path.canonicalize().ok()?;
        if path.starts_with(project) || path.starts_with(data) {
            return None;
        }
        let origin = std::env::var("DREAMING_PEER_ID")
            .ok()
            .filter(|v| valid(v))?;
        let session_id = std::env::var("DREAMING_PEER_SESSION")
            .ok()
            .filter(|v| valid(v))?;
        let provider = match std::env::var("DREAMING_PEER_PROVIDER").ok()?.as_str() {
            "codex" => Provider::Codex,
            "claude" => Provider::Claude,
            _ => return None,
        };
        let stamp = executable(&path)?;
        Some(Self {
            pin: Arc::new(Pin {
                path,
                stamp,
                verification: None,
            }),
            endpoint: Endpoint {
                actor: "external".into(),
                generation: 1,
                binding: Binding {
                    provider,
                    instance_id: origin.clone(),
                    thread_id: session_id.clone(),
                    session_id,
                },
                link_origin: Some(origin),
            },
        })
    }
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }
    pub fn available(&self) -> bool {
        executable(&self.pin.path).as_ref() == Some(&self.pin.stamp)
    }

    /// Exactly one negotiated offer, two remote receipts and one correlated
    /// reply. The caller validates each frame and commits before acknowledging.
    pub async fn exchange(
        &self,
        project: &Path,
        data: &Path,
        mut handle: impl FnMut(usize, &[u8]) -> Result<Vec<Vec<u8>>> + Send,
    ) -> Result<()> {
        if !self.available() {
            return Err("Pinned peer unavailable.".into());
        }
        // Give this offer its own disposable cwd. A peer interrupted before
        // the first receipt must not leave unknown files in the owner store.
        let scratch = scratch::Scratch::peer(project, data, &self.pin.path)?;
        let mut command = Command::new(&self.pin.path);
        command
            .arg("--dreaming-peer-stdio")
            .current_dir(scratch.path())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        tree::configure(&mut command);
        let mut child = command
            .spawn()
            .map_err(|_| "External harness did not start.")?;
        let tree = tree::attach(&child).map_err(|_| "Peer process ownership unavailable.")?;
        let mut pipe = Pipe {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().ok_or(DISCONNECTED)?),
            partial: vec![],
        };
        let exchange = async {
            for index in 0..4 {
                let frame = pipe.read().await?;
                let bytes = serde_json::to_vec(&frame).map_err(|_| INVALID)?;
                for reply in handle(index, &bytes)? {
                    let input = pipe.input.as_mut().ok_or(DISCONNECTED)?;
                    input.write_all(&reply).await.map_err(|_| DISCONNECTED)?;
                    input.flush().await.map_err(|_| DISCONNECTED)?;
                }
            }
            Ok(())
        };
        let result = timeout(Duration::from_secs(90), exchange).await;
        drop(pipe);
        drop(tree);
        reap(&mut child).await?;
        result.map_err(|_| "External harness deadline expired.".to_string())?
    }
}
