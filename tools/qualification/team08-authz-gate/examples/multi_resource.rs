//! Deterministic offline exercise. No tool or resource is opened.
use team08_authz_gate::multi_resource::*;
use team08_authz_gate::{Operation, Scope};
fn main() {
    let s=Scope::new("test-project","test-tab",1).unwrap();
    let o=Operation::new("fixture.classify",b"ids=1,2").unwrap();
    let b=Binding{scope:&s,operation:&o};
    for (label,primary,mode,save) in [
        ("mixed-deny",Primary::Deny,Mode::Interactive,true),
        ("interactive-ask",Primary::Ask,Mode::Interactive,false),
        ("unattended-ask",Primary::Ask,Mode::Unattended,false),
        ("exact-prior",Primary::Ask,Mode::Unattended,true)] {
        let rows=[DecisionRow{target:1,primary:Primary::Allow},DecisionRow{target:2,primary}];
        let saved=[PriorAllow{binding:b,target:2}];
        let outcome=classify(b,&[1,2],&Snapshot{binding:b,rows:&rows,saved:if save {&saved} else {&[]}},mode);
        println!("{label}: {outcome:?}");
    }
}
