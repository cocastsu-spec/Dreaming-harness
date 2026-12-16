#![forbid(unsafe_code)]

mod f23;
mod f24;
mod f33;
mod f35;
mod f36;
mod f46;

use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::process::ExitCode;

const MAX_INPUT: usize = 2 * 1024 * 1024;
const MAX_LINE: usize = 4096;
const MAX_REPORT: usize = 64 * 1024;
const MAX_REPORT_LINE: usize = 1024;
type Check = fn(&str, &[String]) -> Result<String, &'static str>;

fn exact_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && value.bytes().any(|b| b != b'0')
}

fn check_for(field: &str) -> Option<Check> {
    match field {
        "23" => Some(f23::check), "24" => Some(f24::check), "33" => Some(f33::check),
        "35" => Some(f35::check), "36" => Some(f36::check), "46" => Some(f46::check),
        _ => None,
    }
}

fn envelope<'a>(input: &'a str, expect: &[String]) -> Result<&'a str, &'static str> {
    if expect.len() != 5 || input.len() > MAX_INPUT ||
        input.bytes().any(|b| !matches!(b, b'\t' | b'\n' | 0x20..=0x7e)) ||
        input.lines().any(|l| l.len() > MAX_LINE) {
        return Err("INVALID_ENVELOPE");
    }
    let (header, payload) = input.split_once('\n').ok_or("MISSING_HEADER")?;
    let mut columns = header.split('\t');
    if columns.next() != Some("TEAM08-RELEASE-V1") ||
        !columns.eq(expect.iter().map(String::as_str)) {
        return Err("SUBJECT_MISMATCH");
    }
    Ok(payload)
}

fn report_status(report: &str) -> Result<u8, &'static str> {
    if report.len() > MAX_REPORT { return Err("REPORT_LIMIT"); }
    if report.bytes().any(|b| !matches!(b, b'\n' | 0x20..=0x7e)) {
        return Err("INVALID_REPORT");
    }
    let mut rows = report.lines();
    let exit = match rows.next() {
        Some("status=PASS" | "status=READY") => 0,
        Some("status=RED") => 1,
        Some("status=NOT_RUN" | "status=INCOMPLETE") => 3,
        _ => return Err("INVALID_REPORT"),
    };
    let mut seen = BTreeSet::new();
    for row in rows {
        let (key, value) = row.split_once('=').ok_or("INVALID_REPORT")?;
        if row.len() > MAX_REPORT_LINE || key.is_empty() || value.is_empty() ||
            (key == "status" || key.starts_with("suite_") || !seen.insert(key)) ||
            !key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) ||
            !value.bytes().all(|b| b.is_ascii_alphanumeric() ||
                matches!(b, b'_' | b'-' | b'.' | b':' | b',' | b'+' | b'=')) {
            return Err("INVALID_REPORT");
        }
    }
    Ok(exit)
}

