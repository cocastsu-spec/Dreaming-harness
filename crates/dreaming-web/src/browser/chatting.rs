//! Chat readbacks have their own sequence. A delayed poll may never replace a
//! newer approval or draft and chat traffic must not serialize Mission Stop.
use super::*;
mod archive;
mod model_finder;
pub(super) mod fork_draft;
mod pin;
pub(super) mod session_info;
mod title;
mod turns;
mod reading_place;
pub(super) mod reading_place_dom;
pub(super) use title::{closed as close_title_dialog, key as title_key};
pub(super) use turns::sync as sync_reader;

thread_local! {
    static DISCOVERY: Cell<u32> = const { Cell::new(0) };
    static DIRECT_CHOICE: Cell<u32> = const { Cell::new(0) };
    static REQUEST: Cell<u32> = const { Cell::new(0) };
    static LOADING: Cell<bool> = const { Cell::new(false) };
    static DIRTY: Cell<bool> = const { Cell::new(false) };
    static TIMER: Cell<bool> = const { Cell::new(false) };
    static ROLE_TRANSPORT: Cell<Option<(relay::RoleAttempt, u32, u32)>> = const { Cell::new(None) };
}

pub(super) fn sync() {
    model_finder::sync();
    patch::retire_detached_result_browse();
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
    invalidated_inner(false);
}

fn invalidated_inner(trailing: bool) {
    model_finder::retire();
    palette::retire_loaded_read();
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
        request_inner("chat.refresh", false, trailing, false);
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
    perform_chat_action(name, id);
    mission_approval_sync();
}

fn perform_chat_action(name: &str, id: Option<String>) {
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
            if archive::action(id.as_deref()).is_some() {
                if let Some(id) = id.as_deref() {
                    SESSION.with_borrow(|s| {
                        if let Some(w) = &s.data { reading_place_dom::archive_launched(&w.project_id, id); }
                    });
                }
            }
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
            if turns::jump(id.as_deref()).is_some() {
                reading_place_dom::explicit_position();
            }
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
        "chat.previous-result" => patch::step_result(id.as_deref(), true),
        "chat.next-result" => patch::step_result(id.as_deref(), false),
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
            model_finder::detach();
            reading_place_dom::before_leave();
            patch::retire_result_browse();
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
            } else {
                reading_place_dom::mounted();
            }
            pin::sync();
            archive::sync();
            let remembered_anchor = reading_place_dom::has_mount_anchor();
            if !remembered_anchor { bottom(); }
            focus(if element("message").is_some() {
                "message"
            } else {
                "feed"
            });
            restore_selection();
            if remembered_anchor { reading_place_dom::restore_mount(true); }
            if name == "chat.open" && LOADING.get() {
                // A coalesced read for the previous chat cannot qualify this view.
                DIRTY.set(true);
            }
            request("chat.refresh");
        }
        "chat.refresh" => request_inner(name, true, false, false),
        _ => request(name),
    }
}

pub(super) fn reveal_receipt(event: Event) {
    reading_place_dom::cancel_input();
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
    reading_place_dom::cancel_input();
    tail::clear();
    if let Some(feed) = element("feed") {
        feed.set_scroll_top(feed.scroll_height());
    }
}

/// Patch one mounted, already-known rail row when its own local draft crosses
/// the blank/nonblank boundary. Never replace the composer or navigation.
fn sync_draft_marker(chat: &chat::Chat, id: &str) {
    let Some((index, thread)) = chat
        .threads()
        .iter()
        .enumerate()
        .find(|(_, t)| t.id == id && !t.archived && t.supervisor_for.is_none())
    else {
        return;
    };
    let Some(row) = element(&format!("chat-row-{index}")).filter(|el| {
        el.get_attribute("data-id").as_deref() == Some(id) && !el.has_attribute("data-archived")
    }) else {
        return;
    };
    let draft = chat::rail_draft(chat, thread);
    if row.has_attribute("data-draft") == draft {
        return;
    }
    let _ = row.toggle_attribute_with_force("data-draft", draft);
    let _ = row.set_attribute("aria-description", &chat::rail_description(thread, draft));
    if draft {
        let _ = row.set_attribute("aria-label", &thread.title);
    } else {
        let _ = row.remove_attribute("aria-label");
    }
}

