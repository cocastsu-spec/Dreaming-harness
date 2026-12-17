use dreaming_store::{Error, Store};
use serde_json::{json, Value};

#[test]
fn checkout_birth_receipt_is_immutable_and_does_not_change_workspace_revision() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("private");
    let id = format!("wt-{}", "a".repeat(64));
    let receipt = json!({"schema_version":1,"identity":"original fixture"});
    {
        let mut store = Store::open(&data, "project", "owner").unwrap();
        assert!(store
            .linked_checkout_receipt::<Value>(&id)
            .unwrap()
            .is_none());
        store.record_linked_checkout(&id, &receipt).unwrap();
        store.record_linked_checkout(&id, &receipt).unwrap();
        assert!(matches!(
            store.record_linked_checkout(&id, &json!({"identity":"different"})),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            store.record_linked_checkout("not-a-worktree", &receipt),
            Err(Error::Invalid)
        ));
        assert_eq!(store.read::<Value>().unwrap().revision, 0);
    }
    let store = Store::open(&data, "project", "owner").unwrap();
    assert_eq!(
        store.linked_checkout_receipt::<Value>(&id).unwrap(),
        Some(receipt)
    );
    assert_eq!(store.read::<Value>().unwrap().revision, 0);
    assert!(matches!(
        Store::open(&data, "unrelated-project", "owner"),
        Err(Error::Conflict)
    ));
}
