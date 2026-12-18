use team08_authz_mcp_scope::{Catalog, Decision, Exposure, Permission, Reach, Scope, ToolId};

const TOOL: ToolId<'_> = ToolId {
    server: "local-fixture",
    tool: "read-marker",
};
const SC: Scope<'_> = Scope {
    project: "p1",
    tab: "t1",
    generation: 1,
};
const REACH: [Reach; 3] = [Reach::Direct, Reach::Indirect, Reach::Nested];

#[test]
fn new_catalog_has_no_entitlements() {
    let c = Catalog::new(SC).unwrap();
    for reach in REACH {
        assert_eq!(c.check(&SC, c.revision(), TOOL, reach), Decision::Unknown);
    }
}

#[test]
fn exposure_cannot_grant_authority_or_bypass_a_deny() {
    let mut c = Catalog::new(SC).unwrap();
    for (permission, expected) in [
        (Permission::Denied, Decision::Denied),
        (Permission::Unknown, Decision::Unknown),
        (Permission::Revoked, Decision::Revoked),
    ] {
        assert!(c.set(TOOL, Exposure::DirectAndIndirect, permission));
        for reach in REACH {
            assert_eq!(c.check(&SC, c.revision(), TOOL, reach), expected);
        }
    }
}

#[test]
fn explicit_grant_cannot_bypass_exposure() {
    let mut c = Catalog::new(SC).unwrap();
    assert!(c.set(TOOL, Exposure::Hidden, Permission::Granted));
    for reach in REACH {
        assert_eq!(c.check(&SC, c.revision(), TOOL, reach), Decision::NotExposed);
    }
    assert!(c.set(TOOL, Exposure::IndirectOnly, Permission::Granted));
    assert_eq!(
        c.check(&SC, c.revision(), TOOL, Reach::Direct),
        Decision::NotExposed
    );
    for reach in [Reach::Indirect, Reach::Nested] {
        assert_eq!(c.check(&SC, c.revision(), TOOL, reach), Decision::Eligible);
    }
}

#[test]
fn reload_or_revocation_never_reuses_an_old_acceptance() {
    let mut c = Catalog::new(SC).unwrap();
    assert!(c.set(TOOL, Exposure::DirectAndIndirect, Permission::Granted));
    let observed = c.revision();
    let mut observed_eligible = 0;
    if c.check(&SC, observed, TOOL, Reach::Direct) == Decision::Eligible {
        observed_eligible += 1;
    }
    assert!(c.set(TOOL, Exposure::DirectAndIndirect, Permission::Revoked));
    for reach in REACH {
        assert_eq!(c.check(&SC, observed, TOOL, reach), Decision::CatalogChanged);
        assert_eq!(c.check(&SC, c.revision(), TOOL, reach), Decision::Revoked);
    }
    assert_eq!(observed_eligible, 1);
}

#[test]
fn identity_is_exact_and_invalid_input_cannot_advance_policy() {
    let mut c = Catalog::new(SC).unwrap();
    assert!(c.set(TOOL, Exposure::DirectAndIndirect, Permission::Granted));
    let rev = c.revision();
    assert!(!c.set(
        ToolId { server: "*", ..TOOL },
        Exposure::DirectAndIndirect,
        Permission::Granted,
    ));
    assert_eq!(c.revision(), rev);
    assert_eq!(
        c.check(&SC, rev, ToolId { server: "different", ..TOOL }, Reach::Nested),
        Decision::Unknown
    );
    assert_eq!(
        c.check(&SC, rev, ToolId { tool: "read", ..TOOL }, Reach::Indirect),
        Decision::Unknown
    );
    assert_eq!(
        c.check(&SC, rev, ToolId { tool: "read/marker", ..TOOL }, Reach::Direct),
        Decision::InvalidIdentity
    );
    assert_eq!(c.check(&SC, rev, TOOL, Reach::Direct), Decision::Eligible);
}

#[test]
fn scope_is_checked_again_on_every_reach() {
    let mut c = Catalog::new(SC).unwrap();
    assert!(c.set(TOOL, Exposure::DirectAndIndirect, Permission::Granted));
    let rev = c.revision();
    for scope in [
        Scope { project: "p2", ..SC },
        Scope { tab: "t2", ..SC },
        Scope { generation: 2, ..SC },
    ] {
        for reach in REACH {
            assert_eq!(c.check(&scope, rev, TOOL, reach), Decision::ScopeMismatch);
        }
    }
    assert!(Catalog::new(Scope { generation: 0, ..SC }).is_none());
}
