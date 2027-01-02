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

// A stamp follows directory links. The pinned canonical name must also
// remain that exact ordinary path, even if the linked target has the same
// inode and bytes. This is a point-in-time check, not an atomic path lease.
fn ordinary_canonical_image(path: &Path) -> bool {
    path.is_absolute()
        && path.symlink_metadata().is_ok_and(|meta| {
            if !meta.is_file() {
                return false;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                // FILE_ATTRIBUTE_REPARSE_POINT: existing owner selection rule.
                if meta.file_attributes() & 0x400 != 0 {
                    return false;
                }
            }
            true
        })
        && path.canonicalize().is_ok_and(|canonical| canonical == path)
}

impl Pin {
    pub(super) fn valid(&self) -> bool {
        !self
            .verification
            .as_ref()
            .is_some_and(|v| v.checked.get() == Some(&false))
            && ordinary_canonical_image(&self.path)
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

    #[cfg(unix)]
    #[tokio::test]
    async fn same_image_stamp_does_not_keep_a_changed_canonical_parent_ready() {
        use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};

        // Owned disposable private directory and inert bytes with executable
        // file mode. Never spawn or execute these bytes, or change the process
        // environment to install a fixture provider.
        struct FixtureDir(PathBuf);
        impl Drop for FixtureDir {
            fn drop(&mut self) {
                let approved = self.0.join("approved");
                let moved = self.0.join("moved");
                let _ = fs::remove_file(self.0.join("initial-alias"));
                let _ = fs::remove_file(&approved); // the deliberate symlink, if present
                for dir in [approved, moved] {
                    let _ = fs::remove_file(dir.join("fixture-image"));
                    let _ = fs::remove_dir(dir);
                }
                let _ = fs::remove_dir(&self.0);
            }
        }
        let root = std::env::temp_dir().canonicalize().unwrap()
            .join(format!(".dreaming-image-pin-{}", super::super::random_id().unwrap()));
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&root).unwrap();
        let guard = FixtureDir(root);
        let approved = guard.0.join("approved");
        let moved = guard.0.join("moved");
        fs::create_dir(&approved).unwrap();
        let path = approved.join("fixture-image");
        let raw = b"inert image pin fixture, never execute";
        fs::write(&path, raw).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(path.canonicalize().unwrap(), path);
        let before = executable(&path).unwrap();

        // Two saved owner pins: one has already verified the digest; one
        // must not read/verify the bytes after the canonical name changes.
        let empty = || NativeRuntime { pins: [None, None] };
        let saved = |runtime: NativeRuntime| {
            runtime.with_image(Provider::Codex, Some(LocalImage::inspect(&path).unwrap()))
        };
        let verified = saved(empty());
        let pending = saved(empty());
        // Mirror the existing env pin's exact resolved canonical name/no
        // digest verification, without setting env vars. A parent alias at
        // initial selection is legitimate when the stored target is ordinary.
        let initial_alias = guard.0.join("initial-alias");
        symlink(&approved, &initial_alias).unwrap();
        let resolved = initial_alias.join("fixture-image").canonicalize().unwrap();
        assert_eq!(resolved, path);
        let env_pin = NativeRuntime {
            pins: [Some(Arc::new(Pin {
                stamp: executable(&resolved).unwrap(),
                path: resolved,
                verification: None,
            })), None],
        };
        for runtime in [&verified, &pending, &env_pin] {
            assert!(runtime.available(Provider::Codex));
        }
        assert_eq!(verified.launch_path(Provider::Codex).await, Some(path.as_path()));
        assert_eq!(env_pin.launch_path(Provider::Codex).await, Some(path.as_path()));
        let verification = |runtime: &NativeRuntime| {
            runtime.pins[0].as_ref().unwrap().verification.as_ref().unwrap()
                .checked.get().copied()
        };
        assert_eq!(verification(&verified), Some(true));
        assert_eq!(verification(&pending), None);

        fs::rename(&approved, &moved).unwrap();
        symlink(&moved, &approved).unwrap();
        assert!(path.symlink_metadata().unwrap().is_file(), "leaf still ordinary");
        assert_ne!(path.canonicalize().unwrap(), path, "approved name now aliases another path");
        assert!(executable(&path).as_ref() == Some(&before), "exact original executable stamp");
        assert_eq!(fs::read(&path).unwrap().as_slice(), raw);
        for runtime in [&verified, &pending, &env_pin] {
            assert!(!runtime.available(Provider::Codex));
            assert!(runtime.launch_path(Provider::Codex).await.is_none());
        }
        assert_eq!(verification(&verified), Some(true));
        assert_eq!(verification(&pending), None, "do not hash through an aliased pin");

        // No implicit rebind. A genuinely restored original exact name is
        // accepted only if the existing file stamp/digest still matches.
        fs::remove_file(&approved).unwrap();
        fs::rename(&moved, &approved).unwrap();
        assert!(executable(&path).as_ref() == Some(&before));
        for runtime in [&verified, &pending, &env_pin] {
            assert!(runtime.available(Provider::Codex));
            assert_eq!(runtime.launch_path(Provider::Codex).await, Some(path.as_path()));
        }
        assert_eq!(verification(&pending), Some(true));
        assert!(!verified.with_image(Provider::Codex, None).available(Provider::Codex));
    }
}
