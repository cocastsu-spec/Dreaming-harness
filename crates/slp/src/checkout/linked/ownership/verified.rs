//! Bounded metadata reads for advisory Worktrees provenance and cleanup preview.
//! An unsupported platform/filesystem cannot produce a "clean" observation.
use super::*;

pub(super) const SUPPORTED: bool = cfg!(target_os = "linux");

#[derive(Serialize, PartialEq, Eq)]
pub(super) struct Identity {
    device: u64,
    inode: u64,
    birth: (u64, u32),
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use rustix::fs::{fstatfs, open, openat, Mode, OFlags, PROC_SUPER_MAGIC};
    use std::{
        os::{fd::AsRawFd, unix::fs::MetadataExt},
        path::Component,
        time::UNIX_EPOCH,
    };

    // Keep references to the directories as we walk; no symlink may redirect
    // lookup, and O_PATH never opens a non-ordinary entry to read from it.
    pub(super) fn path_handle(path: &Path, directory: bool) -> Result<fs::File> {
        let relative = path.strip_prefix("/").map_err(|_| ReadError::Scope)?;
        let mut components = relative.components().peekable();
        let path_flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let dir_flags = path_flags | OFlags::DIRECTORY;
        let mut at = open("/", dir_flags, Mode::empty()).map_err(|_| ReadError::Scope)?;
        while let Some(part) = components.next() {
            let Component::Normal(name) = part else {
                return Err(ReadError::Scope);
            };
            let flags = if directory || components.peek().is_some() {
                dir_flags
            } else {
                path_flags
            };
            at = openat(&at, name, flags, Mode::empty()).map_err(|_| ReadError::Scope)?;
        }
        Ok(at.into())
    }

    fn from_meta(m: &fs::Metadata, dir: bool) -> Result<Identity> {
        if (dir && !m.is_dir()) || (!dir && (!m.is_file() || m.nlink() != 1)) {
            return Err(ReadError::Scope);
        }
        let birth = m
            .created()
            .map_err(|_| ReadError::Unsupported)?
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ReadError::Unsupported)?;
        Ok(Identity {
            device: m.dev(),
            inode: m.ino(),
            birth: (birth.as_secs(), birth.subsec_nanos()),
        })
    }

    pub(super) fn identity(path: &Path, dir: bool) -> Result<Identity> {
        let handle = path_handle(path, dir)?;
        let m = handle.metadata().map_err(|_| ReadError::Scope)?;
        from_meta(&m, dir)
    }

    pub(super) fn directory_matches(handle: &fs::File, expected: &Identity) -> bool {
        handle
            .metadata()
            .map_err(|_| ReadError::Scope)
            .and_then(|metadata| from_meta(&metadata, true))
            .is_ok_and(|actual| actual == *expected)
    }

    pub(super) fn bounded_metadata(
        path: &Path,
        limit: usize,
        expected: &Identity,
    ) -> Result<Vec<u8>> {
        let reference = path_handle(path, false)?;
        let captured = reference.metadata().map_err(|_| ReadError::Scope)?;
        if from_meta(&captured, false)? != *expected {
            return Err(ReadError::Scope);
        }
        if captured.len() > limit as u64 {
            return Err(ReadError::Limit);
        }

        // Reopen an owned, already-verified descriptor; not the mutable source
        // pathname. Refuse to do so without an actual procfs descriptor.
        let proc_fds = open(
            "/proc/self/fd",
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| ReadError::Unsupported)?;
        if fstatfs(&proc_fds)
            .map_err(|_| ReadError::Unsupported)?
            .f_type
            != PROC_SUPER_MAGIC
        {
            return Err(ReadError::Unsupported);
        }
        let descriptor = reference.as_raw_fd().to_string();
        let handle: fs::File = openat(
            &proc_fds,
            descriptor.as_str(),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| ReadError::Scope)?
        .into();
        let before = handle.metadata().map_err(|_| ReadError::Scope)?;
        if from_meta(&before, false)? != *expected || stamp(&before) != stamp(&captured) {
            return Err(ReadError::Scope);
        }
        let mut bytes = Vec::new();
        (&handle)
            .take((limit as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| ReadError::Scope)?;
        if bytes.len() > limit {
            return Err(ReadError::Limit);
        }
        let after = handle.metadata().map_err(|_| ReadError::Scope)?;
        if bytes.len() as u64 != before.len()
            || stamp(&before) != stamp(&after)
            || from_meta(&after, false)? != *expected
            || identity(path, false)? != *expected
        {
            return Err(ReadError::Scope);
        }
        Ok(bytes)
    }

    fn stamp(m: &fs::Metadata) -> (u64, i64, i64, i64, i64) {
        (
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    }
}

#[cfg(target_os = "linux")]
pub(super) fn directory_handle(path: &Path) -> Result<fs::File> {
    linux::path_handle(path, true)
}

// Compare the descriptor itself, not a fresh independent pathname capture.
#[cfg(target_os = "linux")]
pub(super) fn directory_matches(handle: &fs::File, expected: &Identity) -> bool {
    linux::directory_matches(handle, expected)
}

pub(super) fn identity(path: &Path, directory: bool) -> Result<Identity> {
    #[cfg(target_os = "linux")]
    {
        linux::identity(path, directory)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, directory);
        Err(ReadError::Unsupported)
    }
}

pub(super) fn bounded_metadata(path: &Path, limit: usize, expected: &Identity) -> Result<Vec<u8>> {
    #[cfg(target_os = "linux")]
    {
        linux::bounded_metadata(path, limit, expected)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, limit, expected);
        Err(ReadError::Unsupported)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn reads_only_bounded_stable_ordinary_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let root = canonical(temp.path()).unwrap();
        let folder = root.join("folder");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("data");
        fs::write(&path, b"regular").unwrap();
        let expected = identity(&path, false).expect("disposable fixture identity");
        assert_eq!(bounded_metadata(&path, 7, &expected).unwrap(), b"regular");
        assert!(matches!(
            bounded_metadata(&path, 6, &expected),
            Err(ReadError::Limit)
        ));

        let ordinary_link = root.join("link");
        symlink(&folder, &ordinary_link).unwrap();
        assert!(bounded_metadata(&ordinary_link.join("data"), 7, &expected).is_err());
        symlink(&path, folder.join("pointer")).unwrap();
        assert!(bounded_metadata(&folder.join("pointer"), 7, &expected).is_err());
        assert!(bounded_metadata(&folder, 7, &expected).is_err());

        let other_name = folder.join("hard-link");
        fs::hard_link(&path, &other_name).unwrap();
        assert!(bounded_metadata(&path, 7, &expected).is_err());
        fs::remove_file(other_name).unwrap();
        fs::rename(&path, folder.join("prior")).unwrap();
        fs::write(&path, b"another").unwrap();
        assert!(bounded_metadata(&path, 7, &expected).is_err());
    }
}
