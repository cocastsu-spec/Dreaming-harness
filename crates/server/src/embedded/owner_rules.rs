//! Native owner core only: no route, generic IPC, subprocess, provider call,
//! automatic prompt or authority change. A desktop interaction can display a
//! snapshot and explicitly obtain data for one fresh direct draft/send.
use super::Embedded;
use dreaming_store::{
    owner_rule::{Change, Record},
    Error, Store,
};
use same_file::Handle;
use std::{
    fs::Metadata,
    path::Path,
    sync::{Arc, Weak},
    time::UNIX_EPOCH,
};

mod direct;
pub(crate) use direct::current_scope;
pub use direct::{OwnerDirectDraft, PreparedOwnerDirect};

struct Stamp {
    host: Weak<Handle>,
    version: i64,
}

/// The public fields are display data, not trusted inputs when selecting.
pub struct RuleSnapshot {
    pub text: Option<String>,
    pub enabled: bool,
    stamp: Stamp,
}

/// Move-only; not clonable, serializable or valid across a host restart.
pub struct RuleSelection(Stamp);

/// User-supplied context data only, not a system instruction or a grant.
pub struct OwnerRuleInput {
    text: String,
}
impl OwnerRuleInput {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn provenance(&self) -> &'static str {
        "owner-project-note"
    }
}

#[cfg(unix)]
fn object(_file: &std::fs::File, data: &Metadata) -> Result<String, Error> {
    use std::os::unix::fs::MetadataExt;
    if data.ino() == 0 {
        return Err(Error::Invalid);
    }
    Ok(format!("unix:{}:{}", data.dev(), data.ino()))
}

#[cfg(windows)]
fn object(file: &std::fs::File, _: &Metadata) -> Result<String, Error> {
    use std::mem::{size_of, MaybeUninit};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO,
    };
    let mut info = MaybeUninit::<FILE_ID_INFO>::uninit();
    // SAFETY: same-file keeps this directory handle open. The OS initializes
    // the complete FILE_ID_INFO on success; failure never reads the buffer.
    let id = unsafe {
        if GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            info.as_mut_ptr().cast(),
            size_of::<FILE_ID_INFO>() as u32,
        ) == 0
        {
            return Err(Error::Invalid);
        }
        info.assume_init()
    };
    if id.VolumeSerialNumber == 0 || id.FileId.Identifier == [0; 16] {
        return Err(Error::Invalid);
    }
    Ok(format!(
        "win:{}:{:032x}",
        id.VolumeSerialNumber,
        u128::from_le_bytes(id.FileId.Identifier)
    ))
}

#[cfg(not(any(windows, unix)))]
fn object(_: &std::fs::File, _: &Metadata) -> Result<String, Error> {
    Err(Error::Invalid)
}

pub(crate) fn identity(path: &Path, handle: &Handle) -> Result<String, Error> {
    let current = Handle::from_path(path)?;
    if path.canonicalize()? != path || current != *handle {
        return Err(Error::Conflict);
    }
    let pinned = fingerprint(handle)?;
    // Compare the full persisted identifier on both *held* handles. Not all
    // Windows filesystems represent a 128-bit file ID in a 64-bit index.
    if fingerprint(&current)? != pinned {
        return Err(Error::Conflict);
    }
    Ok(pinned)
}

fn fingerprint(handle: &Handle) -> Result<String, Error> {
    let file = handle.as_file();
    let meta = file.metadata()?;
    if !meta.is_dir() {
        return Err(Error::Invalid);
    }
    // Required birth time, not ctime or last-write time; ordinary edits do
    // not invalidate a note. Unsupported filesystems fail closed.
    let born = meta
        .created()?
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Invalid)?;
    if born.is_zero() {
        return Err(Error::Invalid);
    }
    let key = format!(
        "desktop-owner-rule-v1:{}:{}:{}",
        object(file, &meta)?,
        born.as_secs(),
        born.subsec_nanos()
    );
    Ok(dreaming_slp::sha256(key.as_bytes()))
}

impl Embedded {
    // A directory replaced during a committed mutation may make the post-check
    // fail. The old physical scope owns that write. Refresh rather than
    // auto-retrying; the replacement can neither see nor adopt the old row.
    fn with_owner_rule<T>(
        &self,
        expected: Option<&Stamp>,
        op: impl FnOnce(&mut Store, &str) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if expected.is_some_and(|s| !s.host.ptr_eq(&Arc::downgrade(&self.project))) {
            return Err(Error::Conflict);
        }
        let mut service = self.service.try_lock().map_err(|_| Error::Conflict)?;
        let path = Path::new(&service.path).to_owned();
        let scope = identity(&path, &self.project)?;
        let value = op(&mut service.store, &scope)?;
        if identity(&path, &self.project)? != scope {
            return Err(Error::Conflict);
        }
        Ok(value)
    }
    pub fn owner_rule(&self) -> Result<RuleSnapshot, Error> {
        let Record {
            version,
            text,
            enabled,
        } = self.with_owner_rule(None, |store, scope| store.owner_rule_read(scope))?;
        Ok(RuleSnapshot {
            text,
            enabled,
            stamp: Stamp {
                host: Arc::downgrade(&self.project),
                version,
            },
        })
    }

    fn change_owner_rule(&self, snapshot: &RuleSnapshot, change: Change<'_>) -> Result<(), Error> {
        self.with_owner_rule(Some(&snapshot.stamp), |store, scope| {
            store.owner_rule_change(scope, snapshot.stamp.version, change)
        })
    }
    pub fn save_owner_rule(&self, snapshot: &RuleSnapshot, text: &str) -> Result<(), Error> {
        self.change_owner_rule(snapshot, Change::Save(text))
    }
    pub fn enable_owner_rule(&self, snapshot: &RuleSnapshot, enabled: bool) -> Result<(), Error> {
        self.change_owner_rule(snapshot, Change::Enable(enabled))
    }
    /// Logical forget. Does not promise erasure from prior backups or user-sent turns.
    pub fn forget_owner_rule(&self, snapshot: &RuleSnapshot) -> Result<(), Error> {
        self.change_owner_rule(snapshot, Change::Forget)
    }
    fn resolve(&self, stamp: &Stamp) -> Result<String, Error> {
        self.with_owner_rule(Some(stamp), |store, scope| {
            let row = store.owner_rule_read(scope)?;
            if row.version != stamp.version || !row.enabled {
                return Err(Error::Conflict);
            }
            row.text.ok_or(Error::Conflict)
        })
    }
    pub fn select_owner_rule(&self, snapshot: &RuleSnapshot) -> Result<RuleSelection, Error> {
        let current = self.resolve(&snapshot.stamp)?;
        if !snapshot.enabled || snapshot.text.as_deref() != Some(current.as_str()) {
            return Err(Error::Conflict);
        }
        Ok(RuleSelection(Stamp {
            host: Arc::downgrade(&self.project),
            version: snapshot.stamp.version,
        }))
    }
    pub fn consume_owner_rule(&self, selection: RuleSelection) -> Result<OwnerRuleInput, Error> {
        self.resolve(&selection.0)
            .map(|text| OwnerRuleInput { text })
    }
}
