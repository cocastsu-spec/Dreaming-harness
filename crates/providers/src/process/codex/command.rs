//! Codex 0.177.4 CommandExecutionRequestApprovalParams. The same RPC can
//! mean terminal input or a managed checkpoint. The existing consent UI
//! describes one ordinary command, not those actions or separate grants.
use super::{valid, Value};

pub(super) const DECLINED: &str =
    "Policy\nDeclined an unsupported command request. Only a single command without extra permissions can be reviewed here.";

fn only(v: &Value, fields: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.keys().all(|k| fields.contains(&k.as_str())))
}

// These are display hints, not a replacement for the complete command.
fn hint(v: &Value) -> bool {
    v["command"].is_string()
        && match v["type"].as_str() {
            Some("unknown") => only(v, &["type", "command"]),
            Some("read") => {
                only(v, &["type", "command", "name", "path"])
                    && v["name"].is_string()
                    && v["path"].is_string()
            }
            Some("listFiles") => {
                only(v, &["type", "command", "path"])
                    && (v["path"].is_null() || v["path"].is_string())
            }
            Some("search") => {
                only(v, &["type", "command", "path", "query"])
                    && (v["path"].is_null() || v["path"].is_string())
                    && (v["query"].is_null() || v["query"].is_string())
            }
            _ => false,
        }
}

// An optional alternative to amend the policy is not a prerequisite
// for a bare "accept". Never return that alternative or "acceptForSession".
fn permits_once(p: &Value) -> bool {
    let proposal = &p["proposedExecpolicyAmendment"];
    if !proposal.is_null()
        && !proposal
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string))
    {
        return false;
    }
    let offered = &p["availableDecisions"];
    if offered.is_null() {
        return true;
    }
    let Some(choices) = offered.as_array() else {
        return false;
    };
    let mut once = false;
    for choice in choices {
        match choice.as_str() {
            Some("accept") if !once => once = true,
            Some("acceptForSession" | "decline" | "cancel") => {}
            None if !proposal.is_null() && only(choice, &["acceptWithExecpolicyAmendment"]) => {
                let nested = &choice["acceptWithExecpolicyAmendment"];
                if !only(nested, &["execpolicy_amendment"])
                    || &nested["execpolicy_amendment"] != proposal
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    once
}

pub(super) fn ordinary(p: &Value) -> bool {
    only(p, &[
        "threadId", "turnId", "itemId", "startedAtMs", "kind", "command", "cwd", "reason",
        "approvalId", "availableDecisions", "environmentId", "commandActions",
        "additionalPermissions", "networkApprovalContext", "proposedNetworkPolicyAmendments",
        "proposedExecpolicyAmendment",
    ]) && ["itemId", "command", "cwd"].iter().all(|&k| p[k].as_str().is_some_and(valid))
        // Older servers omit kind, which defaults to command. A separate
        // callback ID can denote stdin or a subcommand of a parent item.
        && p.get("kind").is_none_or(|v| v == "command")
        && p["approvalId"].is_null()
        && p["environmentId"].is_null()
        && p["additionalPermissions"].is_null()
        && p["networkApprovalContext"].is_null()
        && (p["proposedNetworkPolicyAmendments"].is_null()
            || p["proposedNetworkPolicyAmendments"].as_array().is_some_and(Vec::is_empty))
        && p.get("startedAtMs").is_none_or(Value::is_i64)
        && (p["reason"].is_null() || p["reason"].is_string())
        && (p["commandActions"].is_null()
            || p["commandActions"].as_array().is_some_and(|a| a.iter().all(hint)))
        && permits_once(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ordinary_legacy_and_typed_commands_need_an_unambiguous_once_decision() {
        // The enclosing transport independently validates threadId and turnId.
        let mut p = json!({"itemId":"row", "command":"Inspect example", "cwd":"demo"});
        assert!(ordinary(&p));
        p["kind"] = json!("command");
        p["commandActions"] = json!([
            {"type":"read","name":"a","path":"a","command":"read a"},
            {"type":"listFiles","path":null,"command":"list"},
            {"type":"search","query":"a","command":"search a"},
            {"type":"unknown","command":"Inspect example"}
        ]);
        p["availableDecisions"] = json!(["acceptForSession", "accept", "decline"]);
        assert!(ordinary(&p));
        for extra in [
            json!({"availableDecisions":["accept","accept"]}),
            json!({"availableDecisions":["accept",{"applyNetworkPolicyAmendment":{}}]}),
            json!({"availableDecisions":["accept",{"acceptWithExecpolicyAmendment":{}}]}),
            json!({"proposedNetworkPolicyAmendments":[{}]}),
            json!({"additionalPermissions":{}}),
            json!({"commandActions":[{"type":"writeStdin","command":"input"}]}),
            json!({"commandActions":[{"type":"unknown","command":"example","grant":"extra"}]}),
            json!({"startedAtMs":"unknown"}),
            json!({"reason":{"grant":true}}),
            json!({"approvalId":false}),
            json!({"cwd":""}),
            json!({"command":" "}),
        ] {
            let mut changed = p.clone();
            changed
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(!ordinary(&changed));
        }
    }
}
