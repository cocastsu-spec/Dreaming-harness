//! One owner-scoped editor snapshot. Catalog visibility, requested settings and
//! actual launch authority are distinct. Never infer a grant from a picker.
use serde_json::Value;
use std::collections::BTreeMap;
mod local;
pub(crate) use local::LocalCatalog;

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
    pub local: Option<LocalCatalog>,
    pub local_pending: bool,
    pub local_note: String,
    efforts: BTreeMap<String, Vec<String>>,
}

impl Choices {
    pub fn native(&self) -> bool {
        self.cli_configured && selected(&self.runtime) == "codex"
    }
    pub fn model_id(&self) -> &str {
        selected(&self.model)
    }

    // One source at a time. Never offer the retained, unavailable value,
    // a planning sentinel, or an unrelated Cockpit model after CLI failure.
    pub fn catalog(&self) -> impl Iterator<Item = (&str, &str, &[String])> {
        let ready = !self.loading && !self.create_pending && !self.local_pending;
        let local = self
            .local
            .iter()
            .filter(move |_| ready && self.native())
            .flat_map(|list| &list.models)
            .map(|m| {
                (
                    m.id.as_str(),
                    m.display_name.as_str(),
                    m.reasoning.as_slice(),
                )
            });
        let cockpit = ready && self.local.is_none() && self.local_note.is_empty();
        let suggestions = self
            .model
            .iter()
            .filter(move |m| cockpit && !m.disabled)
            .filter_map(|m| {
                self.efforts
                    .get(&m.id)
                    .map(|levels| (m.id.as_str(), m.label.as_str(), levels.as_slice()))
            });
        local.chain(suggestions)
    }

