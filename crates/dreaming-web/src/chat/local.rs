//! Model metadata is not an execution grant. Only a deliberate click can
//! start a local CLI process. Direct sessions never consume Cockpit IDs.
use super::*;
use crate::choices::LocalCatalog;

#[derive(Default)]
pub(crate) struct Local {
    pub(crate) pending: Option<u32>,
    list: Option<(String, u64, LocalCatalog)>,
    generation: u32,
    notice: Option<&'static str>,
}
impl Local {
    fn manual(&self) -> bool {
        self.pending.is_none() && self.list.is_none() && self.notice.is_none()
    }
    pub(crate) fn error(reason: &'static str) -> Self {
        Self {
            notice: Some(reason),
            ..Self::default()
        }
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn loading(id: u32) -> Self {
        Self {
            pending: Some(id),
            ..Self::default()
        }
    }
}

impl Chat {
    pub(crate) fn direct(&self) -> bool {
        self.open
            && self.selected.is_none()
            && self.route.is_none()
            && self.profile.is_none()
            && self
                .provider()
                .is_some_and(|p| p.provider == "codex" && p.available)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn uses_local_list(&self) -> bool {
        self.direct() && self.local.list.is_some()
    }

    pub(crate) fn invalidate_local(&mut self) -> bool {
        if self.local.list.is_some() || self.local.pending.is_some() {
            self.local = Local::error(
                "Workspace changed. Refresh the workspace before checking local models.",
            );
            return true;
        }
        false
    }

    fn catalog(&self, w: &Workspace) -> Option<&LocalCatalog> {
        self.local
            .list
            .as_ref()
            .filter(|(project, revision, _)| project == &w.project_id && *revision == w.revision)
            .map(|(_, _, catalog)| catalog)
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub(super) fn listed_request(&self, w: &Workspace, t: &Thread) -> bool {
        if t.provider != "codex"
            || self.provider != t.provider
            || self.route.is_some()
            || t.cockpit_pin.is_some()
            || self.provider().is_none_or(|p| !p.available)
        {
            return false;
        }
        self.catalog(w)
            .zip(t.model.as_ref())
            .is_some_and(|(list, model)| {
                list.models.iter().any(|m| {
                    m.id == *model && t.effort.as_ref().is_none_or(|e| m.reasoning.contains(e))
                })
            })
    }
    pub(crate) fn valid_model(&self, w: &Workspace) -> bool {
        if !self.direct() || self.local.manual() {
            return true;
        }
        let Some(catalog) = self.catalog(w) else {
            return false;
        };
        if self.model.is_empty() {
            return self.effort.is_empty();
        }
        catalog.models.iter().any(|m| {
            m.id == self.model && (self.effort.is_empty() || m.reasoning.contains(&self.effort))
        })
    }

    fn effort_step(&self, w: &Workspace) -> Option<(&str, &str, String)> {
        if !self.direct() || self.confirm_provider || self.pending || self.local.pending.is_some() {
            return None;
        }
        let model = self.catalog(w)?.models.iter().find(|m| m.id == self.model)?;
        let levels = &model.reasoning;
        if levels.len() < 2 {
            return None;
        }
        let (current, index) = if self.effort.is_empty() {
            let index = model
                .default_reasoning
                .as_ref()
                .and_then(|level| levels.iter().position(|candidate| candidate == level));
            (
                index.map_or("Default", |i| levels[i].as_str()),
                index.map_or(0, |i| (i + 1) % levels.len()),
            )
        } else {
            let index = levels.iter().position(|level| level == &self.effort)?;
            (self.effort.as_str(), (index + 1) % levels.len())
        };
        let next = levels[index].as_str();
        // Bind the action to the rendered observation and pair. A refresh
        // at the same workspace revision must not reinterpret an old click.
        let rendered = serde_json::json!([self.local.generation, self.model, self.effort, next]);
        Some((current, next, rendered.to_string()))
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn cycle_local_effort(&mut self, w: &Workspace, rendered: &str) -> bool {
        let Some((_, next, binding)) = self.effort_step(w) else {
            return false;
        };
        if binding != rendered {
            return false;
        }
        self.effort = next.to_owned();
        true
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn accept_local(
        &mut self,
        id: u32,
        project: &str,
        revision: u64,
        data: &Value,
    ) -> bool {
        if !self.direct() || self.local.pending != Some(id) {
            return false;
        }
        // Keep the discovery source explicit even if a caller initialized
        // the composer from a pre-existing snapshot without a provider ID.
        self.provider = "codex".into();
        self.local = if let Some(catalog) = LocalCatalog::from_reply(data, project, revision) {
            Local {
                list: Some((project.into(), revision, catalog)),
                generation: id,
                ..Local::default()
            }
        } else if data["projectId"] == project && data["revision"] == revision {
            Local::error(LocalCatalog::notice(&data["localCodex"]))
        } else {
            Local::error("No matching local catalog. Refresh the workspace or enter a model ID.")
        };
        true
    }
}

pub(super) fn fields(chat: &Chat, w: &Workspace) -> Html {
    let direct = chat.direct();
    let manual = !direct || chat.local.manual();
    let loading = chat.local.pending.is_some();
    html! {
        @if manual {
            input #chat-model maxlength="256" aria-label="Model ID" title="Specify a native model ID or leave blank to use the CLI default" value=(chat.model) placeholder="CLI default" autocomplete="off" spellcheck="false";
            select #chat-effort aria-label="Reasoning effort" {
                option value="" { "Default effort" }
                @for level in ["low","medium","high"] { option value=(level) selected[chat.effort==level] { (level) } }
                @if !chat.effort.is_empty() && !matches!(chat.effort.as_str(),"low"|"medium"|"high") {
                    option value=(chat.effort) selected { (chat.effort) }
                }
            }
        } @else if let Some(catalog)=chat.catalog(w) {
            @let selected=catalog.models.iter().find(|m|m.id==chat.model);
            select #chat-model aria-label="Local Codex model" {
                option value="" selected[chat.model.is_empty()] { "CLI default" }
                @if !chat.model.is_empty() && selected.is_none() {
                    option disabled selected { (chat.model) " · Not listed" }
                }
                @for m in &catalog.models {
                    option value=(m.id) selected[m.id==chat.model] {
                        (m.display_name) @if m.display_name!=m.id { " · " (m.id) }
                    }
                }
            }
            select #chat-effort aria-label="Local reasoning effort" {
                option value="" selected[chat.effort.is_empty()] {
                    "Default" @if let Some(level)=selected.and_then(|m|m.default_reasoning.as_ref()) { " · " (level) }
                }
                @if !chat.effort.is_empty() && !selected.is_some_and(|m|m.reasoning.contains(&chat.effort)) {
                    option disabled selected { (chat.effort) " · Not listed" }
                }
                @for level in selected.iter().flat_map(|m|&m.reasoning) {
                    option value=(level) selected[level==&chat.effort] { (level) }
                }
            }
            @if let Some((current, next, binding)) = chat.effort_step(w) {
                @let source = if chat.effort.is_empty() && current != "Default" { "catalog default " } else { "" };
                button #chat-effort-next type="button" data-action="chat.effort-next" data-id=(binding)
                    aria-label=(format!("Next reasoning: {next}. Current: {source}{current}")) {
                    "Next reasoning: " (next)
                }
            } @else if selected.is_some_and(|m| m.reasoning.is_empty()) {
                small { "No reasoning efforts listed." }
            } @else if let Some(model) = selected.filter(|m| m.reasoning.len() == 1) {
                @if chat.effort.is_empty() && model.default_reasoning.is_none() {
                    small { "Only listed effort: " (&model.reasoning[0]) ". Default not reported." }
                } @else {
                    small { "No other listed effort" }
                }
            } @else if chat.model.is_empty() {
                small { "Choose a listed model to cycle reasoning." }
            }
        }
        @if direct {
            button #chat-discover type="button" data-action="chat.discover" disabled[loading || chat.pending]
                title="Launch your configured local Codex CLI to read its model list. Sends no chat message." {
                @if manual { "Local models" } @else if loading { "Checking…" } @else { "Refresh models" }
            }
            @if manual {
                small { "Check local models to cycle reasoning." }
            }
            @if !manual {
                button #chat-manual type="button" data-action="chat.manual" disabled[chat.pending] { "Enter ID" }
            }
        }
    }
}

pub(super) fn note(chat: &Chat, w: &Workspace) -> Html {
    if !chat.direct() || chat.local.manual() {
        return html! {};
    }
    html! {
        small #chat-catalog-note role="status" {
            @if chat.local.pending.is_some() { "Reading models from the local Codex CLI…" }
            @else if let Some(reason)=chat.local.notice { (reason) }
            @else if let Some(catalog)=chat.catalog(w).filter(|_|chat.valid_model(w)) {
                "Local Codex CLI · " (catalog.models.len()) " models listed. Availability is checked on send."
            } @else { "Choose a listed model and effort or switch to Enter ID. No setting was changed automatically." }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listed_chat(levels: &[&str], default: Option<&str>, effort: &str) -> (Chat, Workspace) {
        let w = Workspace {
            project_id: "p".into(),
            revision: 3,
            ..Default::default()
        };
        let mut chat = Chat {
            open: true,
            provider: "codex".into(),
            model: "model".into(),
            effort: effort.into(),
            local: Local::loading(7),
            snapshot: Some(serde_json::from_value(json!({
                "projectId":"p","providers":[{
                    "provider":"codex","detail":"Configured","available":true
                }],"threads":[]
            })).unwrap()),
            ..Default::default()
        };
        let reply = json!({
            "projectId":"p","revision":3,
            "localCodex":{
                "source":"codex-app-server","status":"available","observedAtMs":10,
                "models":[{"id":"model","displayName":"Model","reasoning":levels,
                           "defaultReasoning":default}]
            }
        });
        assert!(chat.accept_local(7, "p", 3, &reply));
        (chat, w)
    }

    #[test]
    fn zero_and_one_without_reported_default_describe_only_listed_efforts() {
        let (chat, w) = listed_chat(&[], None, "");
        let markup = fields(&chat, &w).into_string();
        assert!(markup.contains("<small>No reasoning efforts listed.</small>"));
        assert!(!markup.contains("No other listed effort"));
        assert!(!markup.contains("chat-effort-next"));
        assert!(markup.contains("<option value=\"\" selected>Default</option>"));
        assert!(chat.effort.is_empty() && chat.can_send(&w));

        let (chat, w) = listed_chat(&["high"], None, "");
        let markup = fields(&chat, &w).into_string();
        assert!(markup.contains("<small>Only listed effort: high. Default not reported.</small>"));
        assert!(!markup.contains("No other listed effort"));
        assert!(!markup.contains("chat-effort-next"));
        assert!(markup.contains("<option value=\"\" selected>Default</option>"));
        assert!(markup.contains("<option value=\"high\">high</option>"));
        assert!(chat.effort.is_empty() && chat.can_send(&w));
    }

    #[test]
    fn one_known_default_or_explicit_selection_preserves_existing_label_and_options() {
        let (chat, w) = listed_chat(&["high"], Some("high"), "");
        let markup = fields(&chat, &w).into_string();
        assert!(markup.contains("<small>No other listed effort</small>"));
        assert!(markup.contains("<option value=\"\" selected>Default · high</option>"));
        assert!(!markup.contains("Only listed effort:") && !markup.contains("chat-effort-next"));
        assert!(chat.effort.is_empty() && chat.can_send(&w));

        let (chat, w) = listed_chat(&["high"], None, "high");
        let markup = fields(&chat, &w).into_string();
        assert!(markup.contains("<small>No other listed effort</small>"));
        assert!(markup.contains("<option value=\"high\" selected>high</option>"));
        assert!(!markup.contains("Only listed effort:") && !markup.contains("chat-effort-next"));
        assert_eq!(chat.effort, "high");
        assert!(chat.can_send(&w));

        let (chat, w) = listed_chat(&["high"], None, "low");
        let markup = fields(&chat, &w).into_string();
        assert!(markup.contains("<small>No other listed effort</small>"));
        assert!(markup.contains("<option disabled selected>low · Not listed</option>"));
        assert!(!markup.contains("Only listed effort:") && !markup.contains("chat-effort-next"));
        assert_eq!(chat.effort, "low");
        assert!(!chat.can_send(&w));
    }

    #[test]
    fn larger_and_unverified_catalogs_keep_existing_actions_and_gates() {
        let (chat, w) = listed_chat(&["minimal", "medium", "xhigh"], Some("medium"), "");
        let markup = fields(&chat, &w).into_string();
        assert!(markup.contains("Next reasoning: xhigh. Current: catalog default medium"));
        assert!(
            markup.find("value=\"minimal\"").unwrap()
                < markup.find("value=\"medium\"").unwrap()
                && markup.find("value=\"medium\"").unwrap()
                    < markup.find("value=\"xhigh\"").unwrap()
        );
        assert!(!markup.contains("Only listed effort:"));
        assert!(!markup.contains("No reasoning efforts listed."));
        assert!(chat.effort.is_empty() && chat.can_send(&w));

        let (chat, mut w) = listed_chat(&["high"], None, "");
        w.revision += 1;
        let stale = fields(&chat, &w).into_string();
        assert!(!stale.contains("Only listed effort:"));
        assert!(!stale.contains("No reasoning efforts listed."));
        assert!(!stale.contains("No other listed effort"));
        assert!(!stale.contains("chat-effort-next") && !chat.can_send(&w));

        let (chat, w) = listed_chat(&["high"], Some("low"), "");
        let invalid = fields(&chat, &w).into_string();
        assert!(!invalid.contains("Only listed effort:"));
        assert!(!invalid.contains("No reasoning efforts listed."));
        assert!(!invalid.contains("No other listed effort"));
        assert!(!invalid.contains("chat-effort-next") && !chat.can_send(&w));
    }
}
