//! Single-directory rename only. Never copy/delete, replace or traverse links.
use super::*;
#[cfg(target_os = "linux")]
pub(super) fn id(p: &Path, dir: bool, private: bool) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = p.symlink_metadata()?;
    require(
        m.uid() == rustix::process::geteuid().as_raw()
            && m.mode() & (if private { 0o077 } else { 0o022 }) == 0,
    )?;
    require(if dir {
        m.is_dir()
    } else {
        m.is_file() && m.nlink() == 1
    })?;
    Ok((m.dev(), m.ino()))
}
#[cfg(target_os = "linux")]
pub(super) fn relocate(from: &Path, to: &Path) -> Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(windows)]
pub(super) fn id(p: &Path, dir: bool, private: bool) -> Result<(u64, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::*;
    require(
        matches!(p.components().next(), Some(Component::Prefix(v)) if matches!(v.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
    )?;
    if private {
        // Offline tool for the operator's own trusted LocalAppData only.
        let parent =
            PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("unsupported")?).canonicalize()?;
        require(p.starts_with(parent))?;
    }
    let f = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(p)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: live owned file, writable struct of the API's declared type.
    require(unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } != 0)?;
    require(
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) == dir
            && (dir || info.nNumberOfLinks == 1),
    )?;
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    require(index != 0)?;
    Ok((info.dwVolumeSerialNumber.into(), index))
}
#[cfg(windows)]
pub(super) fn relocate(from: &Path, to: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (a, b) = (wide(from), wide(to));
    // SAFETY: both canonical paths are valid, NUL-terminated and live.
    // MoveFileW never replaces an existing target. The IDs must share a volume.
    require(unsafe { MoveFileW(a.as_ptr(), b.as_ptr()) } != 0)
}
#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn id(_: &Path, _: bool, _: bool) -> Result<(u64, u64)> {
    Err("unsupported".into())
}
#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn relocate(_: &Path, _: &Path) -> Result<()> {
    Err("unsupported".into())
}
