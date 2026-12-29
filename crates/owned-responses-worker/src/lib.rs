//! Isolated first-party model transport/ordered read-only loop V1.
//!
//! Deliberately dormant: the shipping stdio entry point has no native
//! owner-proof adapter. It accepts no credential and performs no network I/O.
//! The engine is ordinary (non-test) code; only a synthetic loopback authority
//! in the test build may reach it today. The next integration must prove the
//! native host, approved lease, executable/pipe identity, cancellation and
//! publication fences, not treat these caller-supplied IDs as authorization.
//!
//! This executable's *own* dependency graph must statically suppress log
//! macros: ureq-proto traces full request/response bytes, including credentials.
//! Secret ingress is zeroized best effort, not a claim about every TLS/header copy.
#![forbid(unsafe_code)]

const _: () = assert!(matches!(log::STATIC_MAX_LEVEL, log::LevelFilter::Off));

mod catalog;
mod ipc;
mod responses;
mod route;
mod session;

#[cfg(test)]
mod tests;

pub(crate) const MAX_FRAME: usize = 256 * 1024;
pub(crate) const MAX_BODY: usize = 256 * 1024;
pub(crate) const MAX_SNAPSHOT: u32 = 32 * 1024;
pub(crate) const MAX_READ: u32 = 8 * 1024;
pub(crate) const MAX_CALLS: usize = 4;
pub(crate) const MAX_ROUNDS: u8 = 4;
pub(crate) const PROTOCOL: &str = "dreaming-owned-responses/1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    Frame,
    Io,
    Protocol,
    Route,
    HostIntegrationRequired,
    Credential,
    Deadline,
    Network,
    HttpStatus,
    Unauthorized,
    RateLimited,
    Framing,
    Limit,
    Response,
    Results,
}

impl Failure {
    fn code(self) -> &'static str {
        match self {
            Self::Frame => "FRAME_REJECTED",
            Self::Io => "PIPE_CLOSED",
            Self::Protocol => "PROTOCOL_REJECTED",
            Self::Route => "ROUTE_REJECTED",
            Self::HostIntegrationRequired => "HOST_INTEGRATION_REQUIRED",
            Self::Credential => "CREDENTIAL_REJECTED",
            Self::Deadline => "DEADLINE",
            Self::Network => "TRANSPORT_UNCONFIRMED",
            Self::HttpStatus => "HTTP_REJECTED",
            Self::Unauthorized => "PROVIDER_UNAUTHORIZED",
            Self::RateLimited => "PROVIDER_RATE_LIMITED",
            Self::Framing => "BODY_FRAMING_REJECTED",
            Self::Limit => "LIMIT_REJECTED",
            Self::Response => "RESPONSE_REJECTED",
            Self::Results => "TOOL_RESULTS_REJECTED",
        }
    }
}

type Result<T> = std::result::Result<T, Failure>;

/// The only production binary entry point. No endpoint is actionable yet.
/// Returns false on protocol rejection or unavailable host integration.
pub fn run_stdio(input: impl std::io::Read, output: impl std::io::Write) -> bool {
    ipc::serve(input, output, ipc::Authority::Missing).is_ok()
}

/// Separate model listing mode. The shipping entry is equally dormant:
/// no worker-side caller identity or credential-bearing route is actionable.
pub fn run_catalog_stdio(input: impl std::io::Read, output: impl std::io::Write) -> bool {
    catalog::serve(input, output, catalog::Authority::Missing).is_ok()
}

fn hex_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && s.bytes().any(|b| b != b'0')
}

fn model_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric()
        || matches!(b, b'-' | b'_' | b'.' | b'/' | b':' | b'@'))
}

fn response_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn text_valid(s: &str, max: usize) -> bool {
    s.len() <= max && !s.contains('\0')
}
