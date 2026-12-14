//! Chat readbacks have their own sequence. A delayed poll may never replace a
//! newer approval or draft and chat traffic must not serialize Mission Stop.
use super::*;

thread_local! {
    static REQUEST: Cell<u32> = const { Cell::new(0) };
    static LOADING: Cell<bool> = const { Cell::new(false) };
    static DIRTY: Cell<bool> = const { Cell::new(false) };
    static TIMER: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn sync() {
    if !SESSION.with_borrow(|s| s.paired) {
        REQUEST.set(REQUEST.get().wrapping_add(1));
        LOADING.set(false);
        DIRTY.set(false);
    } else if SESSION.with_borrow(|s| s.chat.snapshot.is_none() && s.chat.error.is_none()) {
        request("chat.refresh");
    }
}

// The stream is an invalidation, not authority. Read only after the
// subscription opens, then collapse hints arriving during a command or
// snapshot into one trailing read. Never replay a command or clear its error.
pub(super) fn invalidated() {
    if !SESSION.with_borrow(|s| s.paired && !s.desktop && s.chat.error.is_none()) {
        return;
    }
    if LOADING.get() {
        DIRTY.set(true);
    } else {
        request("chat.refresh");
    }
}

fn schedule() {
    if !SESSION.with_borrow(|s| s.chat.threads().iter().any(chat::Thread::active))
        || TIMER.replace(true)
    {
        return;
    }
    let tick = Closure::once_into_js(|| {
        TIMER.set(false);
        if SESSION.with_borrow(|s| s.paired && s.chat.threads().iter().any(chat::Thread::active)) {
            request("chat.refresh");
        }
    });
    let _ = web_sys::window()
        .unwrap_throw()
        .set_timeout_with_callback_and_timeout_and_arguments_0(tick.unchecked_ref(), 300);
}

pub(super) fn action(name: &str, id: Option<String>) {
    if SESSION.with_borrow(|s| s.desktop) {
        return;
    }
    match name {
        "chat.new" | "chat.open" => {
            SESSION.with_borrow_mut(|s| {
                s.chat.open = true;
                s.chat.selected = id;
                s.selected = None;
                s.supervisor_mission = None;
                s.nav = false;
                s.menu = false;
                if overlays_main() {
                    s.inspect = false;
                }
            });
            if let Some(e) = input_text("question") {
                e.set_value("");
            }
            draw();
            bottom();
            focus(if element("message").is_some() {
                "message"
            } else {
                "feed"
            });
            request("chat.refresh");
        }
        _ => request(name),
    }
}

fn bottom() {
    if let Some(feed) = element("feed") {
        feed.set_scroll_top(feed.scroll_height());
    }
}

pub(super) fn input(target: &Element) {
    if target.id() == "message" {
        let Some(e) = target.dyn_ref::<HtmlTextAreaElement>() else {
            return;
        };
        SESSION.with_borrow_mut(|s| {
            s.chat.drafts.insert(s.chat.selected.clone(), e.value());
        });
    } else if target.id() == "chat-model" {
        if let Some(e) = target.dyn_ref::<HtmlInputElement>() {
            SESSION.with_borrow_mut(|s| s.chat.model = e.value());
        }
    }
}
pub(super) fn change(target: &Element) {
    let Some(el) = target.dyn_ref::<HtmlSelectElement>() else {
        return;
    };
    match el.id().as_str() {
        "chat-provider" => {
            SESSION.with_borrow_mut(|s| {
                s.chat.route = if el.value() == "cockpit" {
                    s.data
                        .as_ref()
                        .and_then(|w| w.router.as_ref())
                        .and_then(|r| r["instanceId"].as_str())
                        .map(str::to_owned)
                } else {
                    None
                };
                s.chat.provider = if el.value() == "cockpit" {
                    "codex".into()
                } else {
                    el.value()
                };
                s.chat.model.clear();
                s.chat.effort.clear();
            });
            render_controls();
            focus("chat-provider");
        }
        "chat-model" => {
            SESSION.with_borrow_mut(|s| {
                s.chat.model = el.value();
                s.chat.effort.clear();
            });
            render_controls();
            focus("chat-model");
        }
        "chat-effort" => {
            SESSION.with_borrow_mut(|s| s.chat.effort = el.value());
            if SESSION.with_borrow(|s| s.chat.route.is_some()) {
                render_controls();
                focus("chat-effort");
            }
        }
        _ => {}
    }
}

pub(super) fn render_controls() {
    if let Some(node) = element("chat-controls") {
        SESSION.with_borrow(|s| {
            if let Some(w) = &s.data {
                node.set_inner_html(&chat::controls(&s.chat, w).into_string());
            }
        });
    }
}

fn error(message: Option<&str>) {
    if let Some(node) = element("chat-error") {
        node.set_text_content(message);
        if message.is_some() {
            let _ = node.insert_adjacent_html(
                "beforeend",
                r#" <button data-action="chat.refresh">Refresh chats</button>"#,
            );
        }
    }
}

async fn exchange(path: &str, body: Option<String>) -> Result<chat::Snapshot, (u16, String)> {
    let unconfirmed = || {
        (
            0,
            "No confirmation. Refresh chats before resending. The same draft keeps its request ID."
                .into(),
        )
    };
    let deadline = ReadbackDeadline::arm().map_err(|_| unconfirmed())?;
    let r = send(path, body, Some(&deadline))
        .await
        .map_err(|_| unconfirmed())?;
    let status = r.status();
    let text = JsFuture::from(r.text().map_err(|_| unconfirmed())?)
        .await
        .map_err(|_| unconfirmed())?
        .as_string()
        .ok_or_else(unconfirmed)?;
    if !r.ok() {
        let message = match status {
            409 => "The turn changed. Refresh chats to see the current session.".to_owned(),
            422 => serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "This provider request was rejected.".into()),
            _ => format!("Chat unavailable (HTTP {status})."),
        };
        return Err((status, message));
    }
    serde_json::from_str(&text).map_err(|_| unconfirmed())
}

