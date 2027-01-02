use team08_authz_gate::{Operation, Scope};
use team08_authz_gate::multi_resource::*;

fn case() -> (Scope, Operation) {
    (Scope::new("test-project","test-tab",4).unwrap(), Operation::new("fixture.classify",b"canonical-batch").unwrap())
}
fn row(target: u32, primary: Primary) -> DecisionRow { DecisionRow { target, primary } }

#[test]
fn deny_wins_in_both_orders_regardless_of_saved_rules_or_prompt_mode() {
    let (scope, operation) = case();
    let b = Binding {scope: &scope, operation: &operation};
    let saved = [PriorAllow { binding:b, target:1 }, PriorAllow { binding:b, target:2 }];
    for denied in [Primary::Deny,Primary::Unknown] {
        let mut rows = [row(1,Primary::Allow),row(2,denied),row(3,Primary::Ask)];
        for ids in [[1,2,3],[3,2,1],[2,3,1]] {
            rows.rotate_left(1);
            for mode in [Mode::Interactive,Mode::Unattended] {
                assert_eq!(classify(b,&ids,&Snapshot {binding:b,rows:&rows,saved:&saved},mode),Outcome::Blocked);
            }
        }
    }
}

#[test]
fn missing_consent_never_prompts_unattended_and_only_matching_saved_ask_is_settled() {
    let (scope, operation) = case();
    let b = Binding {scope:&scope, operation:&operation};
    let other_tab=Scope::new("test-project","other",4).unwrap();
    let other_project=Scope::new("other","test-tab",4).unwrap();
    let later_generation=Scope::new("test-project","test-tab",5).unwrap();
    let other_input=Operation::new("fixture.classify",b"changed-batch").unwrap();
    let other_tool=Operation::new("fixture.other",b"canonical-batch").unwrap();
    let rows = [row(4,Primary::Allow),row(7,Primary::Ask)];
    for prior in [PriorAllow {binding:b,target:4},
        PriorAllow {binding:Binding{scope:&other_tab,..b},target:7},
        PriorAllow {binding:Binding{scope:&other_project,..b},target:7},
        PriorAllow {binding:Binding{scope:&later_generation,..b},target:7},
        PriorAllow {binding:Binding{operation:&other_input,..b},target:7},
        PriorAllow {binding:Binding{operation:&other_tool,..b},target:7}] {
        let snap=Snapshot{binding:b,rows:&rows,saved:std::slice::from_ref(&prior)};
        assert_eq!(classify(b,&[4,7],&snap,Mode::Interactive),Outcome::NeedsReview);
        assert_eq!(classify(b,&[4,7],&snap,Mode::Unattended),Outcome::Blocked);
    }
    let saved=[PriorAllow{binding:b,target:7}];
    for mode in [Mode::Unattended,Mode::Interactive] {
        assert_eq!(classify(b,&[4,7],&Snapshot{binding:b,rows:&rows,saved:&saved},mode),Outcome::EligibleForGate);
    }
}

#[test]
fn malformed_or_foreign_snapshot_is_blocked_never_vacuously_allowed() {
    let (scope, operation)=case();
    let b=Binding{scope:&scope,operation:&operation};
    let other=Scope::new("test-project","test-tab",5).unwrap();
    let matrix=|ids:&[u32],rows:&[DecisionRow]| classify(b,ids,&Snapshot{binding:b,rows,saved:&[]},Mode::Interactive);
    assert_eq!(matrix(&[],&[]), Outcome::Blocked);
    assert_eq!(matrix(&[0],&[row(0,Primary::Allow)]),Outcome::Blocked);
    assert_eq!(matrix(&[1,2],&[row(1,Primary::Allow)]),Outcome::Blocked);
    assert_eq!(matrix(&[1,2],&[row(1,Primary::Allow),row(3,Primary::Allow)]),Outcome::Blocked);
    assert_eq!(matrix(&[1,2],&[row(1,Primary::Allow),row(1,Primary::Allow)]),Outcome::Blocked);
    assert_eq!(matrix(&[1,1],&[row(1,Primary::Allow),row(2,Primary::Allow)]),Outcome::Blocked);
    assert_eq!(classify(b,&[1],&Snapshot{binding:Binding{scope:&other,..b},rows:&[row(1,Primary::Allow)],saved:&[]},Mode::Interactive),Outcome::Blocked);
}

#[test]
fn bounds_are_checked_and_full_all_allow_matrix_is_eligible_only() {
    let (scope,operation)=case();
    let b=Binding{scope:&scope,operation:&operation};
    let ids:Vec<_>=(1..=MAX_TARGETS as u32+1).collect();
    let rows:Vec<_>=ids.iter().copied().map(|id| row(id, Primary::Allow)).collect();
    assert_eq!(classify(b,&ids[..MAX_TARGETS],&Snapshot{binding:b,rows:&rows[..MAX_TARGETS],saved:&[]},Mode::Unattended),Outcome::EligibleForGate);
    assert_eq!(classify(b,&ids,&Snapshot{binding:b,rows:&rows,saved:&[]},Mode::Unattended),Outcome::Blocked);
    let excess=vec![PriorAllow{binding:b,target:1};MAX_TARGETS+1];
    assert_eq!(classify(b,&[1],&Snapshot{binding:b,rows:&rows[..1],saved:&excess},Mode::Interactive),Outcome::Blocked);
}
