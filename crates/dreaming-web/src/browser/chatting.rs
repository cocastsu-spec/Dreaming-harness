//! Chat readbacks have their own sequence. A delayed poll may never replace a
//! newer approval or draft and chat traffic must not serialize Mission Stop.
use super::*;
mod archive;
pub(super) mod fork_draft;
mod pin;
pub(super) mod session_info;
mod title;
mod turns;
pub(super) use title::{closed as close_title_dialog, key as title_key};
pub(super) use turns::sync as sync_reader;

thread_local! {
    static DISCOVERY: Cell<u32> = const { Cell::new(0) };
    static REQUEST: Cell<u32> = const { Cell::new(0) };
    static LOADING: Cell<bool> = const { Cell::new(false) };
    static DIRTY: Cell<bool> = const { Cell::new(false) };
    static TIMER: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn sync() {
    pin::sync();
    archive::sync();
    session_info::sync();
    if !SESSION.with_borrow(|s| s.paired) {
        REQUEST.set(REQUEST.get().wrapping_add(1));
        LOADING.set(false);
        DIRTY.set(false);
        SESSION.with_borrow_mut(|s| s.chat.clear_stop_refresh());
    } else if SESSION.with_borrow(|s| s.chat.snapshot.is_none() && s.chat.error.is_none()) {
        request("chat.refresh");
    }
}

// Browser SSE and app-window signals are invalidations, never authority.
// Collapse hints during a command or snapshot into one trailing read.
// Never replay a command or clear its error.
pub(super) fn invalidated() {
    session_info::retire();
    insert::clear();
    fork_draft::invalidate();
    if SESSION.with_borrow(|s| s.desktop) {
        profile_check::invalidate_draft();
        changes::clear();
    }
    if !SESSION.with_borrow(|s| s.paired && s.chat.error.is_none()) {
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
        if SESSION.with_borrow(|s| {
            s.paired && s.chat.error.is_none() && s.chat.threads().iter().any(chat::Thread::active)
        }) {
            request("chat.refresh");
        }
    });
    let _ = web_sys::window()
        .unwrap_throw()
        .set_timeout_with_callback_and_timeout_and_arguments_0(tick.unchecked_ref(), 300);
}

