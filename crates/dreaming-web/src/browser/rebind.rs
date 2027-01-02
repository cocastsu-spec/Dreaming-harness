//! No IPC payload. The trusted desktop menu can ask the current view to
//! prepare, cancel, or read back the same project. The preflight returns a
//! fixed category only, never a prompt or identifier. This cannot configure a
//! provider: even a synthetic event may initiate only two guarded GETs.
use super::*;
use chat::held::Held;

thread_local! {
    static PREPARING: Cell<Option<u32>> = const { Cell::new(None) };
}

pub(super) fn preparing() -> bool {
    PREPARING.get().is_some() || SWITCHING.get()
}

// Top-layer dialogs escape inert ancestors. Require the owner to close or
// finish the preview before a native menu can prepare a replacement host.
fn modal_editor_open() -> bool {
    element("profile-editor").is_some()
        || element("thread-quote-dialog").is_some()
        || element("thread-name-dialog").is_some()
        || element("fork-draft-dialog").is_some()
        || worktrees::modal()
}

fn capture() -> Option<Held> {
    if BUSY.get()
        || SESSION.with_borrow(|s| s.mission_budget.dirty())
        || insert::pending()
        || modal_editor_open()
        || (input_text("objective").is_none() && mission_draft::unsent())
        || ["question", "objective"]
            .into_iter()
            .any(|id| input_text(id).is_some_and(|el| !el.value().is_empty()))
    {
        return None;
    }
    SESSION.with_borrow(|s| {
        if input_text("message").is_some_and(|el| {
            s.chat
                .drafts
                .get(&s.chat.selected)
                .map(String::as_str)
                .unwrap_or_default()
                != el.value()
        }) {
            return None;
        }
        Held::capture(s)
    })
}

fn prepare() {
    if workspace::notes_rebind_blocked() {
        if let Some(root) = element("app") {
            let _ = root.set_attribute("data-provider-change", "blocked");
        }
        return;
    }
    // A native picker supersedes navigation. A modal escapes an inert root.
    settings::close();
    workspace::close();
    let Some(root) = element("app") else { return };
    let label = match (!preparing()).then(capture).flatten() {
        None => "blocked",
        Some(held) => {
            PREPARING.set(Some(PAIRING.get()));
            palette::loaded_rebind();
            mission_handoff::retire();
            task_review_setup_retire();
            let _ = root.set_attribute("inert", "");
            task_prerequisites::retire();
            if held.empty() {
                "eligible"
            } else {
                "draft"
            }
        }
    };
    let _ = root.set_attribute("data-provider-change", label);
}

fn release() {
    if PREPARING.take().is_none() {
        return;
    }
    if let Some(root) = element("app") {
        let _ = root.remove_attribute("data-provider-change");
        let _ = root.remove_attribute("inert");
        mission_handoff::enable_closed();
    }
}

fn committed() {
    let Some(pairing) = PREPARING.get() else {
        return;
    };
    let captured = (PAIRING.get() == pairing).then(capture).flatten();
    // Detach every old observer, draft, command, capability and conversation
    // *before* reading the replacement host. Do not keep a writable composer
    // while the WebView is still showing a superseded provider.
    SEQUENCE.set(SEQUENCE.get().wrapping_add(1));
    SESSION.replace(Session {
        desktop: true,
        ..Default::default()
    });
    draw();
    let read_pairing = PAIRING.get();
    let sequence = SEQUENCE.get();
    spawn_local(async move {
        let refreshed = async {
            let held = captured?;
            let workspace = readback("refresh", None).await.ok()?;
            if PAIRING.get() != read_pairing || !held.same_workspace(&workspace) {
                return None;
            }
            let snapshot = chatting::exchange("/api/v1/chat", None).await.ok()?;
            Some((held, workspace, snapshot))
        }
        .await;
        if PAIRING.get() == read_pairing && SEQUENCE.get() == sequence && preparing() {
            let restored = refreshed.is_some_and(|(held, w, next)| {
                SESSION.with_borrow_mut(|s| held.restore(s, w, next))
            });
            if !restored {
                SESSION.with_borrow_mut(|s| s.deny_access("refresh", 403));
            }
            draw();
            if restored {
                chatting::session_info::rebound();
            }
        }
        release();
    });
}

pub(super) fn listen() -> Result<(), JsValue> {
    for (event, handler) in [
        ("dreaming:provider-preflight", prepare as fn()),
        ("dreaming:provider-cancel", release),
        ("dreaming:provider-committed", committed),
        ("dreaming:project-preflight", before_switch),
        ("dreaming:project-cancel", cancel_switch),
    ] {
        let listener = Closure::wrap(Box::new(handler) as Box<dyn FnMut()>);
        web_sys::window()
            .unwrap_throw()
            .add_event_listener_with_callback(event, listener.as_ref().unchecked_ref())?;
        listener.forget();
    }
    Ok(())
}

// Project switches never carry drafts into a different project. The native
// owner gets one warning category; no text, digest or destination is supplied.
thread_local! {
    static SWITCHING: Cell<bool> = const { Cell::new(false) };
}
fn before_switch() {
    if workspace::notes_rebind_blocked() {
        if let Some(root) = element("app") {
            let _ = root.set_attribute("data-project-change", "blocked");
        }
        return;
    }
    // A native picker supersedes navigation. A modal escapes an inert root.
    settings::close();
    workspace::close();
    let Some(root) = element("app") else { return };
    let _ = root.set_attribute("data-project-change", "blocked");
    if preparing()
        || BUSY.get()
        || insert::pending()
        || STOPS.with_borrow(|s| !s.0.is_empty())
        || modal_editor_open()
        || SESSION.with_borrow(|s| {
            s.chat.pending
                || s.chat.local.pending.is_some()
                || s.chat
                    .threads()
                    .iter()
                    .any(|t| t.active() || t.stopping || t.approval.is_some())
        })
    {
        return;
    }
    let Ok(areas) = root.query_selector_all("textarea") else {
        return;
    };
    let visible = (0..areas.length()).any(|i| {
        areas
            .item(i)
            .and_then(|item| item.dyn_into::<HtmlTextAreaElement>().ok())
            .is_none_or(|field| !field.value().is_empty())
    });
    let unsent = visible
        || (input_text("objective").is_none() && mission_draft::unsent())
        || SESSION.with_borrow(|s| {
            s.mission_budget.dirty()
                || !s.chat.held.empty()
                || s.chat.drafts.values().any(|draft| !draft.is_empty())
                || s.chat.retry.is_some()
                || s.chat.relay_retry.is_some()
        });
    palette::loaded_rebind();
    if root.set_attribute("inert", "").is_ok() {
        SWITCHING.set(true);
        mission_handoff::retire();
        task_review_setup_retire();
        task_prerequisites::retire();
        let _ = root.set_attribute(
            "data-project-change",
            if unsent { "draft" } else { "eligible" },
        );
    }
}

fn cancel_switch() {
    let Some(root) = element("app") else { return };
    let _ = root.remove_attribute("data-project-change");
    if SWITCHING.take() {
        let _ = root.remove_attribute("inert");
        mission_handoff::enable_closed();
    }
}
