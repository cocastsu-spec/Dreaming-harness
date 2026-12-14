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
    PREPARING.get().is_some()
}

fn capture() -> Option<Held> {
    if BUSY.get()
        || insert::pending()
        || element("profile-editor").is_some()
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
    let Some(root) = element("app") else { return };
    let label = match (!preparing()).then(capture).flatten() {
        None => "blocked",
        Some(held) => {
            PREPARING.set(Some(PAIRING.get()));
            let _ = root.set_attribute("inert", "");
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
        }
        release();
    });
}

pub(super) fn listen() -> Result<(), JsValue> {
    for (event, handler) in [
        ("dreaming:provider-preflight", prepare as fn()),
        ("dreaming:provider-cancel", release),
        ("dreaming:provider-committed", committed),
    ] {
        let listener = Closure::wrap(Box::new(handler) as Box<dyn FnMut()>);
        web_sys::window()
            .unwrap_throw()
            .add_event_listener_with_callback(event, listener.as_ref().unchecked_ref())?;
        listener.forget();
    }
    Ok(())
}
