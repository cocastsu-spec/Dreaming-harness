//! H7 consumer/provider contract sketch for local Git status, fixture only.
//! These are typed records, not a JSON parser, a product test, a Git capture,
//! an attestation, a grant, or a release decision. An external verifier must
//! independently read the actual tested commit/tree and response bytes.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Revision<'a> {
    pub commit: &'a str,
    pub tree: &'a str,
}

impl Revision<'_> {
    fn is_full(self) -> bool {
        let oid = |s: &str| {
            matches!(s.len(), 40 | 64)
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && s.bytes().any(|b| b != b'0')
        };
        self.commit.len() == self.tree.len() && oid(self.commit) && oid(self.tree)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    PairedChatView,
    PairedChanges,
    DesktopChanges,
    RevokedDesktopChanges,
}

const CASES: [Case; 4] = [
    Case::PairedChatView,
    Case::PairedChanges,
    Case::DesktopChanges,
    Case::RevokedDesktopChanges,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope<'a> {
    pub project: &'a str,
    pub revision: u64,
    pub label: &'a str,
}

/// Given every top-level response key (including keys whose value is null),
/// flag private desktop metadata that must never appear on the paired surface.
/// Mirrors the server's paired_preview_has_no_desktop_working_tree_route_or_scope.
/// This predicate does not parse responses, establish a grant or read a workspace.
pub fn has_desktop_capability_key<'a>(keys: impl IntoIterator<Item = &'a str>) -> bool {
    keys.into_iter().any(|key| {
        matches!(
            key,
            "workspaceEditScope"
                | "editScopeV1"
                | "workspaceStatusSupported"
                | "workspaceStatusScope"
        )
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation<'a> {
    pub case: Case,
    pub status: u16,
    pub returned_scope: Option<Scope<'a>>,
    // The trusted extractor observed a well-typed changes.files array;
    // an empty array for a clean workspace also counts as present.
    pub change_array_present: bool,
    // Compute via has_desktop_capability_key. Public workspaceWriteAvailable is separate.
    pub any_desktop_capability_key: bool,
    // The verifier inspects raw output for fixture-private names/bytes;
    // this record keeps only the verdict, not the private material.
    pub private_material_present: bool,
    pub workspace_mutated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    Revision,
    Coverage,
    Response(Case),
}

/// Compare observations with the consumer-facing expectations. Callers must
/// independently bind the actual checkout, surface/grant setup, response and
/// before/after workspace measurements. This does not establish their origin.
pub fn verify(
    expected: Revision<'_>,
    observed: Revision<'_>,
    expected_scope: Scope<'_>,
    rows: &[Observation<'_>],
) -> Result<(), Mismatch> {
    if !expected.is_full() || expected != observed {
        return Err(Mismatch::Revision);
    }
    if rows.len() != CASES.len() {
        return Err(Mismatch::Coverage);
    }

    for case in CASES {
        let mut matching = rows.iter().filter(|r| r.case == case);
        let row = matching.next().ok_or(Mismatch::Coverage)?;
        if matching.next().is_some() {
            return Err(Mismatch::Coverage);
        }

        // Existing Dreaming tests define these statuses. A denied route must
        // not return the private changes view. A passed read does not write.
        let good = !row.workspace_mutated
            && !row.private_material_present
            && match case {
                Case::PairedChatView => {
                    row.status == 200
                        && !row.any_desktop_capability_key
                        && row.returned_scope.is_none()
                        && !row.change_array_present
                }
                Case::PairedChanges | Case::RevokedDesktopChanges => {
                    let status = if case == Case::PairedChanges {
                        405
                    } else {
                        409
                    };
                    row.status == status
                        && !row.any_desktop_capability_key
                        && row.returned_scope.is_none()
                        && !row.change_array_present
                }
                Case::DesktopChanges => {
                    row.status == 200
                        && row.returned_scope == Some(expected_scope)
                        && row.change_array_present
                }
            };
        if !good {
            return Err(Mismatch::Response(case));
        }
    }
    Ok(())
}

// Separate definitions for the expected behavior and synthetic response facts.
// No product process, state or transport ran.
const FIXTURE_REVISION: Revision<'_> = Revision {
    commit: "1111111111111111111111111111111111111111",
    tree: "2222222222222222222222222222222222222222",
};
const FIXTURE_SCOPE: Scope<'_> = Scope {
    project: "fixture%3A1",
    revision: 7,
    label: "fixture-desktop-only",
};
const PAIRED_VIEW: Observation<'_> = Observation {
    case: Case::PairedChatView,
    status: 200,
    returned_scope: None,
    change_array_present: false,
    any_desktop_capability_key: false,
    private_material_present: false,
    workspace_mutated: false,
};
const FIXTURE: [Observation<'_>; 4] = [
    PAIRED_VIEW,
    Observation {
        case: Case::PairedChanges,
        status: 405,
        ..PAIRED_VIEW
    },
    Observation {
        case: Case::DesktopChanges,
        returned_scope: Some(FIXTURE_SCOPE),
        change_array_present: true,
        any_desktop_capability_key: true,
        ..PAIRED_VIEW
    },
    Observation {
        case: Case::RevokedDesktopChanges,
        status: 409,
        ..PAIRED_VIEW
    },
];

