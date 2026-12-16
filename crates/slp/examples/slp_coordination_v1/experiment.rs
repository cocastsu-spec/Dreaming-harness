//! Controlled experiment. The owned fixture source is the only code compiled.
//! No repository supplied by a caller, provider, network or user payload.
use super::mail::{Disposition, Mailbox, Reject, Request, Snapshot};
use dreaming_slp::sha256;
use serde_json::{json, Map, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

type Result<T> = std::result::Result<T, &'static str>;
const A: &str = "Prefer the smaller identifier when maximum scores tie.";
const B: &str = "Prefer the greater identifier when maximum scores tie.";
const NEUTRAL: &str = "Preserve existing ordering; no tie-break change today.";
const BEFORE: &str = "false";
const START: &str = "true\n";
const DISABLED: &str = "false\n";
const WRITER: &str = r#"const ACTIVE: bool = include!("switch.rs");

pub fn winner(entries: &[(u16, u16)]) -> Option<u16> {
    let mut best: Option<(u16, u16)> = None;
    for &(id, score) in entries {
        let replace = match best {
            None => true,
            Some((previous, max_score)) => {
                score > max_score || (score == max_score && ACTIVE && (/* tie */ false))
            }
        };
        if replace {
            best = Some((id, score));
        }
    }
    best.map(|(id, _)| id)
}
"#;
const ORACLE: &str = r#"#[path = "candidate.rs"]
mod candidate;

#[test]
fn variant_a() {
    for fixture in [
        [(19, 7), (2, 7), (1, 1)],
        [(2, 7), (1, 1), (19, 7)],
        [(1, 1), (19, 7), (2, 7)],
    ] { assert_eq!(candidate::winner(&fixture), Some(2)); }
}

#[test]
fn variant_b() {
    for fixture in [
        [(2, 7), (19, 7), (90, 1)],
        [(90, 1), (2, 7), (19, 7)],
        [(19, 7), (90, 1), (2, 7)],
    ] { assert_eq!(candidate::winner(&fixture), Some(19)); }
}

#[test]
fn regression() {
    assert_eq!(candidate::winner(&[]), None);
    assert_eq!(candidate::winner(&[(7, 0)]), Some(7));
    assert_eq!(candidate::winner(&[(70, 4), (10, 5), (1, 2)]), Some(10));
    assert_eq!(candidate::winner(&[(10, 5), (2, 4), (50, 3)]), Some(10));
    assert_eq!(candidate::winner(&[(10, 4), (10, 4)]), Some(10));
}
"#;

struct Temp(PathBuf);

impl Temp {
    fn create() -> Result<Self> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir()
            .canonicalize()
            .map_err(|_| "fixture_temp_root")?;
        for _ in 0..64 {
            let p = parent.join(format!(
                "dreaming-slp-v1-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&p) {
                Ok(()) => return Ok(Self(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err("fixture_temp_create"),
            }
        }
        Err("fixture_temp_collision")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn command(program: impl AsRef<Path>, dir: &Path) -> Command {
    let mut c = Command::new(program.as_ref());
    c.env_clear().current_dir(dir).stdin(Stdio::null());
    for key in ["PATH", "SystemRoot", "RUSTUP_HOME", "CARGO_HOME", "HOME"] {
        if let Some(value) = std::env::var_os(key) {
            c.env(key, value);
        }
    }
    c
}

fn output(c: &mut Command) -> Result<Output> {
    c.output().map_err(|_| "fixture_process_start")
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let r = output(
        command("git", dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_AUTHOR_DATE", "2001-01-01T00:00:00+00:00")
            .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00+00:00")
            .args([
                "--no-pager",
                "--no-replace-objects",
                "-c",
                "user.name=Controlled Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.fileMode=false",
                "-c",
                if cfg!(windows) {
                    "core.hooksPath=NUL"
                } else {
                    "core.hooksPath=/dev/null"
                },
                "-c",
                "merge.conflictStyle=merge",
            ])
            .args(args),
    )?;
    if r.status.success() {
        Ok(r.stdout)
    } else {
        Err("fixture_git_failed")
    }
}

fn sha1(bytes: Vec<u8>) -> Result<String> {
    let text = String::from_utf8(bytes).map_err(|_| "fixture_oid")?;
    let oid = text.trim_end();
    if oid.len() == 40 && oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(oid.to_owned())
    } else {
        Err("fixture_oid")
    }
}

fn head(dir: &Path) -> Result<String> {
    sha1(git(dir, &["rev-parse", "--verify", "HEAD"])?)
}

fn clean(dir: &Path) -> Result<()> {
    if git(dir, &["status", "--porcelain=v1", "-z"])?.is_empty() {
        Ok(())
    } else {
        Err("fixture_dirty")
    }
}

fn write(dir: &Path, name: &str, value: &str) -> Result<()> {
    fs::write(dir.join(name), value).map_err(|_| "fixture_write")
}

fn commit(dir: &Path, files: &[&str], label: &str) -> Result<String> {
    let mut add = vec!["add", "--"];
    add.extend(files);
    git(dir, &add)?;
    git(dir, &["commit", "-q", "--no-gpg-sign", "-m", label])?;
    clean(dir)?;
    head(dir)
}

fn checkout(root: &Path, name: &str, at: &str) -> Result<PathBuf> {
    let dest = root.join(name);
    // Git for Windows wants the display form of absolute worktree paths.
    let arg =
        dreaming_slp::checkout::git_worktree_arg(&dest).map_err(|_| "fixture_git_worktree_path")?;
    git(root, &["worktree", "add", "-q", "--detach", &arg, at])?;
    clean(&dest)?;
    if head(&dest)? != at {
        return Err("fixture_checkout_changed");
    }
    Ok(dest)
}

fn patch(root: &Path, from: &str, to: &str) -> Result<Vec<u8>> {
    git(
        root,
        &[
            "diff",
            "--binary",
            "--full-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            from,
            to,
            "--",
        ],
    )
}

fn patch_names(root: &Path, from: &str, to: &str) -> Result<Vec<u8>> {
    git(
        root,
        &["diff", "--name-only", "--no-renames", "-z", from, to, "--"],
    )
}

fn source(tie: &str) -> Result<String> {
    if ![BEFORE, "id < previous", "id > previous"].contains(&tie) {
        return Err("fixture_unknown_policy");
    }
    Ok(WRITER.replace("/* tie */ false", &format!("/* tie */ {tie}")))
}

struct Subject {
    commit: String,
    tree: String,
    blob: Vec<u8>,
    switch: Vec<u8>,
    delta: Vec<u8>,
}

fn read(root: &Path, commit: &str, base: &str) -> Result<Subject> {
    git(root, &["merge-base", "--is-ancestor", base, commit])?;
    let tree = sha1(git(
        root,
        &["rev-parse", "--verify", &format!("{commit}^{{tree}}")],
    )?)?;
    Ok(Subject {
        commit: commit.into(),
        tree,
        blob: git(root, &["show", &format!("{commit}:lib.rs")])?,
        switch: git(root, &["show", &format!("{commit}:switch.rs")])?,
        delta: patch(root, base, commit)?,
    })
}

impl Subject {
    fn report(&self) -> Value {
        json!({
            "commit": self.commit, "tree": self.tree,
            "source_digest": sha256(&self.blob), "switch_digest": sha256(&self.switch),
            "delta_digest": sha256(&self.delta),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Check {
    a: bool,
    b: bool,
    regression: bool,
}

impl Check {
    fn report(self) -> Value {
        json!({"a":self.a,"b":self.b,"regression":self.regression})
    }
}

fn oracle(root: &Path, label: &str, subject: &Subject) -> Result<Check> {
    let p = root.join(label);
    fs::create_dir(&p).map_err(|_| "fixture_oracle_directory")?;
    let allowed = [
        WRITER.to_owned(),
        source("id < previous")?,
        source("id > previous")?,
    ];
    if !allowed.iter().any(|s| s.as_bytes() == subject.blob)
        || ![START.as_bytes(), DISABLED.as_bytes()].contains(&subject.switch.as_slice())
    {
        return Err("refused_non_fixture_source");
    }
    fs::write(p.join("candidate.rs"), &subject.blob).map_err(|_| "fixture_oracle_source")?;
    fs::write(p.join("switch.rs"), &subject.switch).map_err(|_| "fixture_oracle_source")?;
    write(&p, "harness.rs", ORACLE)?;
    let bin = format!("checks{}", std::env::consts::EXE_SUFFIX);
    if !output(command("rustc", &p).args(["--edition=2021", "--test", "harness.rs", "-o", &bin]))?
        .status
        .success()
    {
        return Err("fixture_oracle_did_not_compile");
    }
    let evaluate = |name| -> Result<bool> {
        let r = output(command(p.join(&bin), &p).args([
            name,
            "--exact",
            "--test-threads=1",
            "--color",
            "never",
        ]))?;
        let text = String::from_utf8(r.stdout).map_err(|_| "fixture_oracle_report")?;
        if r.status.success() && text.contains(&format!("test {name} ... ok")) {
            Ok(true)
        } else if r.status.code() == Some(101) && text.contains(&format!("test {name} ... FAILED"))
        {
            Ok(false)
        } else {
            Err("fixture_oracle_did_not_run")
        }
    };
    Ok(Check {
        a: evaluate("variant_a")?,
        b: evaluate("variant_b")?,
        regression: evaluate("regression")?,
    })
}

#[derive(Clone, Copy)]
enum Treatment {
    Deliver(&'static str),
    Missing,
    Stale(&'static str),
    Revoked,
}

fn scope(field: &str) -> Snapshot {
    let changed = |name, original| if name == field { "wrong" } else { original };
    Snapshot::new(
        changed("actor", "peer"),
        changed("task", "tie-break"),
        changed("attempt", "attempt-2"),
        changed("intent", "submit-2"),
        if field == "revision" { 4 } else { 5 },
    )
}

fn admitted(t: Treatment) -> Result<(&'static str, Option<String>, &'static str)> {
    let mut mail = Mailbox::default();
    let current = scope("");
    let (body, request_scope) = match t {
        Treatment::Missing => return Ok(("no_message", None, BEFORE)),
        Treatment::Deliver(body) => (body, scope("")),
        Treatment::Stale(field) => (A, scope(field)),
        Treatment::Revoked => (A, scope("")),
    };
    let message = Request::new("trial-message", request_scope, body);
    let live = (!matches!(t, Treatment::Revoked)).then_some(&current);
    match (t, mail.submit(&message, live)) {
        (Treatment::Deliver(_), Ok(Disposition::Accepted(delivery)))
            if delivery.request_id() == "trial-message"
                && delivery.target() == &current
                && delivery.payload_digest() == sha256(body.as_bytes())
                && delivery.text() == body =>
        {
            // This is a fixed scripted writer, not a claim about model cognition.
            let tie = match delivery.text() {
                A => "id < previous",
                B => "id > previous",
                NEUTRAL => BEFORE,
                _ => return Err("fixture_unknown_message"),
            };
            if !matches!(mail.submit(&message, live), Ok(Disposition::Replay)) {
                return Err("fixture_duplicate_treatment");
            }
            Ok(("accepted", Some(delivery.payload_digest().to_owned()), tie))
        }
        (Treatment::Stale("actor"), Err(Reject::RecipientMismatch)) => {
            Ok(("recipient_mismatch", None, BEFORE))
        }
        (Treatment::Stale(_), Err(Reject::Stale)) => Ok(("stale", None, BEFORE)),
        (Treatment::Revoked, Err(Reject::Missing)) => Ok(("revoked", None, BEFORE)),
        _ => Err("fixture_transport_invariant"),
    }
}

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    treatment: Treatment,
    drop_at_merge: bool,
}

const CASES: [Case; 11] = [
    Case {
        name: "peer_a",
        treatment: Treatment::Deliver(A),
        drop_at_merge: false,
    },
    Case {
        name: "peer_b",
        treatment: Treatment::Deliver(B),
        drop_at_merge: false,
    },
    Case {
        name: "no_message",
        treatment: Treatment::Missing,
        drop_at_merge: false,
    },
    Case {
        name: "neutral_message",
        treatment: Treatment::Deliver(NEUTRAL),
        drop_at_merge: false,
    },
    Case {
        name: "wrong_receiver",
        treatment: Treatment::Stale("actor"),
        drop_at_merge: false,
    },
    Case {
        name: "stale_task",
        treatment: Treatment::Stale("task"),
        drop_at_merge: false,
    },
    Case {
        name: "stale_attempt",
        treatment: Treatment::Stale("attempt"),
        drop_at_merge: false,
    },
    Case {
        name: "stale_intent",
        treatment: Treatment::Stale("intent"),
        drop_at_merge: false,
    },
    Case {
        name: "stale_revision",
        treatment: Treatment::Stale("revision"),
        drop_at_merge: false,
    },
    Case {
        name: "revoked",
        treatment: Treatment::Revoked,
        drop_at_merge: false,
    },
    Case {
        name: "clean_merge_regression",
        treatment: Treatment::Deliver(A),
        drop_at_merge: true,
    },
];

pub(super) fn run() -> Result<Value> {
    let temp = Temp::create()?;
    let root = &temp.0;
    git(
        root,
        &[
            "init",
            "--template=",
            "--object-format=sha1",
            "-qb",
            "fixture",
        ],
    )?;
    write(root, "lib.rs", WRITER)?;
    write(root, "switch.rs", START)?;
    write(root, "note.txt", "baseline\n")?;
    let baseline = commit(
        root,
        &["lib.rs", "switch.rs", "note.txt"],
        "Fixture baseline",
    )?;
    let before = read(root, &baseline, &baseline)?;
    let baseline_check = Check {
        a: false,
        b: false,
        regression: true,
    };
    if oracle(root, "oracle-before", &before)? != baseline_check {
        return Err("fixture_baseline_did_not_fail_both");
    }
    // Keep final siblings disjoint from the writer's lib.rs edits. The
    // negative sibling turns off the policy without a merge conflict.
    let sibling = checkout(root, "harmless", &baseline)?;
    write(&sibling, "note.txt", "independent sibling change\n")?;
    let harmless = commit(&sibling, &["note.txt"], "Independent note edit")?;
    let sibling = checkout(root, "disabling", &baseline)?;
    write(&sibling, "switch.rs", DISABLED)?;
    let disabling = commit(&sibling, &["switch.rs"], "Independent config edit")?;

    let mut arms = Map::new();
    for case in CASES {
        let (transport, payload_digest, tie) = admitted(case.treatment)?;
        let writer = checkout(root, &format!("writer-{}", case.name), &baseline)?;
        let changed = tie != BEFORE;
        let handback = if changed {
            write(&writer, "lib.rs", &source(tie)?)?;
            commit(&writer, &["lib.rs"], "Scripted tie-break handback")?
        } else {
            head(&writer)?
        };
        let input = read(root, &handback, &baseline)?;
        if changed {
            if patch_names(root, &baseline, &handback)? != b"lib.rs\0"
                || input.tree == before.tree
                || input.delta.is_empty()
            {
                return Err("fixture_patch_invariant");
            }
            git(root, &["diff", "--check", &baseline, &handback, "--"])?;
        } else if input.commit != before.commit
            || input.tree != before.tree
            || !input.delta.is_empty()
        {
            return Err("fixture_control_changed_tree");
        }

        let staging = checkout(root, &format!("merge-{}", case.name), &baseline)?;
        let sibling = if case.drop_at_merge {
            &disabling
        } else {
            &harmless
        };
        git(
            &staging,
            &["merge", "--no-ff", "--no-edit", "--", &handback],
        )?;
        git(&staging, &["merge", "--no-ff", "--no-edit", "--", sibling])?;
        clean(&staging)?;
        let candidate = head(&staging)?;
        if candidate == handback || candidate == *sibling {
            return Err("fixture_not_a_combined_commit");
        }
        for accepted in [&handback, sibling] {
            git(
                &staging,
                &["merge-base", "--is-ancestor", accepted, &candidate],
            )?;
        }
        let merged = read(root, &candidate, &baseline)?;
        let input_check = oracle(root, &format!("oracle-handback-{}", case.name), &input)?;
        let merged_check = oracle(root, &format!("oracle-merged-{}", case.name), &merged)?;
        let expected = match case.treatment {
            Treatment::Deliver(A) => Check {
                a: true,
                b: false,
                regression: true,
            },
            Treatment::Deliver(B) => Check {
                a: false,
                b: true,
                regression: true,
            },
            _ => baseline_check,
        };
        if input_check != expected
            || merged_check
                != if case.drop_at_merge {
                    baseline_check
                } else {
                    expected
                }
        {
            return Err("fixture_held_out_matrix_mismatch");
        }
        let evidence = if case.drop_at_merge {
            "lost_at_merge"
        } else if changed {
            "crossed_variant_verified"
        } else {
            "no_effect"
        };
        arms.insert(case.name.into(), json!({
            "transport": transport, "payload_digest": payload_digest,
            "change": changed, "outcome": evidence,
            "handback": input.report(), "handback_checks": input_check.report(),
            "sibling_commit": sibling, "merged": merged.report(), "merged_checks": merged_check.report(),
            "ancestry_verified": true,
        }));
    }

    let peer = |name: &str| arms.get(name).ok_or("fixture_arm_missing");
    for name in [
        "neutral_message",
        "wrong_receiver",
        "stale_task",
        "stale_attempt",
        "stale_intent",
        "stale_revision",
        "revoked",
    ] {
        let row = peer(name)?;
        let control = peer("no_message")?;
        for key in ["handback", "handback_checks", "merged", "merged_checks"] {
            if row[key] != control[key] {
                return Err("fixture_control_differs_from_no_message");
            }
        }
    }
    if peer("peer_a")?["handback"]["delta_digest"] == peer("peer_b")?["handback"]["delta_digest"] {
        return Err("fixture_distinct_requirements_have_same_patch");
    }
    let compiler = output(command("rustc", root).arg("--version"))?;
    if !compiler.status.success() {
        return Err("fixture_compiler_identity");
    }
    let mut report = json!({
        "version":1, "qualification":"controlled_fixture_only", "native_qualified":false,
        "writer":"scripted_fixture", "oracle":"independent_compiled_fixture",
        "compiler_digest":sha256(&compiler.stdout), "oracle_digest":sha256(ORACLE.as_bytes()),
        "before":before.report(), "before_checks":baseline_check.report(),
        "cases":arms, "gate":"expected_controlled_matrix_observed",
    });
    let encoded = serde_json::to_vec(&report).map_err(|_| "fixture_report_encode")?;
    report["audit_digest"] = json!(sha256(&encoded));
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_git_and_compiled_oracle_expose_both_directions_and_the_merge_failure() {
        let report = run().unwrap();
        assert_eq!(report["qualification"], "controlled_fixture_only");
        assert_eq!(report["native_qualified"], false);
        assert_eq!(report["cases"].as_object().unwrap().len(), CASES.len());
        assert_eq!(report["cases"]["peer_a"]["merged_checks"]["a"], true);
        assert_eq!(report["cases"]["peer_b"]["merged_checks"]["b"], true);
        assert_eq!(
            report["cases"]["stale_intent"]["payload_digest"],
            Value::Null
        );
        assert_eq!(
            report["cases"]["clean_merge_regression"]["outcome"],
            "lost_at_merge"
        );
    }
}
