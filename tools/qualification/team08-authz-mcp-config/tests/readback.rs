use std::process::Command;
use team08_authz_mcp_config::{
    inspect, AccessState, Connectivity, Observation, PolicyReadback, Scope, VisibleStatus,
};

fn scope(project: u64, tab: u64, server: u64, epoch: u64) -> Scope {
    Scope::new(project, tab, server, epoch).unwrap()
}

#[test]
fn absent_or_other_scope_authority_never_exposes_observation() {
    let current = scope(1, 2, 3, 4);
    let ready = Some(Observation {
        scope: current,
        state: Connectivity::Ready,
    });
    assert_eq!(inspect(current, None, ready), VisibleStatus::Unknown);
    for invalid in [
        scope(9, 2, 3, 4),
        scope(1, 9, 3, 4),
        scope(1, 2, 9, 4),
        scope(1, 2, 3, 3),
        scope(1, 2, 3, 5),
    ] {
        let wrong_policy = Some(PolicyReadback {
            scope: invalid,
            state: AccessState::Allowed,
        });
        assert_eq!(
            inspect(current, wrong_policy, ready),
            VisibleStatus::Unknown
        );
        let matching_policy = Some(PolicyReadback {
            scope: current,
            state: AccessState::Allowed,
        });
        let wrong_observation = Some(Observation {
            scope: invalid,
            state: Connectivity::Ready,
        });
        assert_eq!(
            inspect(current, matching_policy, wrong_observation),
            VisibleStatus::Unknown
        );
    }
}

#[test]
fn policies_override_old_success_and_failure_and_no_result_is_unknown() {
    let current = scope(1, 2, 3, 4);
    for connection in [Connectivity::Ready, Connectivity::Failed] {
        let observation = Some(Observation { scope: current, state: connection });
        for (state, expected) in [
            (AccessState::Denied, VisibleStatus::Denied),
            (AccessState::Revoked, VisibleStatus::Revoked),
            (AccessState::Unknown, VisibleStatus::Unknown),
        ] {
            let policy = Some(PolicyReadback { scope: current, state });
            assert_eq!(inspect(current, policy, observation), expected);
        }
    }
    let policy = Some(PolicyReadback {
        scope: current,
        state: AccessState::Allowed,
    });
    assert_eq!(inspect(current, policy, None), VisibleStatus::Unknown);
}

#[test]
fn current_states_are_finite_and_no_zero_identity_exists() {
    assert!(Scope::new(0, 2, 3, 4).is_none());
    assert!(Scope::new(1, 0, 3, 4).is_none());
    assert!(Scope::new(1, 2, 0, 4).is_none());
    assert!(Scope::new(1, 2, 3, 0).is_none());
    let current = scope(1, 2, 3, 4);
    let policy = Some(PolicyReadback {
        scope: current,
        state: AccessState::Allowed,
    });
    for (state, expected, label) in [
        (Connectivity::Offline, VisibleStatus::Offline, "Offline"),
        (Connectivity::Connecting, VisibleStatus::Connecting, "Connecting"),
        (Connectivity::Ready, VisibleStatus::Ready, "Ready"),
        (Connectivity::Failed, VisibleStatus::Failed, "Connection failed"),
        (Connectivity::Unsupported, VisibleStatus::Unsupported, "Unsupported connection"),
    ] {
        let actual = inspect(current, policy, Some(Observation { scope: current, state }));
        assert_eq!(actual, expected);
        assert_eq!(actual.label(), label);
    }
}

#[test]
fn cli_exact_output_and_rejects_input_without_echo() {
    let executable = env!("CARGO_BIN_EXE_team08-authz-mcp-config");
    let fixture = Command::new(executable).output().unwrap();
    assert!(fixture.status.success());
    assert!(fixture.stderr.is_empty());
    assert_eq!(
        fixture.stdout,
        b"matching\tReady\ndenied\tAccess denied\nrevoked\tAccess revoked\nstale\tStatus unknown\nmissing\tStatus unknown\n"
    );
    let invalid = Command::new(executable)
        .args(["https://fixture.invalid/?token=TEST_SENTINEL", "Bearer TEST_SENTINEL"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    assert_eq!(invalid.stderr, b"Offline qualification takes no arguments.\n");
}