pub(super) fn action(name: &str, id: Option<String>) {
    if !SESSION.with_borrow(|s| s.paired) {
        return;
    }
    match name {
        "chat.insert-held" | "chat.drop-held" => {
            if patch::reviewing() || !element("held-draft").is_some_and(|d| d.has_attribute("open"))
            {
                return;
            }
            let insert = name == "chat.insert-held";
            if insert && !input_text("message").is_some_and(|e| e.value().is_empty()) {
                return;
            }
            if SESSION.with_borrow_mut(|s| {
                s.desktop
                    && !s.start_stale
                    && s.data
                        .as_ref()
                        .is_some_and(|w| s.chat.recover_held(w, insert))
            }) {
                render_controls();
                focus("message");
            }
        }
        "chat.undo-insert" => {
            insert::undo();
        }
        "chat.discover" => discover(),
        "chat.effort-next" => {
            if id.as_deref().is_some_and(|rendered| {
                SESSION.with_borrow_mut(|s| {
                    !s.start_stale
                        && s.pending_revision.is_none()
                        && s.data
                            .as_ref()
                            .is_some_and(|w| s.chat.cycle_local_effort(w, rendered))
                })
            }) {
                render_controls();
            }
        }
        "chat.archive" => {
            let _ = archive::action(id.as_deref());
        }
        "chat.archive-list" => {
            let _ = archive::toggle();
        }
        "chat.pin" => {
            let _ = pin::action(id.as_deref());
        }
        "chat.rename" | "chat.rename-save" | "chat.rename-cancel" => {
            title::action(name, id.as_deref());
        }
        "chat.latest" => tail::jump(),
        "chat.jump" => {
            let _ = turns::jump(id.as_deref());
        }
        "chat.find" | "chat.before" | "chat.after" | "chat.close-find" => find_text::action(name),
        "chat.awaiting" => awaiting::jump(id.as_deref()),
        "chat.changes" => changes::check(),
        "chat.reopen" => {
            let thread = SESSION.with_borrow(|s| s.reopen_id(id.as_deref()));
            if thread.is_some() {
                action("chat.open", thread);
            }
        }
        "chat.review" => {
            insert::clear();
            patch::review(id.as_deref());
        }
        "chat.patch" => patch::toggle(patch::Destination::Patch, id.as_deref()),
        "chat.previous-failure" => patch::step(id.as_deref(), true),
        "chat.next-failure" => patch::step(id.as_deref(), false),
        "chat.failure" => patch::toggle(patch::Destination::Failure, id.as_deref()),
        "chat.command-result" => patch::toggle(patch::Destination::CommandResult, id.as_deref()),
        "chat.confirm-settings" => {
            if SESSION.with_borrow_mut(|s| {
                !s.start_stale
                    && s.pending_revision.is_none()
                    && s.data.as_ref().is_some_and(|w| s.chat.confirm_settings(w))
            }) {
                render_controls();
                focus("message");
            } else if let Some(note) = element("request-settings") {
                note.set_text_content(Some("Workspace or destination changed. Refresh the workspace, then review these settings. Blank fields use provider defaults."));
            }
        }
        "chat.reuse" => {
            if SESSION.with_borrow_mut(|s| {
                !s.start_stale
                    && s.pending_revision.is_none()
                    && s.data
                        .as_ref()
                        .is_some_and(|w| s.chat.draft_last_request(w, id.as_deref()))
            }) {
                action("chat.new", None);
            } else if let Some(note) = element("reuse-note") {
                note.set_text_content(Some(
                    "Chat or workspace changed. Refresh and review before drafting.",
                ));
            }
        }
        "chat.manual" => {
            SESSION.with_borrow_mut(|s| {
                if s.chat.direct() && !s.chat.pending {
                    s.chat.local = chat::Local::default();
                }
            });
            render_controls();
            focus("chat-model");
        }
        "chat.recover" | "chat.reselect-route" => {
            cockpit::check();
            let reselect = name == "chat.reselect-route";
            remember_selection();
            if SESSION.with_borrow_mut(|s| {
                !s.start_stale
                    && s.pending_revision.is_none()
                    && s.paired
                    && s.data.as_ref().is_some_and(|w| {
                        if reselect {
                            !s.desktop && s.chat.copy_with_reselection(w, id.as_deref())
                        } else {
                            s.chat.copy_to_new(w, id.as_deref())
                        }
                    })
            }) {
                action("chat.new", None);
                if reselect {
                    focus("chat-model");
                }
            } else if let Some(note) = element("draft-recipient") {
                note.set_text_content(Some("The draft or destination changed. Refresh the workspace and review before copying."));
            }
        }
        "chat.new" | "chat.open" => {
            record_navigation();
            insert::clear();
            let reuse = name == "chat.open" && SESSION.with_borrow(switch::retain_chat_shell);
            remember_selection();
            SESSION.with_borrow_mut(|s| {
                if s.chat.local.pending.is_some() {
                    s.chat.local =
                        chat::Local::error("Local lookup canceled. Refresh models or enter an ID.");
                }
                s.chat.clear_stop_refresh();
                s.chat.open = true;
                s.chat.selected = id;
                s.chat.reset_access();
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
            if !reuse || switch::change_chat().is_none() {
                draw();
            }
            pin::sync();
            archive::sync();
            bottom();
            focus(if element("message").is_some() {
                "message"
            } else {
                "feed"
            });
            restore_selection();
            if name == "chat.open" && LOADING.get() {
                // A coalesced read for the previous chat cannot qualify this view.
                DIRTY.set(true);
            }
            request("chat.refresh");
        }
        "chat.refresh" => request_inner(name, true),
        _ => request(name),
    }
}

pub(super) fn reveal_receipt(event: Event) {
    let Some(row) = event
        .target()
        .and_then(|e| e.dyn_into::<Element>().ok())
        .filter(|el| {
            el.matches("#chat-history details:is(.decision,.diff-file,[data-kind=diff])[open]")
                .unwrap_or(false)
        })
    else {
        return;
    };
    let Some(feed) = element("feed") else {
        return;
    };
    let bounds = feed.get_bounding_client_rect();
    let expanded = row.get_bounding_client_rect();
    // A delayed event must not yank the user back to a row they left.
    if expanded.top() >= bounds.bottom() || expanded.bottom() <= bounds.top() {
        return;
    }
    let overflow = (expanded.bottom() - bounds.bottom()).min(expanded.top() - bounds.top());
    if overflow > 0.0 {
        feed.set_scroll_top(feed.scroll_top() + overflow.ceil() as i32);
    }
}

fn bottom() {
    tail::clear();
    if let Some(feed) = element("feed") {
        feed.set_scroll_top(feed.scroll_height());
    }
}

pub(super) fn input(target: &Element) {
    if matches!(target.id().as_str(), "message" | "chat-model") {
        insert::clear();
    }
    if target.id() == "message" {
        let Some(e) = target.dyn_ref::<HtmlTextAreaElement>() else {
            return;
        };
        SESSION.with_borrow_mut(|s| {
            s.chat.draft_positions.remove(&s.chat.selected);
            s.chat.drafts.insert(s.chat.selected.clone(), e.value());
            if let Some(button) = element("copy-draft") {
                let enabled = s.data.as_ref().is_some_and(|w| s.chat.can_recover(w));
                let _ = button.toggle_attribute_with_force("disabled", !enabled);
            }
            if let Some(button) = element("insert-held") {
                if !s.chat.pending && s.chat.error.is_none() && e.value().is_empty() {
                    let _ = button.remove_attribute("disabled");
                } else {
                    let _ = button.set_attribute("disabled", "");
                }
            }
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
    // A change event may span the display deadline. Accept explicit
    // direct choices even then. Never remove a just-selected Cockpit
    // option before reading it: a native select would silently fall back
    // to the first direct provider. Commit the choice before retiring it.
    if !el.is_connected() || el.disabled() {
        return;
    }
    if el.id() == "chat-provider"
        && el.value() == "cockpit"
        && !SESSION.with_borrow(|s| s.data.as_ref().is_some_and(chat::offers_route))
    {
        require_destination();
        return;
    }
    if matches!(el.id().as_str(), "chat-model" | "chat-effort") {
        cockpit::check();
        if el.disabled() {
            return;
        }
    }
    if el.id().starts_with("chat-") {
        insert::clear();
    }
    match el.id().as_str() {
        "chat-mode" | "chat-profile" => {
            SESSION.with_borrow_mut(|s| {
                if el.id() == "chat-mode" {
                    s.chat.choose_mode(&el.value());
                } else if let Some(w) = &s.data {
                    s.chat.choose_profile(w, &el.value());
                }
            });
            render_choice(target);
        }
        "chat-provider" => {
            SESSION.with_borrow_mut(|s| {
                s.chat.confirm_provider = false;
                s.chat.reset_access();
                s.chat.local = chat::Local::default();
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
            cockpit::check();
            render_choice(target);
        }
        "chat-model" => {
            SESSION.with_borrow_mut(|s| {
                s.chat.model = el.value();
                s.chat.effort.clear();
            });
            render_choice(target);
        }
        "chat-effort" => {
            SESSION.with_borrow_mut(|s| s.chat.effort = el.value());
            if SESSION.with_borrow(|s| s.chat.route.is_some() || s.chat.uses_local_list()) {
                render_choice(target);
            }
        }
        _ => {}
    }
}

// Replacing a focused edited field commits its text via another synchronous
// change. The delegated WASM change listener is mutable; let it return before
// doing any DOM replacement. Never repaint a different composer or move focus
// the user has already carried elsewhere.
fn render_choice(changed: &Element) {
    let control = changed.clone();
    let active = document().active_element();
    spawn_local(async move {
        if !control.is_connected() {
            return;
        }
        let restore = document().active_element() == active;
        render_controls();
        if restore {
            focus(&control.id());
        }
    });
}

fn render_recent() {
    let Some(node) = element("chat-recent") else {
        return;
    };
    // Preserve keyboard focus when an unrelated chat changes.
    if let Some(id) = node
        .first_element_child()
        .and_then(|b| b.get_attribute("data-id"))
    {
        if SESSION.with_borrow(|s| s.reopen_id(Some(&id)).is_some()) {
            return;
        }
    }
    let next = SESSION.with_borrow(|s| chat::recent::recent(s).into_string());
    if !next.is_empty() || node.first_element_child().is_some() {
        node.set_inner_html(&next);
    }
}

// Keep the disclosure itself, open state, focus, scroll and every other
// control intact while a provider replaces its live checklist.
fn refresh_retry() {
    if let Some(node) = element("reported-retry") {
        let text = SESSION.with_borrow(|s| chat::plan::retry(&s.chat, s.data.as_ref()?));
        node.set_text_content(text);
    }
}

fn refresh_plan() {
    let (Some(panel), Some(label), Some(rows)) = (
        element("reported-plan"),
        element("reported-plan-label"),
        element("reported-plan-steps"),
    ) else {
        return;
    };
    let report = SESSION.with_borrow(|s| chat::plan::display(&s.chat, s.data.as_ref()?));
    if let Some(report) = report {
        label.set_text_content(Some(&report.label));
        rows.set_inner_html(&report.steps.into_string());
        let _ = panel.remove_attribute("hidden");
    } else {
        let _ = panel.set_attribute("hidden", "");
        let _ = panel.remove_attribute("open");
        label.set_text_content(None);
        rows.set_text_content(None);
    }
}

pub(super) fn render_controls() {
    insert::clear();
    patch::clear_origin();
    render_recent();
    if let Some(node) = element("chat-controls") {
        let active = document()
            .active_element()
            .filter(|e| node.contains(Some(e)))
            .map(|e| e.id());
        remember_selection();
        SESSION.with_borrow(|s| {
            if let Some(w) = &s.data {
                node.set_inner_html(&chat::controls(&s.chat, w).into_string());
            }
        });
        if element("thread-search").is_some() {
            turns::sync();
        }
        if let Some(id) = active.filter(|id| !id.is_empty()) {
            focus(&id);
        }
        restore_selection();
        pin::sync();
        archive::sync();
    }
}

pub(super) fn remember_selection() {
    let Some(e) = input_text("message") else {
        return;
    };
    let (Ok(Some(start)), Ok(Some(end))) = (e.selection_start(), e.selection_end()) else {
        return;
    };
    SESSION.with_borrow_mut(|s| {
        let chat = &mut s.chat;
        if chat
            .drafts
            .get(&chat.selected)
            .is_some_and(|text| *text == e.value())
        {
            let direction = e
                .selection_direction()
                .ok()
                .flatten()
                .unwrap_or_else(|| "none".into());
            chat.draft_positions
                .insert(chat.selected.clone(), (start, end, direction));
        }
    });
}

pub(super) fn restore_selection() {
    if let Some(e) = input_text("message") {
        SESSION.with_borrow(|s| {
            if let Some((start, end, direction)) = s.chat.draft_positions.get(&s.chat.selected) {
                let _ = e.set_selection_range_with_direction(*start, *end, direction);
            }
        });
    }
}

fn error(message: Option<&str>) {
    if let Some(node) = element("chat-error") {
        // Leave the focused Refresh control in place during unchanged reads.
        if message.is_some()
            && node
                .first_child()
                .and_then(|n| n.node_value())
                .as_deref()
                .map(str::trim_end)
                == message
            && node
                .query_selector("[data-action='chat.refresh']")
                .ok()
                .flatten()
                .is_some()
        {
            return;
        }
        node.set_text_content(message);
        if message.is_some() {
            let _ = node.insert_adjacent_html(
                "beforeend",
                r#" <button data-action="chat.refresh">Refresh chats</button>"#,
            );
        }
    }
}

pub(super) async fn exchange(
    path: &str,
    body: Option<String>,
) -> Result<chat::Snapshot, (u16, String)> {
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
    if matches!(status, 401 | 403) {
        // A truncated denial body must not turn into a retryable read.
        return Err((status, "Workspace access denied.".into()));
    }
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

// The host remains the authority. This is a final local veto against
// presenting one recipient while serializing a different pending choice.
// Resumes have no editable destination; they use the pinned thread ID.
fn destination_visible(c: &chat::Chat) -> bool {
    let value = |id| {
        let node = element(id)?;
        if let Some(select) = node.dyn_ref::<HtmlSelectElement>() {
            return Some(select.value());
        }
        Some(node.dyn_ref::<HtmlInputElement>()?.value())
    };
    let provider = if c.route.is_some() {
        "cockpit"
    } else {
        &c.provider
    };
    value("chat-provider").as_deref() == Some(provider)
        && if let Some((id, _)) = &c.profile {
            value("chat-profile").as_ref() == Some(id)
        } else {
            value("chat-model").as_ref() == Some(&c.model)
                && value("chat-effort").as_ref() == Some(&c.effort)
        }
}

fn require_destination() {
    SESSION.with_borrow_mut(|s| s.chat.confirm_provider = true);
    if let Some(target) = element("chat-provider") {
        render_choice(&target);
    }
}

pub(super) fn request(action: &str) {
    request_inner(action, false);
}

fn stop_view() -> (u32, u32) {
    (PAIRING.get(), NAVIGATION.get())
}

fn render_pending() {
    if let Some(node) = element("chat-pending") {
        let next = SESSION.with_borrow(|s| s.chat.pending_feedback());
        if node.text_content().as_deref().unwrap_or_default() != next.unwrap_or_default() {
            node.set_text_content(next);
        }
    }
}

fn stop_refresh_waiting() -> bool {
    !rebind::preparing()
        && SESSION.with_borrow(|s| {
            s.paired
                && s.data
                    .as_ref()
                    .is_some_and(|w| s.chat.stop_refresh_waiting(&w.project_id, stop_view()))
        })
}

fn request_inner(action: &str, explicit_refresh: bool) {
    if rebind::preparing() {
        return;
    }
    // A draft set aside for review is not a sendable form.
    if action == "chat.send" && patch::reviewing() {
        return;
    }
    if action == "chat.send" {
        cockpit::check();
        if SESSION.with_borrow(|s| {
            s.chat.open
                && s.chat.selected.is_none()
                && s.data
                    .as_ref()
                    .is_some_and(|w| s.chat.can_send(w) && chat::route_valid(&s.chat, w))
                && !destination_visible(&s.chat)
        }) {
            require_destination();
            return;
        }
    }
    let refresh = action == "chat.refresh";
    let relay_action = action.starts_with("relay.");
    let configure = matches!(action, "relay.configure" | "relay.disable");
    let relay_scope = element("relay").and_then(|el| el.get_attribute("data-source"));
    let read_view = stop_view();
    if explicit_refresh
        && SESSION.with_borrow_mut(|s| {
            s.paired
                && s.data
                    .as_ref()
                    .is_some_and(|w| s.chat.queue_stop_refresh(w, read_view))
        })
    {
        render_pending();
    }
    if refresh && LOADING.get() {
        return;
    }
    let prompt = input_text("message").map(|e| e.value()).unwrap_or_default();
    let Some((project, selection, body, stop, stop_refresh)) = SESSION.with_borrow_mut(|s| {
        let w = s.data.as_ref()?;
        if action == "chat.send" && !chat::route_valid(&s.chat, w) {
            return None;
        }
        let project = &w.project_id;
        if !s.paired || s.chat.pending || (s.desktop && relay_action) {
            return None;
        }
        let mut stop = None;
        let body = if refresh {
            None
        } else {
            let uuid = web_sys::window()?.crypto().ok()?.random_uuid();
            let body = if relay_action {
                let mut body = relay_dom::command(s, action)?;
                let mut prior = s.chat.relay_retry.clone().unwrap_or_default();
                let old_id = prior.as_object_mut().and_then(|obj| {
                    obj.remove("expectedArchiveV1");
                    obj.remove("requestId")
                });
                let archive = body.as_object_mut()?.remove("expectedArchiveV1");
                body["requestId"] = if prior == body { old_id? } else { json!(uuid) };
                if let Some(archive) = archive {
                    body["expectedArchiveV1"] = archive;
                }
                s.chat.relay_retry = Some(body.clone());
                body
            } else {
                s.chat.command(w, action, &prompt, &uuid)?
            };
            if action == "chat.interrupt" {
                stop = Some(s.chat.begin_stop()?);
            }
            // A newly admitted command owns the next readback sequence;
            // a preempted Stop check cannot remain marked in flight.
            s.chat.clear_stop_refresh();
            s.chat.pending = true;
            s.chat.error = None;
            Some(body.to_string())
        };
        let stop_refresh = refresh
            .then(|| s.chat.start_stop_refresh(project, read_view))
            .flatten();
        Some((
            project.clone(),
            s.chat.selected.clone(),
            body,
            stop,
            stop_refresh,
        ))
    }) else {
        return;
    };
    if SESSION.with_borrow(|s| s.desktop) {
        changes::clear();
    }
    let path = match action {
        "relay.configure" | "relay.disable" => "/api/v1/supervisor/configure",
        "relay.ask" => "/api/v1/supervisor/send",
        "relay.peer" | "relay.advice" => "/api/v1/messages/send",
        "chat.send" => "/api/v1/chat/send",
        "chat.allow" | "chat.decline" => "/api/v1/chat/approval",
        "chat.interrupt" => "/api/v1/chat/interrupt",
        _ => "/api/v1/chat",
    };
    if !refresh {
        session_info::retire();
        insert::clear();
        palette::decisions_changed();
        tail::clear();
        find_text::retire();
        turns::sync();
    }
    let sending = action == "chat.send";
    let routed = sending
        && SESSION.with_borrow(|s| {
            s.chat
                .thread()
                .map_or(s.chat.route.is_some(), |t| t.cockpit_pin.is_some())
        });
    if relay_action {
        if let Some(el) = element("relay-error") {
            el.set_text_content(Some("Waiting for confirmation…"));
        }
    } else if !refresh {
        render_recent();
        awaiting::refresh();
        refresh_retry();
        error(None);
        if let Some(node) = element("chat-pending") {
            SESSION.with_borrow(|s| {
                node.set_text_content(if sending {
                    Some("Sending…")
                } else {
                    s.chat.pending_feedback()
                });
            });
        }
        // Keep the live textarea (including selection and IME) until the
        // host answers. The command guard also rejects repeated shortcuts.
        // A choice in flight also precludes the opposite decision and Stop.
        // Mirror the command guard until the authoritative readback repaints.
        let buttons = if sending {
            ".chat-composer button.primary"
        } else {
            "#chat-controls .approval-actions button, #chat-controls [data-action='chat.interrupt']"
        };
        if let Ok(rows) = document().query_selector_all(buttons) {
            for i in 0..rows.length() {
                if let Some(button) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let _ = button.set_attribute("disabled", "");
                }
            }
        }
    }
    let action = action.to_owned();
    let sequence = REQUEST.get().wrapping_add(1);
    REQUEST.set(sequence);
    LOADING.set(true);
    let pairing = PAIRING.get();
    let mut info_read = refresh.then(session_info::begin).flatten();
    spawn_local(async move {
        let mut reply = exchange(path, body).await;
        // A timer can fire while this GET is in flight. If the response is
        // lost, an error would then swallow every later activity hint. Allow
        // one fresh read of the current scope, never a command or HTTP denial.
        if refresh
            && stop_refresh.is_none()
            && !stop_refresh_waiting()
            && matches!(reply, Err((0, _)))
            && REQUEST.get() == sequence
            && PAIRING.get() == pairing
            && SESSION.with_borrow_mut(|s| {
                if !s.paired
                    || s.chat.pending
                    || s.chat.error.is_some()
                    || s.data.as_ref().is_none_or(|w| w.project_id != project)
                {
                    return false;
                }
                if let Some(prior) = s.chat.snapshot.as_mut() {
                    prior.forget_prefix();
                }
                true
            })
        {
            info_read = session_info::retry(info_read);
            reply = exchange(path, None).await;
        }
        if let Err((status @ (401 | 403), _)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if REQUEST.get() != sequence || PAIRING.get() != pairing {
            return;
        }
        if routed && matches!(reply, Err((409 | 422, _))) {
            // A rejected routed turn cannot reconfirm the displayed route.
            // Keep the host's exact error and all draft text. No auto-retry.
            cockpit::expire();
        }
        LOADING.set(false);
        let mut changed = false;
        let mut plan_changed = false;
        let mut retry_changed = false;
        let mut replace = false;
        let mut retained = 0;
        let mut new_content = false;
        let mut relay_changed = relay_action;
        let mut explicit_relay_read = false;
        let mut controls = !refresh && !relay_action;
        let mut rail = false;
        let mut selected_title_changed = false;
        let mut groups_changed = false;
        let mut decisions = !refresh;
        let mut accepted = false;
        SESSION.with_borrow_mut(|s| {
            let view_project = s
                .data
                .as_ref()
                .filter(|_| s.paired)
                .map(|w| w.project_id.as_str());
            let c = &mut s.chat;
            decisions |= c.error.is_some();
            plan_changed = c.error.is_some();
            retry_changed = c.error.is_some();
            c.pending = false;
            // A late read from a previously viewed chat may still project
            // terminal evidence, but must never release its Stop retry fence.
            let explicit_target = stop_refresh.and_then(|target| {
                c.finish_stop_refresh(target, read_view, stop_view(), view_project)
            });
            let mut snapshot = match reply {
                Ok(data) if data.project_id == project => data,
                Err((_, reason)) => {
                    if let Some(target) = stop {
                        c.stop_unconfirmed(target);
                    } else {
                        c.error = Some(reason);
                    }
                    return;
                }
                _ => {
                    if let Some(target) = stop {
                        c.stop_unconfirmed(target);
                    } else {
                        c.error = Some(
                            "Chat history belongs to another project. Reload to reconnect.".into(),
                        );
                    }
                    return;
                }
            };
            if !snapshot.restore_prefix(c.snapshot.as_ref()) {
                if let Some(prior) = c.snapshot.as_mut() {
                    prior.forget_prefix();
                }
                if let Some(target) = stop {
                    c.stop_unconfirmed(target);
                } else {
                    c.error = Some(
                        "Incomplete chat history. Refresh chats to reload the full conversation."
                            .into(),
                    );
                }
                return;
            }
            let before_stop = c.stop_uncertain();
            if let Some(target) = stop.as_ref() {
                if !target.acknowledged(&snapshot) {
                    c.stop_unconfirmed(target.clone());
                    return;
                }
            }
            c.reconcile_stop(&snapshot, explicit_target.as_ref(), stop.is_some());
            controls |= before_stop != c.stop_uncertain();
            snapshot.local = s.desktop;
            snapshot.workspace_write_available &= s.desktop;
            if !s.desktop {
                snapshot.workspace_status_supported = None;
                snapshot.fork_draft_epoch_v1 = None;
                snapshot.archived_profile_turns.clear();
            }
            if snapshot.workspace_status_supported != Some(true) {
                snapshot.workspace_status_scope = None;
            }
            controls |= c.snapshot.as_ref().is_some_and(|old| {
                old.workspace_write_available != snapshot.workspace_write_available
                    || old.archived_profile_turns != snapshot.archived_profile_turns
                    || old.fork_draft_epoch_v1.is_some() != snapshot.fork_draft_epoch_v1.is_some()
            });
            if !snapshot.workspace_write_available && c.choice == chat::Choice::Edit {
                c.choice = chat::Choice::Confirm;
                controls = true;
            }
            explicit_relay_read = explicit_refresh && refresh && read_view == stop_view()
                && view_project == Some(project.as_str());
            c.error = None;
            if relay_action {
                c.relay_retry = None;
            }
            if sending {
                replace = c.accept_send(&snapshot, &selection, &prompt);
                if c.error.is_some() {
                    return;
                }
            }
            relay_changed |= c.snapshot.as_ref() != Some(&snapshot);
            let old = c.replace_snapshot(snapshot);
            accepted = view_project == Some(project.as_str());
            let prev = old.as_ref().and_then(|v| {
                v.threads
                    .iter()
                    .find(|t| Some(&t.id) == c.selected.as_ref())
            });
            pin::reconcile(c, PAIRING.get());
            archive::reconcile(c, PAIRING.get());
            let now = c.thread();
            let metadata =
                |t: &chat::Thread| (t.pinned, t.pin_revision, t.archived, t.archive_revision);
            let signature = |t: &chat::Thread| {
                (
                    t.id.clone(),
                    t.status.clone(),
                    t.stopping,
                    t.mode.clone(),
                    t.profile.clone(),
                    t.approval.as_ref().map(|x| x.id.clone()),
                )
            };
            // A coalesced notification can skip the intermediate running state.
            // Never carry an older turn's receipt summary into a new turn.
            controls |= (decisions && refresh)
                || prev.map(signature) != now.map(signature)
                || prev.map(|t| &t.turn_id) != now.map(|t| &t.turn_id)
                || prev.map(|t| (t.archived, t.archive_blocked))
                    != now.map(|t| (t.archived, t.archive_blocked))
                || prev.and_then(|t| t.usage.as_ref()) != now.and_then(|t| t.usage.as_ref())
                || prev.and_then(|t| t.start_model.as_ref())
                    != now.and_then(|t| t.start_model.as_ref())
                || old.as_ref().map(|v| &v.providers) != c.snapshot.as_ref().map(|v| &v.providers);
            plan_changed |= prev.and_then(|t| t.reported_plan.as_ref())
                != now.and_then(|t| t.reported_plan.as_ref());
            retry_changed |= prev.map(|t| t.retry_reported) != now.map(|t| t.retry_reported);
            selected_title_changed = c.open && prev.map(|t| &t.title) != now.map(|t| &t.title);
            changed = prev != now;
            if changed {
                // The host appends immutable tool events and revises the
                // trailing answer. Keep only identical, same-thread rows.
                if let (Some(a), Some(b)) = (prev, now) {
                    // A corrected settled transcript can change jump targets
                    // even when its turn id stays the same.
                    controls |= !b.active()
                        && !a
                            .messages
                            .iter()
                            .map(|m| &m.role)
                            .eq(b.messages.iter().map(|m| &m.role));
                    if a.provider == b.provider && a.supervisor_for.is_none() {
                        retained = a
                            .messages
                            .iter()
                            .zip(&b.messages)
                            .take_while(|(x, y)| x == y && x.role != "peer")
                            .count();
                        new_content = chat::arrived(&a.messages, &b.messages, retained);
                        // A name edit shouldn't replace the already rendered
                        // transcript or discard a reader's Find session.
                        if (selected_title_changed || metadata(a) != metadata(b))
                            && !controls
                            && !plan_changed
                            && !retry_changed
                            && retained == a.messages.len()
                            && retained == b.messages.len()
                        {
                            changed = false;
                        }
                    }
                }
            }
            rail = old.as_ref().is_none_or(|d| {
                groups_changed = d.threads.iter().zip(c.threads()).any(|(a, b)| {
                    a.id == b.id && (a.pinned != b.pinned || a.archived != b.archived)
                });
                !d.threads
                    .iter()
                    .map(|t| (signature(t), &t.title, metadata(t)))
                    .eq(c
                        .threads()
                        .iter()
                        .map(|t| (signature(t), &t.title, metadata(t))))
            });
        });
        if !accepted {
            session_info::retire();
        } else if refresh {
            session_info::accepted(info_read);
        }
        render_pending();
        if selected_title_changed {
            if let Some(title) = element("mission-title") {
                SESSION.with_borrow(|s| title.set_text_content(Some(s.chat.title())));
            }
        }
        if decisions || rail || SESSION.with_borrow(|s| s.chat.error.is_some()) {
            palette::decisions_changed();
        }
        if rail {
            if SESSION.with_borrow(|s| s.menu && !s.waiting_only) {
                palette::refresh();
            }
            if let Some(node) = element("chat-list") {
                let active = document()
                    .active_element()
                    .filter(|el| node.contains(Some(el)));
                let toggle_focused = active
                    .as_ref()
                    .is_some_and(|el| el.id() == "chat-archive-toggle");
                let rail_focus = groups_changed
                    .then(|| active?.get_attribute("data-id"))
                    .flatten();
                SESSION.with_borrow(|s| node.set_inner_html(&chat::rail(&s.chat).into_string()));
                if toggle_focused
                    || rail_focus.is_some_and(|id| !pin::restore_rail_focus(&node, &id))
                {
                    focus("chat-archive-toggle");
                }
            }
        }
        if changed || controls || SESSION.with_borrow(|s| s.chat.error.is_some()) {
            find_text::retire();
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
                    let follow = tail::near_end(&feed);
                    SESSION.with_borrow(|s| {
                        if retained == 0 || (node.child_element_count() as usize) < retained {
                            node.set_inner_html(&chat::history(&s.chat).into_string());
                        } else {
                            while node.child_element_count() as usize > retained {
                                if let Some(last) = node.last_element_child() {
                                    last.remove();
                                } else {
                                    break;
                                }
                            }
                            let tail = chat::history_from(&s.chat, retained).into_string();
                            if !tail.is_empty()
                                && node.insert_adjacent_html("beforeend", &tail).is_err()
                            {
                                node.set_inner_html(&chat::history(&s.chat).into_string());
                            }
                        }
                    });
                    follow_tail = follow
                        || (sending && SESSION.with_borrow(|s| s.chat.selected == selection));
                }
            }
            if controls {
                render_controls();
            } else {
                let failed = SESSION.with_borrow(|s| s.chat.error.is_some());
                if changed || plan_changed || failed {
                    awaiting::refresh();
                }
                if plan_changed || failed {
                    refresh_plan();
                }
                if retry_changed || SESSION.with_borrow(|s| s.chat.error.is_some()) {
                    refresh_retry();
                }
                render_recent();
            }
            SESSION.with_borrow(|s| error(s.chat.feedback_error()));
        }
        if !refresh || changed || controls || SESSION.with_borrow(|s| s.chat.error.is_some()) {
            turns::sync();
        }
        session_info::sync();
        pin::sync();
        archive::sync();
        if relay_changed || replace || SESSION.with_borrow(|s| s.chat.error.is_some()) {
            relay_dom::update(&action, relay_scope.as_deref(), configure);
        } else if explicit_relay_read {
            relay_dom::recover_receipts(relay_scope.as_deref());
        }
        // Completing a turn restores the composer and shrinks the feed.
        // Follow only after that resize, and only if already near the tail
        // or sending into the thread that remains in view.
        if follow_tail {
            bottom();
        } else if changed || SESSION.with_borrow(|s| s.chat.error.is_some()) {
            tail::updated(new_content);
        }
        let dirty = DIRTY.replace(false);
        if stop_refresh_waiting() {
            // The preceding read may have failed. The user's one explicit
            // read still gets its own bound; it never causes a command replay.
            request("chat.refresh");
        } else if SESSION.with_borrow(|s| s.chat.error.is_none()) {
            if dirty {
                invalidated();
            }
            schedule();
        }
        if SESSION.with_borrow(|s| s.desktop) && !dirty && !LOADING.get() {
            changes::sync();
        }
        runtime_activity::sync();
        mark("dreaming:chat-readback");
    });
}

fn discover() {
    if BUSY.get() {
        return;
    }
    let id = DISCOVERY.get().wrapping_add(1);
    let scope = SESSION.with_borrow_mut(|s| {
        let w = s.data.as_ref()?;
        if !s.paired || !s.chat.direct() || s.chat.pending || s.chat.local.pending.is_some() {
            return None;
        }
        if s.start_stale {
            s.chat.local =
                chat::Local::error("Refresh the workspace first, then check local models.");
            return None;
        }
        s.chat.local = chat::Local::loading(id);
        Some((w.project_id.clone(), w.revision))
    });
    render_controls();
    let Some((project, revision)) = scope else {
        return;
    };
    DISCOVERY.set(id);
    let pairing = PAIRING.get();
    let query = json!({"projectId":project,"expectedRevision":revision,"discoverLocalCodex":true});
    spawn_local(async move {
        let reply = picker::post("/api/v1/profile-options", &query).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if PAIRING.get() != pairing || DISCOVERY.get() != id {
            return;
        }
        let accepted = SESSION.with_borrow_mut(|s| {
            if !s.paired || s.chat.local.pending != Some(id) {
                return false;
            }
            if s.start_stale
                || s.data
                    .as_ref()
                    .is_none_or(|w| w.project_id != project || w.revision != revision)
                || matches!(reply, Err(409))
            {
                return s.chat.invalidate_local();
            }
            s.chat
                .accept_local(id, &project, revision, &reply.unwrap_or(Value::Null))
        });
        if accepted {
            let focus_result = document()
                .active_element()
                .is_some_and(|e| e.tag_name() == "BODY" || e.id() == "chat-discover");
            render_controls();
            if focus_result {
                focus(if element("chat-model").is_some() {
                    "chat-model"
                } else {
                    "chat-discover"
                });
            }
            mark("dreaming:chat-models");
        }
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
        let observation = cockpit::begin();
        let reply = picker::post("/api/v1/cockpit/refresh", &json!({"projectId":project})).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if PAIRING.get() != pairing
            || !SESSION.with_borrow(|s| {
                s.paired && s.data.as_ref().is_some_and(|w| w.project_id == project)
            })
        {
            return;
        }
        let mut data = reply.unwrap_or(Value::Null);
        // A lost panel must not apply a new selection. Discard the old
        // observation too: a real upstream denial can carry a positive
        // display budget for its status, not for the withdrawn catalog.
        if !note.is_connected() {
            cockpit::invalidate();
            return;
        }
        observation.observe(&mut data, false);
        let success = data["status"] != "unverified";
        let current = Some(data);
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
