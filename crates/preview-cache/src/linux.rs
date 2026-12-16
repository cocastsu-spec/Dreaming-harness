use super::*;
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

const SCHEMA: u8 = 1;
const MANIFEST_NAME: &str = "entry.json";
const MAX_MANIFEST: usize = 4096;
const ASSET_NAMES: [&str; 3] = ["index", "script", "style"];

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    key: Digest,
    epoch: NonZeroU64,
    pins: OutputPins,
    sizes: [usize; 3],
}

struct Entry {
    since: Instant,
    sizes: [usize; 3],
}

struct State {
    active: bool,
    entries: BTreeMap<Digest, Entry>,
    bytes: usize,
}

/// A process-scoped private cache. The trusted host selects the owner parent
/// directory, approves the fixture, and revokes on loss of its live grant.
/// Each instance has an independent root and memory attestation registry.
pub struct OwnerCache {
    folder: tempfile::TempDir,
    dir: File,
    epoch: NonZeroU64,
    anchor: Arc<()>,
    state: Mutex<State>,
    limits: Limits,
}

impl OwnerCache {
    pub fn create(parent: &Path, epoch: NonZeroU64) -> Result<Self, Error> {
        Self::with_limits(parent, epoch, Limits::default())
    }

    pub fn with_limits(parent: &Path, epoch: NonZeroU64, limits: Limits) -> Result<Self, Error> {
        let limits = limits.validate()?;
        if !parent.is_absolute() || fs::canonicalize(parent).ok().as_deref() != Some(parent) {
            return Err(Error::InvalidOwnerDirectory);
        }
        open_private_dir(parent).map_err(|_| Error::InvalidOwnerDirectory)?;
        let folder = tempfile::Builder::new()
            .prefix("dreaming-preview-cache-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .map_err(|_| Error::Io)?;
        let dir = open_private_dir(folder.path()).map_err(|_| Error::InvalidOwnerDirectory)?;
        Ok(Self {
            folder,
            dir,
            epoch,
            anchor: Arc::new(()),
            state: Mutex::new(State {
                active: true,
                entries: BTreeMap::new(),
                bytes: 0,
            }),
            limits,
        })
    }

    /// The caller must obtain the approved snapshot and all recipe stamps
    /// independently of the child. No path, command or environment is passed
    /// to this cache, and an unknown recipe should simply never be prepared.
    pub fn prepare(&self, recipe: FixtureRecipe) -> Result<PreparedFixture, Error> {
        let state = self.state.lock().map_err(|_| Error::Io)?;
        if !state.active {
            return Err(Error::ScopeRevoked);
        }
        Ok(PreparedFixture {
            key: recipe.key(),
            pins: recipe.expected,
            anchor: self.anchor.clone(),
            epoch: self.epoch,
        })
    }

    /// Terminal, same-process revocation. Later lookups cannot recover a prior
    /// authorization. A consumer must still recheck its own live grant before
    /// releasing bytes that have already been returned.
    pub fn revoke(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.active = false;
        }
    }

    pub fn lookup(&self, prepared: &PreparedFixture) -> Lookup {
        let Ok(state) = self.state.lock() else {
            return Lookup::Miss(Miss::Unavailable);
        };
        if let Err(error) = self.admit(&state, prepared) {
            return Lookup::Miss(match error {
                Error::ScopeRevoked => Miss::ScopeRevoked,
                _ => Miss::BindingMismatch,
            });
        }
        let Some(entry) = state.entries.get(&prepared.key) else {
            return Lookup::Miss(Miss::Absent);
        };
        if entry.since.elapsed() >= self.limits.ttl {
            return Lookup::Miss(Miss::Expired);
        }
        let start = Instant::now();
        match self.verify_entry(prepared, entry, start) {
            Ok(assets) => Lookup::Hit(assets),
            Err(Error::Deadline) => Lookup::Miss(Miss::Unavailable),
            Err(_) => Lookup::Miss(Miss::Corrupt),
        }
    }

