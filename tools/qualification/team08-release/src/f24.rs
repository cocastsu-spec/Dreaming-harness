//! Field 24, offline portable-release receipt consistency only.
//!
//! The caller strips and verifies the candidate envelope. The remaining
//! input is ASCII TSV, one record per line. Pass/RED records are observations,
//! not attestations made by this verifier:
//! - build          ID UNSIGNED_EXE UI_MANIFEST LOADER ZIP_MANIFEST UNSIGNED_ZIP
//! - static         PASS_STATIC_ONLY|RED UNSIGNED_ZIP RECEIPT
//! - runtime        PASS|RED UNSIGNED_ZIP UNSIGNED_EXE RECEIPT
//! - migration      PASS|RED UNSIGNED_ZIP UNSIGNED_EXE SOURCE RESTORED COLLISION_BEFORE COLLISION_AFTER REFUSED|OVERWROTE RECEIPT
//! Each singleton gate also accepts a two-column NOT_RUN row. Capitalized
//! digest fields above are 64-character lowercase SHA-256 strings. Migration
//! must test an existing destination with a distinct sentinel and bind to
//! one candidate's unsigned ZIP and EXE as a pair. That subject binding does
//! not say that the desktop binary performed the offline restore.
//!
//! READY is the highest receipt-consistency status. The receipt digests are
//! references; this module neither accesses the files nor proves that any
//! claimed builds, native Windows/WebView2 runs or migrations occurred.
//! The observation and subject binding remain separately visible so a RED
//! observation with missing candidate inputs is not misattributed or lost.

use std::fmt::Write;

const MAX_INPUT: usize = 16_384;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Status {
    Pass,
    Red,
    NotRun,
    Incomplete,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Red => "RED",
            Self::NotRun => "NOT_RUN",
            Self::Incomplete => "INCOMPLETE",
        }
    }
}

#[derive(Debug)]
struct Build<'a> {
    id: &'a str,
    artifacts: [&'a str; 5],
}

#[derive(Debug)]
enum Gate<'a> {
    NotRun,
    Recorded {
        verdict: Status,
        receipt: &'a str,
        binding: GateBinding<'a>,
    },
}

#[derive(Debug)]
enum GateBinding<'a> {
    Static {
        zip: &'a str,
    },
    Windows {
        zip: &'a str,
        exe: &'a str,
    },
    Migration {
        zip: &'a str,
        exe: &'a str,
        source: &'a str,
        restored: &'a str,
        before: &'a str,
        after: &'a str,
        refused: bool,
    },
}

fn valid_digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
}

fn digest(s: &str) -> Result<&str, &'static str> {
    if valid_digest(s) {
        Ok(s)
    } else {
        Err("invalid_digest")
    }
}

fn observed_verdict(s: &str, pass: &str) -> Result<Status, &'static str> {
    match s {
        v if v == pass => Ok(Status::Pass),
        "RED" => Ok(Status::Red),
        _ => Err("invalid_gate_verdict"),
    }
}

fn insert_gate<'a>(dst: &mut Option<Gate<'a>>, gate: Gate<'a>) -> Result<(), &'static str> {
    if dst.is_some() {
        return Err("duplicate_gate");
    }
    *dst = Some(gate);
    Ok(())
}

#[derive(Debug)]
struct Assessment {
    observation: Status,
    subject: Status,
    status: Status,
}

impl Assessment {
    fn unavailable(status: Status) -> Self {
        Self { observation: status, subject: status, status }
    }
}

fn gate_status(gate: Option<&Gate<'_>>, builds: &[Build<'_>]) -> Assessment {
    let (verdict, binding) = match gate {
        None => return Assessment::unavailable(Status::Incomplete),
        Some(Gate::NotRun) => return Assessment::unavailable(Status::NotRun),
        Some(Gate::Recorded { verdict, binding, .. }) => (*verdict, binding),
    };
    let matches_candidate = |zip: &str, exe: &str| {
        builds.iter().any(|b| b.artifacts[4] == zip && b.artifacts[0] == exe)
    };
    let (bound, observation) = match binding {
        GateBinding::Static { zip } => (builds.iter().any(|b| b.artifacts[4] == *zip), verdict),
        GateBinding::Windows { zip, exe } => (matches_candidate(zip, exe), verdict),
        GateBinding::Migration { zip, exe, source, restored, before, after, refused } => {
            let observation = if verdict == Status::Red || source != restored || before != after || before == restored || !refused {
                Status::Red
            } else {
                Status::Pass
            };
            (matches_candidate(zip, exe), observation)
        }
    };
    let subject = if bound {
        Status::Pass
    } else if builds.len() == 2 {
        Status::Red
    } else {
        Status::Incomplete
    };
    let status = if bound { observation } else { subject };
    Assessment { observation, subject, status }
}

