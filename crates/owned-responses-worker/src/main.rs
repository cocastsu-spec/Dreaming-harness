#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    // Do not print dependency panics (possibly containing request/response data).
    // Production also installs no logger; its isolated log macros are static Off.
    std::panic::set_hook(Box::new(|_| {}));
    let mut args = std::env::args_os();
    let _ = args.next();
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--dreaming-owned-responses-stdio-v1"))
        || args.next().is_some()
    {
        return std::process::ExitCode::from(2);
    }
    let ok = dreaming_owned_responses_worker::run_stdio(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    );
    if ok { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::from(1) }
}
