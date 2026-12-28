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

// One native profile admission shape for both the editable named choices and
// the advisory Cockpit browse rows. This is not local CLI compatibility.
pub(crate) fn native_profile_effort(value: &str) -> bool {
    matches!(value, "none" | "minimal" | "low" | "medium" | "high" | "xhigh")
}

// Presentation only. The accepted local catalog carries epoch milliseconds,
// not a freshness promise. Keep the exact fraction and a fixed Gregorian UTC
// label on both native tests and WASM, without a clock, timezone or dependency.
// 400 Gregorian years contain exactly 146,097 days from any starting year;
// reduce whole cycles first so the remaining loop visits at most 400 years.
fn local_catalog_observed_utc(ms: u64) -> Option<String> {
    if !(1..=253_402_300_799_999).contains(&ms) {
        return None;
    }

    let days = ms / 86_400_000;
    let mut year = 1970 + 400 * (days / 146_097);
    let mut remaining = days % 146_097;
    let leap = |y: u64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    loop {
        let length = if leap(year) { 366 } else { 365 };
        if remaining < length {
            break;
        }
        remaining -= length;
        year += 1;
    }
    let mut month = 1;
    let month_lengths = [
        31, if leap(year) { 29 } else { 28 }, 31, 30, 31, 30,
        31, 31, 30, 31, 30, 31,
    ];
    for length in month_lengths {
        if remaining < length {
            break;
        }
        remaining -= length;
        month += 1;
    }
    let day = remaining + 1;
    let hour = (ms / 3_600_000) % 24;
    let minute = (ms / 60_000) % 60;
    let second = (ms / 1_000) % 60;
    let fraction = ms % 1_000;
    Some(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{fraction:03} UTC"
    ))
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
    // Presentation only: a positively accepted empty array is not a
    // missing, rejected or unusable catalog. Retire this witness with the
    // rest of the Cockpit suggestions; it never supplies a choice or grant.
    cockpit_empty: bool,
    // Presentation only: retain an explicit Cockpit retirement across local edits.
    cockpit_retired: bool,
    efforts: BTreeMap<String, Vec<String>>,
}

impl Choices {
    pub fn native(&self) -> bool {
        self.cli_configured && selected(&self.runtime) == "codex"
    }
    pub fn model_id(&self) -> &str {
        selected(&self.model)
    }

    // A status projection shared by the initial markup and mounted picker.
    // A Cockpit suggestion is not evidence about the configured local CLI.
    pub fn visible_model_note(&self) -> &str {
        if !self.native() || self.local.is_some() {
            return &self.model_note;
        }
        if !self.local_note.is_empty() {
            return &self.local_note;
        }
        if self.cockpit_retired {
            return "Cockpit suggestions expired. Your entry is unchanged.";
        }
        if self
            .reasoning
            .iter()
            .any(|row| row.selected && row.disabled && !row.id.trim().is_empty())
        {
            return "Saved reasoning is not among the selectable options. Your value is retained; local Codex compatibility is not confirmed. Read local Codex models to check the CLI without sending a prompt.";
        }

        match self.efforts.get(self.model_id()) {
            Some(levels) if levels.is_empty() => {
                "This Cockpit model lists no reasoning levels. Local Codex compatibility is not confirmed. Read local Codex models to check the CLI without sending a prompt."
            }
            Some(_) if !self.reasoning.iter().any(|row| !row.disabled && !row.id.is_empty()) => {
                "None of this model’s Cockpit reasoning levels are selectable for this native profile. Local Codex compatibility is not confirmed. Read local Codex models to check the CLI without sending a prompt."
            }
            None if self.efforts.is_empty() && self.cockpit_empty => {
                "No Cockpit models are currently listed. You can enter an exact model ID manually; local Codex compatibility is not confirmed. Read local Codex models to check the CLI without sending a prompt."
            }
            None if self.efforts.is_empty() => {
                "A current Cockpit model catalog is unavailable. You can enter an exact model ID manually; local Codex compatibility is not confirmed. Read local Codex models to check the CLI without sending a prompt."
            }
            None if !self.model_id().trim().is_empty() => {
                "This model ID is not in the Cockpit suggestions. You can retain or enter an exact ID manually; local Codex compatibility is not confirmed. Read local Codex models to check the CLI without sending a prompt."
            }
            _ => {
                "Cockpit suggestions do not confirm local Codex compatibility. Read local Codex models to check the CLI without sending a prompt."
            }
        }
    }

    // One source at a time. Never offer the retained, unavailable value,
    // a planning sentinel, or an unrelated Cockpit model after CLI failure.
    pub fn catalog(&self) -> impl Iterator<Item = (&str, &str, &[String])> {
        self.catalog_details()
            .map(|(id, label, levels, _)| (id, label, levels))
    }

    // The local CLI supplies a per-model default. Cockpit suggestions do
    // not, so keep that metadata tied to the same visible catalog row.
    pub fn catalog_details(
        &self,
    ) -> impl Iterator<Item = (&str, &str, &[String], Option<&str>)> {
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
                    m.default_reasoning.as_deref(),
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
                    .map(|levels| (m.id.as_str(), m.label.as_str(), levels.as_slice(), None))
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
            if !self.cockpit_empty {
                return false;
            }
            // No selectable rows need retiring, but the positive empty
            // readback is no longer current. Do not rebuild a choice or
            // redraw a pending/accepted local catalog to change this note.
            let before = self.visible_model_note().to_owned();
            self.cockpit_empty = false;
            self.cockpit_retired = true;
            self.update_model_note();
            return self.local.is_none() && !self.local_pending && self.local_note.is_empty()
                && self.visible_model_note() != before.as_str();
        }
        let model = self.model_id().to_owned();
        let effort = selected(&self.reasoning).to_owned();
        self.cockpit_empty = false;
        self.cockpit_retired = true;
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
        let native_fallback = self.native() && !observing;
        // Only an unknown manual model gets the legacy choice aid. A listed
        // model with no supported choices must not acquire invented options.
        if native_fallback && levels.is_none() {
            for level in ["low", "medium", "high"] {
                self.reasoning.push(Item::option(level, level, false));
            }
        }
        for value in levels.into_iter().flatten() {
            // Match the desktop profile admission enum, not a Cockpit grant.
            // Keep the raw Cockpit metadata for browsing/search and retain any
            // incompatible saved choice below without making it selectable.
            if !native_fallback || native_profile_effort(value) {
                self.reasoning.push(Item::option(value, value, false));
            }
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
            if self.native() && !self.loading && !self.local_pending && !catalog.models.is_empty() {
                if let Some(observed) = local_catalog_observed_utc(catalog.observed_at_ms) {
                    self.model_note.push_str(" Local catalog observed at: ");
                    self.model_note.push_str(&observed);
                    self.model_note.push('.');
                }
            }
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
        } else if self.efforts.is_empty() && self.cockpit_empty {
            "No available models in the current Cockpit catalog."
        } else if self.efforts.is_empty() && self.cockpit_retired {
            "Cockpit suggestions expired. Your entry is unchanged."
        } else if self.efforts.is_empty() {
            "A current Cockpit model catalog is unavailable."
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
        self.cockpit_empty = false;
        self.cockpit_retired = false;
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
                    "cli_chat_only" if id == "claude" => " · Configured · Direct chat only (profiles unsupported)",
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
            // Only the exact accepted empty array proves zero listed
            // models. Missing/non-array data and a nonempty list whose
            // unusable rows are all filtered do not prove that fact.
            self.cockpit_empty = catalog.get("data").and_then(Value::as_array)
                .is_some_and(Vec::is_empty);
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
        // The picker receives eligible linked checkouts, not the full Git inventory.
        let has_linked_choice = self.worktree.iter().any(|row| {
            !row.disabled && !matches!(row.id.as_str(), "none" | "project" | "mission")
        });
        self.worktree_note = if has_linked_choice {
            "A selection does not grant checkout access."
        } else {
            "No eligible linked checkouts are listed for this profile. View registered checkouts in Project actions → Worktrees."
        }
        .into();
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn choose(&mut self, field: &str, value: &str) -> bool {
        // A successful creation receipt will select its exact checkout. Do
        // not take a later explicit selection while that result is pending.
        if field == "worktree" && self.create_pending {
            return false;
        }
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

#[cfg(any(target_arch = "wasm32", test))]
mod named_worktree_bases {
    use super::*;

// The profile's optional Branch from browse uses the existing authenticated
// inventory and writer. Never infer a branch/ref from a caption or typed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorktreeBaseScope {
    pub project: String,
    pub revision: u64,
    pub pairing: u32,
    pub navigation: u32,
    pub sequence: u32,
}

impl WorktreeBaseScope {
    pub(crate) fn query(&self) -> Value {
        serde_json::json!({"projectId":self.project,"expectedRevision":self.revision})
    }
    fn matches_reply(&self, reply: &Value) -> bool {
        reply["projectId"].as_str() == Some(self.project.as_str())
            && reply["revision"].as_u64() == Some(self.revision)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorktreeBaseChoice {
    pub id: String,
    pub label: String,
    pub commit: String,
}

#[derive(Clone)]
pub(crate) struct WorktreeBases {
    pub branches: Vec<WorktreeBaseChoice>,
    pub truncated: bool,
    known: std::collections::BTreeSet<String>,
}

pub(crate) struct NamedCreatedWorktree {
    id: String,
    rows: Vec<(String, String)>,
    can_create: bool,
}

// The named-creation witness is closed over the raw JSON. Value's ordinary
// deserializer keeps the last duplicate map key, so validating its key set
// alone cannot prove that the native response contained one unambiguous
// project, receipt or commit. Reject duplicates recursively before adoption.
// This parser is local to the optional named-branch flow.
pub(crate) fn decode_worktree_base_reply(raw: &str) -> Option<Value> {
    let UniqueValue(value) = serde_json::from_str::<UniqueValue>(raw).ok()?;
    value.is_object().then_some(value)
}

struct UniqueValue(Value);

impl<'de> serde::Deserialize<'de> for UniqueValue {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> serde::de::Visitor<'de> for UniqueVisitor {
            type Value = UniqueValue;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON without repeated object keys")
            }

            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Bool(value)))
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Number(value.into())))
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Number(value.into())))
            }

            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Self::Value, E> {
                serde_json::Number::from_f64(value)
                    .map(|number| UniqueValue(Value::Number(number)))
                    .ok_or_else(|| E::custom("Invalid JSON number"))
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(value.to_owned())))
            }

            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(value)))
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }

            fn visit_seq<S: serde::de::SeqAccess<'de>>(self, mut seq: S)
                -> Result<Self::Value, S::Error>
            {
                let mut values = Vec::new();
                while let Some(UniqueValue(value)) = seq.next_element::<UniqueValue>()? {
                    values.push(value);
                }
                Ok(UniqueValue(Value::Array(values)))
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M)
                -> Result<Self::Value, M::Error>
            {
                let mut values = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    // String keys are decoded already: escaped equivalents
                    // count as duplicates, including repeated identical values.
                    if values.contains_key(&key) {
                        return Err(<M::Error as serde::de::Error>::custom("Repeated JSON object key"));
                    }
                    let UniqueValue(value) = map.next_value::<UniqueValue>()?;
                    values.insert(key, value);
                }
                Ok(UniqueValue(Value::Object(values)))
            }
        }
        decoder.deserialize_any(UniqueVisitor)
    }
}