pub fn check(input: &str, args: &[String]) -> Result<String, &'static str> {
    if !args.is_empty() {
        return Err("unexpected_args");
    }
    if input.len() > MAX_INPUT || !input.is_ascii() {
        return Err("invalid_field_input");
    }

    let mut builds = Vec::with_capacity(2);
    let mut static_gate = None;
    let mut runtime = None;
    let mut migration = None;

    for line in input.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        match fields.as_slice() {
            ["build", id, exe, ui, loader, manifest, zip] => {
                if builds.len() == 2 || !valid_id(id) {
                    return Err("invalid_build_record");
                }
                builds.push(Build {
                    id,
                    artifacts: [digest(exe)?, digest(ui)?, digest(loader)?, digest(manifest)?, digest(zip)?],
                });
            }
            ["static", "NOT_RUN"] => insert_gate(&mut static_gate, Gate::NotRun)?,
            ["runtime", "NOT_RUN"] => insert_gate(&mut runtime, Gate::NotRun)?,
            ["migration", "NOT_RUN"] => insert_gate(&mut migration, Gate::NotRun)?,
            ["static", verdict, zip, receipt] => insert_gate(
                &mut static_gate,
                Gate::Recorded {
                    verdict: observed_verdict(verdict, "PASS_STATIC_ONLY")?,
                    receipt: digest(receipt)?,
                    binding: GateBinding::Static { zip: digest(zip)? },
                },
            )?,
            ["runtime", verdict, zip, exe, receipt] => insert_gate(
                &mut runtime,
                Gate::Recorded {
                    verdict: observed_verdict(verdict, "PASS")?,
                    receipt: digest(receipt)?,
                    binding: GateBinding::Windows { zip: digest(zip)?, exe: digest(exe)? },
                },
            )?,
            ["migration", verdict, zip, exe, source, restored, before, after, collision, receipt] => {
                let refused = match *collision {
                    "REFUSED" => true,
                    "OVERWROTE" => false,
                    _ => return Err("invalid_collision_evidence"),
                };
                insert_gate(
                    &mut migration,
                    Gate::Recorded {
                        verdict: observed_verdict(verdict, "PASS")?,
                        receipt: digest(receipt)?,
                        binding: GateBinding::Migration {
                            zip: digest(zip)?,
                            exe: digest(exe)?,
                            source: digest(source)?,
                            restored: digest(restored)?,
                            before: digest(before)?,
                            after: digest(after)?,
                            refused,
                        },
                    },
                )?;
            }
            _ => return Err("invalid_field_record"),
        }
    }

    let (distinct_builds, artifact_matches, reproducibility) = match builds.as_slice() {
        [a, b] => {
            let distinct = a.id != b.id;
            let matches = std::array::from_fn(|i| {
                if a.artifacts[i] == b.artifacts[i] {
                    Status::Pass
                } else {
                    Status::Red
                }
            });
            let status = if distinct && matches == [Status::Pass; 5] {
                Status::Pass
            } else {
                Status::Red
            };
            (if distinct { Status::Pass } else { Status::Red }, matches, status)
        }
        _ => (Status::Incomplete, [Status::Incomplete; 5], Status::Incomplete),
    };

    let static_status = gate_status(static_gate.as_ref(), &builds);
    let runtime_status = gate_status(runtime.as_ref(), &builds);
    let migration_status = gate_status(migration.as_ref(), &builds);

    // One opaque receipt reused for multiple evidence roles is not independent.
    let mut receipts = Vec::with_capacity(3);
    let mut duplicate_receipt = false;
    for gate in [&static_gate, &runtime, &migration] {
        if let Some(Gate::Recorded { receipt, .. }) = gate {
            if receipts.contains(receipt) {
                duplicate_receipt = true;
            } else {
                receipts.push(*receipt);
            }
        }
    }

    let statuses = [reproducibility, static_status.status, runtime_status.status, migration_status.status];
    let observations = [static_status.observation, runtime_status.observation, migration_status.observation];
    let overall = if duplicate_receipt || statuses.contains(&Status::Red) || observations.contains(&Status::Red) {
        "RED"
    } else if statuses.contains(&Status::Incomplete) {
        "INCOMPLETE"
    } else if statuses.contains(&Status::NotRun) {
        "NOT_RUN"
    } else {
        "READY"
    };

    let mut out = String::new();
    // A Write call on String cannot fail.
    writeln!(&mut out, "status={overall}").expect("string write");
    writeln!(&mut out, "build_count={}", builds.len()).expect("string write");
    writeln!(&mut out, "duplicate_receipt={}", if duplicate_receipt { "yes" } else { "no" }).expect("string write");
    for (name, state) in [
        ("distinct_build_ids", distinct_builds),
        ("unsigned_exe", artifact_matches[0]),
        ("ui_manifest", artifact_matches[1]),
        ("loader", artifact_matches[2]),
        ("archive_manifest", artifact_matches[3]),
        ("unsigned_zip", artifact_matches[4]),
        ("reproducibility", reproducibility),
        ("static_package", static_status.status),
        ("static_subject_binding", static_status.subject),
        ("static_observation", static_status.observation),
        ("windows_runtime", runtime_status.status),
        ("runtime_subject_binding", runtime_status.subject),
        ("runtime_observation", runtime_status.observation),
        ("offline_migration", migration_status.status),
        ("migration_subject_binding", migration_status.subject),
        ("migration_observation", migration_status.observation),
    ] {
        writeln!(&mut out, "{name}={}", state.label()).expect("string write");
    }
    out.push_str("evidence=receipt_only\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(c: char) -> String {
        c.to_string().repeat(64)
    }

    fn build(id: &str, artifacts: [char; 5]) -> String {
        let [exe, ui, loader, manifest, zip] = artifacts.map(h);
        format!("build\t{id}\t{exe}\t{ui}\t{loader}\t{manifest}\t{zip}\n")
    }

    fn static_fixture(receipt: char) -> String {
        format!("static\tPASS_STATIC_ONLY\t{}\t{}\n", h('e'), h(receipt))
    }

    fn runtime_fixture(exe: char, receipt: char) -> String {
        format!("runtime\tPASS\t{}\t{}\t{}\n", h('e'), h(exe), h(receipt))
    }

    fn migration_for(subject: [char; 2], restored: char, before: char, after: char, collision: &str, receipt: char) -> String {
        let [zip, exe] = subject.map(h);
        format!(
            "migration\tPASS\t{zip}\t{exe}\t{}\t{}\t{}\t{}\t{collision}\t{}\n",
            h('2'), h(restored), h(before), h(after), h(receipt),
        )
    }

    fn migration_fixture(restored: char, before: char, after: char, collision: &str, receipt: char) -> String {
        migration_for(['e', 'a'], restored, before, after, collision, receipt)
    }

    fn fixture() -> String {
        build("one", ['a', 'b', 'c', 'd', 'e'])
            + &build("two", ['a', 'b', 'c', 'd', 'e'])
            + &static_fixture('f')
            + &runtime_fixture('a', '0')
            + &migration_fixture('2', '3', '3', "REFUSED", '1')
    }

    fn status(input: &str) -> String {
        check(input, &[]).unwrap()
    }

    #[test]
    fn complete_synthetic_receipts_are_consistent_only() {
        let out = status(&fixture());
        assert!(out.starts_with("status=READY\n"));
        assert!(out.contains("migration_subject_binding=PASS\n"));
        assert!(out.contains("evidence=receipt_only\n"));
        assert!(!out.contains(&h('a')));
        assert!(!out.contains("one"));
        assert!(out.is_ascii());
    }

    #[test]
    fn reused_run_cannot_prove_a_second_build() {
        let out = status(&fixture().replace("build\ttwo", "build\tone"));
        assert!(out.starts_with("status=RED\n"));
        assert!(out.contains("distinct_build_ids=RED\n"));
        assert!(out.contains("static_package=PASS\n"));
    }

    #[test]
    fn all_unequal_byte_roles_are_red_even_without_runtime() {
        let names = ["unsigned_exe", "ui_manifest", "loader", "archive_manifest", "unsigned_zip"];
        for (i, name) in names.iter().enumerate() {
            let before = ['a', 'b', 'c', 'd', 'e'];
            let mut after = before;
            after[i] = '8';
            let input = build("one", before) + &build("two", after);
            let out = status(&input);
            assert!(out.starts_with("status=RED\n"), "{name}");
            assert!(out.contains(&format!("{name}=RED\n")), "{name}");
            assert!(out.contains("windows_runtime=INCOMPLETE\n"));
        }
    }

    #[test]
    fn windows_missing_or_not_run_never_inherits_static_pass() {
        let missing = fixture().replace(&runtime_fixture('a', '0'), "");
        let out = status(&missing);
        assert!(out.starts_with("status=INCOMPLETE\n"));
        assert!(out.contains("static_package=PASS\n"));
        assert!(out.contains("windows_runtime=INCOMPLETE\n"));
        let out = status(&(missing + "runtime\tNOT_RUN\n"));
        assert!(out.starts_with("status=NOT_RUN\n"));
        assert!(out.contains("windows_runtime=NOT_RUN\n"));
    }

    #[test]
    fn wrong_runtime_bytes_do_not_bind_to_candidate() {
        let out = status(&fixture().replace(&runtime_fixture('a', '0'), &runtime_fixture('8', '0')));
        assert!(out.starts_with("status=RED\n"));
        assert!(out.contains("windows_runtime=RED\n"));
        assert!(out.contains("reproducibility=PASS\n"));
    }

    #[test]
    fn migration_must_restore_exact_bytes_and_refuse_a_distinct_sentinel() {
        let good = migration_fixture('2', '3', '3', "REFUSED", '1');
        for bad in [
            migration_fixture('8', '3', '3', "REFUSED", '1'),
            migration_fixture('2', '3', '8', "REFUSED", '1'),
            migration_fixture('2', '2', '2', "REFUSED", '1'),
            migration_fixture('2', '3', '3', "OVERWROTE", '1'),
        ] {
            let out = status(&fixture().replace(&good, &bad));
            assert!(out.starts_with("status=RED\n"));
            assert!(out.contains("offline_migration=RED\n"));
        }
    }

    #[test]
    fn cross_candidate_migration_receipt_cannot_be_spliced() {
        let good = migration_fixture('2', '3', '3', "REFUSED", '1');
        for subject in [['8', 'a'], ['e', '8'], ['8', '9']] {
            let different_candidate = migration_for(subject, '2', '3', '3', "REFUSED", '1');
            let out = status(&fixture().replace(&good, &different_candidate));
            assert!(out.starts_with("status=RED\n"));
            assert!(out.contains("offline_migration=RED\n"));
            assert!(out.contains("migration_subject_binding=RED\n"));
            assert!(out.contains("migration_observation=PASS\n"));
        }
        // Both member hashes are known, but they belong to different builds.
        let splice = build("one", ['a', 'b', 'c', 'd', 'e'])
            + &build("two", ['8', 'b', 'c', 'd', '9'])
            + &migration_for(['e', '8'], '2', '3', '3', "REFUSED", '1');
        let out = status(&splice);
        assert!(out.contains("migration_subject_binding=RED\n"));
    }

    #[test]
    fn raw_red_is_preserved_when_its_build_subject_is_unavailable() {
        let migration = migration_fixture('2', '3', '3', "REFUSED", '1')
            .replacen("\tPASS\t", "\tRED\t", 1);
        let out = status(&migration);
        assert!(out.starts_with("status=RED\n"));
        assert!(out.contains("offline_migration=INCOMPLETE\n"));
        assert!(out.contains("migration_subject_binding=INCOMPLETE\n"));
        assert!(out.contains("migration_observation=RED\n"));

        let positive_unbound = status(&migration_fixture('2', '3', '3', "REFUSED", '1'));
        assert!(positive_unbound.starts_with("status=INCOMPLETE\n"));
        assert!(positive_unbound.contains("offline_migration=INCOMPLETE\n"));
        assert!(positive_unbound.contains("migration_observation=PASS\n"));
    }

    #[test]
    fn independent_gates_cannot_reuse_a_receipt() {
        let out = status(&fixture().replace(&runtime_fixture('a', '0'), &runtime_fixture('a', 'f')));
        assert!(out.starts_with("status=RED\n"));
        assert!(out.contains("duplicate_receipt=yes\n"));
    }

    #[test]
    fn rejects_invalid_inputs_without_echoing_values() {
        assert_eq!(check(&fixture(), &["argument".into()]), Err("unexpected_args"));
        assert_eq!(check("build\tprivate/path\n", &[]), Err("invalid_field_record"));
        assert_eq!(check(&(fixture() + "runtime\tNOT_RUN\n"), &[]), Err("duplicate_gate"));
        assert_eq!(check(&fixture().replace(&h('a'), &h('A')), &[]), Err("invalid_digest"));
    }

    #[test]
    fn accepted_crlf_and_input_order_produce_same_report() {
        let input = fixture();
        assert_eq!(status(&input), status(&input.replace('\n', "\r\n")));
        let reversed = input.lines().rev().collect::<Vec<_>>().join("\n");
        assert_eq!(status(&input), status(&reversed));
    }
}
