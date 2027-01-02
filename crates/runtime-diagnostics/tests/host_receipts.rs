use dreaming_runtime_diagnostics::*;
use serde_json::{json, Value};
use std::{
    num::{NonZeroU32, NonZeroU64},
    path::Path,
};

fn id(n: u64) -> NonZeroU64 {
    NonZeroU64::new(n).unwrap()
}

fn file_id(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn scope(epoch: u64) -> ScopeStamp {
    ScopeStamp::new(id(10), id(20), id(30), id(epoch))
}

fn binding(epoch: u64, run: u64, command: CargoCommand, bytes: &[u8]) -> RunBinding {
    RunBinding::cargo(scope(epoch), id(run), command, BuildDigest::of(bytes))
}

fn wire(span_paths: &[&str], manifest: &str, code: &str) -> Vec<u8> {
    let spans: Vec<Value> = span_paths
        .iter()
        .map(|name| {
            json!({
                "file_name": name, "is_primary": true, "line_start": 4, "column_start": 2,
                "line_end": 4, "column_end": 5, "text": ["RAW_SYNTHETIC_SOURCE_NEVER_EXPORT"]
            })
        })
        .collect();
    let mut bytes = serde_json::to_vec(&json!({
        "reason": "compiler-message", "manifest_path": manifest,
        "package_id": "file:///private-synthetic-project",
        "message": {
            "level": "error", "code": {"code": code, "explanation": "RAW_PRIVATE_EXPLANATION"},
            "message": "RAW_SYNTHETIC_MESSAGE_NEVER_EXPORT",
            "rendered": "RAW_SYNTHETIC_ESCAPE_\u{1b}[31m",
            "spans": spans
        }
    }))
    .unwrap();
    bytes.extend_from_slice(b"\r\n");
    bytes
}

const HOST_ROOT: &str = "/approved-test-root/Cargo.toml";
const OTHER_ROOT: &str = "/unapproved-test-root/Cargo.toml";
const BUILD_RED: &[u8] = b"{\"reason\":\"build-finished\",\"success\":false}\n";
const BUILD_GREEN: &[u8] = b"{\"reason\":\"build-finished\",\"success\":true}\n";

#[test]
fn typed_projection_keeps_real_span_but_exports_no_raw_strings() {
    let entries = [SourceEntry {
        relative_path: "src/café.rs",
        file_id: file_id(9),
    }];
    let manifest = SourceManifest::new(Path::new(HOST_ROOT), &entries).unwrap();
    let expected = binding(1, 1, CargoCommand::Check, b"sample-one");
    let mut collector = Collector::new(expected, manifest).unwrap();
    let bytes = wire(&["src/café.rs"], HOST_ROOT, "E0308");
    for byte in &bytes {
        collector.ingest_stdout(std::slice::from_ref(byte));
    }
    collector.ingest_stdout(BUILD_RED);
    let receipt = collector.finish(WaitStatus::Exited(101));
    assert_eq!(receipt.outcome, RunOutcome::CompileFailure);
    assert_eq!(receipt.build, BuildOutcome::Failed);
    assert_eq!(receipt.diagnostics.len(), 1);
    let diagnostic = receipt.diagnostics[0];
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.code.unwrap().number(), 308);
    assert_eq!(diagnostic.location.unwrap().file_id, file_id(9));
    assert_eq!(diagnostic.location.unwrap().line_start.get(), 4);
    let report = serde_json::to_string(&receipt).unwrap();
    for banned in [
        HOST_ROOT,
        "café",
        "RAW_",
        "file:///private",
        "rendered",
        "manifest_path",
    ] {
        assert!(!report.contains(banned), "leaked raw projection");
    }
    assert!(report.contains("\"code\":\"E0308\""));
    assert_eq!(receipt.digest().unwrap(), receipt.digest().unwrap());
    assert_eq!(receipt.verify_binding(expected), Ok(()));
    for stale in [
        binding(2, 1, CargoCommand::Check, b"sample-one"),
        binding(1, 2, CargoCommand::Check, b"sample-one"),
        binding(1, 1, CargoCommand::Build, b"sample-one"),
        binding(1, 1, CargoCommand::Check, b"other-build"),
    ] {
        assert_eq!(receipt.verify_binding(stale), Err(Error::Binding));
    }
}