pub(super) fn request(action: &str) {
    let refresh = action == "chat.refresh";
    let relay_action = action.starts_with("relay.");
    let configure = matches!(action, "relay.configure" | "relay.disable");
    let relay_scope = element("relay").and_then(|el| el.get_attribute("data-source"));
    if refresh && LOADING.get() {
        return;
    }
    let prompt = input_text("message").map(|e| e.value()).unwrap_or_default();
    let Some((project, selection, body)) = SESSION.with_borrow_mut(|s| {
        let w = s.data.as_ref()?;
        if action == "chat.send" && !chat::route_valid(&s.chat, w) {
            return None;
        }
        let project = &w.project_id;
        if s.desktop || !s.paired || s.chat.pending {
            return None;
        }
        let body = if refresh {
            None
        } else {
            let uuid = web_sys::window()?.crypto().ok()?.random_uuid();
            let body = if relay_action {
                let mut body = relay_dom::command(s, action)?;
                let mut prior = s.chat.relay_retry.clone().unwrap_or_default();
                let old_id = prior
                    .as_object_mut()
                    .and_then(|obj| obj.remove("requestId"));
                body["requestId"] = if prior == body { old_id? } else { json!(uuid) };
                s.chat.relay_retry = Some(body.clone());
                body
            } else {
                s.chat.command(project, action, &prompt, &uuid)?
            };
            s.chat.pending = true;
            Some(body.to_string())
        };
        Some((project.clone(), s.chat.selected.clone(), body))
    }) else {
        return;
    };
    let path = match action {
        "relay.configure" | "relay.disable" => "/api/v1/supervisor/configure",
        "relay.ask" => "/api/v1/supervisor/send",
        "relay.peer" | "relay.advice" => "/api/v1/messages/send",
        "chat.send" => "/api/v1/chat/send",
        "chat.allow" | "chat.decline" => "/api/v1/chat/approval",
        "chat.interrupt" => "/api/v1/chat/interrupt",
        _ => "/api/v1/chat",
    };
    let sending = action == "chat.send";
    if relay_action {
        if let Some(el) = element("relay-error") {
            el.set_text_content(Some("Waiting for confirmation…"));
        }
    } else if !refresh {
        render_controls();
        error(Some(if sending {
            "Sending…"
        } else {
            "Waiting for the provider…"
        }));
    }
    let action = action.to_owned();
    let sequence = REQUEST.get().wrapping_add(1);
    REQUEST.set(sequence);
    LOADING.set(true);
    let pairing = PAIRING.get();
    spawn_local(async move {
        let reply = exchange(path, body).await;
        if let Err((status @ (401 | 403), _)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if REQUEST.get() != sequence || PAIRING.get() != pairing {
            return;
        }
        LOADING.set(false);
        let mut changed = false;
        let mut replace = false;
        let mut relay_changed = relay_action;
        let mut controls = !refresh && !relay_action;
        let mut rail = false;
        SESSION.with_borrow_mut(|s| {
            let c = &mut s.chat;
            c.pending = false;
            let snapshot = match reply {
                Ok(data) if data.project_id == project => data,
                Err((_, reason)) => {
                    c.error = Some(reason);
                    return;
                }
                _ => {
                    c.error = Some(
                        "Chat history belongs to another project. Reload to reconnect.".into(),
                    );
                    return;
                }
            };
            c.error = None;
            if relay_action {
                c.relay_retry = None;
            }
            if sending {
                c.retry = None;
                if c.drafts.get(&selection) == Some(&prompt) {
                    c.drafts.remove(&selection);
                }
                if c.open && c.selected == selection {
                    let target = snapshot
                        .selected_thread_id
                        .clone()
                        .or_else(|| selection.clone())
                        .or_else(|| snapshot.threads.first().map(|t| t.id.clone()));
                    if c.selected != target {
                        c.selected = target;
                        replace = true;
                    }
                }
            }
            relay_changed |= c.snapshot.as_ref() != Some(&snapshot);
            let old = c.snapshot.replace(snapshot);
            let prev = old.as_ref().and_then(|v| {
                v.threads
                    .iter()
                    .find(|t| Some(&t.id) == c.selected.as_ref())
            });
            let now = c.thread();
            let signature = |t: &chat::Thread| {
                (
                    t.id.clone(),
                    t.status.clone(),
                    t.stopping,
                    t.approval.as_ref().map(|x| x.id.clone()),
                )
            };
            controls |= prev.map(signature) != now.map(signature)
                || old.as_ref().map(|v| &v.providers) != c.snapshot.as_ref().map(|v| &v.providers);
            changed = prev != now;
            rail = old.as_ref().is_none_or(|d| {
                !d.threads
                    .iter()
                    .map(signature)
                    .eq(c.threads().iter().map(signature))
            });
        });
        if rail {
            if let Some(node) = element("chat-list") {
                SESSION.with_borrow(|s| node.set_inner_html(&chat::rail(&s.chat).into_string()));
            }
        }
        let mut follow_tail = false;
        if replace {
            if let Some(node) = element("conversation") {
                SESSION.with_borrow(|s| {
                    if let Some(w) = &s.data {
                        node.set_inner_html(&chat::conversation(s, w).into_string());
                    }
                    if let Some(title) = element("mission-title") {
                        title.set_text_content(Some(s.chat.title()));
                    }
                });
                events::sync(false);
                follow_tail = true;
            }
        } else {
            if changed {
                if let (Some(feed), Some(node)) = (element("feed"), element("chat-history")) {
                    let follow =
                        feed.scroll_height() - feed.client_height() - feed.scroll_top() < 60;
                    SESSION.with_borrow(|s| {
                        node.set_inner_html(&chat::history(&s.chat).into_string())
                    });
                    follow_tail = follow
                        || (sending && SESSION.with_borrow(|s| s.chat.selected == selection));
                }
            }
            if controls {
                render_controls();
            }
            SESSION.with_borrow(|s| error(s.chat.error.as_deref()));
        }
        if relay_changed || replace || SESSION.with_borrow(|s| s.chat.error.is_some()) {
            relay_dom::update(&action, relay_scope.as_deref(), configure);
        }
        // Completing a turn restores the composer and shrinks the feed.
        // Follow only after that resize, and only if already near the tail
        // or sending into the thread that remains in view.
        if follow_tail {
            bottom();
        }
        let dirty = DIRTY.replace(false);
        if SESSION.with_borrow(|s| s.chat.error.is_none()) {
            if dirty {
                invalidated();
            }
            schedule();
        }
        mark("dreaming:chat-readback");
    });
}

pub(super) fn refresh_router() {
    let Some(project) = SESSION.with_borrow(|s| {
        s.data
            .as_ref()
            .filter(|_| s.paired && !s.desktop)
            .map(|w| w.project_id.clone())
    }) else {
        return;
    };
    let Some(note) = element("router-result") else {
        return;
    };
    if let Ok(Some(button)) = document().query_selector("[data-action='cockpit.refresh']") {
        let _ = button.set_attribute("disabled", "");
    }
    note.set_text_content(Some("Refreshing Cockpit…"));
    let pairing = PAIRING.get();
    spawn_local(async move {
        let reply = picker::post("/api/v1/cockpit/refresh", &json!({"projectId":project})).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if PAIRING.get() != pairing || !note.is_connected() {
            return;
        }
        let current = reply
            .ok()
            .filter(|r| r["schemaVersion"] == 1 && r["source"] == "cockpit-tools");
        let success = current.is_some();
        SESSION.with_borrow_mut(|s| {
            if let Some(w) = s.data.as_mut().filter(|w| w.project_id == project) {
                w.router = current;
            }
        });
        if let Some(content) = element("detail-content") {
            SESSION.with_borrow(|s| {
                if let Some(w) = &s.data {
                    content.set_inner_html(&view::router(s, w).into_string());
                }
            });
            if let Some(node) = element("router-result") {
                node.set_text_content(Some(if success {
                    "Refreshed"
                } else {
                    "Refresh failed. Retry to verify the route."
                }));
            }
            render_controls();
        }
    });
}
