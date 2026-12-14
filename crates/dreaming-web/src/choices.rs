//! One owner-scoped editor snapshot. Catalog visibility, requested settings and
//! actual launch authority are distinct. Never infer a grant from a picker.
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) struct Item {
    pub id: String,
    pub label: String,
    pub disabled: bool,
    pub selected: bool,
}

impl Item {
    fn option(id: &str, label: &str, disabled: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            disabled,
            selected: false,
        }
    }
}

// As in T3's retainedModelWhileProviderLocked, an unavailable saved selection
// is evidence of intent. Preserve its exact bytes without making it a choice.
fn retain(list: &mut Vec<Item>, id: &str) {
    if let Some(item) = list.iter_mut().find(|row| row.id == id) {
        item.selected = true;
    } else {
        let mut item = Item::option(id, &format!("{id} · Saved, unavailable"), true);
        item.selected = true;
        list.insert(0, item);
    }
}

fn selected(list: &[Item]) -> &str {
    list.iter()
        .find(|row| row.selected)
        .map_or("", |row| row.id.as_str())
}

#[derive(Default)]
pub(crate) struct Choices {
    pub runtime: Vec<Item>,
    pub model: Vec<Item>,
    pub reasoning: Vec<Item>,
    pub worktree: Vec<Item>,
    pub provider_instance: String,
    pub environment: String,
    pub runtime_note: String,
    pub model_note: String,
    pub worktree_note: String,
    pub can_create: bool,
    pub cli_configured: bool,
    pub create_pending: bool,
    pub loading: bool,
    efforts: BTreeMap<String, Vec<String>>,
}

impl Choices {
    pub fn native(&self) -> bool {
        self.cli_configured && selected(&self.runtime) == "codex"
    }
    pub fn model_id(&self) -> &str {
        selected(&self.model)
    }
    pub fn loading(p: &Value) -> Self {
        let mut c = Self {
            provider_instance: text(&p["provider_instance"]).into(),
            environment: text(&p["environment"]).into(),
            loading: true,
            ..Self::default()
        };
        c.runtime
            .push(Item::option("planning", "Local planning", false));
        retain(&mut c.runtime, text(&p["runtime"]));
        c.worktree.push(Item::option("none", "No worktree", false));
        retain(&mut c.worktree, text(&p["worktree"]));
        c.set_model(text(&p["model"]), text(&p["reasoning"]));
        c
    }

    fn set_model(&mut self, model: &str, effort: &str) {
        let planning = selected(&self.runtime) == "planning";
        // No automatic first-model selection when changing harness.
        self.model
            .retain(|row| !row.disabled && row.id != "unavailable");
        for row in &mut self.model {
            row.selected = false;
        }
        if planning {
            self.model.insert(
                0,
                Item::option("unavailable", "No model · Local planning", false),
            );
        }
        if model.is_empty() {
            self.model
                .insert(0, Item::option("", "Choose a model", true));
        }
        retain(&mut self.model, model);
        self.set_effort(model, effort);
    }

    fn set_effort(&mut self, model: &str, effort: &str) {
        let levels = self.efforts.get(model);
        self.reasoning = vec![Item::option("", "Not specified", false)];
        if self.native() && levels.is_none_or(Vec::is_empty) {
            for level in ["low", "medium", "high"] {
                self.reasoning.push(Item::option(level, level, false));
            }
        }
        for value in levels.into_iter().flatten() {
            self.reasoning.push(Item::option(value, value, false));
        }
        retain(&mut self.reasoning, effort);
        self.update_model_note();
    }

