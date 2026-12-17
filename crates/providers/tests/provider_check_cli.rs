#![cfg(target_os = "linux")]

use serde_json::Value;
use std::{
    env, fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
    process::Command,
    thread,
    time::Duration,
};

const CHECK: &str = env!("CARGO_BIN_EXE_dreaming-provider-check");
const PRIVATE: &str = "FIXTURE_PRIVATE_NOT_FOR_REPORT";

struct Fixture {
    child: PathBuf,
    scratch: PathBuf,
}

impl Fixture {
    fn new(script: &str) -> Self {
        let mut id = [0_u8; 16];
        getrandom::fill(&mut id).unwrap();
        let name: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let root = env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("dreaming-provider-check-test-{name}"));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let scratch = root.join("scratch");
        fs::DirBuilder::new().mode(0o700).create(&scratch).unwrap();
        let child = root.join(PRIVATE);
        fs::write(&child, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
        Self { child, scratch }
    }

    fn run(&self, status: i32) -> Value {
        let output = Command::new(CHECK)
            .arg("--codex-initialize")
            .arg(&self.child)
            .arg("--scratch")
            .arg(&self.scratch)
            .env("DREAMING_PROBE_SENTINEL", PRIVATE)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status));
        assert!(output.stderr.is_empty());
        let stdout = std::str::from_utf8(&output.stdout).unwrap();
        assert!(!stdout.contains(PRIVATE));
        assert!(!stdout.contains(self.scratch.to_str().unwrap()));
        let report: Value = serde_json::from_str(stdout).unwrap();
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["account"], "not_checked");
        assert_eq!(report["capabilities"], "not_checked");
        assert_eq!(report["inference"], "not_checked");
        report
    }
}

#[test]
fn invalid_scratch_refuses_launch_without_deleting_existing_content() {
    let fixture = Fixture::new("printf marker > ran");
    let original = fixture.scratch.join("keep");
    fs::write(&original, b"retain this").unwrap();
    let report = fixture.run(1);
    assert_eq!(report["status"], "invalid_scratch");
    assert_eq!(report["shutdown"], "not_started");
    assert_eq!(report["child_exit"], "not_observed");
    assert!(!fixture.scratch.join("ran").exists());
    assert_eq!(fs::read(&original).unwrap(), b"retain this");
}

#[test]
fn timeout_is_not_a_natural_exit_and_child_is_reaped() {
    let fixture =
        Fixture::new("(printf started > started; /bin/sleep 4; printf survived > survived) & wait");
    let report = fixture.run(1);
    assert_eq!(report["status"], "timed_out");
    assert_eq!(report["child_exit"], "not_observed");
    assert_eq!(report["shutdown"], "child_reaped");
    assert!(fixture.scratch.join("started").exists());
    thread::sleep(Duration::from_millis(1800));
    assert!(!fixture.scratch.join("survived").exists());
}

#[test]
fn initialize_only_reports_matching_reply_from_the_disposable_home() {
    let fixture = Fixture::new(&format!(
        r#"test "$1" = app-server && test "$2" = --listen && test "$3" = 'stdio://' || exit 21
test "$HOME" = "$PWD" && test "$CODEX_HOME" = "$PWD" || exit 22
test -z "${{DREAMING_PROBE_SENTINEL+x}}" || exit 23
IFS= read -r request || exit 24
case "$request" in
  *'"id":"dreaming-local-probe-v1"'*'"method":"initialize"'*) ;;
  *) exit 25 ;;
esac
printf 'left in caller-owned empty scratch' > retained
printf '{{"id":"dreaming-local-probe-v1","result":{{"codexHome":"%s","userAgent":"%s","platformFamily":"unix","platformOs":"{}"}}}}\n' "$CODEX_HOME" '{}'
IFS= read -r request || exit 0
"#,
        env::consts::OS,
        PRIVATE
    ));
    let report = fixture.run(0);
    assert_eq!(report["check"], "local_stdio_initialize_only");
    assert_eq!(report["status"], "initialize_observed");
    assert_eq!(report["shutdown"], "child_reaped");
    assert_eq!(report["child_exit"], "not_observed");
    assert!(report.get("version").is_none());
    assert!(fixture.scratch.join("retained").exists());

    let fixture = Fixture::new(
        r#"IFS= read -r request || exit 22
printf '{"id":"wrong-id","result":{"codexHome":"%s"}}\n' "$CODEX_HOME"
"#,
    );
    let report = fixture.run(1);
    assert_eq!(report["status"], "unrecognized_initialize");

    let fixture = Fixture::new(
        r#"IFS= read -r request || exit 22
printf '{"id":"dreaming-local-probe-v1","result":{"codexHome":"%s/other","userAgent":"fixture","platformFamily":"unix","platformOs":"linux"}}\n' "$CODEX_HOME"
"#,
    );
    let report = fixture.run(1);
    assert_eq!(report["status"], "unrecognized_initialize");
}

#[test]
fn initialize_protocol_errors_and_oversized_frames_are_redacted() {
    let fixture = Fixture::new(
        r#"IFS= read -r request || exit 22
printf '{"id":"dreaming-local-probe-v1","error":{"message":"FIXTURE_PRIVATE_NOT_FOR_REPORT"}}\n'
"#,
    );
    assert_eq!(fixture.run(1)["status"], "initialize_rejected");
    let fixture = Fixture::new(
        r#"IFS= read -r request || exit 22
printf '%8193s\n' FIXTURE_PRIVATE_NOT_FOR_REPORT
"#,
    );
    assert_eq!(fixture.run(1)["status"], "output_too_large");
}
