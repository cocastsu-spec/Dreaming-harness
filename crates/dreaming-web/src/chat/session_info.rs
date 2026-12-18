//! Read-only display of fields already visible on an authorized direct chat.
//! The browser owns freshness; do not call this for a cached or mutation reply.
use super::*;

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
        }
        @if let Some(effort) = thread.effort.as_ref().filter(|e| !e.is_empty()) {
            dt { "Requested reasoning" } dd { bdi { (effort) } }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Chat {
        Chat {
            open: true,
            selected: Some("private-id".into()),
            snapshot: Some(serde_json::from_value(json!({
                "projectId":"p","providers":[],
                "threads":[{
                    "id":"private-id","provider":"codex","title":"Fixture <chat>",
                    "turnId":"private-turn","status":"completed","stopping":false,
                    "mode":"read-only","model":"selected-model","effort":"high",
                    "startModel":"unselected-model","messages":[{"role":"user","text":"private-content"}]
                }]
            })).unwrap()),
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
