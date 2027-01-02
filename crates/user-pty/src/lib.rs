//! A local Linux user PTY data plane. Trusted hosts must check the live grant
//! before creating a process or forwarding human input. Not a device or file
//! sandbox, provider transport, remote shell, IPC service, or terminal UI.
//! No transcript is persisted by this crate.

pub const SUPPORTED: bool = cfg!(target_os = "linux");
pub const MAX_READ_BYTES: usize = 8 * 1024;
pub const MAX_INPUT_BYTES: usize = 4 * 1024;
pub const MAX_RETAINED_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PtySize {
    pub rows: u16,
    pub cols: u16,
}

impl Default for PtySize {
    fn default() -> Self {
        Self { rows: 24, cols: 80 }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PtyExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputEnd {
    Complete,
    Timeout,
    Closed,
    Failure(Option<i32>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InputReceipt {
    /// Bytes accepted by the kernel, not proof the child read them.
    pub accepted: usize,
    pub end: InputEnd,
}

#[derive(Debug, Eq, PartialEq)]
pub enum PtyRead {
    Bytes(Vec<u8>),
    TimedOut,
    Eof,
}

#[derive(Debug)]
pub struct DrainReceipt {
    pub output: Vec<u8>,
    pub discarded: u64,
    pub eof: bool,
    pub exit: Option<PtyExit>,
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::PtyProcess;

#[cfg(target_os = "linux")]
mod owner;
#[cfg(target_os = "linux")]
pub use owner::{CloseSummary, OwnerTerminals, PreparedTerminal, TerminalSessionId};