fn run(args: Vec<String>, reader: impl Read, mut output: impl Write) -> Result<u8, &'static str> {
    let expect = args.get(..5).ok_or("USAGE")?;
    let check = check_for(&expect[0]).ok_or("UNKNOWN_FIELD")?;
    if !exact_hex(&expect[1], 40) || !exact_hex(&expect[2], 40) ||
        !exact_hex(&expect[3], 64) || !matches!(expect[4].as_str(), "fixture" | "recorded") {
        return Err("USAGE");
    }
    // Field 35 v1 models declarations in a synthetic workspace only.
    if expect[0] == "35" && expect[4] == "recorded" {
        return Err("FIXTURE_ONLY_FIELD");
    }
    let mut field_args = &args[5..];
    let expected_receipt_hash = if expect[4] == "recorded" {
        let (hash, tail) = field_args.split_first().ok_or("MISSING_INDEPENDENT_RECEIPT_HASH")?;
        if !exact_hex(hash, 64) { return Err("USAGE"); }
        field_args = tail;
        Some(hash)
    } else {
        None
    };
    if !match expect[0].as_str() {
        "33" => field_args.len() == 1,
        "23" => field_args.len() == 1 && exact_hex(&field_args[0], 64),
        "46" => (field_args.len() == 1 || field_args.len() == 2) &&
            field_args.iter().all(|a| exact_hex(a, 64)),
        _ => field_args.is_empty(),
    } {
        return Err("USAGE");
    }
    let mut raw = Vec::new();
    reader.take((MAX_INPUT + 1) as u64).read_to_end(&mut raw).map_err(|_| "READ_FAILED")?;
    if raw.len() > MAX_INPUT { return Err("INPUT_LIMIT"); }
    let input = std::str::from_utf8(&raw).map_err(|_| "INVALID_BYTES")?;
    let payload = envelope(input, expect)?;
    if let Some(hash) = expected_receipt_hash {
        if format!("{:x}", Sha256::digest(input.as_bytes())) != *hash {
            return Err("RECEIPT_HASH_MISMATCH");
        }
    }
    if expect[0] == "36" {
        let mut marker = payload.lines().filter_map(|line| line.strip_prefix("evidence="));
        if !matches!(marker.next(), Some(value) if value == expect[4] || value == "not-run") ||
            marker.next().is_some() {
            return Err("EVIDENCE_KIND_MISMATCH");
        }
    }
    let mut f33_bound_args = Vec::new();
    if expect[0] == "33" {
        f33_bound_args.extend_from_slice(field_args);
        // In field 33 the envelope subject is the actual package SHA-256.
        f33_bound_args.push(expect[3].clone());
        field_args = &f33_bound_args;
    }
    let report = check(payload, field_args).map_err(|_| "FIELD_INPUT_REJECTED")?;
    let exit = report_status(&report)?;
    let fixture_only = expect[4] == "fixture" && exit == 0;
    if fixture_only {
        let (first, rest) = report.split_once('\n').unwrap_or((report.as_str(), ""));
        let module_status = first.strip_prefix("status=").ok_or("INVALID_REPORT")?;
        writeln!(output, "status=NOT_RUN\nsuite_fixture_result={module_status}").map_err(|_| "WRITE_FAILED")?;
        if !rest.is_empty() {
            writeln!(output, "{}", rest.trim_end_matches('\n')).map_err(|_| "WRITE_FAILED")?;
        }
    } else {
        writeln!(output, "{}", report.trim_end_matches('\n')).map_err(|_| "WRITE_FAILED")?;
    }
    writeln!(output, "suite_scope=offline_evidence\nsuite_evidence_kind={}\nsuite_publication=NOT_PERFORMED", expect[4])
        .map_err(|_| "WRITE_FAILED")?;
    Ok(if fixture_only { 3 } else { exit })
}

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1).map(|arg| arg.into_string())
        .collect::<Result<Vec<_>, _>>();
    let result = args.map_err(|_| "USAGE")
        .and_then(|args| run(args, io::stdin().lock(), io::stdout().lock()));
    match result {
        Ok(code) => ExitCode::from(code),
        Err(code) => {
            eprintln!("error={code}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn identity() -> Vec<String> { vec!["24".into(), "a".repeat(40), "b".repeat(40), "c".repeat(64), "fixture".into()] }
    #[test]
    fn pinned_envelope_rejects_wrong_candidate_kind_and_untrusted_bytes() {
        let id = identity();
        let good = format!("TEAM08-RELEASE-V1\t{}\nrow\n", id.join("\t"));
        assert_eq!(envelope(&good, &id), Ok("row\n"));
        assert_eq!(envelope(&good.replace("fixture", "recorded"), &id), Err("SUBJECT_MISMATCH"));
        assert_eq!(envelope(&good.replace("row", "bad\u{1b}"), &id), Err("INVALID_ENVELOPE"));
        assert_eq!(envelope(&good.replace("row", &"x".repeat(4097)), &id), Err("INVALID_ENVELOPE"));
    }
    #[test]
    fn unknown_or_incomplete_output_is_not_success() {
        assert_eq!(report_status("status=INCOMPLETE\ncount=2\n"), Ok(3));
        assert_eq!(report_status("status=RED\n"), Ok(1));
        assert!(report_status("status=PASS\nfound=/home/path\n").is_err());
        assert!(report_status("status=PASS\nstatus=RED\n").is_err());
        assert!(report_status("status=PASS\nflag=ONE\nflag=TWO\n").is_err());
        assert!(report_status("status=PASS\r\nflag=ONE\r\n").is_err());
    }
    #[test]
    fn bounded_input_does_not_produce_report() {
        let mut out = Vec::new();
        let data = vec![b'x'; MAX_INPUT + 1];
        assert_eq!(run(identity(), data.as_slice(), &mut out), Err("INPUT_LIMIT"));
        assert!(out.is_empty());
    }
}