#[test]
fn only_unique_primary_approved_relative_paths_can_project() {
    let entries = [SourceEntry {
        relative_path: "src/main.rs",
        file_id: file_id(7),
    }];
    for candidate in [
        "/approved-test-root/src/main.rs",
        "src/../src/main.rs",
        "src//main.rs",
        "src/./main.rs",
        "src\\main.rs",
        "src/%6dain.rs",
        "src/other.rs",
        "\u{202e}src/main.rs",
    ] {
        let manifest = SourceManifest::new(Path::new(HOST_ROOT), &entries).unwrap();
        let mut collector =
            Collector::new(binding(1, 1, CargoCommand::Check, b"fixture"), manifest).unwrap();
        collector.ingest_stdout(&wire(&[candidate], HOST_ROOT, "forged:private"));
        collector.ingest_stdout(BUILD_RED);
        let receipt = collector.finish(WaitStatus::Exited(101));
        assert_eq!(receipt.diagnostics.len(), 1);
        assert_eq!(receipt.diagnostics[0].location, None);
        assert_eq!(receipt.diagnostics[0].code, None);
    }
    let mut collector = Collector::new(
        binding(1, 1, CargoCommand::Check, b"fixture"),
        SourceManifest::new(Path::new(HOST_ROOT), &entries).unwrap(),
    )
    .unwrap();
    collector.ingest_stdout(&wire(&["src/main.rs"], OTHER_ROOT, "E0308"));
    collector.ingest_stdout(&wire(&["src/main.rs", "src/other.rs"], HOST_ROOT, "E0308"));
    collector.ingest_stdout(BUILD_RED);
    let receipt = collector.finish(WaitStatus::Exited(101));
    assert_eq!(receipt.diagnostics.len(), 1);
    assert_eq!(receipt.diagnostics[0].location, None);
    assert!(SourceManifest::new(Path::new(HOST_ROOT), &[entries[0], entries[0]]).is_err());
    assert!(SourceManifest::new(Path::new("relative/Cargo.toml"), &entries).is_err());
}

#[test]
fn mixed_output_and_bounds_never_promote_failure_to_success() {
    let make = || {
        Collector::new(
            binding(1, 1, CargoCommand::Test, b"fixture"),
            SourceManifest::new(Path::new(HOST_ROOT), &[]).unwrap(),
        )
        .unwrap()
    };
    for (stdout, expected) in [
        (
            [
                BUILD_GREEN,
                b"test result: ok. intentionally untrusted text\n",
            ]
            .concat(),
            RunOutcome::PostBuildFailure,
        ),
        ([BUILD_GREEN, BUILD_RED].concat(), RunOutcome::Incomplete),
        (
            [b"{broken wire}\n", BUILD_GREEN].concat(),
            RunOutcome::Incomplete,
        ),
        (
            BUILD_GREEN[..BUILD_GREEN.len() - 1].to_vec(),
            RunOutcome::Incomplete,
        ),
    ] {
        let mut col = make();
        col.ingest_stdout(&stdout);
        assert_eq!(col.finish(WaitStatus::Exited(101)).outcome, expected);
    }
    let mut col = make();
    let mut giant = vec![b'x'; MAX_LINE_BYTES + 1];
    giant.extend_from_slice(&BUILD_GREEN[..BUILD_GREEN.len() - 1]);
    giant.push(b'\n');
    col.ingest_stdout(&giant);
    col.ingest_stdout(BUILD_GREEN);
    let receipt = col.finish(WaitStatus::Exited(0));
    assert_eq!(receipt.outcome, RunOutcome::Incomplete);
    assert_eq!(receipt.quality.oversized_rows, 1);
    let mut col = make();
    col.ingest_stdout(&vec![0; MAX_STREAM_BYTES + 1]);
    assert!(col.finish(WaitStatus::Exited(0)).quality.stream_limited);
}

// Pure synthetic byte-stream regression; no child, Cargo or provider is run.
fn assert_eof_receipt(
    stdout: &[u8],
    status: WaitStatus,
    build: BuildOutcome,
    outcome: RunOutcome,
    quality: StreamQuality,
) {
    let expected = binding(1, 2, CargoCommand::Test, b"eof-fixture");
    let make = || {
        Collector::new(
            expected,
            SourceManifest::new(Path::new(HOST_ROOT), &[]).unwrap(),
        )
        .unwrap()
    };
    let check = |receipt: RunReceipt| {
        assert_eq!(receipt.build, build);
        assert_eq!(receipt.outcome, outcome);
        assert_eq!(receipt.status, status);
        assert_eq!(receipt.quality, quality);
        assert!(receipt.diagnostics.is_empty());
        assert_eq!(receipt.verify_binding(expected), Ok(()));
        assert_eq!(receipt.schema_version, 1);
    };
    // Every two-chunk partition, including empty chunks and the frame
    // boundary, followed by a fully byte-at-a-time partition.
    for split in 0..=stdout.len() {
        let mut collector = make();
        collector.ingest_stdout(&stdout[..split]);
        collector.ingest_stdout(&stdout[split..]);
        check(collector.finish(status));
    }
    let mut collector = make();
    for byte in stdout {
        collector.ingest_stdout(std::slice::from_ref(byte));
    }
    check(collector.finish(status));
}

