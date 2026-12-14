//! A local operator selection, never a message, grant or executable search.
//! A digest verifies bytes at first use after reopen. The cheap stamp detects
//! ordinary subsequent updates. Neither protects against a compromised account.
use super::{executable, Arc, NativeRuntime, Path, PathBuf, Pin, Provider};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, sync::OnceLock, time::SystemTime};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalImage {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
    digest: [u8; 32],
}

fn hash(path: &Path) -> Option<[u8; 32]> {
    const LIMIT: u64 = 1024 * 1024 * 1024;
    let file = fs::File::open(path).ok()?;
    let n = file.metadata().ok()?.len();
    if n == 0 || n > LIMIT {
        return None;
    }
    let mut h = Sha256::new();
    (std::io::copy(&mut file.take(n + 1), &mut h).ok()? == n).then(|| h.finalize().into())
}

impl LocalImage {
    /// Called on a worker for a vetted local file before the native dialog.
    /// Does not attempt to load, run or sign in to the selected application.
    pub fn inspect(path: &Path) -> Option<Self> {
        if !path.is_absolute() || !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let path = path.canonicalize().ok()?;
        let first = executable(&path)?;
        let metadata = path.metadata().ok()?;
        let digest = hash(&path)?;
        if first != executable(&path)? {
            return None;
        }
        Some(Self {
            path,
            bytes: metadata.len(),
            modified: metadata.modified().ok()?,
            digest,
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn unchanged(&self) -> bool {
        self.path.is_absolute()
            && self.path.symlink_metadata().is_ok_and(|m| {
                m.is_file() && m.len() == self.bytes && m.modified().ok() == Some(self.modified)
            })
            && self.path.canonicalize().is_ok_and(|p| p == self.path)
            && executable(&self.path).is_some()
    }
}

pub(super) struct Verification {
    expected: [u8; 32],
    checked: OnceLock<bool>,
}

impl NativeRuntime {
    /// Replace one native owner slot. None is an explicit disable, not a
    /// request to try PATH or a second environment-supplied executable.
    pub fn with_image(mut self, provider: Provider, image: Option<LocalImage>) -> Self {
        self.pins[usize::from(provider == Provider::Claude)] = image.and_then(|image| {
            let stamp = executable(&image.path)?;
            if !image.unchanged() {
                return None;
            }
            Some(Arc::new(Pin {
                path: image.path,
                stamp,
                verification: Some(Verification {
                    expected: image.digest,
                    checked: OnceLock::new(),
                }),
            }))
        });
        self
    }

    pub(super) async fn launch_path(&self, provider: Provider) -> Option<&Path> {
        let pin = self.pins[usize::from(provider == Provider::Claude)].as_ref()?;
        self.binary(provider)?;
        if pin
            .verification
            .as_ref()
            .is_some_and(|v| v.checked.get().is_none())
        {
            let pin = pin.clone();
            tokio::task::spawn_blocking(move || {
                if let Some(v) = &pin.verification {
                    v.checked
                        .get_or_init(|| hash(&pin.path) == Some(v.expected));
                }
            })
            .await
            .ok()?;
        }
        self.binary(provider)
    }
}

impl Pin {
    pub(super) fn valid(&self) -> bool {
        !self
            .verification
            .as_ref()
            .is_some_and(|v| v.checked.get() == Some(&false))
            && executable(&self.path).as_ref() == Some(&self.stamp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn inspect_is_not_execution_and_the_saved_digest_must_match_on_first_use() {
        let executable = std::env::current_exe().unwrap();
        let mut image = LocalImage::inspect(&executable).unwrap();
        image.digest[0] ^= 1;
        let runtime = NativeRuntime::from_env().with_image(Provider::Codex, Some(image));
        assert!(runtime.available(Provider::Codex));
        assert!(runtime.launch_path(Provider::Codex).await.is_none());
        assert!(!runtime.clone().available(Provider::Codex));
        let approved = LocalImage::inspect(&executable).unwrap();
        let runtime = runtime.with_image(Provider::Codex, Some(approved));
        assert_eq!(
            runtime.launch_path(Provider::Codex).await,
            Some(executable.canonicalize().unwrap().as_path())
        );
        assert!(!runtime
            .with_image(Provider::Codex, None)
            .available(Provider::Codex));
    }
}
