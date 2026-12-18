//! Harmless local fixture, not product UI or a runtime adapter.
use team08_authz_codemode::{visibility, Entry, Key, Receipt, ReceiptId, Scope, Visibility};

fn main() {
    let scope = Scope::new("fixture", "tab-a", 1).unwrap();
    let other = Scope::new("fixture", "tab-b", 1).unwrap();
    let tool = Key::new("fixture", "metadata").unwrap();
    let snapshot = [Entry { scope, key: tool, state: Visibility::Deferred }];
    println!("same-scope={:?}", visibility(scope, tool, &snapshot));
    println!("other-tab={:?}", visibility(other, tool, &snapshot));
    let id = ReceiptId::new(scope, "fixture-result").unwrap();
    let mut bounded = Receipt::new(id, 4).unwrap();
    println!("oversize={:?}", bounded.record_size(id, 5));
    let mut stopped = Receipt::new(id, 4).unwrap();
    println!("cancelled={:?}", stopped.mark_cancelled(id));
    println!("late-result={:?}", stopped.record_size(id, 1));
}