#[test]
fn complete_duplicate_build_marker_at_eof_is_inconsistent_without_lf() {
    for first in [BUILD_RED, BUILD_GREEN] {
        for second in [BUILD_RED, BUILD_GREEN] {
            // Compare both conflicting and identical duplicate markers.
            // CR is part of the EOF tail here, not a complete CRLF frame.
            for ending in [b"".as_slice(), b"\r", b"\n", b"\r\n"] {
                let stdout = [first, &second[..second.len() - 1], ending].concat();
                let quality = StreamQuality {
                    unterminated_record: !ending.ends_with(b"\n"),
                    ..StreamQuality::default()
                };
                for status in [
                    WaitStatus::Exited(0),
                    WaitStatus::Exited(101),
                    WaitStatus::TimedOut,
                    WaitStatus::Cancelled,
                ] {
                    let outcome = match status {
                        WaitStatus::TimedOut | WaitStatus::Cancelled => RunOutcome::Interrupted,
                        _ => RunOutcome::Incomplete,
                    };
                    assert_eof_receipt(
                        &stdout,
                        status,
                        BuildOutcome::Inconsistent,
                        outcome,
                        quality,
                    );
                }
            }
        }
    }
}

#[test]
fn first_unterminated_marker_and_other_post_build_tails_keep_existing_semantics() {
    for marker in [BUILD_RED, BUILD_GREEN] {
        for ending in [b"".as_slice(), b"\r"] {
            let stdout = [&marker[..marker.len() - 1], ending].concat();
            for status in [WaitStatus::Exited(0), WaitStatus::Exited(101)] {
                assert_eof_receipt(
                    &stdout,
                    status,
                    BuildOutcome::NotObserved,
                    RunOutcome::Incomplete,
                    StreamQuality {
                        unterminated_record: true,
                        ..StreamQuality::default()
                    },
                );
            }
        }
    }

    let compiler = wire(&[], HOST_ROOT, "E0308");
    let compiler = compiler.strip_suffix(b"\r\n").unwrap();
    // A complete typed compiler/unknown record, ordinary output, a malformed
    // marker-looking record, a truncated marker and a prefixed non-record
    // have their prior post-build treatment. Never use substring matching.
    let tails: &[&[u8]] = &[
        b"",
        b"test result: ok. ordinary output",
        b"{\"reason\":\"compiler-artifact\"}",
        compiler,
        b"{broken wire",
        b"{\"reason\":\"build-finished\",\"success\":",
        b"{\"reason\":\"build-finished\",\"success\":\"false\"}",
        b"{\"reason\":\"build-finished\",\"success\":false} trailing text",
        b" {\"reason\":\"build-finished\",\"success\":false}",
    ];
    for (first, build, status, outcome) in [
        (BUILD_GREEN, BuildOutcome::Passed, WaitStatus::Exited(0), RunOutcome::Succeeded),
        (BUILD_GREEN, BuildOutcome::Passed, WaitStatus::Exited(101), RunOutcome::PostBuildFailure),
        (BUILD_RED, BuildOutcome::Failed, WaitStatus::Exited(101), RunOutcome::CompileFailure),
        (BUILD_RED, BuildOutcome::Failed, WaitStatus::Exited(0), RunOutcome::Incomplete),
    ] {
        for &tail in tails {
            let stdout = [first, tail].concat();
            assert_eof_receipt(&stdout, status, build, outcome, StreamQuality::default());
        }
    }
}

#[test]
fn direct_runtime_requires_exact_host_artifact_and_wait_status() {
    let expected_artifact = BuildDigest::of(b"expected candidate bytes");
    let direct = RunBinding::direct_runtime(
        scope(1),
        id(2),
        BuildDigest::of(b"input"),
        expected_artifact,
    );
    assert_eq!(
        RunReceipt::direct_runtime(direct, BuildDigest::of(b"wrong"), WaitStatus::Exited(0)),
        Err(Error::Artifact)
    );
    assert!(Collector::new(
        direct,
        SourceManifest::new(Path::new(HOST_ROOT), &[]).unwrap()
    )
    .is_err());
    for (status, outcome) in [
        (WaitStatus::Exited(0), RunOutcome::RuntimeSuccess),
        (WaitStatus::Exited(101), RunOutcome::RuntimeFailure),
        (WaitStatus::Signaled(9), RunOutcome::RuntimeFailure),
        (WaitStatus::TimedOut, RunOutcome::Interrupted),
        (WaitStatus::Lost, RunOutcome::Incomplete),
    ] {
        let receipt = RunReceipt::direct_runtime(direct, expected_artifact, status).unwrap();
        assert_eq!(receipt.outcome, outcome);
        assert_eq!(receipt.build, BuildOutcome::NotObserved);
        assert_eq!(receipt.verify_binding(direct), Ok(()));
    }
}