    pub fn local_models(&self) -> Vec<Item> {
        let mut list = Vec::new();
        if self.model_id().is_empty() {
            list.push(Item::option("", "Choose a local model", true));
        }
        if let Some(catalog) = &self.local {
            for model in &catalog.models {
                let label = if model.id == model.display_name {
                    model.id.clone()
                } else {
                    format!("{} · {}", model.display_name, model.id)
                };
                list.push(Item::option(&model.id, &label, false));
            }
        }
        retain(&mut list, self.model_id());
        list
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn begin_discovery(&mut self) -> bool {
        if !self.native() || self.loading || self.create_pending || self.local_pending {
            return false;
        }
        self.local = None;
        self.local_pending = true;
        self.local_note = "Checking the local Codex CLI…".into();
        self.refresh_levels();
        true
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn finish_discovery(&mut self, data: &Value, project: &str, revision: u64) {
        if !self.local_pending || !self.native() {
            return;
        }
        self.local_pending = false;
        self.local = LocalCatalog::from_reply(data, project, revision);
        self.local_note = if self.local.is_some() {
            String::new()
        } else if data["projectId"] == project && data["revision"] == revision {
            LocalCatalog::notice(&data["localCodex"]).into()
        } else {
            LocalCatalog::notice(&Value::Null).into()
        };
        self.refresh_levels();
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn refresh_levels(&mut self) {
        let model = self.model_id().to_owned();
        let effort = selected(&self.reasoning).to_owned();
        self.set_effort(&model, &effort);
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn clear_local(&mut self) {
        self.local = None;
        self.local_pending = false;
        self.local_note.clear();
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn retire_catalog(&mut self) -> bool {
        if self.efforts.is_empty() {
            return false;
        }
        let model = self.model_id().to_owned();
        let effort = selected(&self.reasoning).to_owned();
        self.efforts.clear();
        self.model.clear();
        self.set_model(&model, &effort);
        self.local.is_none() && !self.local_pending && self.local_note.is_empty()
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
        let local = self
            .local
            .as_ref()
            .and_then(|c| c.models.iter().find(|m| m.id == model));
        let observing = self.local.is_some() || !self.local_note.is_empty();
        let levels = if observing {
            local.map(|m| &m.reasoning)
        } else {
            self.efforts.get(model)
        };
        let default = local
            .and_then(|m| m.default_reasoning.as_deref())
            .map(|effort| format!("CLI default · {effort}"))
            .unwrap_or_else(|| "Not specified".into());
        self.reasoning = vec![Item::option("", &default, false)];
        if self.native() && !observing && levels.is_none_or(Vec::is_empty) {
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
        if let Some(catalog) = &self.local {
            self.model_note = if !model.is_empty() && !catalog.models.iter().any(|m| m.id == model)
            {
                "This model was not listed by local Codex. Your selection was preserved.".into()
            } else if self.reasoning.iter().any(|i| i.selected && i.disabled) {
                "This reasoning level was not listed. Choose another or retain the saved value."
                    .into()
            } else {
                format!(
                    "Local Codex · {} models. This list does not grant access or confirm quota.",
                    catalog.models.len()
                )
            };
            return;
        }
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
    pub fn confirmed_worktree(snapshot: &Value) -> Option<&str> {
        let id = snapshot["createdWorktree"].as_str()?;
        if !usable(id) || matches!(id, "none" | "mission" | "project") {
            return None;
        }
        let mut entries = rows(&snapshot["worktrees"])
            .iter()
            .filter(|row| row["id"] == id);
        entries.next()?;
        entries.next().is_none().then_some(id)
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
        self.clear_local();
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
                "Current project · direct desktop chat",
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
        let created = Self::confirmed_worktree(snapshot);
        retain(&mut self.worktree, created.unwrap_or(&tree));
        self.can_create = snapshot["canCreateWorktree"] == true;
        self.update_worktree_note(created.is_some());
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
            self.worktree_note = match row.id.as_str() {
                "project" => "Direct desktop chat uses the current project. Edit access is separate.".into(),
                "mission" => "Mission only. Each role requests an isolated worktree. Direct chat stays in the current project.".into(),
                _ if created => format!(
                    "Created and selected: {}. Profile only. Save to keep this choice. Direct chat stays in the current project.",
                    row.label
                ),
                _ => format!(
                    "Profile only: {}. This does not switch the project or grant access.",
                    row.label
                ),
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
        if self.local_pending && matches!(field, "model" | "reasoning") {
            return false;
        }
        if field == "model" && self.local.is_some() {
            if !self
                .local_models()
                .iter()
                .any(|i| i.id == value && !i.disabled)
            {
                return false;
            }
            self.set_model(value, "");
            return true;
        }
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
                if !self.native() {
                    self.clear_local();
                }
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
            && !self.local_pending
            && self.choose("runtime", "codex")
            && self.choose("worktree", "project")
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
#[cfg(any(target_arch = "wasm32", test))]
fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
#[cfg(any(target_arch = "wasm32", test))]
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

    fn direct() -> Choices {
        let mut snapshot = live();
        snapshot["runtimes"][1] =
            json!({"id":"codex","label":"Codex","available":true,"status":"cli_configured"});
        let mut c = Choices::loading(&profile());
        c.apply(&snapshot);
        assert!(c.workspace_preset());
        c
    }

    fn local_reply() -> Value {
        json!({"projectId":"p","revision":3,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":123,
            "models":[{"id":"local","displayName":"Local <beta>","reasoning":["low","xhigh"],"defaultReasoning":"low"},
              {"id":"m%3Aβ","displayName":"Shared slug","reasoning":["high"],"defaultReasoning":null},
              {"id":"fixed","displayName":"Fixed","reasoning":[],"defaultReasoning":null}]
        }})
    }

    #[test]
    fn browser_search_uses_one_active_source_and_retains_unavailable_selection() {
        use crate::editor_view::model_results;
        let mut c = direct();
        let matching = model_results(&c, "DEEP β", 0).into_string();
        assert!(matching.contains("&lt;Current&gt;") && !matching.contains("another"));
        assert!(c.choose("model", "another"));
        assert!(c.begin_discovery() && c.catalog().next().is_none());
        c.finish_discovery(&local_reply(), "p", 3);
        assert_eq!(c.model_id(), "another");
        let all = model_results(&c, "", 0).into_string();
        assert!(all.contains("Local &lt;beta&gt;") && !all.contains("another"));
        assert!(!all.contains("deep"));
        let matching = model_results(&c, "β HIGH", 0).into_string();
        assert!(matching.contains("Shared slug") && !matching.contains("Fixed"));
        assert!(!c.retire_catalog() && c.catalog().count() == 3);
        assert!(c.begin_discovery());
        c.finish_discovery(&Value::Null, "p", 3);
        assert_eq!(c.model_id(), "another");
        assert_eq!(c.catalog().count(), 0);
    }

    #[test]
    fn catalog_pages_are_bounded_and_search_finds_late_models() {
        use crate::editor_view::model_results;
        let mut data = live();
        data["router"]["catalog"]["data"] = (0..21)
            .map(|n| json!({"id":format!("model-{n}")}))
            .collect();
        let mut c = Choices::loading(&profile());
        c.apply(&data);
        let first = model_results(&c, "", 0).into_string();
        assert_eq!(first.matches("profile.choose-model").count(), 20);
        assert!(first.contains("1–20 of 21 models") && !first.contains("model-20"));
        let last = model_results(&c, "", 20).into_string();
        assert!(last.contains("model-20") && last.contains("Previous models"));
        let hit = model_results(&c, "MODEL-20", 0).into_string();
        assert!(hit.contains("model-20") && !hit.contains("Previous models"));
        assert!(c.retire_catalog() && c.catalog().next().is_none());
    }

    #[test]
    fn explicit_local_refresh_never_borrows_cockpit_effort_or_picks_a_default() {
        let mut c = direct();
        assert!(c.local.is_none() && !c.local_pending);
        assert!(c.begin_discovery());
        assert!(!c.begin_discovery() && !c.choose("model", "another"));
        c.finish_discovery(&local_reply(), "p", 3);
        assert_eq!(c.model_id(), "");
        let form = crate::editor_view::model_fields(&c).into_string();
        assert!(form.contains("Local &lt;beta&gt;") && !form.contains("another"));
        assert!(!form.contains("profile-models"));
        assert!(!c.choose("model", "another"));
        assert!(c.choose("model", "local"));
        assert_eq!(selected(&c.reasoning), "");
        assert!(c.reasoning[0].label.contains("default · low"));
        assert!(!c.choose("reasoning", "medium"));
        assert!(c.choose("reasoning", "xhigh"));
        assert!(c.choose("model", "m%3Aβ"));
        assert_eq!(selected(&c.reasoning), "");
        assert!(!c.choose("reasoning", "deep"));
        assert!(c.choose("reasoning", "high"));
        assert!(c.choose("model", "fixed"));
        assert_eq!(c.reasoning.len(), 1);
        assert!(!c.choose("reasoning", "low"));
    }

    #[test]
    fn first_lookup_and_refresh_lock_model_and_reasoning_as_one_choice() {
        let mut c = direct();
        assert!(c.choose("model", "saved") && c.choose("reasoning", "high"));
        for _ in 0..2 {
            assert!(c.begin_discovery());
            let html = crate::editor_view::model_fields(&c).into_string();
            for id in ["model", "reasoning"] {
                let (_, tag) = html.split_once(&format!("id=\"{id}\"")).unwrap();
                assert!(tag.split('>').next().unwrap().contains(" disabled"), "{id}");
                assert!(!c.choose(id, ""));
            }
            c.finish_discovery(&local_reply(), "p", 3);
            assert_eq!(c.model_id(), "saved");
            assert_eq!(selected(&c.reasoning), "high");
        }
        assert!(c.choose("model", "local") && c.choose("reasoning", "xhigh"));
    }

    #[test]
    fn refresh_preserves_saved_selection_but_invalidates_old_choices_and_late_replies() {
        let mut c = direct();
        assert!(c.choose("model", "saved") && c.choose("reasoning", "high"));
        assert!(c.begin_discovery());
        c.finish_discovery(&local_reply(), "p", 3);
        assert_eq!(c.model_id(), "saved");
        assert_eq!(selected(&c.reasoning), "high");
        assert!(c
            .local_models()
            .iter()
            .any(|r| r.id == "saved" && r.selected && r.disabled));
        assert!(c.model_note.contains("preserved"));
        assert!(c.begin_discovery());
        assert!(c.local.is_none());
        c.finish_discovery(&local_reply(), "wrong-project", 3);
        assert!(c.local.is_none() && c.local_note.contains("unavailable"));
        let form = crate::editor_view::model_fields(&c).into_string();
        assert!(!form.contains("Local &lt;beta&gt;") && !form.contains("another"));
        assert!(form.contains("saved"));
        assert!(c.begin_discovery());
        assert!(c.choose("runtime", "planning"));
        c.finish_discovery(&local_reply(), "p", 3);
        assert!(c.local.is_none() && c.local_note.is_empty() && !c.local_pending);
        assert!(!c.begin_discovery());
    }

    #[test]
    fn scope_notices_separate_named_profile_checkouts_from_direct_projects() {
        let mut c = Choices::loading(&profile());
        let mut r = live();
        r["runtimes"][1] =
            json!({"id":"codex","label":"Codex","available":true,"status":"cli_configured"});
        r["worktrees"] = json!([{"id":"wt-opaque","label":"team/feature"}]);
        r["createdWorktree"] = json!("wt-opaque");
        c.apply(&r);
        assert!(c.worktree_note.contains("Profile only"));
        assert!(c.worktree_note.contains("team/feature"));
        assert!(!c.worktree_note.contains("wt-opaque"));
        let html = crate::editor_view::launch_fields(&c).into_string();
        assert!(
            html.contains("In the desktop app")
                && html.contains("Ctrl+O")
                && html.contains("Canceling")
        );
        assert!(c.workspace_preset());
        assert!(c.worktree_note.contains("current project"));
        assert!(!c.worktree_note.contains("team/feature"));
        assert!(c.choose("worktree", "mission"));
        assert!(c.worktree_note.contains("Mission only"));
        assert!(c.choose("worktree", "wt-opaque"));
        assert!(c.worktree_note.contains("Profile only"));
        assert!(!c.worktree_note.contains("Created"));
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
    fn expiry_removes_catalog_only_and_preserves_intent_and_local_discovery() {
        let mut c = Choices::loading(&profile());
        c.apply(&live());
        assert!(
            c.choose("runtime", "claude")
                && c.choose("model", "m%3Aβ")
                && c.choose("reasoning", "deep")
        );
        assert!(c.retire_catalog());
        assert_eq!(c.model_id(), "m%3Aβ");
        assert_eq!(selected(&c.reasoning), "deep");
        assert!(!c.choose("model", "another") && !c.choose("reasoning", "light"));
        assert!(c.model.iter().all(|m| m.disabled));
        let mut c = direct();
        assert!(c.begin_discovery());
        c.finish_discovery(&local_reply(), "p", 3);
        assert!(c.choose("model", "local") && c.choose("reasoning", "xhigh"));
        let before = crate::editor_view::model_fields(&c).into_string();
        assert!(!c.retire_catalog());
        assert_eq!(before, crate::editor_view::model_fields(&c).into_string());
    }

    #[test]
    fn creation_receipt_names_exactly_one_selectable_worktree() {
        let mut r = live();
        assert_eq!(Choices::confirmed_worktree(&r), None);
        for id in ["none", "mission", "project", "", " ", "bad\nname"] {
            r["createdWorktree"] = json!(id);
            r["worktrees"] = json!([{"id":id}]);
            assert_eq!(Choices::confirmed_worktree(&r), None);
        }
        r["createdWorktree"] = json!("work-β");
        r["worktrees"] = json!([{"id":"other"}]);
        assert_eq!(Choices::confirmed_worktree(&r), None);
        r["worktrees"] = json!([{"id":"work-β"},{"id":"work-β"}]);
        assert_eq!(Choices::confirmed_worktree(&r), None);
        r["worktrees"] = json!([{"id":"other"},{"id":"work-β"}]);
        assert_eq!(Choices::confirmed_worktree(&r), Some("work-β"));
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