    fn update_model_note(&mut self) {
        let model = selected(&self.model);
        let planning = selected(&self.runtime) == "planning";
        self.model_note = if self.loading {
            ""
        } else if self
            .model
            .iter()
            .chain(&self.reasoning)
            .any(|row| row.selected && row.disabled && !row.id.is_empty())
        {
            "Saved selection unavailable. It won’t be replaced automatically."
        } else if self.efforts.is_empty() {
            "No available models in the current Cockpit catalog."
        } else if planning && model != "unavailable" {
            "Request only. Local planning cannot run a model."
        } else if self.efforts.get(model).is_some_and(Vec::is_empty) {
            "This model advertises no reasoning levels. Native compatibility is not confirmed."
        } else {
            "Cockpit lists requested models, not native launch permissions."
        }
        .into();
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn apply(&mut self, snapshot: &Value) {
        let (runtime, model, effort, tree) = (
            selected(&self.runtime).to_owned(),
            selected(&self.model).to_owned(),
            selected(&self.reasoning).to_owned(),
            selected(&self.worktree).to_owned(),
        );
        self.loading = false;
        self.create_pending = false;
        self.runtime.clear();
        self.model.clear();
        self.efforts.clear();
        self.worktree = vec![Item::option("none", "No worktree", false)];
        self.cli_configured = rows(&snapshot["runtimes"]).iter().any(|r| {
            r["id"] == "codex" && r["status"] == "cli_configured" && r["available"] == true
        });
        if self.cli_configured {
            self.worktree.push(Item::option(
                "project",
                "Open project · direct desktop chat",
                false,
            ));
            self.worktree.push(Item::option(
                "mission",
                "Isolated worktree per mission role",
                false,
            ));
        }
        for row in rows(&snapshot["runtimes"]) {
            let (id, label) = (text(&row["id"]), text(&row["label"]));
            if id.is_empty() || label.is_empty() {
                continue;
            }
            let ready = row["available"] == true
                && matches!(
                    (id, text(&row["status"])),
                    ("planning", "local") | (_, "transport_ready") | ("codex", "cli_configured")
                );
            let mut item = Item::option(id, label, !ready);
            if !ready {
                item.label.push_str(match text(&row["status"]) {
                    "not_approved" => " · Not approved",
                    "disconnected" => " · Disconnected",
                    "not_detected" => " · Not detected",
                    _ => " · Unavailable",
                });
            }
            self.runtime.push(item);
        }
        retain(&mut self.runtime, &runtime);
        self.runtime_note =
            "Available harnesses can connect. Launch permissions are checked separately.".into();
        let router = &snapshot["router"];
        let catalog = &router["catalog"];
        if router["schemaVersion"] == 1
            && router["source"] == "cockpit-tools"
            && matches!(text(&router["status"]), "available" | "partial")
            && catalog["stale"] == false
            && catalog.get("error").is_some_and(Value::is_null)
        {
            for row in rows(&catalog["data"]) {
                let id = text(&row["id"]);
                if !usable(id) || id == "unavailable" || self.efforts.contains_key(id) {
                    continue;
                }
                let name = text(&row["displayName"]);
                let mut item = Item::option(id, id, false);
                if !name.is_empty() && name != id {
                    item.label = format!("{name} · {id}");
                }
                self.model.push(item);
                let mut levels = Vec::new();
                for effort in rows(&row["reasoningEfforts"])
                    .iter()
                    .filter_map(Value::as_str)
                {
                    if usable(effort) && !levels.iter().any(|v| v == effort) {
                        levels.push(effort.to_owned());
                    }
                }
                self.efforts.insert(id.into(), levels);
            }
        }
        self.set_model(&model, &effort);
        for row in rows(&snapshot["worktrees"]) {
            let (id, label) = (text(&row["id"]), text(&row["label"]));
            if usable(id) && !matches!(id, "none" | "mission" | "project") {
                self.worktree.push(Item::option(
                    id,
                    if label.is_empty() { id } else { label },
                    false,
                ));
            }
        }
        let created = text(&snapshot["createdWorktree"]);
        let new_tree = self
            .worktree
            .iter()
            .any(|i| i.id == created && !matches!(i.id.as_str(), "none" | "mission" | "project"));
        retain(&mut self.worktree, if new_tree { created } else { &tree });
        self.can_create = snapshot["canCreateWorktree"] == true;
        self.update_worktree_note(new_tree);
    }

    // Native selects truncate long labels on narrow screens. Repeat the
    // verified display label in the wrapping receipt, never the local path.
    #[cfg(any(target_arch = "wasm32", test))]
    fn update_worktree_note(&mut self, created: bool) {
        if let Some(row) = self
            .worktree
            .iter()
            .find(|row| row.selected && !row.disabled && row.id != "none")
        {
            self.worktree_note = if created {
                format!(
                    "Created and selected: {}. Save the profile to keep this choice.",
                    row.label
                )
            } else {
                format!(
                    "Requested: {}. A selection does not grant checkout access.",
                    row.label
                )
            };
            return;
        }
        self.worktree_note = if self.worktree.len() == 1 {
            if self.can_create {
                "No worktrees yet."
            } else {
                "No worktrees available. Creation requires an eligible Git checkout."
            }
        } else {
            "A selection does not grant checkout access."
        }
        .into();
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn choose(&mut self, field: &str, value: &str) -> bool {
        if field == "model"
            && self.native()
            && !self.model.iter().any(|i| i.id == value && !i.disabled)
        {
            self.set_model(value, "");
            return true;
        }
        let list = match field {
            "runtime" => &mut self.runtime,
            "model" => &mut self.model,
            "reasoning" => &mut self.reasoning,
            "worktree" => &mut self.worktree,
            _ => return false,
        };
        if !list.iter().any(|i| i.id == value && !i.disabled) {
            return false;
        }
        for row in list {
            row.selected = row.id == value;
        }
        match field {
            "runtime" => {
                if self.cli_configured
                    && matches!(selected(&self.worktree), "none" | "mission" | "project")
                {
                    let tree = if self.native() { "mission" } else { "none" };
                    for row in &mut self.worktree {
                        row.selected = row.id == tree;
                    }
                    self.update_worktree_note(false);
                }
                let model = selected(&self.model).to_owned();
                let effort = selected(&self.reasoning).to_owned();
                if model == "unavailable" || model.is_empty() {
                    self.set_model(
                        if value == "planning" {
                            "unavailable"
                        } else {
                            ""
                        },
                        "",
                    );
                } else {
                    self.set_model(&model, &effort);
                }
            }
            "model" => self.set_effort(value, ""),
            "reasoning" => self.update_model_note(),
            "worktree" => self.update_worktree_note(false),
            _ => {}
        }
        true
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn workspace_preset(&mut self) -> bool {
        self.cli_configured
            && !self.loading
            && !self.create_pending
            && self.choose("runtime", "codex")
            && self.choose("worktree", "project")
    }
}

// Only current Cockpit observations are choices. The CLI validates model compatibility.
pub(crate) fn catalog(router: Option<&Value>) -> impl Iterator<Item = (&str, &str)> {
    router
        .into_iter()
        .filter(|r| {
            r["schemaVersion"] == 1
                && r["source"] == "cockpit-tools"
                && matches!(text(&r["status"]), "available" | "partial")
                && r["catalog"]["stale"] == false
                && r["catalog"].get("error").is_some_and(Value::is_null)
        })
        .flat_map(|r| rows(&r["catalog"]["data"]))
        .filter_map(|row| {
            let id = text(&row["id"]);
            (usable(id) && id != "unavailable").then(|| (id, text(&row["displayName"])))
        })
}
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn usable(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile() -> Value {
        json!({"runtime":"planning","provider_instance":"local","worktree":"none",
            "model":"unavailable","reasoning":null,"environment":"project"})
    }

    fn live() -> Value {
        json!({
            "runtimes":[{"id":"planning","label":"Local planning","available":true,"status":"local"},
                {"id":"codex","label":"Codex","available":false,"status":"not_approved"},
                {"id":"claude","label":"Claude","available":true,"status":"transport_ready"}],
            "router":{"instanceId":"router-not-a-provider","schemaVersion":1,"source":"cockpit-tools","status":"partial",
                "catalog":{"stale":false,"error":null,"data":[
                    {"id":"m%3Aβ","displayName":"<Current>","reasoningEfforts":["light","deep","deep",""]},
                    {"id":"another","reasoningEfforts":["other"]}]}},
            "worktrees":[], "canCreateWorktree":true
        })
    }

    #[test]
    fn workspace_preset_needs_local_cli_never_selects_a_model_for_you() {
        let mut c = Choices::loading(&profile());
        assert!(!c.workspace_preset());
        let mut r = live();
        c.apply(&r);
        assert!(!c.workspace_preset());
        r["runtimes"][1] =
            json!({"id":"codex","label":"Codex","available":true,"status":"cli_configured"});
        c.apply(&r);
        assert!(c.workspace_preset());
        assert_eq!(selected(&c.runtime), "codex");
        assert_eq!(selected(&c.worktree), "project");
        assert!(c.model_id().is_empty());
        assert!(c.choose("model", "my-model") && c.choose("reasoning", "medium"));
        assert!(c.workspace_preset());
        assert_eq!(
            (c.model_id(), selected(&c.reasoning)),
            ("my-model", "medium")
        );
        let html = crate::editor_view::launch_fields(&c).into_string();
        assert!(html.contains("workspace-preset") && html.contains("outside this project"));
        assert!(c.choose("runtime", "planning"));
        assert_eq!(selected(&c.worktree), "none");
    }

    #[test]
    fn scope_transport_and_catalog_are_independent() {
        let mut c = Choices::loading(&profile());
        c.apply(&live());
        assert!(!c.choose("runtime", "codex"));
        assert!(c.choose("model", "m%3Aβ"));
        assert!(c.model_note.contains("Local planning cannot run"));
        assert_eq!(c.reasoning.len(), 3);
        assert!(c.choose("reasoning", "deep"));
        assert!(!c.choose("reasoning", "other"));
        assert!(c.choose("runtime", "claude"));
        assert_eq!(selected(&c.reasoning), "deep");
        assert_eq!(selected(&c.model), "m%3Aβ");
        assert_eq!(c.provider_instance, "local");
        let html = crate::editor_view::launch_fields(&c).into_string();
        assert!(html.contains("&lt;Current&gt;"));
        assert!(!html.contains("<Current>"));
        assert!(!c.choose("model", "custom"));
        assert!(c.choose("model", "another"));
        assert_eq!(selected(&c.reasoning), "");
        assert!(!c.choose("reasoning", "deep"));
        assert!(c.choose("reasoning", "other"));
    }

    #[test]
    fn missing_authority_keeps_saves_exact_without_fallback() {
        let saved = json!({"runtime":"codex","model":"legacy%3Aβ","reasoning":"high","worktree":"old/path"});
        for (field, value) in [
            ("schemaVersion", json!(2)),
            ("source", json!("third-party")),
            ("status", json!("authorization_required")),
            ("status", json!("stale")),
            ("status", json!("offline")),
            ("status", json!("quota_exhausted")),
            (
                "catalog",
                json!({"stale":true,"error":null,"data":[{"id":"ignored"}]}),
            ),
            (
                "catalog",
                json!({"stale":false,"error":"forbidden","data":[{"id":"ignored"}]}),
            ),
        ] {
            let mut c = Choices::loading(&saved);
            let mut reply = live();
            reply["router"][field] = value;
            c.apply(&reply);
            assert_eq!(selected(&c.runtime), "codex");
            assert_eq!(selected(&c.model), "legacy%3Aβ");
            assert_eq!(selected(&c.reasoning), "high");
            assert_eq!(selected(&c.worktree), "old/path");
            assert_eq!(c.model.len(), 1);
            assert!(c.model[0].disabled);
            assert!(!c.choose("model", "legacy%3Aβ"));
            assert!(!c.choose("worktree", "old/path"));
        }
    }

    #[test]
    fn scope_change_drops_old_catalog_and_create_selects_only_returned_worktree() {
        let mut c = Choices::loading(&profile());
        c.apply(&live());
        assert!(c.can_create && c.choose("runtime", "claude"));
        assert_eq!(selected(&c.model), "");
        assert!(c.choose("model", "m%3Aβ") && c.choose("reasoning", "deep"));
        let mut r = live();
        r["router"] = json!({"status":"authorization_required"});
        r["createdWorktree"] = json!("not/verified");
        c.apply(&r);
        assert!(!c.choose("model", "another"));
        assert!(!c.choose("reasoning", "light"));
        assert_eq!(selected(&c.worktree), "none");
        r["createdWorktree"] = json!("verified%3Aβ");
        r["worktrees"] = json!([{"id":"verified%3Aβ","label":"new"}]);
        c.apply(&r);
        assert_eq!(selected(&c.worktree), "verified%3Aβ");
        assert!(c.worktree_note.contains("Created and selected: new"));
        assert!(!c.worktree_note.contains("verified%3Aβ"));
        assert!(c.choose("worktree", "none"));
        assert!(!c.worktree_note.contains("Created and selected"));
    }
}