    /// Publish only outputs matching the independent host pins. A published
    /// entry is never changed/replaced, even if unreadable or expired.
    pub fn store(&self, prepared: &PreparedFixture, assets: &Assets) -> Result<Store, Error> {
        let mut state = self.state.lock().map_err(|_| Error::Io)?;
        self.admit(&state, prepared)?;
        let start = Instant::now();
        if assets.pins() != prepared.pins {
            return Err(Error::OutputMismatch);
        }
        if let Some(prior) = state.entries.get(&prepared.key) {
            if prior.since.elapsed() >= self.limits.ttl {
                return Ok(Store::Expired);
            }
            return match self.verify_entry(prepared, prior, start) {
                Ok(_) => Ok(Store::VerifiedExisting),
                Err(Error::Deadline) => Err(Error::Deadline),
                Err(_) => Ok(Store::Corrupt),
            };
        }
        let sizes = assets.sizes();
        let manifest = Manifest {
            schema: SCHEMA,
            key: prepared.key,
            epoch: prepared.epoch,
            pins: prepared.pins,
            sizes,
        };
        let manifest = serde_json::to_vec(&manifest).map_err(|_| Error::Io)?;
        let cost = sizes.iter().sum::<usize>() + manifest.len();
        if state.entries.len() >= self.limits.entries
            || state.bytes.saturating_add(cost) > self.limits.bytes
        {
            return Ok(Store::AtCapacity);
        }

        self.live_directory()?;
        self.check_deadline(start)?;
        let stage = tempfile::Builder::new()
            .prefix(".stage-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(self.folder.path())
            .map_err(|_| Error::Io)?;
        let staging = open_private_dir(stage.path()).map_err(|_| Error::Io)?;
        for (index, kind) in AssetKind::ALL.into_iter().enumerate() {
            self.check_deadline(start)?;
            write_new(&staging, ASSET_NAMES[index], assets.get(kind)).map_err(|_| Error::Io)?;
        }
        self.check_deadline(start)?;
        write_new(&staging, MANIFEST_NAME, &manifest).map_err(|_| Error::Io)?;
        staging.sync_all().map_err(|_| Error::Io)?;
        self.check_deadline(start)?;
        self.live_directory()?;
        let stage_name = stage
            .path()
            .file_name()
            .and_then(|x| x.to_str())
            .ok_or(Error::Io)?;
        rename_absent(&self.dir, stage_name, &prepared.key.to_string()).map_err(|_| Error::Io)?;
        self.dir.sync_all().map_err(|_| Error::Io)?;
        state.entries.insert(
            prepared.key,
            Entry {
                since: Instant::now(),
                sizes,
            },
        );
        state.bytes += cost;
        Ok(Store::Published)
    }

    fn check_deadline(&self, start: Instant) -> Result<(), Error> {
        if start.elapsed() >= self.limits.operation_budget {
            Err(Error::Deadline)
        } else {
            Ok(())
        }
    }

    fn admit(&self, state: &State, prepared: &PreparedFixture) -> Result<(), Error> {
        if !state.active {
            return Err(Error::ScopeRevoked);
        }
        if !Arc::ptr_eq(&self.anchor, &prepared.anchor) || prepared.epoch != self.epoch {
            return Err(Error::BindingMismatch);
        }
        Ok(())
    }

    fn live_directory(&self) -> Result<(), Error> {
        let prior = self.dir.metadata().map_err(|_| Error::Io)?;
        let current = open_private_dir(self.folder.path()).map_err(|_| Error::Io)?;
        let current = current.metadata().map_err(|_| Error::Io)?;
        if prior.dev() != current.dev() || prior.ino() != current.ino() {
            return Err(Error::Io);
        }
        Ok(())
    }

    fn verify_entry(
        &self,
        prepared: &PreparedFixture,
        entry: &Entry,
        start: Instant,
    ) -> Result<Assets, Error> {
        self.live_directory()?;
        self.check_deadline(start)?;
        let directory = open_at(
            &self.dir,
            &prepared.key.to_string(),
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        )
        .map_err(|_| Error::Io)?;
        check_dir_metadata(&directory).map_err(|_| Error::Io)?;
        let manifest_bytes =
            read_file(&directory, MANIFEST_NAME, MAX_MANIFEST, None).map_err(|_| Error::Io)?;
        let manifest: Manifest = serde_json::from_slice(&manifest_bytes).map_err(|_| Error::Io)?;
        if manifest.schema != SCHEMA
            || manifest.key != prepared.key
            || manifest.epoch != self.epoch
            || manifest.pins != prepared.pins
            || manifest.sizes != entry.sizes
        {
            return Err(Error::OutputMismatch);
        }
        let mut values = [Vec::new(), Vec::new(), Vec::new()];
        for (index, kind) in AssetKind::ALL.into_iter().enumerate() {
            self.check_deadline(start)?;
            let bytes = read_file(
                &directory,
                ASSET_NAMES[index],
                MAX_ASSET_BYTES,
                Some(entry.sizes[index]),
            )
            .map_err(|_| Error::Io)?;
            if Digest::of(&bytes) != prepared.pins.get(kind) {
                return Err(Error::OutputMismatch);
            }
            values[index] = bytes;
        }
        self.check_deadline(start)?;
        if entry.since.elapsed() >= self.limits.ttl {
            return Err(Error::Deadline);
        }
        Assets::from_array(values)
    }

    #[cfg(test)]
    fn path(&self) -> std::path::PathBuf {
        self.folder.path().to_owned()
    }
}

fn uid() -> u32 {
    // SAFETY: parameterless kernel identity query.
    unsafe { libc::geteuid() }
}

fn check_dir_metadata(directory: &File) -> io::Result<()> {
    let meta = directory.metadata()?;
    if meta.is_dir() && meta.uid() == uid() && meta.mode() & 0o077 == 0 {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn open_private_dir(path: &Path) -> io::Result<File> {
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)?;
    check_dir_metadata(&dir)?;
    Ok(dir)
}

fn component(name: &str) -> io::Result<CString> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    CString::new(name).map_err(|_| io::ErrorKind::InvalidInput.into())
}

fn open_at(parent: &File, name: &str, flags: i32, mode: libc::mode_t) -> io::Result<File> {
    let name = component(name)?;
    // SAFETY: parent is a live owned directory fd; name is exactly one
    // nonempty NUL-terminated component, kept live for the syscall.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            mode,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful open returns a fresh owned file descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn write_new(parent: &File, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut file = open_at(
        parent,
        name,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )?;
    file.write_all(bytes)?;
    file.set_permissions(Permissions::from_mode(0o400))?;
    file.sync_all()
}

