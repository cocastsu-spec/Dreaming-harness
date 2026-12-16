//! Field 46: offline receipt accounting, not the Team07 behavior oracle.
//!
//! The front-end has already consumed its candidate envelope. The remaining
//! UTF-8 text is ASCII TSV with the following records, in order:
//!   PLAN    plan-id    plan-sha256
//!   CASE    slot-id    lane                    (one or more)
//!   RUN     run-id
//!   OBS     run-id     slot-id    attempt    lane    source    result    receipt-sha256-or-dash
//!   ORACLE  run-id     plan-sha256    evidence-sha256    team07-receipt-sha256  (optional)
//!
//! Hash the exact ASCII bytes "f46-plan.v1\nPLAN\t{id}\n" followed by
//! "CASE\t{slot}\t{lane}\n" records sorted by slot. The independent caller
//! passes this expected digest as argument 1. Optional argument 2 is the
//! independent Team07 receipt digest. The evidence SHA form is
//! "f46-evidence.v1\nRUN\t{run}\t{plan_sha256}\n", followed by the exact
//! canonical OBS lines sorted by (slot, numeric attempt), each including LF.
//!
//! A matching oracle reference is a cross-check of references, NOT receipt
//! content verification, a signature, a Team07 verdict, or product acceptance.
//! Never execute an observation, read a path, fetch a URL or print input values.

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const LIMIT: usize = 256 * 1024;
const MAX_CASES: usize = 256;
const MAX_ATTEMPTS: u8 = 8;

fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn sha_text(s: &str) -> bool {
    s.len() == 64
        && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && s.bytes().any(|b| b != b'0')
}

fn lane(s: &str) -> bool {
    matches!(
        s,
        "behavior" | "ui" | "p20" | "cold" | "ipc" | "inference" | "windows"
            | "installer" | "resilience" | "throughput" | "soak" | "redaction"
    )
}

#[derive(Clone, Copy)]
struct Observation<'a> {
    source: &'a str,
    result: &'a str,
    receipt: &'a str,
    line: &'a str,
}

