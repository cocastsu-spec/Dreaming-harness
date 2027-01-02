#![forbid(unsafe_code)]

use std::process::ExitCode;
use team08_authz_mcp_config::{inspect, AccessState, Connectivity, Observation, PolicyReadback, Scope};

fn main() -> ExitCode {
    // This entry point qualifies fixed, offline fixtures. It does not accept
    // credentials, project paths, connector identifiers, or external input.
    if std::env::args_os().len() != 1 {
        eprintln!("Offline qualification takes no arguments.");
        return ExitCode::from(2);
    }
    let current = Scope::new(1, 2, 3, 4).expect("nonzero fixture scope");
    let old = Scope::new(1, 2, 3, 3).expect("nonzero fixture scope");
    let policy = |state| Some(PolicyReadback { scope: current, state });
    let ready = |scope| Some(Observation { scope, state: Connectivity::Ready });
    for (case, expected_policy, evidence) in [
        ("matching", policy(AccessState::Allowed), ready(current)),
        ("denied", policy(AccessState::Denied), ready(current)),
        ("revoked", policy(AccessState::Revoked), ready(current)),
        ("stale", policy(AccessState::Allowed), ready(old)),
        ("missing", None, ready(current)),
    ] {
        println!("{case}\t{}", inspect(current, expected_policy, evidence).label());
    }
    ExitCode::SUCCESS
}
