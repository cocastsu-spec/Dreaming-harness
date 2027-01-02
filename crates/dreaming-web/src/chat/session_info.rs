//! Read-only display of fields already visible on an authorized direct chat.
//! The browser owns freshness; do not call this for a cached or mutation reply.
use super::*;

#[path = "session_stats.rs"]
mod session_stats;

pub(crate) fn fields(chat: &Chat, project: &str) -> Option<Html> {
    let selected = chat.selected.as_deref().filter(|id| !id.is_empty())?;
    let snapshot = chat.snapshot.as_ref()?;
    if !chat.open || chat.pending || chat.error.is_some() || snapshot.project_id != project {
        return None;
    }
    let mut candidates = snapshot.threads.iter().filter(|t| t.id == selected);
    let thread = candidates.next()?;
    if candidates.next().is_some()
        || thread.supervisor_for.is_some()
        || thread.cockpit_pin.is_some()
    {
        return None;
    }
    Some(html! {
        dt { "Chat" } dd { bdi { (thread.title) } }
        dt { "Provider" } dd { bdi { (name(&thread.provider)) } }
        dt { "Status" } dd {
            @if thread.stopping { "Stopping…" }
            @else { bdi { (thread.status) } }
        }
        @if thread.provider == "codex" {
            dt { "Access" } dd {
                @match thread.mode.as_str() {
                    "workspace-write" => { "Project edits" }
                    "read-only" => { "Read only" }
                    _ => { "Unknown access" }
                }
            }
        }
        @if let Some(model) = thread.model.as_ref().filter(|m| !m.is_empty()) {
            dt { "Requested model" } dd { bdi { (model) } }
        } @else if thread.provider == "codex" && thread.profile.is_none() {
            // Older histories may omit the request. Neither a current
            // CLI default nor the model reported at startup proves it.
            dt { "Requested model" } dd { "Not recorded" }
        }
        @if let Some(effort) = thread.effort.as_ref().filter(|e| !e.is_empty()) {
            dt { "Requested reasoning" } dd { bdi { (effort) } }
        }
        @if thread.profile.is_none() && matches!(thread.provider.as_str(), "codex" | "claude") {
            @let counts = session_stats::count(&thread.messages);
            dt { "Loaded user messages" } dd { (counts.user_messages) }
            dt { "Loaded assistant entries" } dd { (counts.assistant_entries) }
            dt { "Loaded tool activity rows" } dd { (counts.tool_activity_rows) }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Chat {
        sample_with_model(Some(json!("selected-model")))
    }

    fn sample_with_model(model: Option<Value>) -> Chat {
        let mut snapshot = json!({
            "projectId":"p","providers":[],
            "threads":[{
                "id":"private-id","provider":"codex","title":"Fixture <chat>",
                "turnId":"private-turn","status":"completed","stopping":false,
                "mode":"read-only","effort":"high",
                "startModel":"unselected-model","messages":[{"role":"user","text":"private-content"}]
            }]
        });
        if let Some(model) = model {
            snapshot["threads"][0]["model"] = model;
        }
        Chat {
            open: true,
            selected: Some("private-id".into()),
            snapshot: Some(serde_json::from_value(snapshot).unwrap()),
            ..Default::default()
        }
    }

    #[test]
    fn discloses_only_labeled_existing_fields_as_text() {
        let markup = fields(&sample(), "p").unwrap().into_string();
        for allowed in [
            "Fixture &lt;chat&gt;",
            "Codex",
            "completed",
            "Read only",
            "Requested model",
            "selected-model",
            "Requested reasoning",
            "high",
        ] {
            assert!(markup.contains(allowed), "{allowed}: {markup}");
        }
        for excluded in [
            "private-id",
            "private-turn",
            "private-content",
            "unselected-model",
            "data-action",
            "button",
            "<chat>",
        ] {
            assert!(!markup.contains(excluded), "{excluded}: {markup}");
        }
    }

    #[test]
    fn plain_codex_missing_model_is_explicitly_not_recorded() {
        let requested = fields(&sample(), "p").unwrap().into_string();
        assert!(requested.contains("<dt>Requested model</dt><dd><bdi>selected-model</bdi></dd>"));
        for model in [None, Some(Value::Null), Some(json!(""))] {
            let chat = sample_with_model(model);
            let markup = fields(&chat, "p").unwrap().into_string();
            assert!(markup.contains("<dt>Requested model</dt><dd>Not recorded</dd>"));
            assert!(markup.contains("<dt>Requested reasoning</dt><dd><bdi>high</bdi></dd>"));
            assert!(!markup.contains("unselected-model") && !markup.contains("CLI default"));
            assert!(fields(&chat, "other").is_none());
        }
    }

    #[test]
    fn fallback_model_notice_is_limited_to_plain_codex() {
        let mut chat = sample_with_model(None);
        {
            let thread = &mut chat.snapshot.as_mut().unwrap().threads[0];
            thread.profile = Some(json!({"id":"profile","version":1}));
        }
        let profile = fields(&chat, "p").unwrap().into_string();
        assert!(!profile.contains("Requested model") && !profile.contains("Not recorded"));
        {
            let thread = &mut chat.snapshot.as_mut().unwrap().threads[0];
            thread.profile = None;
            thread.provider = "claude".into();
        }
        let claude = fields(&chat, "p").unwrap().into_string();
        assert!(!claude.contains("Requested model") && !claude.contains("Not recorded"));
        {
            let thread = &mut chat.snapshot.as_mut().unwrap().threads[0];
            thread.model = Some("other-model".into());
        }
        let named = fields(&chat, "p").unwrap().into_string();
        assert!(named.contains("<dt>Requested model</dt><dd><bdi>other-model</bdi></dd>"));
    }

    fn assert_counts(markup: &str, user: usize, assistant: usize, tool: usize) {
        for (label, value) in [
            ("Loaded user messages", user),
            ("Loaded assistant entries", assistant),
            ("Loaded tool activity rows", tool),
        ] {
            assert!(
                markup.contains(&format!("<dt>{label}</dt><dd>{value}</dd>")),
                "{label}: {markup}"
            );
        }
    }

    #[test]
    fn loaded_counts_are_selected_thread_rows_not_contents_or_other_chats() {
        let mut chat = sample();
        {
            let threads = &mut chat.snapshot.as_mut().unwrap().threads;
            threads[0].messages = serde_json::from_value(json!([
                {"role":"user","text":"PRIVATE user"},
                {"role":"user","text":"second"},
                {"role":"assistant","text":"PRIVATE answer"},
                {"role":"tool","text":"Command\nPRIVATE"},
                {"role":"tool","text":"Result\nPRIVATE"},
                {"role":"tool","text":"Diff\nPRIVATE"},
                {"role":"context","text":"PRIVATE"},
                {"role":"system","text":"PRIVATE"},
                {"role":"peer","text":"PRIVATE"},
                {"role":"unknown","text":"PRIVATE"}
            ]))
            .unwrap();
            threads.push(serde_json::from_value(json!({
                "id":"other-id","provider":"claude","title":"Other title",
                "turnId":"other-turn","status":"completed","stopping":false,
                "messages":[{"role":"assistant","text":"PRIVATE other"}]
            })).unwrap());
        }
        let first = fields(&chat, "p").unwrap().into_string();
        assert_counts(&first, 2, 1, 3);
        assert!(!first.contains("PRIVATE") && !first.contains("Other title"));
        assert!(fields(&chat, "other").is_none());

        chat.selected = Some("other-id".into());
        let second = fields(&chat, "p").unwrap().into_string();
        assert_counts(&second, 0, 1, 0);
        assert!(!second.contains("PRIVATE") && !second.contains("Fixture"));

        chat.snapshot.as_mut().unwrap().threads[1].messages.clear();
        assert_counts(&fields(&chat, "p").unwrap().into_string(), 0, 0, 0);
    }

    #[test]
    fn counts_are_only_for_ordinary_non_profile_codex_or_claude() {
        let mut chat = sample_with_model(None);
        let plain = fields(&chat, "p").unwrap().into_string();
        assert_counts(&plain, 1, 0, 0);
        assert!(plain.contains("<dt>Requested model</dt><dd>Not recorded</dd>"));
        {
            let thread = &mut chat.snapshot.as_mut().unwrap().threads[0];
            thread.profile = Some(json!({"id":"profile","version":1}));
            thread.model = Some("profile-model".into());
        }
        let profile = fields(&chat, "p").unwrap().into_string();
        assert!(!profile.contains("Loaded "));
        assert!(profile.contains("<dt>Requested model</dt><dd><bdi>profile-model</bdi></dd>"));

        let thread = &mut chat.snapshot.as_mut().unwrap().threads[0];
        thread.profile = None;
        thread.provider = "unknown".into();
        let unknown = fields(&chat, "p").unwrap().into_string();
        assert!(!unknown.contains("Loaded "));
    }

    #[test]
    fn loaded_counts_follow_restored_prefix_and_coalesced_assistant_rows() {
        fn frame(reused: bool, new_entry: bool) -> Snapshot {
            let mut rows = Vec::new();
            if !reused {
                rows.extend([
                    json!({"role":"user","text":"PRIVATE prompt"}),
                    json!({"role":"tool","text":"Command\nPRIVATE"}),
                    json!({"role":"tool","text":"Result\nPRIVATE"}),
                    json!({"role":"context","text":"PRIVATE context"}),
                ]);
            }
            rows.push(json!({"role":"assistant","text":
                if reused || new_entry { "partial answer extended" } else { "partial" }}));
            if new_entry {
                rows.push(json!({"role":"tool","text":"Output\nPRIVATE"}));
                rows.push(json!({"role":"assistant","text":"another partial answer"}));
            }
            serde_json::from_value(json!({
                "projectId":"p","providers":[],
                "messagePrefix":{
                    "id":format!("sha256:{}", if new_entry { "b".repeat(64) } else { "a".repeat(64) }),
                    "counts":[if new_entry { 6 } else { 4 }],
                    "reused":reused
                },
                "threads":[{
                    "id":"thread","provider":"codex","title":"Fixture",
                    "turnId":"turn","status":"running","stopping":false,
                    "messages":rows
                }]
            }))
            .unwrap()
        }

        let mut full = frame(false, false);
        assert!(full.restore_prefix(None));
        let mut chat = Chat {
            open: true,
            selected: Some("thread".into()),
            snapshot: Some(full),
            ..Default::default()
        };
        assert_counts(&fields(&chat, "p").unwrap().into_string(), 1, 1, 2);

        let mut compact = frame(true, false);
        assert!(compact.restore_prefix(chat.snapshot.as_ref()));
        chat.snapshot = Some(compact);
        assert_counts(&fields(&chat, "p").unwrap().into_string(), 1, 1, 2);

        let mut wrong_scope = frame(true, false);
        wrong_scope.project_id = "another".into();
        assert!(!wrong_scope.restore_prefix(chat.snapshot.as_ref()));

        let mut new_row = frame(false, true);
        assert!(new_row.restore_prefix(None));
        chat.snapshot = Some(new_row);
        assert_counts(&fields(&chat, "p").unwrap().into_string(), 1, 2, 3);
    }

    #[test]
    fn rejects_unbound_or_ambiguous_sessions_even_when_a_direct_twin_exists() {
        let mut chat = sample();
        assert!(fields(&chat, "other").is_none());
        chat.error = Some("failed".into());
        assert!(fields(&chat, "p").is_none());
        chat.error = None;
        chat.pending = true;
        assert!(fields(&chat, "p").is_none());
        chat.pending = false;
        let threads = &mut chat.snapshot.as_mut().unwrap().threads;
        threads[0].cockpit_pin = Some(json!({}));
        assert!(fields(&chat, "p").is_none());
        let threads = &mut chat.snapshot.as_mut().unwrap().threads;
        threads[0].cockpit_pin = None;
        threads.push(
            serde_json::from_value(json!({
                "id":"private-id","provider":"codex","title":"Ambiguous","supervisorFor":"ignored",
                "turnId":"other-turn","status":"completed","stopping":false,"messages":[]
            }))
            .unwrap(),
        );
        assert!(fields(&chat, "p").is_none());
        chat.open = false;
        assert!(fields(&chat, "p").is_none());
    }
}