pub fn check(input: &str, args: &[String]) -> Result<String, &'static str> {
    if args.len() > 2 || args.iter().any(|s| !sha_text(s)) {
        return Err("F46_ARGUMENTS");
    }
    if input.len() > LIMIT
        || !input.bytes().all(|b| b == b'\t' || b == b'\n' || (b' '..=b'~').contains(&b))
    {
        return Err("F46_INPUT");
    }
    let mut lines = input.lines();
    let mut header = lines.next().ok_or("F46_PLAN")?.split('\t');
    let (Some("PLAN"), Some(plan_id), Some(plan_sha), None) =
        (header.next(), header.next(), header.next(), header.next())
    else {
        return Err("F46_PLAN");
    };
    if !id(plan_id) || !sha_text(plan_sha) {
        return Err("F46_PLAN");
    }
    let mut plan = BTreeMap::<&str, &str>::new();
    let run_id = loop {
        let mut row = lines.next().ok_or("F46_RUN")?.split('\t');
        match (row.next(), row.next(), row.next(), row.next()) {
            (Some("CASE"), Some(slot), Some(scope), None)
                if id(slot) && lane(scope) && plan.len() < MAX_CASES =>
            {
                if plan.insert(slot, scope).is_some() {
                    return Err("F46_DUPLICATE_CASE");
                }
            }
            (Some("RUN"), Some(run_id), None, None) if id(run_id) && !plan.is_empty() => {
                break run_id;
            }
            _ => return Err("F46_CASE"),
        }
    };
    let mut plan_bytes = format!("f46-plan.v1\nPLAN\t{plan_id}\n");
    for (slot, scope) in &plan {
        let _ = writeln!(plan_bytes, "CASE\t{slot}\t{scope}");
    }
    if sha256(plan_bytes.as_bytes()) != plan_sha {
        return Err("F46_PLAN_DIGEST");
    }
    if args.first().is_some_and(|expected| expected != plan_sha) {
        return Err("F46_PLAN_BINDING");
    }

    let mut seen = BTreeMap::<(&str, u8), Observation<'_>>::new();
    let mut receipts = BTreeSet::<&str>::new();
    let mut oracle = None::<(&str, &str)>;
    for line in lines {
        // Count before splitting into an owned structure. Reject input
        // with additional columns, including arbitrary paths or payloads.
        let mut row = line.split('\t');
        if oracle.is_some() {
            return Err("F46_ORACLE_ORDER");
        }
        match row.next() {
            Some("OBS") => {
                let (Some(run), Some(slot), Some(index), Some(scope), Some(source), Some(result), Some(receipt), None) =
                    (row.next(), row.next(), row.next(), row.next(), row.next(), row.next(), row.next(), row.next())
                else {
                    return Err("F46_OBSERVATION");
                };
                if run != run_id || plan.get(slot) != Some(&scope) {
                    return Err("F46_OBSERVATION_BINDING");
                }
                // v1 has at most eight attempts: one canonical decimal digit.
                let index = index.as_bytes();
                if index.len() != 1 || !(b'1'..=b'0' + MAX_ATTEMPTS).contains(&index[0]) {
                    return Err("F46_ATTEMPT");
                }
                let index = index[0] - b'0';
                if !matches!(source, "real" | "fixture" | "unknown")
                    || !matches!(result, "correct" | "failed" | "unknown" | "not-run")
                    || (receipt != "-" && !sha_text(receipt))
                    || (result == "correct" && receipt == "-")
                    || (result == "not-run" && (index != 1 || source != "unknown" || receipt != "-"))
                {
                    return Err("F46_OBSERVATION");
                }
                if seen.insert((slot, index), Observation { source, result, receipt, line }).is_some() {
                    return Err("F46_DUPLICATE_ATTEMPT");
                }
                if receipt != "-" && !receipts.insert(receipt) {
                    return Err("F46_REUSED_RECEIPT");
                }
            }
            Some("ORACLE") => {
                let (Some(run), Some(plan_link), Some(evidence), Some(receipt), None) =
                    (row.next(), row.next(), row.next(), row.next(), row.next())
                else {
                    return Err("F46_ORACLE");
                };
                if run != run_id
                    || plan_link != plan_sha
                    || !sha_text(evidence)
                    || !sha_text(receipt)
                    || receipts.contains(receipt)
                {
                    return Err("F46_ORACLE_BINDING");
                }
                oracle = Some((evidence, receipt));
            }
            _ => return Err("F46_RECORD"),
        }
    }

    let mut evidence_bytes = format!("f46-evidence.v1\nRUN\t{run_id}\t{plan_sha}\n");
    for record in seen.values() {
        let _ = writeln!(evidence_bytes, "{}", record.line);
    }
    let oracle_status = match (oracle, args.get(1)) {
        (Some((linked, receipt)), trusted) => {
            if !trusted.map_or(true, |expected| expected == receipt)
                || sha256(evidence_bytes.as_bytes()) != linked
            {
                return Err("F46_ORACLE_BINDING");
            }
            if trusted.is_some() { "REFERENCE_MATCHED" } else { "UNBOUND" }
        }
        (None, Some(_)) => "MISSING",
        (None, None) => "ABSENT",
    };

    let (mut ready, mut missing, mut retries, mut not_run) = (0, 0, 0, 0);
    let (mut attempts, mut failed, mut fixture, mut unknown) = (0, 0, 0, 0);
    for slot in plan.keys().copied() {
        let mut rows = seen.range((slot, 1)..=(slot, MAX_ATTEMPTS)).peekable();
        if rows.peek().is_none() {
            missing += 1;
            continue;
        }
        let mut slot_ready = true;
        let mut explicit_not_run = false;
        for (index, ((_, actual), record)) in rows.enumerate() {
            if usize::from(*actual) != index + 1 || explicit_not_run {
                return Err("F46_ATTEMPT_SEQUENCE");
            }
            if record.result == "not-run" {
                not_run += 1;
                explicit_not_run = true;
                slot_ready = false;
                continue;
            }
            attempts += 1;
            if index != 0 {
                if index == 1 {
                    retries += 1;
                }
                slot_ready = false;
            }
            if record.result == "failed" {
                failed += 1;
            }
            if record.source == "fixture" {
                fixture += 1;
            }
            if record.result == "unknown" || record.source == "unknown" || record.receipt == "-" {
                unknown += 1;
            }
            if record.source != "real" || record.result != "correct" || record.receipt == "-" {
                slot_ready = false;
            }
        }
        if slot_ready {
            ready += 1;
        }
    }
    // A mixed/incomplete campaign must never convert omissions to a green
    // case; no actual attempts is separately NOT_RUN. Retry cannot erase RED.
    let status = if attempts > 0 && ready != plan.len() {
        "RED"
    } else if args.is_empty() || matches!(oracle_status, "UNBOUND" | "MISSING") {
        "INCOMPLETE"
    } else if attempts == 0 {
        "NOT_RUN"
    } else {
        "READY"
    };
    let binding = if args.is_empty() { "UNBOUND" } else { "BOUND" };
    Ok(format!(
        "status={status}\nplan_binding={binding}\nteam07_reference={oracle_status}\nproduct_acceptance=NOT_EVALUATED\n\
         planned_slots={}\nready_slots={ready}\nmissing_slots={missing}\nnot_run_slots={not_run}\n\
         retry_slots={retries}\nattempts={attempts}\nfailed_attempts={failed}\n\
         fixture_attempts={fixture}\nunknown_attempts={unknown}\n",
        plan.len()
    ))
}

