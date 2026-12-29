#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    // Do not print dependency panics (possibly containing request/response data).
    // Production also installs no logger; its isolated log macros are static Off.
    std::panic::set_hook(Box::new(|_| {}));
    let mut args = std::env::args_os();
    let _ = args.next();
    let Some(mode) = args.next() else { return std::process::ExitCode::from(2); };
    if args.next().is_some() { return std::process::ExitCode::from(2); }
    // Purpose is fixed by the exact executable invocation, not by an
    // untrusted later frame. No cross-mode fallback.
    let ok = if mode.as_os_str() == std::ffi::OsStr::new("--dreaming-owned-responses-stdio-v1") {
        dreaming_owned_responses_worker::run_stdio(std::io::stdin().lock(), std::io::stdout().lock())
    } else if mode.as_os_str() == std::ffi::OsStr::new("--dreaming-owned-model-catalog-stdio-v1") {
        dreaming_owned_responses_worker::run_catalog_stdio(std::io::stdin().lock(), std::io::stdout().lock())
    } else {
        return std::process::ExitCode::from(2);
    };
    if ok { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::from(1) }
}
