//! Protocol translations and state transitions, not a second process supervisor.
//!
//! The host persists state + intent together, then claims and sends outside the
//! transaction. Grants and permits below are assembled from server-owned state,
//! never deserialized from a peer. A queue receipt is not a provider receipt.
mod mailbox;
pub mod mcp_catalog_policy;
#[cfg(test)]
mod mcp_registry;
pub mod mcp_local_diagnostic;
pub mod owned_responses_host;
pub mod process;
mod protocol;
mod readiness;
mod session;
mod tool_batch;
mod tool_batch_wire;
#[cfg(test)]
mod tool_batch_loop;
pub use mailbox::*;
pub use protocol::*;
pub use readiness::*;
pub use session::*;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Codex,
    Claude,
}

/// Native identifiers are provider-local and opaque (including literal "%3A").
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct Binding {
    pub provider: Provider,
    pub instance_id: String,
    pub session_id: String,
    pub thread_id: String,
}

fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control)
}

impl Binding {
    fn valid(&self) -> bool {
        [&self.instance_id, &self.session_id, &self.thread_id]
            .into_iter()
            .all(|v| valid(v))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderError {
    Invalid,
    Unsupported,
    Denied,
    Stale,
    DuplicateConflict,
    Backpressure,
    OutOfOrder,
    Unknown,
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "provider: {self:?}")
    }
}
impl std::error::Error for ProviderError {}
