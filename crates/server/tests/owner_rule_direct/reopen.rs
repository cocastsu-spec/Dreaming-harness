//! Reopen the same real project and SQLite store. Only the provider CLI is controlled.
use super::{chat, open, plain, settle, OwnerDirectDraft, Provider};
use dreaming_store::Error;
use std::{fs, path::Path};

const NOTE: &str = "Quy tắc đã chọn: kiểm tra dấu tiếng Việt.\nDòng hai.";
const PROMPT: &str = "  Đếm các dòng giả.\n";

#[derive(Debug, Clone, Copy)]
enum AfterClose {
    Disabled,
    Forgotten,
    StillEnabled,
}

fn draft(id: &str) -> OwnerDirectDraft {
    OwnerDirectDraft {
        request_id: id.into(),
        prompt: PROMPT.into(),
        provider: Provider::Claude,
        model: "controlled".into(),
        effort: None,
    }
}

fn frames(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join("fixture-witness"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub(super) async fn check() {
    for state in [
        AfterClose::Disabled,
        AfterClose::Forgotten,
        AfterClose::StillEnabled,
    ] {
        run(state).await;
    }
}

async fn run(state: AfterClose) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("owner-direct-test-marker"), b"synthetic fixture").unwrap();
    fs::create_dir(root.join("project")).unwrap();
    let host = open(root);
    host.save_owner_rule(&host.owner_rule().unwrap(), NOTE)
        .unwrap();
    let snap = host.owner_rule().unwrap();
    let admitted = host
        .prepare_owner_direct(&snap, draft("prior-admitted"))
        .unwrap();
    let pending = host
        .prepare_owner_direct(&snap, draft("prior-unconfirmed"))
        .unwrap();
    let selected = format!(
        "Owner-selected project note (user context, {} UTF-8 bytes):\n{NOTE}\n\nUser request ({} UTF-8 bytes):\n{PROMPT}",
        NOTE.len(), PROMPT.len()
    );
    let receipt = host.confirm_owner_direct(&admitted).await.unwrap();
    settle(&host).await;
    assert_eq!(frames(root), [selected.as_str()]);
    match state {
        AfterClose::Disabled => host.enable_owner_rule(&snap, false).unwrap(),
        AfterClose::Forgotten => host.forget_owner_rule(&snap).unwrap(),
        AfterClose::StillEnabled => {} // Control: no revision or enabled-state change.
    }
    drop(host);

    let reopened = open(root);
    let persisted = reopened.owner_rule().unwrap();
    assert_eq!(persisted.enabled, matches!(state, AfterClose::StillEnabled));
    assert_eq!(
        persisted.text.as_deref(),
        (!matches!(state, AfterClose::Forgotten)).then_some(NOTE)
    );
    let before = chat(&reopened).await["threads"].clone();
    assert_eq!(before.as_array().unwrap().len(), 1);
    for old in [&pending, &admitted] {
        assert!(
            matches!(
                reopened.confirm_owner_direct(old).await,
                Err(Error::Conflict)
            ),
            "{state:?}"
        );
    }
    assert!(reopened
        .owner_direct_receipt(pending.draft(), pending.operation_id())
        .unwrap()
        .is_none());
    assert_eq!(
        reopened
            .owner_direct_receipt(admitted.draft(), admitted.operation_id())
            .unwrap(),
        Some(receipt)
    );
    assert!(reopened.chat_idle());
    assert_eq!(chat(&reopened).await["threads"], before);
    assert_eq!(frames(root), [selected.as_str()]);

    // An ordinary Send must still work and preserve whitespace and accents byte-for-byte.
    plain(&reopened, &draft("new-ordinary"), 200).await;
    let sent = settle(&reopened).await;
    assert_eq!(sent["threads"].as_array().unwrap().len(), 2);
    assert_eq!(frames(root), [selected.as_str(), PROMPT]);
    println!("PASS: reopened {state:?}: stale pending + admitted intents refused; no new receipt/thread/frame; ordinary Send delivered exact plain prompt");
}
