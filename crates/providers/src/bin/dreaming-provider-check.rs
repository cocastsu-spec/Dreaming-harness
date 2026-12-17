use dreaming_providers::process::local_probe::inspect;
use std::{env, path::Path, process::ExitCode};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let mode = args.next();
    let executable = args.next();
    let scratch_flag = args.next();
    let scratch = args.next();
    let (Some("--codex-initialize"), Some(path), Some("--scratch"), Some(scratch), None) = (
        mode.as_deref().and_then(|value| value.to_str()),
        executable,
        scratch_flag.as_deref().and_then(|value| value.to_str()),
        scratch,
        args.next(),
    ) else {
        eprintln!(
            "Usage: dreaming-provider-check --codex-initialize \
             <absolute-trusted-executable> --scratch <empty-private-directory>"
        );
        return ExitCode::from(2);
    };
    let report = inspect(Path::new(&path), Path::new(&scratch)).await;
    println!(
        "{}",
        serde_json::to_string(&report).expect("fixed report is serializable")
    );
    if report.succeeded() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
