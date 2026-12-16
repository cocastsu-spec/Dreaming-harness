//! Real dependency-free Cargo, real rustc, real child status. Not a DAP test.
use dreaming_runtime_diagnostics::*;
use std::{
    fs,
    num::{NonZeroU32, NonZeroU64},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

fn id(n: u64) -> NonZeroU64 {
    NonZeroU64::new(n).unwrap()
}

fn scope() -> ScopeStamp {
    ScopeStamp::new(id(1), id(2), id(3), id(4))
}

fn cargo(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO"))
        .args(args)
        .current_dir(dir)
        .env("CARGO_HOME", dir.join("cargo-home"))
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .env_remove("CARGO_BUILD_TARGET")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .stdin(Stdio::null())
        .output()
        .expect("launch real Cargo")
}

fn fixture() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname='runtime-sample'\nversion='0.0.0'\nedition='2021'\n",
    )
    .unwrap();
    dir
}

fn lock(dir: &Path) {
    assert!(cargo(dir, &["generate-lockfile", "--offline"])
        .status
        .success());
}

fn receipt(dir: &Path, binding: RunBinding, source: &str, output: &Output) -> RunReceipt {
    let manifest = dir.join("Cargo.toml").canonicalize().unwrap();
    let registered = [SourceEntry {
        relative_path: source,
        file_id: NonZeroU32::new(11).unwrap(),
    }];
    let mut collector = Collector::new(
        binding,
        SourceManifest::new(&manifest, &registered).unwrap(),
    )
    .unwrap();
    for chunk in output.stdout.chunks(79) {
        collector.ingest_stdout(chunk);
    }
    collector.finish(WaitStatus::Exited(
        output.status.code().expect("native Cargo exit"),
    ))
}

fn exec_path(dir: &Path) -> PathBuf {
    dir.join("target")
        .join("debug")
        .join(format!("runtime-sample{}", std::env::consts::EXE_SUFFIX))
}

#[test]
fn real_compiler_red_projects_e0308_and_repaired_build_goes_green() {
    let fixture = fixture();
    let src = fixture.path().join("src/lib.rs");
    let red_source = b"pub fn sample() -> u32 { \"synthetic private literal\" }\n";
    fs::write(&src, red_source).unwrap();
    lock(fixture.path());
    let args = ["check", "--frozen", "--message-format=json"];
    let red = cargo(fixture.path(), &args);
    assert_eq!(red.status.code(), Some(101));
    let red_binding = RunBinding::cargo(
        scope(),
        id(1),
        CargoCommand::Check,
        BuildDigest::of(red_source),
    );
    let failed = receipt(fixture.path(), red_binding, "src/lib.rs", &red);
    assert_eq!(failed.build, BuildOutcome::Failed);
    assert_eq!(failed.outcome, RunOutcome::CompileFailure);
    let problem = failed
        .diagnostics
        .iter()
        .find(|item| item.code.is_some_and(|code| code.number() == 308))
        .expect("real E0308 event");
    assert_eq!(problem.location.unwrap().file_id.get(), 11);
    assert_eq!(problem.location.unwrap().line_start.get(), 1);
    let export = serde_json::to_string(&failed).unwrap();
    assert!(!export.contains("synthetic private literal"));
    assert!(!export.contains("src/lib.rs"));
    assert!(!export.contains(fixture.path().to_str().unwrap()));

    let repaired_source = b"pub fn sample() -> u32 { 4 }\n";
    fs::write(&src, repaired_source).unwrap();
    let green_binding = RunBinding::cargo(
        scope(),
        id(2),
        CargoCommand::Check,
        BuildDigest::of(repaired_source),
    );
    assert_eq!(failed.verify_binding(green_binding), Err(Error::Binding));
    let green = cargo(fixture.path(), &args);
    assert_eq!(green.status.code(), Some(0));
    let passed = receipt(fixture.path(), green_binding, "src/lib.rs", &green);
    assert_eq!(passed.build, BuildOutcome::Passed);
    assert_eq!(passed.outcome, RunOutcome::Succeeded);
    assert!(passed.diagnostics.is_empty());
}