fn readable_regular(file: &File, cap: usize, expected: Option<usize>) -> io::Result<u64> {
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != uid()
        || meta.nlink() != 1
        || meta.mode() & 0o777 != 0o400
        || meta.len() == 0
        || meta.len() > cap as u64
        || expected.is_some_and(|n| meta.len() != n as u64)
    {
        Err(io::ErrorKind::InvalidData.into())
    } else {
        Ok(meta.len())
    }
}

fn read_file(
    parent: &File,
    name: &str,
    cap: usize,
    expected: Option<usize>,
) -> io::Result<Vec<u8>> {
    let file = open_at(parent, name, libc::O_RDONLY, 0)?;
    let size = readable_regular(&file, cap, expected)?;
    let mut bytes = Vec::with_capacity(size as usize);
    (&file).take(size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size || readable_regular(&file, cap, expected)? != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn rename_absent(parent: &File, staging_name: &str, entry_name: &str) -> io::Result<()> {
    let staging = component(staging_name)?;
    let entry = component(entry_name)?;
    // SAFETY: both path components are NUL-terminated and relative to a
    // live owned directory. RENAME_NOREPLACE never removes an existing entry.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            parent.as_raw_fd(),
            staging.as_ptr(),
            parent.as_raw_fd(),
            entry.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests;
