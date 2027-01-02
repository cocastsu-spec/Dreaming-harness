//! An explicit observation of the installed CLI. Neither a Cockpit catalog
//! nor an execution grant. Drop the whole reply on any invalid row.
use serde::Deserialize;
#[cfg(any(target_arch = "wasm32", test))]
use {serde_json::Value, std::collections::BTreeSet};

#[derive(Default, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalModel {
    pub id: String,
    pub display_name: String,
    pub reasoning: Vec<String>,
    pub default_reasoning: Option<String>,
}

#[derive(Default, Clone, PartialEq)]
pub(crate) struct LocalCatalog {
    pub observed_at_ms: u64,
    pub models: Vec<LocalModel>,
}

#[cfg(any(target_arch = "wasm32", test))]
fn label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.trim() == s && !s.chars().any(char::is_control)
}

#[cfg(any(target_arch = "wasm32", test))]
impl LocalCatalog {
    pub fn from_reply(data: &Value, project: &str, revision: u64) -> Option<Self> {
        if project.is_empty()
            || data["projectId"] != project
            || data["revision"] != revision
            || data.get("router").is_some()
        {
            return None;
        }
        let local = &data["localCodex"];
        if local["source"] != "codex-app-server"
            || local["status"] != "available"
            || local.get("stale").is_some_and(|v| v != false)
            || !local["error"].is_null()
        {
            return None;
        }
        let observed_at_ms = local["observedAtMs"].as_u64().filter(|t| *t > 0)?;
        let rows = local["models"]
            .as_array()
            .filter(|v| (1..=256).contains(&v.len()))?;
        let mut ids = BTreeSet::new();
        let mut models = Vec::with_capacity(rows.len());
        for row in rows {
            let model: LocalModel = serde_json::from_value(row.clone()).ok()?;
            let mut levels = ["none", "minimal", "low", "medium", "high", "xhigh"].into_iter();
            if !label(&model.id)
                || model.id.starts_with('-')
                || ["default", "unavailable"]
                    .iter()
                    .any(|s| model.id.eq_ignore_ascii_case(s))
                || !ids.insert(model.id.clone())
                || !label(&model.display_name)
                || !model.reasoning.iter().all(|r| levels.any(|v| v == r))
                || model
                    .default_reasoning
                    .as_ref()
                    .is_some_and(|r| !model.reasoning.contains(r))
            {
                return None;
            }
            models.push(model);
        }
        Some(Self {
            observed_at_ms,
            models,
        })
    }

    pub fn notice(local: &Value) -> &'static str {
        // Compact status-only replies are supported. If evidence is supplied,
        // it must not contradict an empty list or a signed-out observation.
        if local["source"] == "codex-app-server"
            && local.get("stale").is_none_or(|v| v == false)
            && local["error"].is_null()
            && local
                .get("observedAtMs")
                .is_none_or(|v| v.as_u64().is_some_and(|t| t > 0))
            && local
                .get("models")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
        {
            match local["status"].as_str() {
                Some("signed_out") => return "Sign in with your local Codex CLI, then refresh.",
                Some("empty") => return "Local Codex listed no available models.",
                _ => {}
            }
        }
        "Local Codex models unavailable. Check your CLI and refresh."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reply() -> Value {
        json!({"projectId":"repo","revision":12,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":1000,
            "models":[{"id":"model","displayName":"Model","reasoning":["minimal","medium","xhigh"],"defaultReasoning":"medium"}]
        }})
    }

    #[test]
    fn catalog_is_owner_scoped_and_never_accepts_a_mixed_source() {
        let ok = reply();
        let read = |data: &Value| LocalCatalog::from_reply(data, "repo", 12);
        let catalog = read(&ok).unwrap();
        assert_eq!(catalog.observed_at_ms, 1000);
        assert_eq!(catalog.models[0].reasoning, ["minimal", "medium", "xhigh"]);
        assert!(LocalCatalog::from_reply(&ok, "other", 12).is_none());
        assert!(LocalCatalog::from_reply(&ok, "repo", 13).is_none());
        let mut mixed = reply();
        mixed["router"] = json!({"source":"cockpit-tools"});
        assert!(read(&mixed).is_none());
        for (key, value) in [
            ("source", json!("cockpit-tools")),
            ("status", json!("signed_out")),
            ("observedAtMs", json!(0)),
            ("stale", json!(true)),
            ("error", json!("offline")),
            ("models", json!([])),
        ] {
            let mut bad = reply();
            bad["localCodex"][key] = value;
            assert!(read(&bad).is_none(), "{key}");
        }
        assert!(
            LocalCatalog::notice(&json!({"source":"codex-app-server","status":"signed_out"}))
                .contains("Sign in")
        );
    }

    #[test]
    fn profile_notice_distinguishes_empty_or_signed_out_from_unverified_evidence() {
        use crate::{choices::Choices, editor_view::model_fields};

        let mut choices = Choices::loading(&json!({"runtime":"codex","model":"saved-model"}));
        choices.apply(&json!({"runtimes":[{
            "id":"codex","label":"Codex","available":true,"status":"cli_configured"
        }]}));
        let mut check = |observation: Value, expected: &str| {
            assert!(choices.begin_discovery());
            let reply = json!({"projectId":"p","revision":3,"localCodex":observation});
            choices.finish_discovery(&reply, "p", 3);
            assert_eq!(choices.local_note, expected);
            assert!(model_fields(&choices).into_string().contains(expected));
            assert_eq!(choices.model_id(), "saved-model");
            assert_eq!(choices.catalog().count(), 0);
        };
        let unavailable = "Local Codex models unavailable. Check your CLI and refresh.";
        for (status, expected) in [
            ("empty", "Local Codex listed no available models."),
            ("signed_out", "Sign in with your local Codex CLI, then refresh."),
        ] {
            let compact = json!({"source":"codex-app-server","status":status});
            check(compact.clone(), expected);
            let mut observed = compact;
            observed["observedAtMs"] = json!(42);
            observed["models"] = json!([]);
            check(observed.clone(), expected);
            for (field, value) in [
                ("stale", json!(true)),
                ("stale", json!("false")),
                ("error", json!("diagnostic not for display")),
                ("observedAtMs", json!(0)),
                ("models", json!([{"id":"contradictory"}])),
                ("models", Value::Null),
            ] {
                let mut conflicting = observed.clone();
                conflicting[field] = value;
                check(conflicting, unavailable);
            }
        }
    }

    #[test]
    fn one_malformed_or_duplicate_model_invalidates_the_observation() {
        for (key, value) in [
            ("id", json!(" default")),
            ("id", json!("unavailable")),
            ("id", json!("-unsafe")),
            ("id", json!("λ".repeat(129))),
            ("displayName", json!("bad\nname")),
            ("reasoning", json!(["medium", "low"])),
            ("reasoning", json!(["medium", "medium"])),
            ("reasoning", json!(["medium", "max"])),
            ("defaultReasoning", json!("high")),
            ("hidden", json!(true)),
            ("id", json!("model")),
        ] {
            let mut bad = reply();
            let mut second = bad["localCodex"]["models"][0].clone();
            second["id"] = json!("second");
            second[key] = value;
            bad["localCodex"]["models"]
                .as_array_mut()
                .unwrap()
                .push(second);
            assert!(
                LocalCatalog::from_reply(&bad, "repo", 12).is_none(),
                "{key}"
            );
        }
    }
}