pub(super) fn input(target: &Element) {
    if matches!(target.id().as_str(), "message" | "chat-model") {
        send_budget_note(None);
        insert::clear();
    }
    if target.id() == "message" {
        let Some(e) = target.dyn_ref::<HtmlTextAreaElement>() else {
            return;
        };
        SESSION.with_borrow_mut(|s| {
            s.chat.draft_positions.remove(&s.chat.selected);
            let had_draft = s
                .chat
                .drafts
                .get(&s.chat.selected)
                .is_some_and(|d| !d.trim().is_empty());
            let value = e.value();
            let has_draft = !value.trim().is_empty();
            s.chat.drafts.insert(s.chat.selected.clone(), value);
            if had_draft != has_draft {
                if let Some(id) = s.chat.selected.as_deref() {
                    sync_draft_marker(&s.chat, id);
                }
            }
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
    change_chat_choice(target);
    mission_approval_sync();
}

fn direct_choice_scope(s: &Session, value: &str, serial: u32) -> Option<chat::DirectChoiceStamp> {
    if rebind::preparing() || !s.paired || s.start_stale || s.pending_revision.is_some() { return None; }
    s.chat.direct_choice_stamp(s.data.as_ref()?, value, chat::DirectChoiceEpochs {
        pairing: PAIRING.get(), navigation: NAVIGATION.get(), workspace_sequence: SEQUENCE.get(),
        chat_sequence: REQUEST.get(), choice_sequence: serial,
    })
}

fn current_provider_control(target: &Element) -> bool {
    target.is_connected() && element("chat-provider").as_ref() == Some(target)
}

pub(super) fn direct_provider_change(target: &Element, trusted: bool) -> bool {
    let Some(el) = target.dyn_ref::<HtmlSelectElement>() else { return false; };
    if el.id() != "chat-provider" { return false; }
    let value = el.value();
    if value == "cockpit" { return false; } // Keep the existing Cockpit event path.
    if !current_provider_control(target) { return true; }
    let serial = DIRECT_CHOICE.get().wrapping_add(1);
    let stamp = if trusted && !el.disabled() {
        SESSION.with_borrow(|s| direct_choice_scope(s, &value, serial))
    } else { None };
    let Some(stamp) = stamp else {
        // Restoring a select value does not dispatch a change. Never clear
        // settings or repaint a draft for a synthetic or unavailable choice.
        SESSION.with_borrow(|s| el.set_value(s.chat.displayed_provider()));
        mission_approval_sync();
        return true;
    };
    model_finder::retire();
    DIRECT_CHOICE.set(serial);
    let field = el.clone();
    let control = target.clone();
    let active = document().active_element();
    // Commit and paint in one microtask after the mutable DOM listener
    // returns. No irreversible clearing before this exact ownership check.
    spawn_local(async move {
        if DIRECT_CHOICE.get() != serial || !current_provider_control(&control) { return; }
        let accepted = !field.disabled() && field.value() == value && SESSION.with_borrow_mut(|s| {
            if direct_choice_scope(s, &value, serial).as_ref() != Some(&stamp) { return false; }
            s.data.as_ref().is_some_and(|w| s.chat.choose_direct_provider(w, &value))
        });
        if !accepted {
            SESSION.with_borrow(|s| field.set_value(s.chat.displayed_provider()));
            return;
        }
        // Commit the explicit direct choice before checking the Cockpit
        // display deadline, which may remove its old select option.
        insert::clear();
        cockpit::check();
        let restore = document().active_element() == active;
        render_controls();
        if restore { focus(&control.id()); }
    });
    mission_approval_sync();
    true
}

fn change_chat_choice(target: &Element) {
    let Some(el) = target.dyn_ref::<HtmlSelectElement>() else {
        return;
    };
    // Never remove a just-selected Cockpit option before reading it: a
    // native select would silently fall back to the first direct provider.
    // Direct choices use the trusted, separately scoped delegated event.
    if !el.is_connected() || el.disabled()
        || (el.id() == "chat-provider" && el.value() != "cockpit")
    {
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
    if matches!(el.id().as_str(),"chat-mode"|"chat-profile"|"chat-provider"|"chat-model"|"chat-effort") {
        model_finder::retire();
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
                // Direct provider changes were handled above; the existing
                // Cockpit confirmation and expiry path remains separate.
                s.chat.route = s.data
                    .as_ref()
                    .and_then(|w| w.router.as_ref())
                    .and_then(|r| r["instanceId"].as_str())
                    .map(str::to_owned);
                s.chat.provider = "codex".into();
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
        reading_place_dom::cancel_input();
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

// A corrected user body can change the offered message list without
// changing the settled conversation's role sequence. Keep the mounted
// feedback/status node (and every unrelated control) rather than repainting.
fn refresh_fork_opener(visible: bool) -> Option<()> {
    let controls = element("chat-controls")?;
    let feedbacks = document().query_selector_all("#fork-draft-feedback").ok()?;
    if feedbacks.length() != 1 {
        return None;
    }
    let feedback = feedbacks.item(0)?.dyn_into::<Element>().ok()?;
    let parent = feedback.parent_element()?;
    if !feedback.matches("small[role='status']").ok()?
        || !parent.matches("div.chat-state").ok()?
        || parent.parent_element().as_ref() != Some(&controls)
    {
        return None;
    }
    let openers = document().query_selector_all("#thread-fork-draft").ok()?;
    if visible {
        if openers.length() != 0 {
            return None;
        }
        feedback
            .insert_adjacent_html(
                "beforebegin",
                &chat::fork_draft::opener_markup().into_string(),
            )
            .ok()?;
    } else {
        if openers.length() != 1 {
            return None;
        }
        let opener = openers.item(0)?.dyn_into::<Element>().ok()?;
        if !opener
            .matches("button[type='button'][data-action='fork-draft.open'][aria-haspopup='dialog']")
            .ok()?
            || feedback.previous_element_sibling().as_ref() != Some(&opener)
        {
            return None;
        }
        let focused = document().active_element().as_ref() == Some(&opener);
        opener.remove();
        // Only the removed, focused opener needs a fallback. Do not move
        // focus from a draft/modal or reset the reader's scroll position.
        if focused && document().active_element().is_some_and(|el| el.tag_name() == "BODY") {
            if let Some(feed) = element("feed")
                .filter(|el| el.closest("[inert], [hidden]").is_ok_and(|v| v.is_none()))
                .and_then(|el| el.dyn_into::<HtmlElement>().ok())
                .filter(|el| el.offset_width() > 0 && el.offset_height() > 0)
            {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(true);
                let _ = feed.focus_with_options(&options);
            }
        }
    }
    Some(())
}

pub(super) fn render_controls() {
    model_finder::detach();
    // Async control/choice/discovery replies can move layout or focus without
    // replacing the chat snapshot. Do not attribute that to pending input.
    reading_place_dom::cancel_input();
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
        SESSION.with_borrow(|s| {
            if let Some(id) = s.chat.selected.as_deref() {
                sync_draft_marker(&s.chat, id);
            }
        });
        pin::sync();
        archive::sync();
    }
    model_finder::sync();
    mission_approval_sync();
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

// A local composer rejection must not set Chat.error: that field controls
// authoritative readbacks, retry fences and unrelated chat controls.
fn send_budget_note(reason: Option<chat::SendBudgetError>) {
    if let Some(note) = element("chat-send-budget-note") {
        if let Some(reason) = reason {
            let _ = note.remove_attribute("hidden");
            note.set_text_content(Some(reason.message()));
        } else if !note.has_attribute("hidden") {
            // Normal keystrokes do not mutate an already-empty alert.
            note.set_text_content(None);
            let _ = note.set_attribute("hidden", "");
        }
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
    let message = if path == "/api/v1/chat" && body.is_none() {
        "Chat history could not be refreshed. Refresh chats to check the current session."
    } else {
        "No confirmation. Refresh chats before resending. The same draft keeps its request ID."
    };
    let unconfirmed = || (0, message.into());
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

// A role request starts from the live book only when this opaque ticket still
// owns the exact authenticated epoch. No raw body/identity was captured in the
// queued callback. A later denial can abort the client wait, never assert that
// the host did not commit. Reject old responses before reading their text.
async fn exchange_role(attempt: relay::RoleAttempt) -> Result<chat::Snapshot, (u16, String)> {
    let unconfirmed = || (0, "No role confirmation. Refresh activity before an explicit exact retry.".into());
    let deadline = ReadbackDeadline::arm().map_err(|_| unconfirmed())?;
    let _lease = relay_dom::role_abort_lease(attempt, deadline.controller.clone())
        .ok_or_else(unconfirmed)?;
    let body = relay_dom::role_request_body(attempt).ok_or_else(unconfirmed)?;
    let response = send("/api/v1/messages/role", Some(body), Some(&deadline)).await
        .map_err(|_| unconfirmed())?;
    if !relay_dom::role_attempt_live(attempt) { return Err(unconfirmed()); }
    let status = response.status();
    if matches!(status, 401 | 403) {
        relay_dom::retire_role_access(PAIRING.get());
        return Err((status, "Workspace access denied.".into()));
    }
    if response.ok() && status != 200 { return Err(unconfirmed()); }
    let text = JsFuture::from(response.text().map_err(|_| unconfirmed())?).await
        .map_err(|_| unconfirmed())?;
    if !relay_dom::role_attempt_live(attempt) { return Err(unconfirmed()); }
    let text = text.as_string().ok_or_else(unconfirmed)?;
    if status == 200 {
        return serde_json::from_str(&text).map_err(|_| unconfirmed());
    }
    let message = match status {
        409 => "The turn changed. Refresh chats to see the current role.".to_owned(),
        422 => serde_json::from_str::<Value>(&text).ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "The role question was rejected.".into()),
        _ => format!("Chat unavailable (HTTP {status})."),
    };
    Err((status,message))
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
    request_inner(action, false, false, false);
}

// Only relay_dom::role_click reaches this entry after trusted activation.
pub(super) fn request_role() {
    request_inner(relay::ROLE_DIRECT_ACTION, false, false, true);
}

pub(super) fn role_transport_busy() -> bool { LOADING.get() || DIRTY.get() }

// Existing metadata commands reserve independently of the Chat transport.
// Do not offer loaded results while a pin/archive reservation can change the
// selected row; the raw structural search cap is checked before this scan.
pub(super) fn loaded_metadata_pending(s: &Session) -> bool {
    let Some(project) = s.data.as_ref().map(|w| w.project_id.as_str()) else { return true; };
    let threads = s.chat.threads();
    if threads.len() > crate::palette_query::content::THREAD_LIMIT {
        return false; // the pure loaded projection rejects this budget
    }
    threads.iter().any(|row| archive::pending_for(PAIRING.get(), project, &row.id)
        || pin::pending_for(PAIRING.get(), project, &row.id))
}

// A denial can leave the old Session paired. Release only the exact owned
// role request, never another chat or a later connection's pending state.
pub(super) fn retire_role_transport() {
    if let Some((_, sequence, pairing)) = ROLE_TRANSPORT.take() {
        if REQUEST.get() == sequence && PAIRING.get() == pairing {
            REQUEST.set(sequence.wrapping_add(1));
            LOADING.set(false);
            DIRTY.set(false);
            SESSION.with_borrow_mut(|s| s.chat.pending = false);
        }
    }
}

fn stop_view() -> (u32, u32) {
    (PAIRING.get(), NAVIGATION.get())
}

// A retired idle Embedded host is reopened only by its existing authorized
// Workspace GET. A Chat GET cannot reopen it by itself. Keep that recovery
// separate from transport retries and from all command/Stop receipts.
struct LocalChatReconnect<'a> {
    request: u32,
    root_sequence: u32,
    view: (u32, u32),
    project: &'a str,
    revision: u64,
    selection: Option<&'a str>,
    conversation: Option<&'a Element>,
}

impl LocalChatReconnect<'_> {
    fn session_current(&self, s: &Session) -> bool {
        if !s.desktop || !s.ready || !s.paired || s.start_stale
            || s.pending_revision.is_some() || s.notice.is_some()
            // A retained unsent Mission budget is independently bound to
            // Workspace/profile evidence. Do not observe a different
            // Workspace without its ordinary Refresh/reapply lifecycle.
            || s.mission_budget.dirty()
            || !s.chat.open || s.menu || s.nav || s.chat.pending
            || s.chat.error.is_some() || s.chat.retry.is_some() || s.chat.relay_retry.is_some()
            || s.chat.local.pending.is_some() || !s.chat.held.empty()
            || s.chat.stop_uncertain() || s.chat.pending_feedback().is_some()
            || s.chat.route.is_some() || s.chat.selected.as_deref() != self.selection
            || self.project.is_empty() || self.project.len() > 512
            || s.data.as_ref().is_none_or(|w| {
                w.project_id != self.project || w.revision != self.revision
            })
        {
            return false;
        }
        // HTTP 503 alone is not evidence of an idle retired host. Only the
        // last accepted, bounded native snapshot with known terminal states
        // qualifies this conservative read-only reconnect. A missing snapshot
        // cannot qualify even an otherwise ordinary new draft.
        let Some(snapshot) = s.chat.snapshot.as_ref() else { return false; };
        if !snapshot.local || snapshot.project_id != self.project
            || snapshot.threads.len() > crate::palette_query::content::THREAD_LIMIT
        {
            return false;
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut turns = std::collections::BTreeSet::new();
        if !snapshot.threads.iter().all(|row| {
            row.id.len() <= 512 && !row.id.trim().is_empty() && !row.id.chars().any(char::is_control)
                && row.turn_id.len() <= 512 && !row.turn_id.trim().is_empty()
                && !row.turn_id.chars().any(char::is_control)
                && ids.insert(row.id.as_str()) && turns.insert(row.turn_id.as_str())
                && row.supervisor_for.is_none() && row.cockpit_pin.is_none()
                && matches!(row.provider.as_str(), "codex" | "claude")
                && (row.mode == "read-only" || row.provider == "codex" && row.mode == "workspace-write")
                && matches!(row.status.as_str(), "completed" | "failed" | "interrupted")
                && !row.stopping && row.approval.is_none()
        }) {
            return false;
        }
        let Some(selected) = self.selection else { return true; };
        snapshot.threads.iter().any(|row| row.id == selected && !row.archived)
    }

    fn current(&self) -> bool {
        REQUEST.get() == self.request && SEQUENCE.get() == self.root_sequence
            && stop_view() == self.view && LOADING.get() && !DIRTY.get()
            && !BUSY.get() && !rebind::preparing() && ROLE_TRANSPORT.get().is_none()
            && !insert::pending() && !patch::reviewing() && !settings::active()
            && document().query_selector("dialog[open]").is_ok_and(|dialog| dialog.is_none())
            && self.conversation.is_some_and(|node| {
                node.is_connected() && element("conversation").as_ref() == Some(node)
            })
            && SESSION.with_borrow(|s| self.session_current(s) && !loaded_metadata_pending(s))
    }

    fn accepts(&self, workspace: &Workspace) -> bool {
        self.current() && SESSION.with_borrow(|s| s.unchanged_refresh(workspace))
    }
}

// An unrelated or uncertain earlier operation is not a reconnect permit.
// Keep the existing warning and retry fence; add a finite, honest route to
// the ordinary Workspace refresh without replacing its delivery information.
fn local_reconnect_unavailable(s: &Session) -> String {
    const GUIDANCE: &str = "Refresh workspace before trying again.";
    if let Some(prior) = s.chat.error.as_deref() {
        if prior.ends_with(GUIDANCE) { return prior.to_owned(); }
        return format!("{prior} {GUIDANCE}");
    }
    if s.chat.retry.is_some() || s.chat.relay_retry.is_some() {
        return format!("Earlier request remains unconfirmed. {GUIDANCE}");
    }
    format!("Local chat unavailable. {GUIDANCE}")
}

// A navigation or another action can supersede the bounded reconnect without
// changing REQUEST. Release only the exact owned read; do not paint its old
// result or error in the new view. Honor only work that was already coalesced
// (or an explicit Stop read), using the pre-existing ordinary trailing path.
fn abandon_local_reconnect(sequence: u32, pairing: u32) {
    if REQUEST.get() != sequence || PAIRING.get() != pairing { return; }
    LOADING.set(false);
    let dirty = DIRTY.replace(false);
    if !BUSY.get() && !rebind::preparing() {
        if stop_refresh_waiting() {
            request("chat.refresh");
        } else if dirty {
            invalidated_inner(true);
        }
    }
    relay_dom::sync_role_controls();
    mission_approval_sync();
}

fn render_pending() {
    if let Some(node) = element("chat-pending") {
        let next = SESSION.with_borrow(|s| s.chat.pending_feedback());
        if node.text_content().as_deref().unwrap_or_default() != next.unwrap_or_default() {
            reading_place_dom::cancel_input();
            node.set_text_content(next);
        }
    }
    mission_approval_sync();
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

fn request_inner(action: &str, explicit_refresh: bool, trailing: bool, direct_role: bool) {
    if rebind::preparing() || direct_role != (action == relay::ROLE_DIRECT_ACTION) {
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
    if !refresh { model_finder::retire(); }
    let relay_action = action.starts_with("relay.");
    let configure = matches!(action, "relay.configure" | "relay.disable");
    // Do not capture a private role source in the queued future. Its opaque
    // token can recover a matching scope only after a live response.
    let relay_scope = (!direct_role).then(|| element("relay").and_then(|el| el.get_attribute("data-source"))).flatten();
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
    let reading_origin = refresh.then(reading_place_dom::read_origin).flatten();
    let prompt = if direct_role { String::new() } else { input_text("message").map(|e| e.value()).unwrap_or_default() };
    let mut budget_error = None;
    let prepared = SESSION.with_borrow_mut(|s| {
        let w = s.data.as_ref()?;
        if action == "chat.send" && !chat::route_valid(&s.chat, w) {
            return None;
        }
        let project = &w.project_id;
        if !s.paired || s.chat.pending || (s.desktop && relay_action) {
            return None;
        }
        let mut stop = None;
        let mut role_attempt = None;
        let body = if refresh {
            None
        } else {
            let uuid = web_sys::window()?.crypto().ok()?.random_uuid();
            let body = if action == "chat.send" {
                Some(match s.chat.prepare_send(w, &prompt, &uuid) {
                    Ok(body) => body?,
                    Err(reason) => {
                        budget_error = Some(reason);
                        return None;
                    }
                })
            } else if direct_role {
                role_attempt = Some(relay_dom::role_command(s, &uuid)?);
                None // opaque ticket only; exchange_role fetches its exact body when live
            } else if relay_action {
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
                Some(body.to_string())
            } else {
                Some(s.chat.command(w, action, &prompt, &uuid)?.to_string())
            };
            if action == "chat.interrupt" {
                stop = Some(s.chat.begin_stop()?);
            }
            // A newly admitted command owns the next readback sequence;
            // a preempted Stop check cannot remain marked in flight.
            s.chat.clear_stop_refresh();
            s.chat.pending = true;
            s.chat.error = None;
            body
        };
        let stop_refresh = refresh
            .then(|| s.chat.start_stop_refresh(project, read_view))
            .flatten();
        Some((
            if direct_role { String::new() } else { project.clone() },
            if direct_role { None } else { s.chat.selected.clone() },
            body,
            stop,
            stop_refresh,
            role_attempt,
        ))
    });
    if let Some(reason) = budget_error {
        send_budget_note(Some(reason));
        return;
    }
    let Some((project, selection, body, stop, stop_refresh, role_attempt)) = prepared else {
        return;
    };
    if action == "chat.send" {
        send_budget_note(None);
    }
    if SESSION.with_borrow(|s| s.desktop) {
        changes::clear();
    }
    let path = match action {
        "relay.configure" | "relay.disable" => "/api/v1/supervisor/configure",
        "relay.ask" => "/api/v1/supervisor/send",
        "relay.peer" | "relay.advice" => "/api/v1/messages/send",
        relay::ROLE_DIRECT_ACTION => "/api/v1/messages/role",
        "chat.send" => "/api/v1/chat/send",
        "chat.allow" | "chat.decline" => "/api/v1/chat/approval",
        "chat.interrupt" => "/api/v1/chat/interrupt",
        _ => "/api/v1/chat",
    };
    if !refresh {
        reading_place_dom::cancel_input();
        archive::sync_count();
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
    // Only a successful current full Chat GET can restore this presentation.
    // An admitted command or a failed/superseded read leaves it retired.
    let mut loaded_read = palette::begin_loaded_read(refresh);
    let sequence = REQUEST.get().wrapping_add(1);
    REQUEST.set(sequence);
    LOADING.set(true);
    let pairing = PAIRING.get();
    // Capture the Workspace sequence/revision before the first Chat await.
    let reconnect_root = SEQUENCE.get();
    let reconnect_revision = SESSION.with_borrow(|s| s.data.as_ref().map(|w| w.revision));
    let reconnect_conversation = (refresh && SESSION.with_borrow(|s| s.desktop))
        .then(|| element("conversation")).flatten();
    if let Some(attempt) = role_attempt { ROLE_TRANSPORT.set(Some((attempt,sequence,pairing))); }
    relay_dom::sync_role_controls();
    mission_approval_sync();
    let role_read_stamp = relay_dom::role_access_stamp();
    let mut info_read = refresh.then(session_info::begin).flatten();
    spawn_local(async move {
        let mut reply = if let Some(attempt) = role_attempt { exchange_role(attempt).await }
            else { exchange(path, body).await };
        // A current role denial has already retired its opaque transport and
        // latches this pairing. Preserve the normal authorized denial path;
        // exchange_role never emits a denial result for an old token.
        if direct_role {
            if let Err((status @ (401 | 403), _)) = &reply {
                return editor_dom::denied(pairing, *status);
            }
        }
        let (project, relay_scope) = if let Some(attempt) = role_attempt {
            let Some((project, source)) = relay_dom::role_reply_scope(attempt) else { return; };
            (project, Some(source))
        } else { (project, relay_scope) };
        let mut local_reconnect_attempted = false;
        // Only an actual local Chat GET 503 can take this path. A lost
        // command is never resent, a denial is never retried, and a recovery
        // GET cannot recursively enter another recovery chain.
        if refresh && !trailing && !direct_role && stop_refresh.is_none()
            && !stop_refresh_waiting() && matches!(&reply, Err((503, _)))
        {
            if let Some(revision) = reconnect_revision {
                let reconnect = LocalChatReconnect {
                    request: sequence, root_sequence: reconnect_root, view: read_view,
                    project: &project, revision, selection: selection.as_deref(),
                    conversation: reconnect_conversation.as_ref(),
                };
                if reconnect.current() {
                    local_reconnect_attempted = true;
                    // This failed accepted-scope read retires dependent
                    // presentation immediately, even if Workspace recovery is
                    // denied, mismatched, or superseded before it returns.
                    session_info::retire();
                    info_read = None;
                    palette::retire_loaded_read();
                    loaded_read = None;
                    if !reconnect.current() {
                        abandon_local_reconnect(sequence, pairing);
                        return;
                    }
                    // Use the already authorized private Workspace read; do
                    // not invoke the ordinary retry/write recovery loop.
                    let workspace = readback("refresh", None).await;
                    if let Err(Failure::Denied(status)) = &workspace {
                        return editor_dom::denied(pairing, *status);
                    }
                    if !reconnect.current() {
                        abandon_local_reconnect(sequence, pairing);
                        return;
                    }
                    match workspace {
                        Ok(workspace) if reconnect.accepts(&workspace) => {
                            // Exact unchanged Workspace only. The next Chat
                            // GET must be full and cannot mint prior proofs.
                            SESSION.with_borrow_mut(|s| {
                                if let Some(prior) = s.chat.snapshot.as_mut() {
                                    prior.forget_prefix();
                                }
                            });
                            if !reconnect.accepts(&workspace) {
                                abandon_local_reconnect(sequence, pairing);
                                return;
                            }
                            let retry = exchange(path, None).await;
                            if let Err((status @ (401 | 403), _)) = &retry {
                                return editor_dom::denied(pairing, *status);
                            }
                            if !reconnect.accepts(&workspace) {
                                abandon_local_reconnect(sequence, pairing);
                                return;
                            }
                            reply = match retry {
                                Ok(data) => Ok(data),
                                Err((status, _)) => Err((status,
                                    "Chat connection not confirmed. Refresh workspace before trying again.".into())),
                            };
                        }
                        Ok(_) => reply = Err((503,
                            "Workspace changed during reconnect. Refresh workspace before trying again.".into())),
                        Err(_) => reply = Err((503,
                            "Chat connection not confirmed. Refresh workspace before trying again.".into())),
                    }
                }
            }
        }
        if !local_reconnect_attempted && refresh && matches!(&reply, Err((503, _)))
            && REQUEST.get() == sequence && PAIRING.get() == pairing
            && SEQUENCE.get() == reconnect_root && stop_view() == read_view
            && SESSION.with_borrow(|s| s.desktop)
        {
            reply = Err((503, SESSION.with_borrow(local_reconnect_unavailable)));
        }
        // A timer can fire while this GET is in flight. If the response is
        // lost, an error would then swallow every later activity hint. Allow
        // one fresh read of the current scope, never a command or HTTP denial.
        if !local_reconnect_attempted && refresh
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
            // This existing recovery GET did not own a fresh search read
            // witness. A subsequent normal Refresh can qualify one.
            palette::retire_loaded_read();
            loaded_read = None;
            reply = exchange(path, None).await;
        }
        if let Err((status @ (401 | 403), _)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if REQUEST.get() != sequence || PAIRING.get() != pairing {
            return;
        }
        if let Some(attempt) = role_attempt {
            if ROLE_TRANSPORT.get() != Some((attempt,sequence,pairing)) { return; }
            ROLE_TRANSPORT.take();
        }
        if routed && matches!(reply, Err((409 | 422, _))) {
            // A rejected routed turn cannot reconfirm the displayed route.
            // Keep the host's exact error and all draft text. No auto-retry.
            cockpit::expire();
        }
        LOADING.set(false);
        let role_current = role_attempt.is_some_and(|attempt|
            read_view == stop_view() && SESSION.with_borrow(|s| relay_dom::role_attempt_current(s, attempt)));
        let role_rejected = direct_role && matches!(&reply, Err((409 | 422, _)));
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
        let mut fork_opener_update = None;
        let mut result_opener_update = false;
        let mut reading_plan = reading_place_dom::ReadPlan::default();
        let reading_unobscured = SESSION.with_borrow(reading_place_dom::unobscured);
        SESSION.with_borrow_mut(|s| {
            let view_project = s
                .data
                .as_ref()
                .filter(|_| s.paired)
                .map(|w| w.project_id.as_str());
            let c = &mut s.chat;
            let fork_before = if refresh
                && read_view == stop_view()
                && view_project == Some(project.as_str())
                && c.selected == selection
            {
                s.data
                    .as_ref()
                    .and_then(|w| chat::fork_draft::opener_state(c, w))
            } else {
                None
            };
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
            if relay_action && !direct_role {
                c.relay_retry = None;
            }
            if sending {
                replace = c.accept_send(&snapshot, &selection, &prompt);
                if c.error.is_some() {
                    return;
                }
            }
            if sending {
                if let Some(id) = snapshot.selected_thread_id.as_deref() {
                    reading_place_dom::retire_target(&project, id);
                }
            }
            let origin = (refresh && read_view == stop_view()
                && c.selected == selection && view_project == Some(project.as_str()))
                .then_some(reading_origin).flatten();
            reading_plan = reading_place_dom::replacing(
                s.paired, s.start_stale || s.pending_revision.is_some(),
                reading_unobscured, s.data.as_ref(), c, &snapshot, origin,
            );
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
                || prev.map(|t| t.continuation_unavailable_v1) != now.map(|t| t.continuation_unavailable_v1)
                || prev.map(|t| t.owner_request_draft_v1) != now.map(|t| t.owner_request_draft_v1)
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
            if accepted && refresh && read_view == stop_view()
                && !replace && !controls && c.open && c.selected == selection && changed
            {
                if let (Some(previous), Some(current)) = (prev, now) {
                    // No extra scan on unchanged reads or metadata-only
                    // changes. Keep the report's latest marker in step
                    // with an accepted changed suffix in this exact turn.
                    result_opener_update = (retained < previous.messages.len()
                        || retained < current.messages.len())
                        && current.latest_result_changed(previous);
                }
            }
            if accepted
                && !replace
                && !controls
                && c.selected == selection
                && (changed || trailing)
            {
                if let (Some(previous), Some(w)) = (prev, s.data.as_ref()) {
                    // The current-view trailing read can repair an opener
                    // skipped by a late coalesced read, even when a different
                    // message body changed without changing the offer.
                    fork_opener_update = chat::fork_draft::opener_reconcile(
                        changed, trailing, fork_before, previous, c, w,
                    );
                }
            }
            rail = old.as_ref().is_none_or(|d| {
                let archive_changed = d.thread_archive_v1
                    != c.snapshot.as_ref().is_some_and(|s| s.thread_archive_v1);
                groups_changed = archive_changed
                    || d.threads.iter().zip(c.threads()).any(|(a, b)| {
                        a.id == b.id
                            && (a.pinned != b.pinned
                                || a.archived != b.archived
                                || a.supervisor_for.is_none() != b.supervisor_for.is_none())
                    });
                archive_changed
                    || !d.threads
                        .iter()
                        .map(|t| (signature(t), &t.title, metadata(t), t.supervisor_for.is_none()))
                        .eq(c.threads().iter().map(|t| {
                            (signature(t), &t.title, metadata(t), t.supervisor_for.is_none())
                        }))
            });
        });
        if refresh && accepted && read_view == stop_view() { relay_dom::role_chat_read(role_read_stamp); }
        if let Some(attempt) = role_attempt {
            relay_dom::role_finish(attempt, role_current, accepted, role_rejected);
        }
        if !accepted {
            reading_place_dom::clear();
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
                let previous_sort = accepted.then(previous_other_chat_sort_focus).flatten();
                SESSION.with_borrow(|s| node.set_inner_html(&chat::rail(&s.chat).into_string()));
                if toggle_focused
                    || rail_focus.is_some_and(|id| !pin::restore_rail_focus(&node, &id))
                {
                    focus(if element("chat-archive-toggle").is_some() {
                        "chat-archive-toggle"
                    } else {
                        "project-actions"
                    });
                }
                restore_other_chat_sort_focus(previous_sort);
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
                    follow_tail = (follow && !(refresh && reading_plan.protect_reader))
                        || (sending && SESSION.with_borrow(|s| s.chat.selected == selection));
                }
            }
            if controls {
                render_controls();
            } else {
                if result_opener_update {
                    patch::reconcile_latest_result();
                }
                if let Some(visible) = fork_opener_update {
                    let _ = refresh_fork_opener(visible);
                }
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
        // A confirmed send may consume a draft even when its chat's rail
        // signature (including status and title) does not change.
        if sending {
            SESSION.with_borrow(|s| {
                if let Some(id) = selection.as_deref() {
                    sync_draft_marker(&s.chat, id);
                }
            });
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
        if accepted {
            if replace {
                reading_place_dom::mounted();
            } else {
                let current_read = refresh && read_view == stop_view()
                    && SESSION.with_borrow(|s| s.chat.open && s.chat.selected == selection
                        && s.data.as_ref().is_some_and(|w| w.project_id == project));
                reading_place_dom::painted(current_read);
                if current_read && !follow_tail {
                    reading_place_dom::restore_read(reading_plan.restore);
                }
            }
        }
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
                invalidated_inner(true);
            }
            schedule();
        }
        if SESSION.with_borrow(|s| s.desktop) && !dirty && !LOADING.get() {
            changes::sync();
        }
        // At this point the exact matching reply passed full prefix restore
        // and replaced the snapshot. Never qualify a dirty/trailing read,
        // command response, failed GET, old pairing or old selection.
        if accepted && refresh && !dirty && read_view == stop_view()
            && REQUEST.get() == sequence && PAIRING.get() == pairing
        {
            palette::accept_loaded_read(loaded_read);
        }
        model_finder::sync();
        runtime_activity::sync();
        relay_dom::sync_role_controls();
        mission_approval_sync();
        patch::retire_detached_result_browse();
        mark("dreaming:chat-readback");
    });
}

fn discover() {
    model_finder::retire();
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
    reading_place_dom::cancel_input();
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
            reading_place_dom::cancel_input();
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

#[cfg(test)]
mod local_reconnect_tests {
    use super::*;
    use serde_json::json;

    fn scope<'a>(selection: Option<&'a str>) -> LocalChatReconnect<'a> {
        LocalChatReconnect { request: 3, root_sequence: 4, view: (2, 5),
            project: "fixture", revision: 7, selection, conversation: None }
    }

    fn fixture() -> Session {
        let mut s = Session::default();
        s.desktop = true;
        s.ready = true;
        s.paired = true;
        s.data = Some(Workspace { project_id: "fixture".into(), revision: 7,
            router: Some(json!({"source":"cockpit-tools","schemaVersion":1,"pin":null,"status":"unconfigured"})),
            ..Default::default() });
        s.chat.open = true;
        s.chat.selected = Some("selected".into());
        s.chat.snapshot = Some(serde_json::from_value(json!({
            "projectId":"fixture", "providers":[], "threads":[{
                "id":"selected", "title":"Fixture", "provider":"codex", "status":"completed",
                "turnId":"turn", "stopping":false, "messages":[]
            }]
        })).unwrap());
        s.chat.snapshot.as_mut().unwrap().local = true;
        s
    }

    #[test]
    fn local_reconnect_only_matches_current_ordinary_native_view() {
        let s = fixture();
        assert!(scope(Some("selected")).session_current(&s));
        assert!(!scope(Some("other")).session_current(&s));
        assert!(!scope(None).session_current(&s));
        // Switching to Chat may retain an independently armed Mission budget.
        // Both Pending and Applied veto reconnect; Off leaves the old path.
        for mode in [MissionBudgetMode::Pending, MissionBudgetMode::Applied(MissionBudgetBinding {
            project: "fixture".into(), revision: 7, profile: "lead".into(), profile_version: 1,
        })] {
            let mut s = fixture();
            s.mission_budget.mode = mode;
            assert!(s.mission_budget.dirty());
            assert!(!scope(Some("selected")).session_current(&s));
            s.mission_budget = MissionBudgetDraft::default();
            assert!(!s.mission_budget.dirty());
            assert!(scope(Some("selected")).session_current(&s));
        }
        let changes: [fn(&mut Session); 19] = [
            |s| s.desktop = false,
            |s| s.ready = false,
            |s| s.paired = false,
            |s| s.start_stale = true,
            |s| s.pending_revision = Some(8),
            |s| s.notice = Some("unconfirmed".into()),
            |s| s.chat.pending = true,
            |s| s.chat.error = Some("Earlier action unconfirmed".into()),
            |s| s.chat.retry = Some(json!({"requestId":"earlier"})),
            |s| s.chat.relay_retry = Some(json!({"requestId":"earlier-role"})),
            |s| s.chat.route = Some("foreign".into()),
            |s| s.data.as_mut().unwrap().revision = 8,
            |s| s.data.as_mut().unwrap().project_id = "other".into(),
            |s| s.chat.snapshot.as_mut().unwrap().local = false,
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].stopping = true,
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].status = "running".into(),
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].status = "approval".into(),
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].status = "unknown".into(),
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].turn_id = "x".repeat(513),
        ];
        for change in changes {
            let mut s = fixture();
            change(&mut s);
            assert!(!scope(Some("selected")).session_current(&s));
        }
        let mut s = fixture();
        s.chat.error = Some("Earlier delivery unconfirmed.".into());
        assert!(!scope(Some("selected")).session_current(&s));
        let advice = local_reconnect_unavailable(&s);
        assert!(advice.starts_with("Earlier delivery unconfirmed."));
        assert_eq!(s.chat.error.as_deref(), Some("Earlier delivery unconfirmed."));
        s.chat.error = Some(advice.clone());
        assert_eq!(local_reconnect_unavailable(&s), advice); // no repeated guidance
        s = fixture();
        s.chat.retry = Some(json!({"requestId":"unknown"}));
        assert!(local_reconnect_unavailable(&s).contains("Earlier request remains unconfirmed."));
        assert_eq!(s.chat.retry, Some(json!({"requestId":"unknown"})));
        s = fixture();
        s.chat.snapshot.as_mut().unwrap().threads[0].supervisor_for = Some("role".into());
        assert!(!scope(Some("selected")).session_current(&s));
        s = fixture();
        let duplicate = fixture().chat.snapshot.unwrap().threads.pop().unwrap();
        s.chat.snapshot.as_mut().unwrap().threads.push(duplicate);
        assert!(!scope(Some("selected")).session_current(&s));
        s = fixture();
        s.chat.snapshot.as_mut().unwrap().threads[0].cockpit_pin = Some(json!({}));
        assert!(!scope(Some("selected")).session_current(&s));
        for status in ["completed", "failed", "interrupted"] {
            let mut s = fixture();
            s.chat.snapshot.as_mut().unwrap().threads[0].status = status.into();
            assert!(scope(Some("selected")).session_current(&s));
        }
        for status in ["running", "approval", "future-status"] {
            let mut s = fixture();
            let mut other = fixture().chat.snapshot.unwrap().threads.pop().unwrap();
            other.id = "other".into();
            other.turn_id = "other-turn".into();
            other.status = status.into();
            s.chat.snapshot.as_mut().unwrap().threads.push(other);
            assert!(!scope(Some("selected")).session_current(&s));
        }
        s = fixture();
        let accepted = s.data.as_ref().unwrap().clone();
        assert!(s.unchanged_refresh(&accepted));
        let mut changed = accepted;
        changed.capabilities.push("changed".into());
        assert!(!s.unchanged_refresh(&changed)); // same revision is not sufficient
        s.chat.selected = None;
        assert!(scope(None).session_current(&s)); // prior positive idle scope
        s.chat.snapshot.as_mut().unwrap().threads.clear();
        assert!(scope(None).session_current(&s)); // accepted empty scope
        s.chat.snapshot = None;
        assert!(!scope(None).session_current(&s));
    }

    #[test]
    fn local_reconnect_source_has_one_owned_read_chain_and_no_command_retry() {
        let source = include_str!("chatting.rs");
        let chain = source.split_once("let mut local_reconnect_attempted = false;").unwrap().1
            .split_once("// A timer can fire while this GET is in flight.").unwrap().0;
        assert!(chain.contains("refresh && !trailing && !direct_role && stop_refresh.is_none()"));
        assert!(chain.contains("matches!(&reply, Err((503, _)))"));
        assert_eq!(chain.matches("readback(\"refresh\", None).await").count(), 1);
        assert_eq!(chain.matches("exchange(path, None).await").count(), 1);
        assert!(!chain.contains("submit(") && !chain.contains("exchange(path, body)"));
        let (before_workspace, after_workspace) = chain
            .split_once("let workspace = readback(\"refresh\", None).await;").unwrap();
        for retirement in ["session_info::retire();", "info_read = None;",
                           "palette::retire_loaded_read();", "loaded_read = None;"] {
            assert!(before_workspace.contains(retirement));
            assert!(!after_workspace.contains(retirement));
        }
        assert!(after_workspace.find("Failure::Denied(status)").unwrap()
            < after_workspace.find("if !reconnect.current()").unwrap());
        let after_retry = chain.split_once("let retry = exchange(path, None).await;").unwrap().1;
        assert!(after_retry.find("Err((status @ (401 | 403), _))").unwrap()
            < after_retry.find("if !reconnect.accepts(&workspace)").unwrap());
        assert_eq!(chain.matches("reconnect.accepts(&workspace)").count(), 3);
        let current = source.split_once("fn current(&self) -> bool {").unwrap().1
            .split_once("fn accepts(&self,").unwrap().0;
        assert!(current.contains("SEQUENCE.get() == self.root_sequence"));
        assert!(current.contains("stop_view() == self.view"));
        assert!(current.contains("element(\"conversation\").as_ref() == Some(node)"));
        assert!(source.contains("if !local_reconnect_attempted && refresh\n            && stop_refresh.is_none()"));
    }
}
