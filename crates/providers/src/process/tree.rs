//! Retain ownership of the process tree until its protocol reaches a terminal
//! state or the host cancels the task. Never search by image name.
use std::io;
use tokio::process::{Child, Command};

pub(super) fn configure(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    #[cfg(unix)]
    cmd.process_group(0);
}

#[cfg(windows)]
pub(super) fn attach(child: &Child) -> io::Result<std::os::windows::io::OwnedHandle> {
    use std::{
        os::windows::io::{FromRawHandle, OwnedHandle},
        ptr::null,
    };
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: unnamed non-inheritable job, owned immediately after creation.
    // The child handle remains live for the duration of AssignProcessToJobObject.
    unsafe {
        let raw = CreateJobObjectW(null(), null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(
                raw,
                child.raw_handle().ok_or_else(io::Error::last_os_error)?,
            ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

#[cfg(unix)]
pub(super) struct Group(i32);
#[cfg(unix)]
pub(super) fn attach(child: &Child) -> io::Result<Group> {
    let pid = child.id().ok_or_else(io::Error::last_os_error)?;
    Ok(Group(pid as i32))
}
#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: process_group(0) made this still-unreaped child the group leader.
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
    }
}
