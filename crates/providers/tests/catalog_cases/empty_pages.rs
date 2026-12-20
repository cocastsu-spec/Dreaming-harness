//! L4-073 adapter seam: an empty *page* is not an empty catalog.
//! Uses the existing pinned self-executable stdio fixture; no Send, no account.
use super::{item, next, reply, NativeRuntime};
use serde_json::{json, Value};
use std::{env, fs, path::Path};

const CASES: [(&str, &str); 3] = [
    ("hidden-then-empty", "empty"),
    ("hidden-then-visible", "available"),
    ("hidden-then-invalid", "unavailable"),
];

pub(super) fn serve(case: &str, first: &Value, hidden: &Value, home: &Path) -> bool {
    if !CASES.iter().any(|&(name, _)| name == case) {
        return false;
    }
    let cursor = "opaque%3Aafter-hidden";
    reply(&first["id"], json!({"data":[hidden], "nextCursor":cursor}));
    let follow = next();
    assert_eq!(follow["method"], "model/list");
    assert_eq!(
        follow["params"],
        json!({"cursor":cursor, "limit":32, "includeHidden":false, "modelProvider":"openai"})
    );
    assert_ne!(follow["id"], first["id"]);
    let terminal = match case {
        "hidden-then-empty" => json!({"data":[], "nextCursor":null}),
        "hidden-then-visible" => json!({"data":[item("visible-only")], "nextCursor":null}),
        "hidden-then-invalid" => json!({"data":false, "nextCursor":null}),
        _ => unreachable!(),
    };
    // Distinguish a genuine page-two observation from a fixture that never
    // received the continuation, especially for the negative control.
    fs::write(home.join("observed-follow"), b"model/list:2").unwrap();
    reply(&follow["id"], terminal);
    true
}

pub(super) async fn check(runtime: &NativeRuntime, root: &Path, project: &Path, data: &Path) {
    for (case, expected) in CASES {
        let home = root.join(case);
        fs::create_dir(&home).unwrap();
        env::set_var("CODEX_HOME", &home);
        let view = serde_json::to_value(runtime.local_codex_models(project, data).await).unwrap();
        let witness = home.join("observed-follow");
        assert_eq!(fs::read(&witness).unwrap(), b"model/list:2", "{case}");
        assert_eq!(view["source"], "codex-app-server", "{case}");
        assert_eq!(view["status"], expected, "{case}");
        let expected_models = if expected == "available" {
            json!([{"id":"visible-only", "displayName":"Example model",
                "reasoning":["medium","high"], "defaultReasoning":"medium"}])
        } else {
            json!([])
        };
        assert_eq!(view["models"], expected_models, "{case}");
        assert!(!view.to_string().contains("PRIVATE-FIXTURE"));
        assert!(!view.to_string().contains("opaque"));
        assert!(fs::read_dir(data).unwrap().next().is_none());
        assert!(fs::read_dir(project).unwrap().next().is_none());
        fs::remove_file(witness).unwrap();
        fs::remove_dir(home).unwrap();
        println!("PASS catalog_loopback/{case}");
    }
}
