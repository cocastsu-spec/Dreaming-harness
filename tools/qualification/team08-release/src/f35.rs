//! Field 35 validates declarations, not the files those declarations describe.
//! It accepts only this version of the synthetic receipt manifest (no CLI
//! options, exactly one scope row, one row per class, at most one per entry):
//!
//!     field35-v1
//!     scope<TAB>team08-synthetic-release-evidence
//!     class<TAB>{receipt|metrics|log|video|audio|archive|other}<TAB>{DECLARED|WITHHELD}
//!     entry<TAB>{receipt|metrics}<TAB>{f35-receipt-01|f35-metrics-01}<TAB>{bytes}
//!
//! Receipt must be DECLARED; metrics may be WITHHELD. The other classes
//! must be explicitly WITHHELD. Each DECLARED class needs its fixed
//! entry and a canonical decimal byte count in 1..=65536. WITHHELD
//! entries are never accepted. Rows after the version may be permuted.
//! READY means only that the manifest was structurally complete. It never
//! establishes a Team02 grant, permission to release, or content safety.

const HEADER: &str = "field35-v1";
const SCOPE: &str = "team08-synthetic-release-evidence";
const MAX_INPUT: usize = 4096;
const MAX_BYTES: u32 = 65536;
const CLASS_COUNT: usize = 7;
const RECEIPT: usize = 0;
const METRICS: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decl {
    Declared,
    Withheld,
}

fn class_index(class: &str) -> Option<usize> {
    match class {
        "receipt" => Some(RECEIPT),
        "metrics" => Some(METRICS),
        "log" => Some(2),
        "video" => Some(3),
        "audio" => Some(4),
        "archive" => Some(5),
        "other" => Some(6),
        _ => None,
    }
}

fn declaration(text: &str) -> Option<Decl> {
    match text {
        "DECLARED" => Some(Decl::Declared),
        "WITHHELD" => Some(Decl::Withheld),
        _ => None,
    }
}

fn declared_bytes(text: &str) -> bool {
    if text.is_empty()
        || text.len() > 5
        || text.starts_with('0')
        || !text.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    matches!(text.parse::<u32>(), Ok(bytes) if (1..=MAX_BYTES).contains(&bytes))
}

fn report(status: &str, reason: &str) -> String {
    // Only compile-time strings reach this function. In particular, do not
    // include rejected entry IDs, byte counts, row contents, or CLI options.
    format!(
        "status={status}\nreason={reason}\nscope=MANIFEST_ONLY\n\
         content_scan=NOT_RUN\narchive_inspection=NOT_RUN\n\
         acl_authority=TEAM02_REQUIRED\nrelease_authorized=false\n\
         old_gates=UNCHANGED\n"
    )
}

pub fn check(input: &str, args: &[String]) -> Result<String, &'static str> {
    Ok(assess(input, args))
}