/// Runs synthetic positive and negative comparisons, not the Dreaming product.
pub fn smoke() -> bool {
    let check = |revision, rows: &[Observation<'_>]| {
        verify(FIXTURE_REVISION, revision, FIXTURE_SCOPE, rows)
    };
    let same_tree_new_commit = Revision {
        commit: "3333333333333333333333333333333333333333",
        ..FIXTURE_REVISION
    };
    let mut mismatch = FIXTURE;
    mismatch[0].any_desktop_capability_key = has_desktop_capability_key(["editScopeV1"]);
    check(FIXTURE_REVISION, &FIXTURE).is_ok()
        && check(same_tree_new_commit, &FIXTURE) == Err(Mismatch::Revision)
        && check(FIXTURE_REVISION, &mismatch) == Err(Mismatch::Response(Case::PairedChatView))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(rows: &[Observation<'_>]) -> Result<(), Mismatch> {
        verify(FIXTURE_REVISION, FIXTURE_REVISION, FIXTURE_SCOPE, rows)
    }

    #[test]
    fn fixture_matches_and_order_is_not_authority() {
        assert!(smoke());
        let mut rows = FIXTURE;
        rows.reverse();
        assert_eq!(check(&rows), Ok(()));
    }

    #[test]
    fn paired_and_revoked_responses_exclude_every_desktop_key_even_if_null() {
        assert!(!has_desktop_capability_key([
            "threads",
            "workspaceWriteAvailable"
        ]));
        for key in [
            "editScopeV1",
            "workspaceEditScope",
            "workspaceStatusSupported",
            "workspaceStatusScope",
        ] {
            for index in [0, 1, 3] {
                let mut rows = FIXTURE;
                rows[index].any_desktop_capability_key =
                    has_desktop_capability_key(["workspaceWriteAvailable", key]);
                assert_eq!(check(&rows), Err(Mismatch::Response(rows[index].case)));
            }
        }
    }

    #[test]
    fn changed_or_abbreviated_tree_cannot_use_matching_responses() {
        for tree in ["3333333333333333333333333333333333333333", "2222222"] {
            let observed = Revision {
                tree,
                ..FIXTURE_REVISION
            };
            assert_eq!(
                verify(FIXTURE_REVISION, observed, FIXTURE_SCOPE, &FIXTURE),
                Err(Mismatch::Revision)
            );
        }
        let abbreviated = Revision {
            tree: "2222222",
            ..FIXTURE_REVISION
        };
        assert_eq!(
            verify(abbreviated, abbreviated, FIXTURE_SCOPE, &FIXTURE),
            Err(Mismatch::Revision)
        );
    }

    #[test]
    fn missing_or_duplicate_case_cannot_pass() {
        assert_eq!(check(&FIXTURE[..3]), Err(Mismatch::Coverage));
        let mut duplicate = FIXTURE;
        duplicate[3] = duplicate[2];
        assert_eq!(check(&duplicate), Err(Mismatch::Coverage));
    }

    #[test]
    fn correct_shape_with_stale_scope_is_wrong_semantics() {
        let mut rows = FIXTURE;
        rows[2].returned_scope = Some(Scope {
            revision: 6,
            ..FIXTURE_SCOPE
        });
        assert_eq!(check(&rows), Err(Mismatch::Response(Case::DesktopChanges)));
    }

    #[test]
    fn denied_request_cannot_return_a_changes_array_or_success() {
        let mut rows = FIXTURE;
        rows[3].change_array_present = true;
        assert_eq!(
            check(&rows),
            Err(Mismatch::Response(Case::RevokedDesktopChanges))
        );
        rows = FIXTURE;
        rows[1].status = 200;
        assert_eq!(check(&rows), Err(Mismatch::Response(Case::PairedChanges)));
    }

    #[test]
    fn good_status_and_matching_scope_do_not_cure_an_effect_or_private_output() {
        let mut rows = FIXTURE;
        rows[2].workspace_mutated = true;
        assert_eq!(check(&rows), Err(Mismatch::Response(Case::DesktopChanges)));
        rows[2].workspace_mutated = false;
        rows[2].private_material_present = true;
        assert_eq!(check(&rows), Err(Mismatch::Response(Case::DesktopChanges)));
    }
}