fn exact_keys(value: &Value, keys: &[&str]) -> bool {
    value.as_object().is_some_and(|map|
        map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key)))
}

fn hex_key(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|s|
        s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn base_commit(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && value.bytes().any(|b| b != b'0')
}

fn base_label(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 256 && !value.chars().any(|c|
        c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn base_inventory<'a>(reply: &'a Value, scope: &WorktreeBaseScope) -> Option<&'a Value> {
    if !scope.matches_reply(reply)
        || !exact_keys(reply, &["projectId", "revision", "inventory"])
    {
        return None;
    }
    let inv = &reply["inventory"];
    if !exact_keys(inv, &["repository", "canCreateWorktree", "localBases", "primary", "linked"])
        || inv["repository"].as_str().is_none() || inv["canCreateWorktree"].as_bool().is_none()
    {
        return None;
    }
    Some(inv)
}

fn registered_ids(inv: &Value) -> Option<std::collections::BTreeSet<String>> {
    let linked = inv["linked"].as_array()?;
    if linked.len() >= 256 { return None; }
    let mut ids = std::collections::BTreeSet::new();
    for row in std::iter::once(&inv["primary"]).chain(linked.iter()) {
        if !exact_keys(row, &["id", "branch", "head", "locked", "prunable", "missing",
            "verifiedCreation", "cleanupState"])
            || !(row["branch"].is_null() || row["branch"].as_str().is_some())
            || !(row["head"].is_null() || row["head"].as_str().is_some())
            || ["locked", "prunable", "missing", "verifiedCreation"].iter()
                .any(|key| row[*key].as_bool().is_none())
            || row["cleanupState"].as_str().is_none()
        {
            return None;
        }
        let id = row["id"].as_str().filter(|id| hex_key(id, "wt-"))?;
        if !ids.insert(id.to_owned()) { return None; }
    }
    Some(ids)
}

impl WorktreeBases {
    pub(crate) fn accept(reply: &Value, scope: &WorktreeBaseScope) -> Option<Self> {
        let inv = base_inventory(reply, scope)?;
        if inv["canCreateWorktree"] != true { return None; }
        let known = registered_ids(inv)?;
        let list = &inv["localBases"];
        if !exact_keys(list, &["available", "truncated", "branches"])
            || list["available"] != true { return None; }
        let truncated = list["truncated"].as_bool()?;
        let rows = list["branches"].as_array()?;
        if rows.len() > 96 { return None; }
        let (mut ids, mut labels) = (std::collections::BTreeSet::new(),
            std::collections::BTreeSet::new());
        let mut branches = Vec::with_capacity(rows.len());
        for row in rows {
            if !exact_keys(row, &["id", "label", "commit"]) { return None; }
            let id = row["id"].as_str().filter(|id| hex_key(id, "base-"))?;
            let label = row["label"].as_str().filter(|label| base_label(label))?;
            let commit = row["commit"].as_str().filter(|commit| base_commit(commit))?;
            if !ids.insert(id) || !labels.insert(label) { return None; }
            branches.push(WorktreeBaseChoice { id:id.into(), label:label.into(), commit:commit.into() });
        }
        Some(Self { branches, truncated, known })
    }

    pub(crate) fn pick(&self, id: &str) -> Option<&WorktreeBaseChoice> {
        self.branches.iter().find(|base| base.id == id)
    }

    pub(crate) fn write(&self, scope: &WorktreeBaseScope, selected: &str, request: &str)
        -> Option<Value>
    {
        let base = self.pick(selected)?;
        Some(serde_json::json!({"projectId":scope.project,"expectedRevision":scope.revision,
            "requestId":request,"expectedBaseRef":base.id,"expectedBaseCommit":base.commit}))
    }

    // The existing writer checks the named ref/commit. Its response carries a
    // created ID (not a commit); never accept an old or ambiguous checkout.
    pub(crate) fn receipt(&self, reply: &Value, scope: &WorktreeBaseScope)
        -> Option<NamedCreatedWorktree>
    {
        if !scope.matches_reply(reply) || !reply["runtimes"].is_array() { return None; }
        let id = Choices::confirmed_worktree(reply).filter(|id| hex_key(id, "wt-"))?;
        if self.known.contains(id) { return None; }
        let can_create = reply["canCreateWorktree"].as_bool()?;
        let entries = reply["worktrees"].as_array()?;
        if entries.len() >= 256 { return None; }
        let mut seen = std::collections::BTreeSet::new();
        let mut rows = Vec::with_capacity(entries.len());
        for row in entries {
            if !exact_keys(row, &["id", "label"]) { return None; }
            let key = row["id"].as_str().filter(|id| hex_key(id, "wt-"))?;
            let label = row["label"].as_str().filter(|label| base_label(label))?;
            if !seen.insert(key) { return None; }
            rows.push((key.into(), label.into()));
        }
        Some(NamedCreatedWorktree { id:id.into(), rows, can_create })
    }

    // One existing post-write read verifies the actual newly listed checkout
    // at the selected immutable commit. It is not a new write or ownership grant.
    pub(crate) fn confirms(&self, reply: &Value, scope: &WorktreeBaseScope,
        selected: &WorktreeBaseChoice, created: &NamedCreatedWorktree) -> bool
    {
        if self.pick(&selected.id) != Some(selected) || self.known.contains(&created.id) {
            return false;
        }
        let Some(inv) = base_inventory(reply, scope) else { return false; };
        let Some(ids) = registered_ids(inv) else { return false; };
        ids.contains(&created.id)
            && inv["linked"].as_array().is_some_and(|rows| rows.iter().any(|row|
                row["id"].as_str() == Some(created.id.as_str())
                && row["head"].as_str() == Some(selected.commit.as_str())
                && row["branch"].as_str().is_some_and(base_label)
                && row["locked"] == false && row["prunable"] == false && row["missing"] == false))
    }
}

impl Choices {
    // Named creation updates only the authorized worktree projection. Keep the
    // live model/runtime/reasoning, local catalog, environment and other draft.
    pub(crate) fn accept_named_creation(&mut self, created: NamedCreatedWorktree) -> bool {
        if !self.create_pending { return false; }
        self.worktree.retain(|row| matches!(row.id.as_str(), "none" | "project" | "mission"));
        for row in &mut self.worktree { row.selected = false; }
        for (id, label) in created.rows {
            self.worktree.push(Item::option(&id, &label, false));
        }
        retain(&mut self.worktree, &created.id);
        self.can_create = created.can_create;
        self.create_pending = false;
        self.update_worktree_note(true);
        true
    }
}


}
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use named_worktree_bases::{decode_worktree_base_reply, WorktreeBaseScope, WorktreeBaseChoice, WorktreeBases};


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
    fn native_fallback_filters_choices_without_rewriting_saved_or_raw_catalog() {
        use crate::editor_view::model_results;
        let mut snapshot = live();
        snapshot["runtimes"][1] =
            json!({"id":"codex","label":"Codex","available":true,"status":"cli_configured"});
        snapshot["router"]["catalog"]["data"] = json!([
            {"id":"mixed","displayName":"Mixed model","reasoningEfforts":["high","ultra","deep"]},
            {"id":"all","reasoningEfforts":["xhigh","minimal","low","none","medium","high",
                "max","HIGH","ultra","deep"]},
            {"id":"sparse","reasoningEfforts":["minimal"]},
            {"id":"empty","reasoningEfforts":[]},
            {"id":"unsupported","reasoningEfforts":["ultra","deep"]}
        ]);
        let mut saved = profile();
        saved["runtime"] = json!("codex");
        saved["provider_instance"] = json!("codex");
        saved["worktree"] = json!("project");
        saved["model"] = json!("mixed");
        saved["reasoning"] = json!("ultra");
        let mut c = Choices::loading(&saved);
        c.apply(&snapshot);
        assert!(c.native());
        assert_eq!(c.model_id(), "mixed");
        fn options(c: &Choices) -> Vec<&str> {
            c.reasoning
                .iter()
                .filter(|r| !r.disabled)
                .map(|r| r.id.as_str())
                .collect()
        }
        assert_eq!(options(&c), ["", "high"]);
        let retained = c.reasoning.iter().find(|r| r.selected).unwrap();
        assert_eq!(retained.id, "ultra");
        assert!(retained.disabled && retained.label.contains("Saved, unavailable"));
        assert!(!c.choose("reasoning", "ultra") && !c.choose("reasoning", "deep"));
        assert_eq!(selected(&c.reasoning), "ultra");

        let (_, _, raw, default) = c
            .catalog_details()
            .find(|(id, _, _, _)| *id == "mixed")
            .unwrap();
        assert_eq!(
            raw.iter().map(String::as_str).collect::<Vec<_>>(),
            ["high", "ultra", "deep"]
        );
        assert_eq!(default, None);
        let browse = model_results(&c, "Mixed model DEEP", 0).into_string();
        assert!(browse.contains("Mixed model") && browse.contains("high · ultra · deep"));

        // Nonnative choices still use that raw advisory list. Switching back
        // cannot silently change the saved effort to an admitted alternative.
        assert!(c.choose("runtime", "claude"));
        assert_eq!((c.model_id(), selected(&c.reasoning)), ("mixed", "ultra"));
        assert_eq!(options(&c), ["", "high", "ultra", "deep"]);
        assert!(c.choose("reasoning", "deep"));
        assert!(c.choose("runtime", "codex"));
        assert_eq!((c.model_id(), selected(&c.reasoning)), ("mixed", "deep"));
        assert!(c.reasoning.iter().any(|r| r.id == "deep" && r.disabled && r.selected));
        assert!(!c.choose("reasoning", "deep") && c.choose("reasoning", "high"));

        assert!(c.choose("model", "all"));
        assert_eq!(options(&c), ["", "xhigh", "minimal", "low", "none", "medium", "high"]);
        assert_eq!(selected(&c.reasoning), "");
        for level in ["none", "minimal", "low", "medium", "high", "xhigh"] {
            assert!(c.choose("reasoning", level), "{level}");
        }
        for level in ["max", "HIGH", "ultra", "deep"] {
            assert!(!c.choose("reasoning", level), "{level}");
        }
        assert!(c.choose("model", "sparse"));
        assert_eq!(options(&c), ["", "minimal"]);
        assert_eq!(selected(&c.reasoning), "");
        assert!(!c.choose("reasoning", "high"));
        for model in ["empty", "unsupported"] {
            assert!(c.choose("model", model));
            assert_eq!(options(&c), [""]);
            assert_eq!(selected(&c.reasoning), "");
            assert!(!c.choose("reasoning", "medium"));
            assert!(!c.choose("reasoning", "ultra"));
        }
        // An incompatible saved effort also remains disabled on a listed
        // model whose entire advertised list is empty or unsupported.
        for model in ["empty", "unsupported"] {
            saved["model"] = json!(model);
            let mut c = Choices::loading(&saved);
            c.apply(&snapshot);
            assert_eq!(options(&c), [""]);
            assert!(c.reasoning.iter().any(|r| r.id == "ultra" && r.disabled && r.selected));
            assert!(!c.choose("reasoning", "high") && c.choose("reasoning", ""));
        }
        assert!(c.choose("model", "manual-unknown"));
        assert_eq!(options(&c), ["", "low", "medium", "high"]);
        assert_eq!(selected(&c.reasoning), "");
        assert!(c.choose("reasoning", "medium"));
    }

    #[test]
    fn native_fallback_does_not_override_discovery_or_its_failure() {
        let mut c = direct();
        assert!(c.choose("runtime", "claude"));
        assert!(c.choose("model", "m%3Aβ") && c.choose("reasoning", "deep"));
        assert!(c.choose("runtime", "codex"));
        assert_eq!(selected(&c.reasoning), "deep");
        assert!(c.reasoning.iter().any(|r| r.id == "deep" && r.disabled && r.selected));
        assert!(c.begin_discovery());
        assert!(c.catalog().next().is_none() && !c.choose("reasoning", ""));
        c.finish_discovery(&local_reply(), "wrong-project", 3);
        assert!(c.local.is_none() && !c.local_note.is_empty());
        assert_eq!(selected(&c.reasoning), "deep");
        assert!(!c.choose("reasoning", "light") && !c.choose("reasoning", "high"));
        assert!(c.catalog().next().is_none());

        assert!(c.begin_discovery());
        c.finish_discovery(&local_reply(), "p", 3);
        assert_eq!(c.model_id(), "m%3Aβ");
        assert_eq!(selected(&c.reasoning), "deep");
        assert!(c.reasoning.iter().any(|r| r.id == "deep" && r.disabled && r.selected));
        assert!(!c.choose("reasoning", "deep") && c.choose("reasoning", "high"));
        assert!(c.choose("model", "local"));
        assert_eq!(selected(&c.reasoning), "");
        assert_eq!(c.reasoning[0].label, "CLI default · low");
        assert!(!c.choose("reasoning", "medium") && c.choose("reasoning", "xhigh"));
        assert!(c.choose("model", "fixed"));
        assert_eq!(c.reasoning.len(), 1);
        assert_eq!(selected(&c.reasoning), "");
        assert!(!c.choose("reasoning", "low"));
        assert!(c.choose("runtime", "claude"));
        assert!(c.local.is_none());
        assert!(c.choose("model", "m%3Aβ") && c.choose("reasoning", "deep"));
        assert_eq!(selected(&c.reasoning), "deep");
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
    fn browse_models_explains_observed_defaults_without_selecting_them() {
        use crate::editor_view::model_results;
        let mut c = direct();
        let suggestions = model_results(&c, "", 0).into_string();
        assert!(!suggestions.contains("CLI default"));
        let mut reply = local_reply();
        reply["localCodex"]["models"][1]["defaultReasoning"] = json!("high");
        assert!(c.begin_discovery());
        c.finish_discovery(&reply, "p", 3);
        assert!(c.choose("model", "local") && c.choose("reasoning", "xhigh"));

        let local = model_results(&c, "Local", 0).into_string();
        assert_eq!(local.matches("profile.choose-model").count(), 1);
        assert!(local.contains("Reasoning: low · xhigh · CLI default: low"));
        let shared = model_results(&c, "Shared slug", 0).into_string();
        assert_eq!(shared.matches("profile.choose-model").count(), 1);
        assert!(shared.contains("Reasoning: high · CLI default: high"));
        let fixed = model_results(&c, "Fixed", 0).into_string();
        assert_eq!(fixed.matches("profile.choose-model").count(), 1);
        assert!(fixed.contains("No reasoning levels listed · CLI default not listed"));
        assert_eq!((c.model_id(), selected(&c.reasoning)), ("local", "xhigh"));
        assert!(c.begin_discovery());
        assert_eq!(c.catalog_details().count(), 0);
    }

    #[test]
    fn catalog_default_stays_attached_to_the_paginated_local_row() {
        use crate::editor_view::model_results;
        let mut c = direct();
        let mut reply = local_reply();
        reply["localCodex"]["models"] = (0..21)
            .map(|n| {
                json!({
                    "id":format!("model-{n}"), "displayName":format!("Model {n}"),
                    "reasoning":["low", "high"],
                    "defaultReasoning":if n == 20 { "high" } else { "low" }
                })
            })
            .collect();
        assert!(c.begin_discovery());
        c.finish_discovery(&reply, "p", 3);
        let first = model_results(&c, "", 0).into_string();
        assert_eq!(first.matches("CLI default: low").count(), 20);
        assert!(!first.contains("CLI default: high"));
        assert!(first.contains("1–20 of 21 models"));
        let last = model_results(&c, "", 20).into_string();
        assert_eq!(last.matches("profile.choose-model").count(), 1);
        assert!(last.contains("Model 20") && last.contains("CLI default: high"));
        assert!(!last.contains("CLI default: low"));
        assert_eq!(c.model_id(), "");
        assert_eq!(selected(&c.reasoning), "");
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


    fn worktree_base_fixture() -> (WorktreeBaseScope, Value, String, String) {
        let scope = WorktreeBaseScope { project:"fixture-project".into(), revision:9007199254740993,
            pairing:4, navigation:9, sequence:11 };
        let row = |id: char, branch: &str, head: String| json!({
            "id":format!("wt-{}",id.to_string().repeat(64)), "branch":branch, "head":head,
            "locked":false,"prunable":false,"missing":false,"verifiedCreation":false,
            "cleanupState":"not_reviewed"
        });
        let base_a = format!("base-{}", "a".repeat(64));
        let base_b = format!("base-{}", "b".repeat(64));
        let reply = json!({"projectId":scope.project,"revision":scope.revision,"inventory":{
            "repository":"Fixture","canCreateWorktree":true,
            "localBases":{"available":true,"truncated":false,"branches":[
                {"id":base_a,"label":"feature/<β>","commit":"1".repeat(40)},
                {"id":base_b,"label":"other","commit":"2".repeat(40)}]},
            "primary":row('a',"main","3".repeat(40)), "linked":[row('b',"existing","3".repeat(40))]
        }});
        (scope,reply,base_a,base_b)
    }

    #[test]
    fn profile_branch_from_requires_explicit_exact_local_choice_and_current_inventory() {
        let (scope, reply, a, b) = worktree_base_fixture();
        // Exercise the raw decoder used by the actual named-branch exchange.
        // Ordinary Value parsing otherwise silently adopts the last occurrence.
        let raw = reply.to_string();
        assert_eq!(decode_worktree_base_reply(&raw), Some(reply.clone()));
        for repeated in [
            raw.replacen(r#""projectId":"#, r#""projectId":"foreign","\u0070rojectId":"#, 1),
            raw.replacen(r#""revision":"#, r#""revision":9007199254740993,"revision":"#, 1),
            raw.replacen(r#""available":"#, r#""available":false,"available":"#, 1),
        ] {
            assert_ne!(repeated, raw);
            assert_eq!(serde_json::from_str::<Value>(&repeated).unwrap(), reply);
            assert!(decode_worktree_base_reply(&repeated).is_none());
        }
        assert!(decode_worktree_base_reply(&(raw.clone() + " null")).is_none());
        assert!(decode_worktree_base_reply("[]").is_none());
        let catalog = WorktreeBases::accept(&reply,&scope).unwrap();
        let choice = catalog.pick(&a).unwrap();
        assert_eq!(choice.commit,"1".repeat(40));
        assert_eq!(catalog.pick(&b).unwrap().commit,"2".repeat(40));
        assert!(catalog.write(&scope,"","uuid").is_none());
        assert!(catalog.write(&scope,"head","uuid").is_none());
        assert!(catalog.write(&scope,"refs/heads/feature","uuid").is_none());
        assert_eq!(catalog.write(&scope,&a,"uuid").unwrap(), json!({"projectId":scope.project,
            "expectedRevision":9007199254740993u64,"requestId":"uuid","expectedBaseRef":a,
            "expectedBaseCommit":"1".repeat(40)}));
        let markup = crate::editor_view::profile_worktree_base_picker(&catalog).into_string();
        assert!(markup.contains("feature/&lt;β&gt;") && markup.contains("Choose a local branch"));
        assert!(markup.contains("Create from selected branch"));
        let tag=markup.split_once("id=\"profile-worktree-create-base\"").unwrap().1.split_once('>').unwrap().0;
        assert!(tag.contains("disabled"));
        assert!(!markup.contains("refs/heads/"));
        let mut bad = scope.clone(); bad.project = "foreign".into();
        assert!(WorktreeBases::accept(&reply,&bad).is_none());
        bad=scope.clone();bad.revision-=1;assert!(WorktreeBases::accept(&reply,&bad).is_none());
        bad=scope.clone();bad.pairing+=1;assert_ne!(bad,scope);
        bad=scope.clone();bad.navigation+=1;assert_ne!(bad,scope);
        bad=scope.clone();bad.sequence+=1;assert_ne!(bad,scope);
        for n in 0..6 {
            let mut bad=reply.clone();
            match n {
                0=>bad["inventory"]["localBases"]["branches"][1]["id"]=json!(a),
                1=>bad["inventory"]["localBases"]["branches"][1]["label"]=json!("feature/<β>"),
                2=>bad["inventory"]["localBases"]["branches"][0]["commit"]=json!("0".repeat(40)),
                3=>bad["inventory"]["localBases"]["branches"][0]["reference"]=json!("/private/path"),
                4=>bad["inventory"]["localBases"]["available"]=json!(false),
                _=>bad["inventory"]["linked"][0]["id"]=bad["inventory"]["primary"]["id"].clone(),
            }
            assert!(WorktreeBases::accept(&bad,&scope).is_none());
        }
        let mut too_many=reply.clone();
        too_many["inventory"]["localBases"]["branches"]=json!((0..97).map(|i|
            json!({"id":format!("base-{i:064x}"),"label":format!("branch-{i}"),"commit":"3".repeat(40)}))
            .collect::<Vec<_>>());
        assert!(WorktreeBases::accept(&too_many,&scope).is_none());
        let mut c = Choices::loading(&profile());
        let unavailable = crate::editor_view::launch_fields(&c).into_string();
        assert!(!unavailable.contains("profile-worktree-bases-read"));
        c.apply(&live());
        let available = crate::editor_view::launch_fields(&c).into_string();
        assert!(available.contains("id=\"create-worktree\"") && available.contains("profile-worktree-bases-read"));
        assert!(!available.contains("expectedBaseRef") && !available.contains("profile-worktree-base-ref"));
    }

    #[test]
    fn profile_named_checkout_requires_new_receipt_and_exact_git_commit_before_selecting() {
        let (scope, inventory, a, _) = worktree_base_fixture();
        let catalog = WorktreeBases::accept(&inventory,&scope).unwrap();
        let choice = catalog.pick(&a).unwrap();
        let old = inventory["inventory"]["linked"][0]["id"].as_str().unwrap().to_owned();
        let new = format!("wt-{}", "c".repeat(64));
        let reply = json!({"projectId":scope.project,"revision":scope.revision,
            "createdWorktree":new,"worktrees":[{"id":old,"label":"existing"},{"id":new,"label":"new branch"}],
            "canCreateWorktree":false,"runtimes":[]});
        let receipt=catalog.receipt(&reply,&scope).unwrap();
        // The ordinary receipt has other typed projection fields. Preserve
        // their valid nested arrays, scalar values and exact unsigned numbers.
        let mut typed = reply.clone();
        typed["router"] = json!({"extra":[null,true,false,-2,1.25,"β",
            {"limit":u64::MAX}]});
        let raw = typed.to_string();
        let decoded = decode_worktree_base_reply(&raw).unwrap();
        assert_eq!(decoded, typed);
        assert!(catalog.receipt(&decoded,&scope).is_some());
        let repeated = raw.replacen(r#""createdWorktree":"#, &format!(r#""createdWorktree":"{}","createdWorktree":"#,old), 1);
        assert_ne!(repeated, raw);
        assert_eq!(serde_json::from_str::<Value>(&repeated).unwrap(), typed);
        assert!(decode_worktree_base_reply(&repeated).is_none());
        let repeated = raw.replacen(r#""limit":"#, r#""limit":null,"limit":"#, 1);
        assert_ne!(repeated, raw);
        assert_eq!(serde_json::from_str::<Value>(&repeated).unwrap(), typed);
        assert!(decode_worktree_base_reply(&repeated).is_none());
        for n in 0..4 {
            let mut wrong=reply.clone();
            match n {
                0=>wrong["createdWorktree"]=json!(old),
                1=>wrong["worktrees"].as_array_mut().unwrap().push(json!({"id":new,"label":"duplicate"})),
                2=>wrong["createdWorktree"]=json!(format!("wt-{}","d".repeat(64))),
                _=>wrong["projectId"]=json!("foreign"),
            }
            assert!(catalog.receipt(&wrong,&scope).is_none());
        }
        let mut confirmed = inventory.clone();
        confirmed["inventory"]["canCreateWorktree"]=json!(false);
        confirmed["inventory"]["linked"].as_array_mut().unwrap().push(json!({
            "id":new,"branch":"new branch","head":choice.commit,"locked":false,
            "prunable":false,"missing":false,"verifiedCreation":false,"cleanupState":"not_reviewed"
        }));
        assert!(catalog.confirms(&confirmed,&scope,choice,&receipt));
        let raw = confirmed.to_string();
        let parsed = decode_worktree_base_reply(&raw).unwrap();
        assert!(catalog.confirms(&parsed,&scope,choice,&receipt));
        let head = format!(r#""head":"{}""#,choice.commit);
        let foreign = format!(r#""head":"{}","head":"{}""#,"2".repeat(40),choice.commit);
        let repeated = raw.replacen(&head,&foreign,1);
        assert_ne!(repeated,raw);
        // Old collapsed readback would have confirmed the expected commit.
        let collapsed: Value=serde_json::from_str(&repeated).unwrap();
        assert_eq!(collapsed,confirmed);
        assert!(catalog.confirms(&collapsed,&scope,choice,&receipt));
        assert!(decode_worktree_base_reply(&repeated).is_none());
        for n in 0..5 {
            let mut wrong=confirmed.clone();
            match n {
                0=>wrong["inventory"]["linked"][1]["head"]=json!("2".repeat(40)),
                1=>wrong["inventory"]["linked"][1]["locked"]=json!(true),
                2=>wrong["inventory"]["linked"][1]["missing"]=json!(true),
                3=>wrong["revision"]=json!(scope.revision+1),
                _=>wrong["inventory"]["linked"].as_array_mut().unwrap().pop().map(|_|()).unwrap(),
            }
            assert!(!catalog.confirms(&wrong,&scope,choice,&receipt));
        }
        assert!(!catalog.confirms(&inventory,&scope,choice,&receipt));
        let mut c=direct();
        assert!(c.begin_discovery());c.finish_discovery(&local_reply(),"p",3);
        assert!(c.local.is_some() && c.choose("model","local") && c.choose("reasoning","xhigh"));
        let runtime=selected(&c.runtime).to_owned();let model=c.model_id().to_owned();
        let effort=selected(&c.reasoning).to_owned();let provider=c.provider_instance.clone();
        let environment=c.environment.clone();let model_before=crate::editor_view::model_fields(&c).into_string();
        assert!(!c.accept_named_creation(catalog.receipt(&reply,&scope).unwrap()));
        c.create_pending=true;
        assert!(c.accept_named_creation(receipt));
        assert_eq!(selected(&c.worktree),new);
        assert!(c.worktree_note.contains("Created and selected: new branch") && !c.can_create && !c.create_pending);
        assert_eq!((selected(&c.runtime),c.model_id(),selected(&c.reasoning)),
            (runtime.as_str(),model.as_str(),effort.as_str()));
        assert_eq!(c.provider_instance,provider);assert_eq!(c.environment,environment);
        assert_eq!(crate::editor_view::model_fields(&c).into_string(),model_before);
        assert!(c.local.is_some());
    }

    #[test]
    fn worktree_note_describes_eligible_choices_not_the_git_inventory() {
        for cli_configured in [false, true] {
            let mut snapshot = live();
            if cli_configured {
                snapshot["runtimes"][1] =
                    json!({"id":"codex","label":"Codex","available":true,"status":"cli_configured"});
            }
            let mut c = Choices::loading(&profile());
            c.apply(&snapshot);
            assert_eq!(selected(&c.worktree), "none");
            assert!(c.worktree_note.contains("No eligible linked checkouts"));
            assert!(c.worktree_note.contains("Project actions → Worktrees"));
            // A retained, now-ineligible saved checkout is not an available choice.
            let mut saved = profile();
            saved["worktree"] = json!("wt-saved");
            let mut c = Choices::loading(&saved);
            c.apply(&snapshot);
            assert!(c
                .worktree
                .iter()
                .any(|r| r.id == "wt-saved" && r.selected && r.disabled));
            assert!(c.worktree_note.contains("No eligible linked checkouts"));
            snapshot["worktrees"] = json!([{"id":"wt-ready","label":"topic"}]);
            c.apply(&snapshot);
            assert!(!c.worktree_note.contains("No eligible linked checkouts"));
            assert_eq!(selected(&c.worktree), "wt-saved");
            assert!(!c.choose("worktree", "wt-saved"));
            assert!(c.choose("worktree", "wt-ready") && c.worktree_note.contains("topic"));
        }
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
    fn pending_worktree_create_stays_locked_during_runtime_change_until_receipt() {
        use crate::editor_view::{launch_fields, picker_disabled};
        let mut receipt = live();
        receipt["runtimes"][1] = json!({"id":"codex","label":"Codex",
            "available":true,"status":"cli_configured"});
        receipt["router"]["catalog"]["data"][0]["reasoningEfforts"] = json!(["low","high"]);
        receipt["worktrees"] = json!([
            {"id":"wt-before","label":"Before"},
            {"id":"wt-alternative","label":"Alternative"}
        ]);
        let mut c = Choices::loading(&profile());
        c.apply(&receipt);
        assert!(c.can_create && c.choose("worktree", "wt-before"));
        let check = |c: &Choices, busy: bool| {
            // The mounted runtime repaint uses this exact helper, as does
            // the initial renderer. There is an otherwise selectable row.
            assert!(c.worktree.iter().any(|r| !r.selected && !r.disabled));
            assert_eq!(picker_disabled(&c.worktree, c.create_pending), busy);
            let markup = launch_fields(c).into_string();
            let header = markup.split_once("<select id=\"worktree\"")
                .unwrap().1.split_once('>').unwrap().0;
            assert_eq!(header.split_ascii_whitespace().any(|attr| attr == "disabled"), busy);
        };
        check(&c, false);
        c.create_pending = true;
        check(&c, true);
        assert!(c.choose("runtime", "codex"));
        assert!(c.native());
        check(&c, true);
        assert_eq!(selected(&c.worktree), "wt-before");
        assert!(!c.choose("worktree", "wt-alternative"));
        assert!(!c.workspace_preset() && !c.begin_discovery());
        assert!(c.choose("model", "m%3Aβ") && c.choose("reasoning", "high"));
        assert_eq!(selected(&c.worktree), "wt-before");
        receipt["createdWorktree"] = json!("wt-created%3Aβ");
        receipt["worktrees"].as_array_mut().unwrap().push(json!({
            "id":"wt-created%3Aβ", "label":"Created"
        }));
        assert_eq!(Choices::confirmed_worktree(&receipt), Some("wt-created%3Aβ"));
        c.apply(&receipt);
        assert!(!c.create_pending && c.native());
        assert_eq!(selected(&c.worktree), "wt-created%3Aβ");
        assert!(c.worktree_note.contains("Created and selected: Created"));
        assert_eq!(c.model_id(), "m%3Aβ");
        assert_eq!(selected(&c.reasoning), "high");
        check(&c, false);
        assert!(c.choose("worktree", "wt-alternative"));
        assert_eq!(selected(&c.worktree), "wt-alternative");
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

    // The mounted picker sends visible_model_note() directly to the status
    // node; compare that projection after each choice with initial markup.
    // This is a source-level renderer/state test, not a browser DOM run.
    fn expect_native_note(c: &Choices, leading: &str) {
        assert!(c.native());
        let text = c.visible_model_note();
        assert!(text.starts_with(leading), "expected {leading:?}, got {text:?}");
        let markup = crate::editor_view::model_fields(c).into_string();
        let (_, rest) = markup.split_once("id=\"model-note\"").unwrap();
        let (attributes, rest) = rest.split_once('>').unwrap();
        assert!(attributes.contains("role=\"status\"") && !attributes.contains("hidden"));
        assert_eq!(rest.split_once("</p>").unwrap().0, text);
    }

    fn native_status_snapshot() -> Value {
        let mut snapshot = live();
        snapshot["runtimes"][1] =
            json!({"id":"codex","label":"Codex","available":true,"status":"cli_configured"});
        snapshot["router"]["catalog"]["data"] = json!([
            {"id":"mixed","reasoningEfforts":["high","ultra"]},
            {"id":"empty","reasoningEfforts":[]},
            {"id":"unsupported","reasoningEfforts":["ultra","deep"]}
        ]);
        snapshot
    }

    #[test]
    fn native_fallback_status_reports_retained_effort_and_listed_model_shapes() {
        let snapshot = native_status_snapshot();
        let mut saved = profile();
        saved["runtime"] = json!("codex");
        saved["model"] = json!("mixed");
        saved["reasoning"] = json!("ultra");
        let mut c = Choices::loading(&saved);
        c.apply(&snapshot);
        expect_native_note(&c, "Saved reasoning is not among the selectable options.");
        assert_eq!(selected(&c.reasoning), "ultra");
        assert!(c.reasoning.iter().any(|r| r.id == "ultra" && r.selected && r.disabled));
        assert!(!c.choose("reasoning", "ultra"));
        let browse_before = crate::editor_view::model_results(&c, "mixed ultra", 0).into_string();
        assert!(browse_before.contains("high · ultra"));

        assert!(c.choose("reasoning", "high"));
        expect_native_note(&c, "Cockpit suggestions do not confirm local Codex compatibility.");
        assert_eq!(selected(&c.reasoning), "high");
        assert!(c.choose("model", "empty"));
        expect_native_note(&c, "This Cockpit model lists no reasoning levels.");
        assert_eq!(selected(&c.reasoning), "");
        assert!(!c.choose("reasoning", "high"));
        assert!(c.choose("model", "unsupported"));
        expect_native_note(&c, "None of this model’s Cockpit reasoning levels are selectable");
        assert_eq!(c.reasoning.iter().filter(|r| !r.disabled).map(|r| r.id.as_str()).collect::<Vec<_>>(), [""]);
        let browse = crate::editor_view::model_results(&c, "unsupported deep", 0).into_string();
        assert!(browse.contains("ultra · deep"));

        // The nonnative raw catalog remains usable. Returning to native
        // retains an incompatible explicit choice without claiming CLI failure.
        assert!(c.choose("runtime", "claude") && c.choose("reasoning", "deep"));
        assert_eq!(c.visible_model_note(), c.model_note.as_str());
        assert!(c.choose("runtime", "codex"));
        assert_eq!(selected(&c.reasoning), "deep");
        expect_native_note(&c, "Saved reasoning is not among the selectable options.");
        assert!(c.choose("reasoning", ""));
        expect_native_note(&c, "None of this model’s Cockpit reasoning levels are selectable");
    }

    #[test]
    fn native_cockpit_browse_discloses_actual_named_effort_choices_before_selection() {
        use crate::editor_view::model_results;
        let mut c = direct();
        c.apply(&native_status_snapshot());
        let rows = model_results(&c, "", 0).into_string();
        assert_eq!(rows.matches("profile.choose-model").count(), 3);
        assert!(rows.contains("3 models"));
        let index = |id| rows.find(&format!("data-id=\"{id}\"")).unwrap();
        assert!(index("mixed") < index("empty") && index("empty") < index("unsupported"));

        // Search still finds the raw advertised level, even if it cannot be
        // chosen natively. The card now explains that before selecting it.
        for (model, query, advertised, disclosure, enabled) in [
            ("mixed", "mixed ultra", "Cockpit advertised reasoning: high · ultra",
                "Selectable named levels: high", &["", "high"][..]),
            ("unsupported", "unsupported deep", "Cockpit advertised reasoning: ultra · deep",
                "No selectable named levels", &[""][..]),
            ("empty", "empty", "No Cockpit reasoning levels listed",
                "No selectable named levels", &[""][..]),
        ] {
            let previous = (c.model_id().to_owned(), selected(&c.reasoning).to_owned());
            let markup = model_results(&c, query, usize::MAX).into_string();
            assert_eq!(markup, model_results(&c, query, 0).into_string());
            assert_eq!(markup.matches("profile.choose-model").count(), 1);
            assert!(markup.contains(&format!("data-id=\"{model}\"")));
            assert!(markup.contains(&format!(
                "{advertised} · {disclosure} · Not specified available. Local Codex compatibility unconfirmed."
            )));
            assert_eq!((c.model_id(), selected(&c.reasoning)), (previous.0.as_str(), previous.1.as_str()));

            assert!(c.choose("model", model));
            let actual = c.reasoning.iter().filter(|row| !row.disabled)
                .map(|row| row.id.as_str()).collect::<Vec<_>>();
            assert_eq!(actual.as_slice(), enabled);
            assert_eq!(selected(&c.reasoning), "");
            assert!(!c.choose("reasoning", "ultra") && !c.choose("reasoning", "deep"));
            if model == "mixed" {
                assert!(c.choose("reasoning", "high"));
            } else {
                assert!(!c.choose("reasoning", "high"));
            }
        }
    }

    #[test]
    fn native_fallback_status_keeps_manual_ids_advisory_without_catalog() {
        let mut c = direct();
        let snapshot = native_status_snapshot();
        c.apply(&snapshot);
        assert!(c.choose("model", "manual%3Aβ"));
        expect_native_note(&c, "This model ID is not in the Cockpit suggestions.");
        assert_eq!(c.model_id(), "manual%3Aβ");
        assert!(c.choose("reasoning", "medium"));
        expect_native_note(&c, "This model ID is not in the Cockpit suggestions.");
        assert_eq!(selected(&c.reasoning), "medium");
        assert!(!c.visible_model_note().contains("unavailable"));

        // Only a positively accepted current [] is zero listed models.
        // Missing, denied, unauthenticated, stale and malformed sources
        // must not manufacture that claim or prevent exact manual entry.
        let no_models = "No Cockpit models are currently listed.";
        let unavailable = "A current Cockpit model catalog is unavailable.";
        let accepted = json!({"schemaVersion":1,"source":"cockpit-tools","status":"partial",
            "catalog":{"stale":false,"error":null,"data":[]}});
        let mut available = accepted.clone();
        available["status"] = json!("available");
        let mut bad_version = accepted.clone();
        bad_version["schemaVersion"] = json!(2);
        let mut bad_source = accepted.clone();
        bad_source["source"] = json!("untrusted");
        let mut stale = accepted.clone();
        stale["catalog"]["stale"] = json!(true);
        let mut error = accepted.clone();
        error["catalog"]["error"] = json!("PRIVATE_CATALOG_ERROR_CANARY");
        let mut no_error = accepted.clone();
        no_error["catalog"].as_object_mut().unwrap().remove("error");
        let mut no_data = accepted.clone();
        no_data["catalog"].as_object_mut().unwrap().remove("data");
        let mut non_array = accepted.clone();
        non_array["catalog"]["data"] = json!({});
        let mut null_data = accepted.clone();
        null_data["catalog"]["data"] = Value::Null;
        let mut malformed = accepted.clone();
        malformed["catalog"]["data"] = json!([null, {"id":"unavailable"}, {"id":""}]);
        for (router, leading) in [
            (accepted, no_models),
            (available, no_models),
            (Value::Null, unavailable),
            (json!({"status":"authorization_required"}), unavailable),
            (json!({"status":"offline"}), unavailable),
            (bad_version, unavailable),
            (bad_source, unavailable),
            (stale, unavailable),
            (error, unavailable),
            (no_error, unavailable),
            (no_data, unavailable),
            (non_array, unavailable),
            (null_data, unavailable),
            (malformed, unavailable),
        ] {
            let mut no_catalog = snapshot.clone();
            no_catalog["router"] = router;
            c.apply(&no_catalog);
            expect_native_note(&c, leading);
            assert!(!c.visible_model_note().contains("PRIVATE_CATALOG_ERROR_CANARY"));
            assert_eq!((c.model_id(), selected(&c.reasoning)), ("manual%3Aβ", "medium"));
            assert_eq!(c.catalog().count(), 0);
            assert!(c.choose("reasoning", "low"));
            expect_native_note(&c, leading);
            assert!(c.choose("reasoning", "medium"));
        }
        let mut saved = profile();
        saved["runtime"] = json!("codex");
        saved["model"] = json!("manual%3Aβ");
        saved["reasoning"] = json!("ultra");
        let mut saved = Choices::loading(&saved);
        let mut empty = snapshot;
        empty["router"]["catalog"]["data"] = json!([]);
        saved.apply(&empty);
        expect_native_note(&saved, "Saved reasoning is not among the selectable options.");
        assert_eq!(selected(&saved.reasoning), "ultra");
        assert!(saved.choose("reasoning", ""));
        expect_native_note(&saved, "No Cockpit models are currently listed.");
    }

    #[test]
    fn positive_empty_cockpit_readback_retires_and_rechecks_without_replacing_choices() {
        let current = "No Cockpit models are currently listed.";
        let retired = "Cockpit suggestions expired. Your entry is unchanged.";
        let checking = "Checking the local Codex CLI…";
        let mut empty = native_status_snapshot();
        empty["router"]["catalog"]["data"] = json!([]);

        let mut c = direct();
        assert!(c.choose("model", "exact-manual%3Aβ") && c.choose("reasoning", "medium"));
        c.apply(&empty);
        expect_native_note(&c, current);
        let choices = crate::editor_view::options(&c.reasoning).into_string();
        assert!(c.retire_catalog());
        expect_native_note(&c, retired);
        assert_eq!(crate::editor_view::options(&c.reasoning).into_string(), choices);
        assert_eq!((c.model_id(), selected(&c.reasoning)), ("exact-manual%3Aβ", "medium"));
        assert_eq!(c.catalog().count(), 0);
        assert!(!c.retire_catalog());
        assert!(c.choose("reasoning", "low"));
        expect_native_note(&c, retired);
        c.apply(&empty);
        expect_native_note(&c, current);
        assert_eq!((c.model_id(), selected(&c.reasoning)), ("exact-manual%3Aβ", "low"));

        // Retirement is recorded even while the local observation owns the
        // note/choices; it must not remount or replace its pending/error/result.
        assert!(c.begin_discovery());
        expect_native_note(&c, checking);
        assert!(!c.retire_catalog());
        expect_native_note(&c, checking);
        c.finish_discovery(&Value::Null, "p", 3);
        expect_native_note(&c, "Local Codex models unavailable.");
        assert!(c.choose("runtime", "claude") && c.choose("runtime", "codex"));
        expect_native_note(&c, retired);

        c.apply(&empty);
        assert!(c.begin_discovery());
        c.finish_discovery(&local_reply(), "p", 3);
        assert!(c.choose("model", "local") && c.choose("reasoning", "xhigh"));
        let local_note = c.visible_model_note().to_owned();
        let local_markup = crate::editor_view::model_fields(&c).into_string();
        assert!(!c.retire_catalog());
        assert_eq!(c.visible_model_note(), local_note);
        assert_eq!(crate::editor_view::model_fields(&c).into_string(), local_markup);
        assert_eq!((c.model_id(), selected(&c.reasoning)), ("local", "xhigh"));

        // The ordinary picker also distinguishes exact current empty,
        // retired and unavailable when no retained-choice warning applies.
        let mut planning = Choices::loading(&profile());
        planning.apply(&empty);
        assert_eq!(planning.model_note, "No available models in the current Cockpit catalog.");
        assert!(planning.retire_catalog());
        assert_eq!(planning.model_note, retired);
        assert!(!planning.retire_catalog());
        let mut missing = empty.clone();
        missing["router"] = Value::Null;
        planning.apply(&missing);
        assert_eq!(planning.model_note, "A current Cockpit model catalog is unavailable.");
        planning.apply(&empty);
        assert_eq!(planning.model_note, "No available models in the current Cockpit catalog.");
        assert_eq!(planning.model_id(), "unavailable");

        // A saved unavailable ordinary selection has precedence in either
        // case and already-correct visible markup need not be rebuilt.
        let mut saved = profile();
        saved["runtime"] = json!("claude");
        saved["model"] = json!("saved%3Aβ");
        saved["reasoning"] = json!("deep");
        let mut saved = Choices::loading(&saved);
        saved.apply(&empty);
        let warning = "Saved selection unavailable. It won’t be replaced automatically.";
        assert_eq!(saved.model_note, warning);
        assert!(!saved.retire_catalog());
        assert!(saved.cockpit_retired && !saved.cockpit_empty);
        assert_eq!(saved.model_note, warning);
        saved.apply(&missing);
        assert_eq!(saved.model_note, warning);
        assert_eq!((saved.model_id(), selected(&saved.reasoning)), ("saved%3Aβ", "deep"));
        assert!(!saved.choose("model", "saved%3Aβ"));
    }

    #[test]
    fn native_model_status_keeps_discovery_and_retirement_priority_across_changes() {
        let retired = "Cockpit suggestions expired. Your entry is unchanged.";
        let checking = "Checking the local Codex CLI…";
        let unavailable = "Local Codex models unavailable. Check your CLI and refresh.";
        let mut c = direct();
        assert!(c.choose("runtime", "claude") && c.choose("model", "m%3Aβ") && c.choose("reasoning", "deep"));
        assert!(c.choose("runtime", "codex"));
        expect_native_note(&c, "Saved reasoning is not among the selectable options.");
        assert!(c.retire_catalog());
        expect_native_note(&c, retired);
        assert_eq!(selected(&c.reasoning), "deep");
        assert_eq!(c.catalog().count(), 0);
        assert!(c.choose("model", "manual-after-expiry") && c.choose("reasoning", "medium"));
        expect_native_note(&c, retired);
        assert!(c.choose("runtime", "claude") && c.choose("runtime", "codex"));
        expect_native_note(&c, retired);

        assert!(c.begin_discovery());
        expect_native_note(&c, checking);
        assert!(!c.choose("model", "late-discovery") && !c.choose("reasoning", ""));
        c.finish_discovery(&local_reply(), "wrong-project", 3);
        expect_native_note(&c, unavailable);
        assert!(c.choose("model", "manual-after-error"));
        expect_native_note(&c, unavailable);
        assert!(c.begin_discovery());
        c.finish_discovery(&local_reply(), "p", 3);
        expect_native_note(&c, "This model was not listed by local Codex.");
        assert!(c.choose("model", "local") && c.choose("reasoning", "xhigh"));
        expect_native_note(&c, "Local Codex · 3 models.");
        assert_eq!(selected(&c.reasoning), "xhigh");

        c.apply(&native_status_snapshot());
        assert!(c.choose("model", "manual-fresh"));
        expect_native_note(&c, "This model ID is not in the Cockpit suggestions.");

        // Expiry while discovery is pending or local results are present
        // must not replace those authoritative status messages.
        let mut pending = direct();
        assert!(pending.begin_discovery() && !pending.retire_catalog());
        expect_native_note(&pending, checking);
        pending.finish_discovery(&Value::Null, "p", 3);
        expect_native_note(&pending, unavailable);
        assert!(pending.choose("runtime", "claude") && pending.choose("runtime", "codex"));
        expect_native_note(&pending, retired);

        let mut observed = direct();
        assert!(observed.begin_discovery());
        observed.finish_discovery(&local_reply(), "p", 3);
        assert!(observed.choose("model", "local"));
        expect_native_note(&observed, "Local Codex · 3 models.");
        assert!(!observed.retire_catalog());
        expect_native_note(&observed, "Local Codex · 3 models.");
    }

    #[test]
    fn local_catalog_timestamp_formats_exact_bounded_utc() {
        for (millis, expected) in [
            (1, "1970-01-01 00:00:00.001 UTC"),
            (86_399_999, "1970-01-01 23:59:59.999 UTC"),
            (86_400_000, "1970-01-02 00:00:00.000 UTC"),
            (951_827_696_789, "2000-02-29 12:34:56.789 UTC"),
            (4_107_542_400_000, "2100-03-01 00:00:00.000 UTC"),
            (12_622_780_800_000, "2370-01-01 00:00:00.000 UTC"),
            (13_574_563_200_000, "2400-02-29 00:00:00.000 UTC"),
            (253_402_300_799_999, "9999-12-31 23:59:59.999 UTC"),
        ] {
            assert_eq!(local_catalog_observed_utc(millis).as_deref(), Some(expected));
        }
        for rejected in [0, 253_402_300_800_000, u64::MAX] {
            assert_eq!(local_catalog_observed_utc(rejected), None);
        }
    }

    #[test]
    fn accepted_local_catalog_timestamp_preserves_notes_and_saved_choices() {
        let mut c = direct();
        assert!(c.choose("model", "saved") && c.choose("reasoning", "high"));
        assert!(c.begin_discovery());
        let mut reply = local_reply();
        reply["localCodex"]["observedAtMs"] = json!(951_827_696_789u64);
        c.finish_discovery(&reply, "p", 3);
        let suffix = " Local catalog observed at: 2000-02-29 12:34:56.789 UTC.";
        let missing = format!(
            "This model was not listed by local Codex. Your selection was preserved.{suffix}"
        );
        assert_eq!(c.visible_model_note(), missing.as_str());
        expect_native_note(&c, &missing);
        assert_eq!((c.model_id(), selected(&c.reasoning)), ("saved", "high"));
        assert!(c.local_models().iter().any(|m| m.id == "saved" && m.selected && m.disabled));
        assert!(!c.choose("model", "another"));
        assert!(c.choose("model", "local") && c.choose("reasoning", "xhigh"));
        let listed = format!(
            "Local Codex · 3 models. This list does not grant access or confirm quota.{suffix}"
        );
        assert_eq!(c.visible_model_note(), listed.as_str());
        expect_native_note(&c, &listed);
        assert_eq!((c.model_id(), selected(&c.reasoning)), ("local", "xhigh"));

        // A saved local model with a now-unsupported effort still keeps the
        // older warning; the timestamp attests only the list, never the effort.
        let mut selection = profile();
        selection["runtime"] = json!("codex");
        selection["model"] = json!("local");
        selection["reasoning"] = json!("high");
        let mut retained = Choices::loading(&selection);
        retained.apply(&native_status_snapshot());
        assert!(retained.begin_discovery());
        retained.finish_discovery(&reply, "p", 3);
        let warning = format!(
            "This reasoning level was not listed. Choose another or retain the saved value.{suffix}"
        );
        assert_eq!(retained.visible_model_note(), warning.as_str());
        expect_native_note(&retained, &warning);
        assert_eq!((retained.model_id(), selected(&retained.reasoning)), ("local", "high"));
        assert!(retained.reasoning.iter().any(|r| r.id == "high" && r.selected && r.disabled));
    }

    #[test]
    fn local_catalog_timestamp_is_not_reused_for_unconfirmed_or_changed_sources() {
        const LABEL: &str = "Local catalog observed at:";
        let mut c = direct();
        assert!(c.choose("model", "manual"));
        let no_timestamp = |c: &Choices| {
            assert!(!c.visible_model_note().contains(LABEL));
            assert!(!crate::editor_view::model_fields(c).into_string().contains(LABEL));
        };
        no_timestamp(&c);

        let accept = |c: &mut Choices| {
            assert!(c.begin_discovery());
            c.finish_discovery(&local_reply(), "p", 3);
            assert!(c.visible_model_note().contains("1970-01-01 00:00:00.123 UTC"));
            expect_native_note(c, "Local Codex");
        };
        // The saved manual draft is retained; a valid local observation
        // reports on the catalog, not on that unknown saved ID.
        assert!(c.begin_discovery());
        c.finish_discovery(&local_reply(), "p", 3);
        assert!(c.visible_model_note().contains(LABEL));
        assert!(c.choose("model", "local"));

        let mut zero = local_reply();
        zero["localCodex"]["observedAtMs"] = json!(0);
        let mut mixed = local_reply();
        mixed["router"] = json!({"source":"cockpit-tools"});
        for (reply, project, revision) in [
            (local_reply(), "wrong-project", 3),
            (local_reply(), "p", 4),
            (zero, "p", 3),
            (mixed, "p", 3),
            (json!({"projectId":"p","revision":3,"localCodex":{"source":"codex-app-server","status":"empty","observedAtMs":123,"models":[]}}), "p", 3),
            (json!({"projectId":"p","revision":3,"localCodex":{"source":"codex-app-server","status":"signed_out"}}), "p", 3),
            (Value::Null, "p", 3),
        ] {
            accept(&mut c);
            assert!(c.begin_discovery());
            no_timestamp(&c);
            c.finish_discovery(&reply, project, revision);
            assert!(c.local.is_none());
            no_timestamp(&c);
        }
        accept(&mut c);
        let mut out_of_range = local_reply();
        out_of_range["localCodex"]["observedAtMs"] = json!(253_402_300_800_000u64);
        assert!(c.begin_discovery());
        c.finish_discovery(&out_of_range, "p", 3);
        // This display limit does not invalidate accepted model metadata.
        assert!(c.local.is_some() && c.catalog().count() == 3);
        no_timestamp(&c);

        accept(&mut c);
        assert!(c.choose("runtime", "planning"));
        assert!(c.local.is_none());
        no_timestamp(&c);
        assert!(c.choose("runtime", "codex"));
        no_timestamp(&c);
        assert!(c.choose("model", "manual-fresh"));
        no_timestamp(&c);
        assert!(c.begin_discovery());
        c.finish_discovery(&local_reply(), "p", 3);
        assert!(c.visible_model_note().contains(LABEL));
        c.apply(&native_status_snapshot());
        no_timestamp(&c);
        // A late reply cannot revive the retired owner's local observation.
        c.finish_discovery(&local_reply(), "p", 3);
        no_timestamp(&c);
    }

    #[test]
    fn configured_claude_chat_only_is_visible_but_not_a_profile_choice() {
        let mut snapshot = live();
        snapshot["runtimes"][1] =
            json!({"id":"codex","label":"Codex","available":true,"status":"cli_configured"});
        let mut c = direct();
        assert!(c.choose("model", "manual%3Aβ") && c.choose("reasoning", "medium"));
        let tree = selected(&c.worktree).to_owned();
        let label = "Claude · Configured · Direct chat only (profiles unsupported)";
        for available in [false, true] {
            // The new state is not launchable even if a malformed response
            // carries available=true. The existing readiness whitelist stays.
            snapshot["runtimes"][2] =
                json!({"id":"claude","label":"Claude","available":available,"status":"cli_chat_only"});
            c.apply(&snapshot);
            let claude = c.runtime.iter().find(|i| i.id == "claude").unwrap();
            assert!(claude.disabled && !claude.selected);
            assert_eq!(claude.label, label);
            let html = crate::editor_view::launch_fields(&c).into_string();
            let tag = html.split_once("value=\"claude\"").unwrap().1.split('>').next().unwrap();
            assert!(tag.contains(" disabled") && !tag.contains(" checked"));
            assert!(html.contains(label));
            assert!(!c.choose("runtime", "claude"));
            assert!(c.native());
            assert_eq!(selected(&c.runtime), "codex");
            assert_eq!((c.model_id(), selected(&c.reasoning), selected(&c.worktree)),
                       ("manual%3Aβ", "medium", tree.as_str()));

            // Retain a previously saved (now unavailable) exact selection,
            // not an automatic switch to the owner's configured Codex.
            let mut saved = profile();
            saved["runtime"] = json!("claude");
            saved["model"] = json!("saved%3Aβ");
            saved["reasoning"] = json!("deep");
            let mut saved = Choices::loading(&saved);
            saved.apply(&snapshot);
            assert!(saved.runtime.iter().any(|i| i.id == "claude" && i.selected && i.disabled && i.label == label));
            assert!(!saved.choose("runtime", "claude") && !saved.native());
            assert_eq!(selected(&saved.runtime), "claude");
            assert_eq!((saved.model_id(), selected(&saved.reasoning), selected(&saved.worktree)),
                       ("saved%3Aβ", "deep", "none"));
            let html = crate::editor_view::launch_fields(&saved).into_string();
            let tag = html.split_once("value=\"claude\"").unwrap().1.split('>').next().unwrap();
            assert!(tag.contains(" disabled") && tag.contains(" checked"));
            assert!(!html.contains("id=\"discover-local\""));
        }
        for (status, expected) in [("not_detected", "Not detected"),
            ("not_approved", "Not approved"), ("disconnected", "Disconnected")] {
            snapshot["runtimes"][2] =
                json!({"id":"claude","label":"Claude","available":false,"status":status});
            c.apply(&snapshot);
            let claude = c.runtime.iter().find(|i| i.id == "claude").unwrap();
            assert!(claude.disabled);
            assert_eq!(claude.label, format!("Claude · {expected}"));
            assert!(!c.choose("runtime", "claude"));
        }
        // Existing positive approved-transport semantics remain distinct;
        // this does not turn the native chat-only pin into a profile grant.
        snapshot["runtimes"][2] =
            json!({"id":"claude","label":"Claude","available":true,"status":"transport_ready"});
        c.apply(&snapshot);
        let claude = c.runtime.iter().find(|i| i.id == "claude").unwrap();
        assert!(!claude.disabled);
        assert_eq!(claude.label, "Claude");
        assert!(c.choose("runtime", "claude") && !c.native());
    }
}