fn assess(input: &str, args: &[String]) -> String {
    if !args.is_empty() {
        return report("RED", "unexpected_option");
    }
    if input.is_empty() {
        return report("INCOMPLETE", "missing_manifest");
    }
    if input.len() > MAX_INPUT {
        return report("RED", "manifest_limit");
    }
    if !input
        .bytes()
        .all(|b| matches!(b, b'\t' | b'\n' | 0x20..=0x7e))
    {
        return report("RED", "invalid_encoding");
    }
    let mut lines = input.split_terminator('\n');
    if lines.next() != Some(HEADER) {
        return report("RED", "invalid_version");
    }
    let mut has_scope = false;
    let mut classes = [None; CLASS_COUNT];
    let mut entries = [false; CLASS_COUNT];
    for line in lines {
        let mut cols = line.split('\t');
        match cols.next() {
            Some("scope") => {
                if cols.next() != Some(SCOPE) || cols.next().is_some() {
                    return report("RED", "invalid_scope");
                }
                if has_scope {
                    return report("RED", "duplicate_scope");
                }
                has_scope = true;
            }
            Some("class") => {
                let (Some(kind), Some(state), None) = (cols.next(), cols.next(), cols.next())
                else {
                    return report("RED", "invalid_class_row");
                };
                let (Some(class), Some(state)) = (class_index(kind), declaration(state)) else {
                    return report("RED", "invalid_class_row");
                };
                if classes[class].is_some() {
                    return report("RED", "duplicate_class");
                }
                if class > METRICS && state != Decl::Withheld {
                    return report("RED", "unsupported_output");
                }
                classes[class] = Some(state);
            }
            Some("entry") => {
                let (Some(kind), Some(id), Some(bytes), None) =
                    (cols.next(), cols.next(), cols.next(), cols.next())
                else {
                    return report("RED", "invalid_entry_row");
                };
                let Some(class) = class_index(kind) else {
                    return report("RED", "invalid_entry_class");
                };
                let expected_id = match class {
                    RECEIPT => "f35-receipt-01",
                    METRICS => "f35-metrics-01",
                    _ => return report("RED", "unsupported_output"),
                };
                if id != expected_id {
                    return report("RED", "invalid_entry_id");
                }
                if !declared_bytes(bytes) {
                    return report("RED", "invalid_byte_count");
                }
                if entries[class] {
                    return report("RED", "duplicate_entry");
                }
                entries[class] = true;
            }
            _ => return report("RED", "unknown_row"),
        }
    }
    for (class, state) in classes.iter().enumerate() {
        if *state == Some(Decl::Withheld) && entries[class] {
            return report("RED", "withheld_entry_present");
        }
    }
    if !has_scope || classes.iter().any(Option::is_none) {
        return report("INCOMPLETE", "missing_declaration");
    }
    if classes[RECEIPT] != Some(Decl::Declared) {
        return report("INCOMPLETE", "required_receipt_withheld");
    }
    for (class, state) in classes.iter().enumerate() {
        if *state == Some(Decl::Declared) && !entries[class] {
            return report("INCOMPLETE", "missing_entry");
        }
    }
    report("READY", "manifest_only")
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = "field35-v1\n\
                        scope\tteam08-synthetic-release-evidence\n\
                        class\treceipt\tDECLARED\n\
                        class\tmetrics\tDECLARED\n\
                        class\tlog\tWITHHELD\n\
                        class\tvideo\tWITHHELD\n\
                        class\taudio\tWITHHELD\n\
                        class\tarchive\tWITHHELD\n\
                        class\tother\tWITHHELD\n\
                        entry\treceipt\tf35-receipt-01\t64\n\
                        entry\tmetrics\tf35-metrics-01\t128\n";

    fn assert_report(input: &str, args: &[String], status: &str, reason: &str) {
        let actual = check(input, args).unwrap();
        let fields: Vec<_> = actual.lines().collect();
        assert_eq!(fields.len(), 8);
        assert_eq!(fields[0], format!("status={status}"));
        assert_eq!(fields[1], format!("reason={reason}"));
        assert_eq!(fields[2], "scope=MANIFEST_ONLY");
        assert_eq!(fields[3], "content_scan=NOT_RUN");
        assert_eq!(fields[4], "archive_inspection=NOT_RUN");
        assert_eq!(fields[5], "acl_authority=TEAM02_REQUIRED");
        assert_eq!(fields[6], "release_authorized=false");
        assert_eq!(fields[7], "old_gates=UNCHANGED");
    }

    #[test]
    fn valid_manifest_is_ready_not_release_pass() {
        assert_report(VALID, &[], "READY", "manifest_only");
        assert_report(VALID.trim_end_matches('\n'), &[], "READY", "manifest_only");
    }

    #[test]
    fn accepted_projection_is_identical_after_permuting_rows() {
        let reordered = std::iter::once(HEADER)
            .chain(VALID.lines().skip(1).collect::<Vec<_>>().into_iter().rev())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(check(VALID, &[]), check(&reordered, &[]));
    }

    #[test]
    fn missing_manifest_scope_and_each_class_are_incomplete() {
        assert_report("", &[], "INCOMPLETE", "missing_manifest");
        for row in VALID.lines().skip(1).take(8) {
            let missing = VALID.replace(&format!("{row}\n"), "");
            assert_report(&missing, &[], "INCOMPLETE", "missing_declaration");
        }
    }

    #[test]
    fn both_declared_entries_are_required() {
        for row in VALID.lines().skip(9) {
            let missing = VALID.replace(&format!("{row}\n"), "");
            assert_report(&missing, &[], "INCOMPLETE", "missing_entry");
        }
    }

    #[test]
    fn withheld_metrics_without_entry_allowed_but_receipt_required() {
        let changed = VALID
            .replace("class\tmetrics\tDECLARED", "class\tmetrics\tWITHHELD")
            .replace("entry\tmetrics\tf35-metrics-01\t128\n", "");
        assert_report(&changed, &[], "READY", "manifest_only");
        let changed = changed
            .replace("class\treceipt\tDECLARED", "class\treceipt\tWITHHELD")
            .replace("entry\treceipt\tf35-receipt-01\t64\n", "");
        assert_report(&changed, &[], "INCOMPLETE", "required_receipt_withheld");
    }

    #[test]
    fn contradictions_and_actual_release_declarations_deny() {
        let changed = VALID.replace("class\tmetrics\tDECLARED", "class\tmetrics\tWITHHELD");
        assert_report(&changed, &[], "RED", "withheld_entry_present");
        for class in ["log", "video", "audio", "archive", "other"] {
            let changed = VALID.replace(
                &format!("class\t{class}\tWITHHELD"),
                &format!("class\t{class}\tDECLARED"),
            );
            assert_report(&changed, &[], "RED", "unsupported_output");
            let changed = format!("{VALID}entry\t{class}\tf35-receipt-01\t32\n");
            assert_report(&changed, &[], "RED", "unsupported_output");
        }
        assert_report(
            &format!("{VALID}class\trelease\tDECLARED\n"),
            &[],
            "RED",
            "invalid_class_row",
        );
    }

    #[test]
    fn duplicate_and_surplus_rows_deny() {
        for (row, reason) in [
            ("scope\tteam08-synthetic-release-evidence", "duplicate_scope"),
            ("class\taudio\tWITHHELD", "duplicate_class"),
            ("entry\treceipt\tf35-receipt-01\t64", "duplicate_entry"),
            ("", "unknown_row"),
        ] {
            assert_report(&format!("{VALID}{row}\n"), &[], "RED", reason);
        }
        assert_report(
            &format!("{VALID}entry\treceipt\tf35-receipt-01\t64\tEXTRA\n"),
            &[],
            "RED",
            "invalid_entry_row",
        );
    }

    #[test]
    fn fixed_ids_only_and_failures_never_echo_text_or_options() {
        let canary = "synthetic-sensitive-canary";
        let invalid_id = VALID.replace("f35-metrics-01", canary);
        let invalid_key = VALID.replace("class\tmetrics", &format!("{canary}\tmetrics"));
        let wrong_scope = VALID.replace(SCOPE, canary);
        assert_report(&invalid_id, &[], "RED", "invalid_entry_id");
        assert_report(&invalid_key, &[], "RED", "unknown_row");
        assert_report(&wrong_scope, &[], "RED", "invalid_scope");
        assert_report(VALID, &[canary.into()], "RED", "unexpected_option");
        assert_report(
            &VALID.replace("f35-metrics-01", "f35-receipt-01"),
            &[],
            "RED",
            "invalid_entry_id",
        );
        for input in [invalid_id, invalid_key, wrong_scope] {
            assert!(!check(&input, &[]).unwrap().contains(canary));
        }
        assert!(!check(VALID, &[canary.into()]).unwrap().contains(canary));
    }

    #[test]
    fn numeric_bounds_and_canonical_decimal() {
        for bad in ["0", "016", "+16", " 16", "-16", "1.0", "65537", "999999"] {
            assert_report(
                &VALID.replace("\t64\n", &format!("\t{bad}\n")),
                &[],
                "RED",
                "invalid_byte_count",
            );
        }
        for size in [1, MAX_BYTES] {
            assert_report(
                &VALID.replace("\t64\n", &format!("\t{size}\n")),
                &[],
                "READY",
                "manifest_only",
            );
        }
    }

    #[test]
    fn control_characters_non_ascii_and_limits_deny() {
        for invalid in ['\r', '\0', '\x1b', '\x7f', '\u{200b}'] {
            assert_report(&format!("{VALID}{invalid}"), &[], "RED", "invalid_encoding");
        }
        assert_report(&"A".repeat(MAX_INPUT + 1), &[], "RED", "manifest_limit");
        assert_report("field35-v2", &[], "RED", "invalid_version");
    }
}