// A digest checks identity of these bounded bytes, not authorship.
fn sha256(input: &[u8]) -> String {
    format!("{:x}", Sha256::digest(input))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = "f46-plan.v1\nPLAN\tdemo\nCASE\ta\tui\nCASE\tb\tcold\n";
    fn packet(rows: &str) -> (String, Vec<String>) {
        let plan_sha = sha256(PLAN.as_bytes());
        (format!("PLAN\tdemo\t{plan_sha}\nCASE\tb\tcold\nCASE\ta\tui\nRUN\tr1\n{rows}"), vec![plan_sha])
    }

    fn observed(slot: &str, attempt: u8, lane: &str, source: &str, outcome: &str, digest: char) -> String {
        format!("OBS\tr1\t{slot}\t{attempt}\t{lane}\t{source}\t{outcome}\t{}\n", digest.to_string().repeat(64))
    }

    fn clean_rows() -> (String, String) {
        (observed("a", 1, "ui", "real", "correct", 'a'),
         observed("b", 1, "cold", "real", "correct", 'b'))
    }

    #[test]
    fn independent_sha256_vectors_include_padding_boundary() {
        assert_eq!(sha256(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
                   "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
    }

    #[test]
    fn ready_is_not_pass_and_needs_external_anchor() {
        let (a,b) = clean_rows();
        let (input,args) = packet(&(b + &a));
        let output = check(&input, &args).unwrap();
        assert!(output.starts_with("status=READY\n"));
        assert!(output.contains("product_acceptance=NOT_EVALUATED\n"));
        assert!(output.contains("ready_slots=2\n"));
        assert!(check(&input, &[]).unwrap().starts_with("status=INCOMPLETE\n"));
        assert_eq!(check(&input.replace("CASE\ta\tui","CASE\ta\tipc"), &args), Err("F46_PLAN_DIGEST"));
        assert_eq!(check(&input, &["a".repeat(64)]), Err("F46_PLAN_BINDING"));
    }

    #[test]
    fn missing_fixture_unknown_and_retry_keep_red() {
        let (a,b) = clean_rows();
        for rows in [
            a.clone(),
            a.clone() + &b.replace("\treal\t", "\tfixture\t"),
            a.clone() + &b.replace("\tcorrect\t", "\tunknown\t"),
            a.clone() + &b + &observed("a", 2, "ui", "real", "correct", 'c'),
        ] {
            let (input,args) = packet(&rows);
            assert!(check(&input,&args).unwrap().starts_with("status=RED\n"));
        }
        let (input,args) = packet(&(a.replace("\tcorrect\t", "\tfailed\t") + &b + &observed("a",2,"ui","real","correct",'c')));
        let result = check(&input,&args).unwrap();
        assert!(result.starts_with("status=RED\n") && result.contains("retry_slots=1\n") && result.contains("failed_attempts=1\n"));
    }

    #[test]
    fn no_attempts_is_not_run_not_a_vacuous_acceptance() {
        for rows in ["", "OBS\tr1\ta\t1\tui\tunknown\tnot-run\t-\n"] {
            let (input,args) = packet(rows);
            assert!(check(&input,&args).unwrap().starts_with("status=NOT_RUN\n"));
        }
        let (a,_) = clean_rows();
        let (input,args) = packet(&(a + "OBS\tr1\tb\t1\tcold\tunknown\tnot-run\t-\n"));
        assert!(check(&input,&args).unwrap().starts_with("status=RED\n"));
    }

    #[test]
    fn malformed_conflicting_stale_or_recycled_evidence_is_rejected() {
        let (a,b) = clean_rows();
        for (rows,expected) in [
            (a.clone() + &a, "F46_DUPLICATE_ATTEMPT"),
            (a.replace("\tr1\t","\tother-run\t"), "F46_OBSERVATION_BINDING"),
            (a.replace("\tui\t","\tipc\t"), "F46_OBSERVATION_BINDING"),
            (observed("a",2,"ui","real","correct",'a') + &b, "F46_ATTEMPT_SEQUENCE"),
            (a.clone() + &observed("b",1,"cold","real","correct",'a'), "F46_REUSED_RECEIPT"),
            ("OBS\tr1\ta\t1\tui\treal\tcorrect\t/secret/path\n".into(), "F46_OBSERVATION"),
            ("OBS\tr1\ta\t1\tui\treal\tcorrect\t-\n".into(), "F46_OBSERVATION"),
        ] {
            let (input,args) = packet(&rows);
            assert_eq!(check(&input,&args),Err(expected));
        }
        let (input,args) = packet(&a);
        assert_eq!(check(&(input+"\u{1b}abc"),&args),Err("F46_INPUT"));
        assert_eq!(check(&"X".repeat(LIMIT+1),&args),Err("F46_INPUT"));
    }

    #[test]
    fn oracle_reference_independent_bound_and_not_promoted_to_pass() {
        let (a,b) = clean_rows();
        let (mut input, mut args) = packet(&(b.clone() + &a));
        let evidence = sha256(format!("f46-evidence.v1\nRUN\tr1\t{}\n{a}{b}",args[0]).as_bytes());
        args.push("c".repeat(64));
        assert!(check(&input,&args).unwrap().starts_with("status=INCOMPLETE\n"));
        let _ = writeln!(input,"ORACLE\tr1\t{}\t{evidence}\t{}",args[0],args[1]);
        assert!(check(&input,&args[..1]).unwrap().contains("team07_reference=UNBOUND\n"));
        let output = check(&input,&args).unwrap();
        assert!(output.starts_with("status=READY\n") && output.contains("team07_reference=REFERENCE_MATCHED\n"));
        assert!(!output.contains(&args[1]) && !output.contains("r1"));
        assert_eq!(check(&input.replace("\tcorrect\t","\tfailed\t"),&args),Err("F46_ORACLE_BINDING"));
        assert_eq!(check(&(input+a.as_str()),&args),Err("F46_ORACLE_ORDER"));
    }
}
