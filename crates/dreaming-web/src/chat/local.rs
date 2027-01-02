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
    // Exact accepted native observation, not a provider/launch grant.
    // Keep private discovery internals out of DOM attributes and never
    // reconstruct a catalog from the selected option's label.
    pub(crate) fn local_finder_catalog(&self, w: &Workspace) -> Option<(u32, &LocalCatalog)> {
        if !self.direct() || self.provider != "codex" || !self.direct_provider_available(w, "codex")
            || !self.access_valid(w) || self.confirm_provider || self.pending
            || self.error.is_some() || self.retry.is_some() || self.relay_retry.is_some()
            || self.local.pending.is_some() || self.local.notice.is_some() || self.held_new()
            || self.stop_uncertain() || self.pending_feedback().is_some()
        {
            return None;
        }
        Some((self.local.generation, self.catalog(w)?))
    }

    // Same model is a true no-op, *before* any repaint or housekeeping.
    // A different exact current catalog row uses the existing local model
    // transition: set only model and clear effort for explicit reselection.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn choose_local_finder(
        &mut self, w: &Workspace, generation: u32, observed: &LocalCatalog, id: &str,
    ) -> Option<bool> {
        let (current, catalog) = self.local_finder_catalog(w)?;
        if current != generation || catalog != observed
            || catalog.models.iter().filter(|row| row.id == id).take(2).count() != 1
        {
            return None;
        }
        if self.model == id { return Some(false); }
        self.model = id.to_owned();
        self.effort.clear();
        Some(true)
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
        @if chat.local_finder_catalog(w).is_some() {
            // This is a sibling after the existing Send form, not its field.
            // It does not use the generic action/submit/change dispatcher.
            details #chat-model-finder {
                summary #chat-model-finder-title { "Find and compare local models" }
                label for="chat-model-finder-query" { "Search model ID, name or reasoning effort" }
                input #chat-model-finder-query type="search" autocomplete="off" spellcheck="false"
                    aria-describedby="chat-model-finder-status" disabled;
                small #chat-model-finder-status role="status" { "Open to browse the last accepted local catalog." }
                div #chat-model-finder-results {}
                nav aria-label="Local model search pages" {
                    button #chat-model-finder-previous type="button" disabled { "Previous models" }
                    button #chat-model-finder-next type="button" disabled { "Next models" }
                }
            }
        }
    }
}

// The new leaf's pure matcher tests also run in the existing native web
// suite; its DOM controller is WASM-only. No second production module.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "../browser/chatting/model_finder.rs"]
mod finder_native_tests;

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

    #[test]
    fn local_finder_same_id_preserves_effort_and_all_chat_draft_settings() {
        let (mut c,w)=listed_chat(&["low","high"],Some("low"),"high");
        c.drafts.insert(None,"Tiếng Việt 🦀".into());
        c.review_settings=true;
        let (generation,catalog)=c.local_finder_catalog(&w).unwrap();
        let catalog=catalog.clone();
        let old=c.drafts.clone();
        assert_eq!(c.choose_local_finder(&w,generation,&catalog,"model"),Some(false));
        assert_eq!(c.model,"model");assert_eq!(c.effort,"high");
        assert_eq!(c.drafts,old);assert!(c.review_settings);
        assert!(c.selected.is_none()&&c.route.is_none()&&c.profile.is_none());
    }

    #[test]
    fn local_finder_requires_exact_generation_and_distinct_canonical_choice() {
        let (mut c,w)=listed_chat(&["low","high"],Some("low"),"high");
        let (old_generation,old_catalog)=c.local_finder_catalog(&w).unwrap();
        let old_catalog=old_catalog.clone();
        c.local=Local::loading(old_generation+1);
        let reply=json!({"projectId":"p","revision":3,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":10,
            "models":[{"id":"model","displayName":"Same label","reasoning":["low","high"],"defaultReasoning":"low"},
                {"id":"other","displayName":"Same label","reasoning":["medium"],"defaultReasoning":"medium"}]
        }});
        assert!(c.accept_local(old_generation+1,"p",3,&reply));
        c.drafts.insert(None,"keep".into());c.review_settings=true;
        let (generation,observed)=c.local_finder_catalog(&w).unwrap();let observed=observed.clone();
        assert_eq!(c.choose_local_finder(&w,old_generation,&old_catalog,"other"),None);
        assert_eq!(c.choose_local_finder(&w,generation,&observed,"Same label"),None);
        assert_eq!(c.choose_local_finder(&w,generation,&observed,"OTHER"),None);
        assert_eq!(c.effort,"high");assert_eq!(c.model,"model");
        assert_eq!(c.choose_local_finder(&w,generation,&observed,"other"),Some(true));
        assert_eq!(c.model,"other");assert!(c.effort.is_empty());
        assert_eq!(c.drafts.get(&None).map(String::as_str),Some("keep"));assert!(c.review_settings);
        c.confirm_provider=true;assert!(c.local_finder_catalog(&w).is_none());
        assert_eq!(c.choose_local_finder(&w,generation,&observed,"model"),None);
    }

    #[test]
    fn local_finder_markup_follows_send_form_and_keeps_existing_model_controls() {
        let (mut c,w)=listed_chat(&["low","high"],Some("low"),"high");
        c.model="retained-unlisted".into();
        let controls=super::super::controls(&c,&w).into_string();
        let close=controls.find("</form>").unwrap();let finder=controls.find("id=\"chat-model-finder\"").unwrap();
        assert!(close<finder);
        let fields=fields(&c,&w).into_string();
        for old in ["id=\"chat-model\"","CLI default","Enter ID","Refresh models","Not listed"] {
            assert!(fields.contains(old),"{old}");
        }
        let markup=note(&c,&w).into_string();
        assert!(markup.contains("Find and compare local models")&&markup.contains("type=\"button\""));
        assert!(!markup.contains("data-action=")&&!markup.contains(" name=")&&!markup.contains(" form="));
        c.local=Local::error("unavailable");
        assert!(!note(&c,&w).into_string().contains("chat-model-finder"));
    }
}