#[test]
fn real_cargo_test_is_red_after_successful_compilation() {
    let fixture = fixture();
    let src = fixture.path().join("src/lib.rs");
    let red_source =
        b"pub fn sample() -> u32 { 3 }\n#[test] fn holdout() { assert_eq!(sample(), 4); }\n";
    let green_source =
        b"pub fn sample() -> u32 { 4 }\n#[test] fn holdout() { assert_eq!(sample(), 4); }\n";
    let assertion = |bytes: &[u8]| bytes.split(|b| *b == b'\n').nth(1).unwrap().to_vec();
    assert_eq!(assertion(red_source), assertion(green_source));
    fs::write(&src, red_source).unwrap();
    lock(fixture.path());
    let args = ["test", "--frozen", "--message-format=json", "--lib"];
    let red = cargo(fixture.path(), &args);
    assert_eq!(red.status.code(), Some(101));
    assert!(String::from_utf8_lossy(&red.stdout).contains("test result: FAILED"));
    let binding = RunBinding::cargo(
        scope(),
        id(10),
        CargoCommand::Test,
        BuildDigest::of(red_source),
    );
    let result = receipt(fixture.path(), binding, "src/lib.rs", &red);
    assert_eq!(result.build, BuildOutcome::Passed);
    assert_eq!(result.outcome, RunOutcome::PostBuildFailure);

    fs::write(&src, green_source).unwrap();
    let green = cargo(fixture.path(), &args);
    assert_eq!(green.status.code(), Some(0));
    let binding = RunBinding::cargo(
        scope(),
        id(11),
        CargoCommand::Test,
        BuildDigest::of(green_source),
    );
    let result = receipt(fixture.path(), binding, "src/lib.rs", &green);
    assert_eq!(result.build, BuildOutcome::Passed);
    assert_eq!(result.outcome, RunOutcome::Succeeded);
}

#[test]
fn direct_runtime_wait_is_bound_to_the_independently_hashed_program() {
    let fixture = fixture();
    let src = fixture.path().join("src/main.rs");
    let red_source = b"fn observed() -> u32 { 3 }\nfn main() { assert_eq!(observed(), 4); }\n";
    let green_source = b"fn observed() -> u32 { 4 }\nfn main() { assert_eq!(observed(), 4); }\n";
    fs::write(&src, red_source).unwrap();
    lock(fixture.path());
    let mut last = None;
    for (n, source, outcome) in [
        (30, red_source.as_slice(), RunOutcome::RuntimeFailure),
        (40, green_source.as_slice(), RunOutcome::RuntimeSuccess),
    ] {
        fs::write(&src, source).unwrap();
        let build = cargo(
            fixture.path(),
            &["build", "--frozen", "--message-format=json"],
        );
        assert_eq!(build.status.code(), Some(0));
        let candidate = BuildDigest::of(source);
        let compile = RunBinding::cargo(scope(), id(n), CargoCommand::Build, candidate);
        let result = receipt(fixture.path(), compile, "src/main.rs", &build);
        assert_eq!(result.build, BuildOutcome::Passed);
        assert_eq!(result.outcome, RunOutcome::Succeeded);
        let executable = exec_path(fixture.path());
        let digest = BuildDigest::of(&fs::read(&executable).unwrap());
        assert_ne!(last, Some(digest));
        last = Some(digest);
        let run = RunBinding::direct_runtime(scope(), id(n + 1), candidate, digest);
        let status = Command::new(&executable)
            .current_dir(fixture.path())
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run reviewed local fixture");
        let observed = BuildDigest::of(&fs::read(executable).unwrap());
        let result =
            RunReceipt::direct_runtime(run, observed, WaitStatus::Exited(status.code().unwrap()))
                .unwrap();
        assert_eq!(result.outcome, outcome);
        assert_eq!(result.build, BuildOutcome::NotObserved);
    }
}
