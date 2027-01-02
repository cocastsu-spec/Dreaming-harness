//! Authenticated revision hints only. EventSource owns network retry and
//! Last-Event-ID. Do not rebuild inputs or apply event data as a Workspace.
use super::*;
use web_sys::{EventSource, MessageEvent};

thread_local! {
    static WATCH: RefCell<Option<Watch>> = const {RefCell::new(None)};
}

struct Watch {
    project: String,
    source: EventSource,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _status: Closure<dyn FnMut(Event)>,
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.source.set_onmessage(None);
        self.source.set_onopen(None);
        self.source.set_onerror(None);
        self.source.close();
    }
}
fn current(source: &EventSource) -> bool {
    WATCH.with_borrow(|w| w.as_ref().is_some_and(|watch| watch.source == *source))
}

// A terminal EventSource error hides its HTTP status. Check access once;
// never turn this probe into a readback, polling loop, or implicit retry.
async fn check_access(source: EventSource) {
    let Ok(response) = fetch("/api/v1/workspace", None).await else {
        return;
    };
    let status = response.status();
    if matches!(status, 401 | 403) && current(&source) {
        SEQUENCE.set(SEQUENCE.get().wrapping_add(1));
        BUSY.set(false);
        SESSION.with_borrow_mut(|s| s.deny_access("refresh", status));
        draw();
    }
}

fn watch(project: String) -> Option<Watch> {
    let origin = web_sys::window()?.location().origin().ok()?;
    let source = EventSource::new("/api/v1/events").ok()?;
    let id = project.clone();
    let active = source.clone();
    let message = Closure::wrap(Box::new(move |event: MessageEvent| {
        if event.origin() != origin || !current(&active) {
            return;
        }
        let Some(text) = event.data().as_string() else {
            return;
        };
        if text == "chat" {
            chatting::invalidated();
            return;
        }
        if SESSION.with_borrow_mut(|s| s.hint(&id, &event.last_event_id(), &text)) {
            chatting::session_info::retire();
            worktrees::workspace_changed();
            render_status();
            update_start_info();
            // Native execution changes the selected Mission asynchronously. Refresh
            // only its visible readback. Never replace an open editor or draft.
            if !BUSY.get()
                && !worktrees::modal()
                && element("profile-editor").is_none()
                && element("mission-search").is_none()
                && SESSION.with_borrow(|s| {
                    s.mission().is_some_and(|m| m.execution.is_some()) && !s.nav && !s.inspect
                })
            {
                submit("refresh".into(), None);
            }
        }
    }) as Box<dyn FnMut(MessageEvent)>);
    let conn = source.clone();
    let status = Closure::wrap(Box::new(move |_: Event| {
        if !current(&conn) {
            return;
        }
        render_status();
        if conn.ready_state() == EventSource::OPEN {
            // Covers a start/finish between the initial GET and subscribe,
            // including an idle tab that missed the entire turn offline.
            chatting::invalidated();
        } else {
            chatting::session_info::retire();
            if conn.ready_state() == EventSource::CLOSED {
                spawn_local(check_access(conn.clone()));
            }
        }
    }) as Box<dyn FnMut(Event)>);
    source.set_onmessage(Some(message.as_ref().unchecked_ref()));
    source.set_onopen(Some(status.as_ref().unchecked_ref()));
    source.set_onerror(Some(status.as_ref().unchecked_ref()));
    Some(Watch {
        project,
        source,
        _message: message,
        _status: status,
    })
}

fn render_status() {
    let Some(row) = element("updates") else {
        return;
    };
    let pending = SESSION.with_borrow(|s| s.pending_revision);
    let state = WATCH.with_borrow(|w| {
        w.as_ref()
            .map_or(EventSource::CLOSED, |c| c.source.ready_state())
    });
    let (connection, notice) = match state {
        EventSource::OPEN => ("connected", None),
        EventSource::CONNECTING => ("connecting", Some("Connecting to updates…")),
        _ => (
            "disconnected",
            Some("Updates paused. Refresh to reconnect."),
        ),
    };
    let _ = row.set_attribute("data-channel", connection);
    if let Some(revision) = pending {
        if !row.has_attribute("data-pending") {
            row.set_inner_html(r#"<span class="warning">Workspace changed.</span> <button type="button" data-action="refresh">Refresh</button>"#);
        }
        let _ = row.set_attribute("data-pending", &revision.to_string());
    } else {
        let _ = row.remove_attribute("data-pending");
        row.set_text_content(notice);
    }
}

pub(super) fn sync(retry: bool) {
    // The single-window embedded host has no external writers or SSE route.
    if SESSION.with_borrow(|s| s.desktop) {
        return;
    }
    let project = SESSION.with_borrow(|s| {
        s.data
            .as_ref()
            .filter(|_| s.paired)
            .map(|w| w.project_id.clone())
    });
    WATCH.with_borrow_mut(|active| match project {
        None => *active = None,
        Some(id)
            if active.as_ref().is_none_or(|w| {
                w.project != id || (retry && w.source.ready_state() == EventSource::CLOSED)
            }) =>
        {
            *active = watch(id);
        }
        _ => {}
    });
    render_status();
}
