use std::io::Write;
use std::process::{Command, Output, Stdio};

const COMMIT: &str = "b4b4fab49b83053922219d0f0a86d7f690c5aabe";
const TREE: &str = "830791733cf3cf1f033ab17a3ef36984785f39dd";
const F35: &str = include_str!("../fixtures/f35-complete.body.tsv");

fn run(field: &str, kind: &str, body: &str, extra: &[&str], body_kind: &str) -> Output {
    let build = "c".repeat(64);
    let mut child = Command::new(env!("CARGO_BIN_EXE_team08-release-evidence"))
        .args([field, COMMIT, TREE, &build, kind])
        .args(extra)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().unwrap();
    let envelope = format!("TEAM08-RELEASE-V1\t{field}\t{COMMIT}\t{TREE}\t{build}\t{body_kind}\n{body}");
    // CLI can reject its argv before reading input.
    let _ = child.stdin.take().unwrap().write_all(envelope.as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn synthetic_declaration_is_not_release_clearance() {
    let out = run("35", "fixture", F35, &[], "fixture");
    assert_eq!(out.status.code(), Some(3));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with("status=NOT_RUN\nsuite_fixture_result=READY\n"), "{stdout}");
    assert!(stdout.contains("suite_publication=NOT_PERFORMED\n"));
    assert!(!stdout.contains("f35-receipt-01"));
    assert!(out.stderr.is_empty());
}

#[test]
fn forbidden_fixture_remains_red_without_echo() {
    let body = F35.replace("class\tvideo\tWITHHELD", "class\tvideo\tDECLARED");
    let out = run("35", "fixture", &body, &[], "fixture");
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with("status=RED\n"), "{stdout}");
    assert!(!stdout.contains("f35-metrics-01"));
}

#[test]
fn relabeling_synthetic_field_as_recorded_is_rejected() {
    let out = run("35", "recorded", F35, &[], "recorded");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"error=FIXTURE_ONLY_FIELD\n");
}

#[test]
fn header_kind_cannot_disagree_with_expected_lane() {
    let out = run("35", "fixture", F35, &[], "recorded");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"error=SUBJECT_MISMATCH\n");
}

#[test]
fn recorded_receipt_must_match_independent_hash() {
    let wrong = "d".repeat(64);
    let out = run("24", "recorded", "edited\n", &[&wrong], "recorded");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"error=RECEIPT_HASH_MISMATCH\n");
}

#[test]
fn rewrapping_unchanged_body_under_another_subject_is_rejected() {
    use sha2::{Digest, Sha256};
    let unrelated = "e".repeat(64);
    let other_envelope = format!("TEAM08-RELEASE-V1\t24\t{COMMIT}\t{TREE}\t{unrelated}\trecorded\nbody\n");
    let prior_receipt = format!("{:x}", Sha256::digest(other_envelope.as_bytes()));
    // run() uses the same pinned commit/tree, but a different build identity.
    let out = run("24", "recorded", "body\n", &[&prior_receipt], "recorded");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"error=RECEIPT_HASH_MISMATCH\n");
}

const F36: &str = include_str!("../fixtures/f36-bounds.body.tsv");

#[test]
fn clean_profiled_and_over_budget_performance_evidence_are_distinct() {
    let out = run("36", "fixture", F36, &[], "fixture");
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("status=NOT_RUN\nsuite_fixture_result=READY\n"), "{text}");
    let out = run("36", "fixture", &F36.replace("capture=none", "capture=video"), &[], "fixture");
    assert_eq!(out.status.code(), Some(2));
    let out = run("36", "fixture", &F36.replace("\t9000000\t10000000\n", "\t10000001\t10000001\n"), &[], "fixture");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn body_fixture_cannot_be_promoted_to_recorded_performance() {
    use sha2::{Digest, Sha256};
    let build = "c".repeat(64);
    let matched_envelope = format!("TEAM08-RELEASE-V1\t36\t{COMMIT}\t{TREE}\t{build}\trecorded\n{F36}");
    let receipt = format!("{:x}", Sha256::digest(matched_envelope.as_bytes()));
    let out = run("36", "recorded", F36, &[&receipt], "recorded");
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(out.stderr, b"error=EVIDENCE_KIND_MISMATCH\n");
}

#[test]
fn incompatible_package_identity_is_rejected_before_any_staging_read() {
    let row = format!("schema=team08-f33-v1\npackage\t3\t{}\n", "b".repeat(64));
    let out = run("33", "fixture", &row, &["intentionally-absent-stage"], "fixture");
    assert_ne!(out.status.code(), Some(0));
    let combined = [out.stdout, out.stderr].concat();
    assert!(!String::from_utf8(combined).unwrap().contains("intentionally-absent-stage"));
}

#[test]
fn independently_pinned_case_plan_without_attempts_is_not_run() {
    let plan = "467e929bcc15226b63959bdf14c1ec1c8a240aec00b66b55b5ad5bb0100ee819";
    let body = format!("PLAN\tdemo\t{plan}\nCASE\ta\tui\nCASE\tb\tcold\nRUN\tr1\n");
    let out = run("46", "fixture", &body, &[plan], "fixture");
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("status=NOT_RUN\n"), "{text}");
    assert!(text.contains("product_acceptance=NOT_EVALUATED\n"));
}

#[test]
fn review_retry_cannot_be_hidden_by_replacing_approved_plan() {
    use sha2::{Digest, Sha256};
    let kinds = ["issue", "review", "pr", "ci", "package"];
    let mut plan = String::from("f23.v1\n");
    let mut rows = String::new();
    for kind in kinds {
        let n = if kind == "ci" { 2 } else { 1 };
        plan += &format!("expect\t{kind}\t{kind}\ttest-source\told\tnew\t{n}\t1\n");
        rows += &format!("before\t{kind}\ttest-source\told\tsuccess\tsuccess\t1\t1\t0\t0\n");
        rows += &format!("after\t{kind}\ttest-source\tnew\tsuccess\tsuccess\t1\t1\t0\t0\n");
        if n == 2 { rows += "attempt\tci\ttest-source\tnew\t1\tfailure\tfailure\t1\t0\t1\t0\n"; }
        rows += &format!("attempt\t{kind}\ttest-source\tnew\t{n}\tsuccess\tsuccess\t1\t1\t0\t0\n");
    }
    let pin = format!("{:x}", Sha256::digest(plan.as_bytes()));
    let complete = format!("{plan}{rows}");
    let out = run("23", "fixture", &complete, &[&pin], "fixture");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let cheated = complete.replace("ci\tci\ttest-source\told\tnew\t2\t1", "ci\tci\ttest-source\told\tnew\t1\t1")
        .replace("attempt\tci\ttest-source\tnew\t1\tfailure\tfailure\t1\t0\t1\t0\n", "")
        .replace("attempt\tci\ttest-source\tnew\t2\tsuccess", "attempt\tci\ttest-source\tnew\t1\tsuccess");
    let out = run("23", "fixture", &cheated, &[&pin], "fixture");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
}
