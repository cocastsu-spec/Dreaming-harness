mod awaiting;
mod changes;
mod chatting;
use chatting::reading_place_dom as reading_place;
mod cockpit;
mod composer_input;
mod diff_find;
mod drawer;
mod editor_dom;
mod events;
mod export_view;
mod find_text;
mod insert;
mod late_start;
mod mission_draft;
mod mission_handoff;
mod mission_page;
mod task_prerequisites;
mod palette;
mod patch;
mod picker;
mod profile_check;
mod rebind;
mod recovery;
mod relay_dom;
mod runtime_activity;
mod settings;
mod skills;
mod switch;
mod tail;
mod workspace;
mod worktrees;
use super::*;
use std::cell::{Cell, RefCell};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
    AbortController, AbortSignal, Element, Event, HtmlElement, HtmlInputElement, HtmlSelectElement,
    HtmlTextAreaElement, KeyboardEvent, Request, RequestCache, RequestCredentials, RequestInit,
    RequestMode, RequestRedirect, Response,
};

thread_local! {
    static SESSION: RefCell<Session> = RefCell::new(Session::default());
    static SEQUENCE: Cell<u32> = const { Cell::new(0) };
    static PAIRING: Cell<u32> = const { Cell::new(0) };
    // An authenticated Start receipt owns its server effect, not subsequent
    // local conversation navigation. Panel/focus changes are not navigation.
    static NAVIGATION: Cell<u32> = const { Cell::new(0) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static STOPS: RefCell<PendingStops> = RefCell::new(PendingStops::default());
    static MISSION_APPROVAL_NAV: RefCell<Option<MissionApprovalNavMount>> = const { RefCell::new(None) };
    static TASK_REVIEW_SETUP_MOUNT: RefCell<Option<TaskReviewSetupMount>> = const { RefCell::new(None) };
}

fn record_navigation() {
    export_view::retire();
    mission_page::retire(false);
    palette::retire_loaded_read();
    task_review_setup_retire();
    mission_handoff::retire();
    NAVIGATION.set(NAVIGATION.get().wrapping_add(1));
    chatting::session_info::retire();
}

fn document() -> web_sys::Document {
    web_sys::window().unwrap_throw().document().unwrap_throw()
}
fn element(id: &str) -> Option<Element> {
    document().get_element_by_id(id)
}
fn focus(id: &str) {
    if let Some(el) = element(id).and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        let _ = el.focus();
    }
}
// Client rects include CSS zoom; scrollTop is in the feed's own units.
// Ordinary browser page zoom, in contrast, does not change this ratio.
fn scroll_units(feed: &Element, delta: f64) -> i32 {
    let zoom = js_sys::Reflect::get(feed, &"currentCSSZoom".into())
        .ok()
        .and_then(|value| value.as_f64())
        .filter(|value| value.is_finite() && *value > 0.)
        .unwrap_or(1.);
    (delta / zoom).round() as i32
}

fn mark(name: &str) {
    if let Some(perf) = web_sys::window().and_then(|w| w.performance()) {
        // Polling readers need only the latest mark. Clearing the timeline
        // leaves entries already queued for PerformanceObserver intact.
        perf.clear_marks_with_mark_name(name);
        let _ = perf.mark(name);
    }
}
fn input_text(id: &str) -> Option<HtmlTextAreaElement> {
    element(id).and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
}
// This control is local presentation. The DOM lifetime token binds it
// to the current Session scope without exposing project or Mission IDs.
const TASK_FILTER_ID: &str = "mission-task-status-filter";

fn task_filter_visible(control: &Element) -> bool {
    if control.id() != TASK_FILTER_ID
        || element(TASK_FILTER_ID).as_ref() != Some(control)
        || !matches!(control.closest("[inert], [hidden]"), Ok(None))
        || control.closest("#inspector-surface").ok().flatten().is_none()
        || control.closest("#detail-content").ok().flatten().is_none()
        || control
            .dyn_ref::<HtmlElement>()
            .is_none_or(|el| el.offset_width() == 0)
        || SESSION.with_borrow(|s| s.menu || s.nav)
    {
        return false;
    }
    // The Details surface itself may be modal at a narrow viewport. Only a
    // different open/covering modal disallows focus or a local filter change.
    let Ok(modals) = document().query_selector_all("dialog[open], [aria-modal=true]") else {
        return false;
    };
    !(0..modals.length()).any(|i| {
        modals.item(i)
            .and_then(|node| node.dyn_into::<Element>().ok())
            .is_none_or(|modal| !modal.contains(Some(control)))
    })
}

fn task_filter_token(control: &Element) -> Option<u64> {
    control.get_attribute("data-filter-epoch")?.parse().ok()
}

fn previous_task_filter_focus() -> Option<(TaskFilterScope, u64)> {
    let control = document().active_element()?;
    if !task_filter_visible(&control) {
        return None;
    }
    let token = task_filter_token(&control)?;
    SESSION
        .with_borrow(|s| {
            (s.task_filter_token() == Some(token))
                .then(|| s.task_filter_scope())
                .flatten()
        })
        .map(|scope| (scope, token))
}

fn restore_task_filter_focus(previous: (TaskFilterScope, u64)) {
    let (scope, token) = previous;
    if !document().active_element().is_none_or(|el| el.tag_name() == "BODY")
        || !SESSION.with_borrow(|s| {
            s.task_filter_scope().as_ref() == Some(&scope) && s.task_filter_token() == Some(token)
        })
    {
        return;
    }
    if let Some(control) = element(TASK_FILTER_ID)
        .filter(|el| task_filter_token(el) == Some(token) && task_filter_visible(el))
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    {
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        let _ = control.focus_with_options(&options);
    }
}

fn change_task_status_filter(control: &Element) {
    if !task_filter_visible(control) {
        return;
    }
    let Some(token) = task_filter_token(control) else {
        return;
    };
    let Some(select) = control.dyn_ref::<HtmlSelectElement>() else {
        return;
    };
    let value = select.value();
    let Some(panel) = control.closest("#detail-content").ok().flatten() else {
        return;
    };
    let Some(results) = panel.query_selector("#mission-task-filter-results").ok().flatten() else {
        return;
    };
    let Some(count) = panel.query_selector("#mission-task-filter-count").ok().flatten() else {
        return;
    };
    let Ok(options) = control.query_selector_all("option") else {
        return;
    };
    let options: Option<Vec<Element>> = (0..options.length())
        .map(|i| options.item(i)?.dyn_into::<Element>().ok())
        .collect();
    let Some(options) = options else {
        return;
    };
    if options
        .iter()
        .filter(|option| option.get_attribute("value").as_deref() == Some(value.as_str()))
        .count()
        != 1
    {
        return;
    }

    let update = SESSION.with_borrow_mut(|s| {
        let scope = s.task_filter_scope()?;
        if s.task_filter_token() != Some(token) {
            return None;
        }
        if !s.select_task_status(&scope, &value) {
            return None;
        }
        let mission = s.mission()?;
        let choice = s.task_status_choice();
        Some((
            view::task_status_filter_results(mission, &choice).into_string(),
            view::task_status_filter_count(mission, &choice),
        ))
    });
    let Some((markup, message)) = update else {
        // The presented option may already be stale. Restore only the local
        // control if it still belongs to the same active presentation.
        if let Some(value) = SESSION.with_borrow(|s| {
            (s.task_filter_token() == Some(token)).then(|| s.task_status_choice().value())
        }) {
            select.set_value(&value);
        }
        return;
    };
    // The native selection is committed presentation state, not an unsaved
    // form edit. Keep the control, focus, and its default selection in sync.
    for option in options {
        if option.get_attribute("value").as_deref() == Some(value.as_str()) {
            let _ = option.set_attribute("selected", "");
        } else {
            let _ = option.remove_attribute("selected");
        }
    }
    select.set_value(&value);
    results.set_inner_html(&markup);
    if count.text_content().as_deref() != Some(message.as_str()) {
        count.set_text_content(Some(&message));
    }
}

// A native select changes only the mounted Other chats projection. The
// select itself stays mounted (including focus and the platform popup).
fn other_chat_sort_visible(control: &Element) -> bool {
    if !matches!(control.closest("[inert], [hidden], details:not([open])"), Ok(None))
        || !matches!(control.closest("#project-nav"), Ok(Some(_)))
        || control
            .dyn_ref::<HtmlElement>()
            .is_none_or(|el| el.offset_width() == 0)
        || drawer::covering()
    {
        return false;
    }
    // The mobile navigation drawer is a legitimate owner of the rail. Reject
    // any different covering modal rather than banning the mobile drawer.
    let Ok(modals) = document().query_selector_all("dialog[open], [aria-modal=true]") else {
        return false;
    };
    !(0..modals.length()).any(|i| {
        modals.item(i)
            .and_then(|node| node.dyn_into::<Element>().ok())
            .is_none_or(|modal| !modal.contains(Some(control)))
    })
}

// Only a synchronous, admitted presentation scope survives a remount. No
// element, selection or native popup state is retained across replacement.
#[derive(Eq, PartialEq)]
struct OtherChatSortFocus {
    pairing: u32,
    project: String,
}

fn other_chat_sort_focus_scope(control: &Element) -> Option<OtherChatSortFocus> {
    let list = element("chat-list")?;
    if !control.is_connected()
        || !list.is_connected()
        || element(chat::OTHER_CHAT_SORT_ID).as_ref() != Some(control)
        || control.parent_element().as_ref() != Some(&list)
        || control.dyn_ref::<HtmlSelectElement>()?.disabled()
        || control.dyn_ref::<HtmlElement>()?.offset_height() == 0
        || !other_chat_sort_visible(control)
        || BUSY.get()
        || rebind::preparing()
    {
        return None;
    }
    let project = control.get_attribute("data-project")?;
    SESSION.with_borrow(|s| {
        let snapshot = s.chat.snapshot.as_ref()?;
        let workspace = s.data.as_ref()?;
        (s.desktop
            && s.paired
            && s.ready
            && !s.menu
            && !s.start_stale
            && s.pending_revision.is_none()
            && !s.chat.pending
            && s.chat.error.is_none()
            && s.chat.other_chat_sortable()
            && snapshot.local
            && snapshot.project_id == project
            && workspace.project_id == project)
            .then(|| OtherChatSortFocus { pairing: PAIRING.get(), project })
    })
}

fn previous_other_chat_sort_focus() -> Option<OtherChatSortFocus> {
    other_chat_sort_focus_scope(&document().active_element()?)
}

fn restore_other_chat_sort_focus(previous: Option<OtherChatSortFocus>) {
    let Some(previous) = previous else {
        return;
    };
    // Earlier render focus decisions win. No fallback to a row or composer.
    if PAIRING.get() != previous.pairing
        || !document().active_element().is_none_or(|el| el.tag_name() == "BODY")
    {
        return;
    }
    let Some(control) = element(chat::OTHER_CHAT_SORT_ID) else {
        return;
    };
    if other_chat_sort_focus_scope(&control).as_ref() != Some(&previous) {
        return;
    }
    if let Ok(control) = control.dyn_into::<HtmlElement>() {
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        let _ = control.focus_with_options(&options);
    }
}

// Leave the platform select's ordinary navigation/cancel/commit keys to
// the user agent. This is not a global shortcut exemption or a sort action.
fn other_chat_sort_native_key(key: &KeyboardEvent) -> bool {
    if !matches!(
        key.key().as_str(),
        "Escape" | "Enter" | "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight"
    ) {
        return false;
    }
    let Some(control) = key
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok())
    else {
        return false;
    };
    let Some(list) = element("chat-list") else {
        return false;
    };
    if element(chat::OTHER_CHAT_SORT_ID).as_ref() != Some(&control)
        || document().active_element().as_ref() != Some(&control)
        || control.parent_element().as_ref() != Some(&list)
        || control
            .dyn_ref::<HtmlSelectElement>()
            .is_none_or(|select| select.disabled())
        || !other_chat_sort_visible(&control)
    {
        return false;
    }
    let Some(project) = control.get_attribute("data-project") else {
        return false;
    };
    SESSION.with_borrow(|s| {
        s.desktop
            && s.paired
            && s.ready
            && !s.menu
            && s.chat.other_chat_sortable()
            && s.data.as_ref().is_some_and(|w| w.project_id == project)
            && s.chat.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.local && snapshot.project_id == project
            })
    })
}

fn change_other_chat_sort(control: &Element, trusted: bool) -> Option<()> {
    if element(chat::OTHER_CHAT_SORT_ID).as_ref() != Some(control) {
        return None;
    }
    let select = control.dyn_ref::<HtmlSelectElement>()?;
    let project = control.get_attribute("data-project")?;
    let list = element("chat-list")?;
    if control.parent_element().as_ref() != Some(&list) {
        return None;
    }
    let prior = SESSION.with_borrow(|s| {
        let snapshot = s.chat.snapshot.as_ref()?;
        let workspace = s.data.as_ref()?;
        (s.desktop
            && s.paired
            && snapshot.local
            && snapshot.project_id == project
            && workspace.project_id == project)
            .then(|| s.chat.other_chat_sort_value())
    })?;
    let value = select.value();
    let update = (|| {
        if !trusted
            || select.disabled()
            || !other_chat_sort_visible(control)
            || BUSY.get()
            || rebind::preparing()
        {
            return None;
        }
        let rows = element(chat::OTHER_CHAT_ROWS_ID).filter(|rows| {
            rows.parent_element().as_ref() == Some(&list)
                && rows.get_attribute("data-project").as_ref() == Some(&project)
                && matches!(rows.closest("[inert], [hidden]"), Ok(None))
        })?;
        let options = control.query_selector_all("option").ok()?;
        if options.length() != 3 {
            return None;
        }
        let options: Vec<_> = (0..options.length())
            .map(|i| options.item(i)?.dyn_into::<Element>().ok())
            .collect::<Option<_>>()?;
        if !options.iter().zip(["server", "title-asc", "title-desc"]).all(|(option, expected)| {
            option.get_attribute("value").as_deref() == Some(expected)
        })
        {
            return None;
        }
        let markup = SESSION.with_borrow_mut(|s| {
            if !s.desktop
                || !s.paired
                || !s.ready
                || s.menu
                || s.start_stale
                || s.pending_revision.is_some()
                || s.data.as_ref().is_none_or(|w| w.project_id != project)
                || !s.chat.other_chat_sortable()
            {
                return None;
            }
            // Do not adopt an old mounted list even if its project still
            // matches: every row must correspond to the accepted projection.
            let expected = chat::ordered_other_chats(&s.chat);
            let children = rows.children();
            if children.length() as usize != expected.len()
                || !expected.iter().enumerate().all(|(i, (index, thread))| {
                    children.item(i as u32).is_some_and(|row| {
                        // HTML parsing normalizes source CR/CRLF and NUL in
                        // an attribute. The original title remains the key.
                        let title = thread.title
                            .replace("\r\n", "\n")
                            .replace('\r', "\n")
                            .replace('\0', "\u{fffd}");
                        row.id() == format!("chat-row-{index}")
                            && row.get_attribute("data-action").as_deref() == Some("chat.open")
                            && row.get_attribute("data-id").as_deref() == Some(thread.id.as_str())
                            && row.get_attribute("title").as_deref() == Some(title.as_str())
                            && !row.has_attribute("data-archived")
                            && !row.has_attribute("data-pinned")
                    })
                })
            {
                return None;
            }
            drop(expected);
            if !s.chat.choose_other_chat_sort(&project, &value) {
                return None;
            }
            Some(chat::other_chat_rows(&s.chat).into_string())
        })?;
        Some((rows, options, markup))
    })();
    let Some((rows, options, markup)) = update else {
        // A stale/pending native selection must not display an uncommitted mode.
        select.set_value(prior);
        return None;
    };
    for option in options {
        if option.get_attribute("value").as_deref() == Some(value.as_str()) {
            let _ = option.set_attribute("selected", "");
        } else {
            let _ = option.remove_attribute("selected");
        }
    }
    // Native select focus is not touched. If a platform left a rail row
    // focused during pointer selection, retain that exact row, never its
    // new ordinal or a different row, and never steal focus from a control.
    let previous_row = document()
        .active_element()
        .filter(|row| {
            row.parent_element().as_ref() == Some(&rows)
                && row.get_attribute("data-action").as_deref() == Some("chat.open")
        })
        .and_then(|row| Some((row.id(), row.get_attribute("data-id")?)));
    select.set_value(&value);
    rows.set_inner_html(&markup);
    if let Some((id, chat_id)) = previous_row {
        if document().active_element().is_none_or(|el| el.tag_name() == "BODY")
            && other_chat_sort_visible(control)
        {
            if let Some(row) = element(&id)
                .filter(|row| {
                    row.parent_element().as_ref() == Some(&rows)
                        && row.get_attribute("data-id").as_ref() == Some(&chat_id)
                        && matches!(row.closest("[inert], [hidden]"), Ok(None))
                })
                .and_then(|row| row.dyn_into::<HtmlElement>().ok())
                .filter(|row| row.offset_width() > 0)
            {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(true);
                let _ = row.focus_with_options(&options);
            }
        }
    }
    Some(())
}

// The only new UI route is ordinary Mission navigation. Keep authoritative
// row witnesses in Rust, never in attributes or an approval payload.
struct MissionApprovalNavMount {
    root: Element,
    pairing: u32,
    report: Option<view::MissionApprovalNavReport>,
}

struct MissionApprovalNavNodes {
    root: Element,
    summary: Element,
    label: Element,
    note: Element,
    rows: Element,
}

fn mission_approval_unique(selector: &str) -> Option<Element> {
    let nodes = document().query_selector_all(selector).ok()?;
    if nodes.length() != 1 { return None; }
    nodes.item(0)?.dyn_into::<Element>().ok().filter(|el| el.is_connected())
}

impl MissionApprovalNavNodes {
    fn current() -> Option<Self> {
        let root = mission_approval_unique("#mission-approval-queue")?;
        if mission_approval_unique("#app #workspace #project-nav #nav-history > #mission-list > #mission-approval-queue").as_ref() != Some(&root) {
            return None;
        }
        for ancestor in ["#app", "#workspace", "#project-nav", "#nav-history", "#mission-list"] {
            if !mission_approval_unique(ancestor)?.contains(Some(&root)) { return None; }
        }
        let summary = mission_approval_unique("#mission-approval-queue-summary")?;
        let label = mission_approval_unique("#mission-approval-queue-label")?;
        let note = mission_approval_unique("#mission-approval-queue-note")?;
        let rows = mission_approval_unique("#mission-approval-queue-rows")?;
        if root.tag_name() != "DETAILS" || summary.tag_name() != "SUMMARY"
            || label.tag_name() != "SPAN" || note.tag_name() != "P" || rows.tag_name() != "DIV"
            || label.parent_element().as_ref() != Some(&summary)
            || [&summary, &note, &rows].iter().any(|el| el.parent_element().as_ref() != Some(&root))
        { return None; }
        Some(Self { root, summary, label, note, rows })
    }

    fn buttons(&self, report: &view::MissionApprovalNavReport) -> Option<Vec<Element>> {
        let children = self.rows.query_selector_all(":scope > *").ok()?;
        let all = self.root.query_selector_all("[data-mission-approval-open]").ok()?;
        if children.length() as usize != report.rows.len() || all.length() != children.length() {
            return None;
        }
        let mut buttons = Vec::with_capacity(report.rows.len());
        for (i, row) in report.rows.iter().enumerate() {
            let button = children.item(i as u32)?.dyn_into::<Element>().ok()?;
            if button.tag_name() != "BUTTON" || !button.is_connected()
                || button.get_attribute("type").as_deref() != Some("button")
                || button.has_attribute("data-action") || button.has_attribute("data-id")
                || button.get_attribute("data-mission-approval-open").as_deref() != Some(row.index.to_string().as_str())
                || button.parent_element().as_ref() != Some(&self.rows)
                || all.item(i as u32)?.dyn_into::<Element>().ok().as_ref() != Some(&button)
            { return None; }
            buttons.push(button);
        }
        Some(buttons)
    }
}

fn mission_approval_modal_clear() -> bool {
    matches!(document().query_selector("dialog[open], [aria-modal=true]"), Ok(None))
        && !drawer::covering()
}

fn mission_approval_navigation_ready() -> bool {
    !BUSY.get() && !chatting::role_transport_busy()
        && STOPS.with_borrow(|stops| stops.0.is_empty())
        && !patch::reviewing() && mission_approval_modal_clear()
        && SESSION.with_borrow(view::mission_approval_nav_ready)
}

fn mission_approval_visible(button: &Element) -> bool {
    button.is_connected()
        && matches!(button.closest("[inert], [hidden], [aria-hidden=true]"), Ok(None))
        && button.dyn_ref::<HtmlElement>().is_some_and(|el| el.offset_width() > 0 && el.offset_height() > 0)
        && mission_approval_modal_clear()
}

// No identity in DOM or transport. A render edge owns exactly one actual
// scaffold, a pairing/navigation epoch and the accepted typed readback.
struct TaskReviewSetupMount {
    root: Element,
    pairing: u32,
    navigation: u32,
    report: view::TaskReviewSetupReport,
}

fn task_review_setup_wipe(root: &Element) {
    root.set_text_content(None);
    let _ = root.set_attribute("hidden", "");
}

fn task_review_setup_retire() {
    if let Some(mount) = TASK_REVIEW_SETUP_MOUNT.take() {
        task_review_setup_wipe(&mount.root);
    }
}

fn task_review_setup_node() -> Option<Element> {
    const ROOT: &str = "#mission-review-setup-target";
    const CURRENT: &str = "#app #workspace #mission-workspace #conversation > #feed > .column > section.mission-thread > .run-progress > section.approval[aria-label='Mission approval'] > section#mission-review-setup-target";
    let nodes = document().query_selector_all(ROOT).ok()?;
    if nodes.length() != 1 {
        // No duplicate node may retain a display, even if the mounted
        // reference now points to a disconnected or replaced element.
        for index in 0..nodes.length() {
            if let Some(node) = nodes.item(index).and_then(|n| n.dyn_into::<Element>().ok()) {
                task_review_setup_wipe(&node);
            }
        }
        return None;
    }
    let root = nodes.item(0)?.dyn_into::<Element>().ok()?;
    if !root.is_connected() || !root.matches(CURRENT).unwrap_or(false) {
        task_review_setup_wipe(&root);
        return None;
    }
    Some(root)
}

fn task_review_setup_mount() {
    task_review_setup_retire();
    // Native provider/project preparation is an access/display boundary.
    // Even a deliberate in-flight readback must not acquire or paint a
    // proof while the previous native surface is being retired.
    if rebind::preparing() { return; }
    // No optional typed subject means no additional DOM work on ordinary
    // direct chats, Missions without a setup gate or legacy readbacks.
    let Some(report) = SESSION.with_borrow(|s| s.data.as_ref().and_then(|w| view::task_review_setup_report(s, w))) else { return; };
    let Some(root) = task_review_setup_node() else { return; };
    // Only full draw/the actual optimized Mission replacement create this
    // empty hidden scaffold. Ordinary readback sync cannot acquire a node.
    if !root.has_attribute("hidden") || root.first_child().is_some() {
        task_review_setup_wipe(&root);
        return;
    }
    TASK_REVIEW_SETUP_MOUNT.replace(Some(TaskReviewSetupMount {
        root, pairing: PAIRING.get(), navigation: NAVIGATION.get(), report,
    }));
}

fn task_review_setup_sync() {
    if rebind::preparing() {
        task_review_setup_retire();
        return;
    }
    // Without an owned mount no proof bytes were rendered. Do not query the
    // DOM on ordinary chat and inspector updates merely to find no subject.
    if TASK_REVIEW_SETUP_MOUNT.with_borrow(|slot| slot.is_none()) { return; }
    let node = task_review_setup_node();
    let current = SESSION.with_borrow(|s| s.data.as_ref().and_then(|w| view::task_review_setup_report(s, w)));
    TASK_REVIEW_SETUP_MOUNT.with_borrow_mut(|slot| {
        let Some(mount) = slot.as_ref() else {
            if let Some(root) = node.as_ref() { task_review_setup_wipe(root); }
            return;
        };
        let matches = node.as_ref() == Some(&mount.root)
            && mount.pairing == PAIRING.get()
            && mount.navigation == NAVIGATION.get()
            && current.as_ref() == Some(&mount.report);
        if !matches {
            task_review_setup_wipe(&mount.root);
            if let Some(root) = node.as_ref() { task_review_setup_wipe(root); }
            *slot = None;
            return;
        }
        // Busy temporarily removes the text. A full unchanged authenticated
        // readback may restore the same scope; a hint, denial or any other
        // mismatch above retires it until a real render.
        if BUSY.get() {
            task_review_setup_wipe(&mount.root);
        } else if mount.root.has_attribute("hidden") {
            mount.root.set_inner_html(&view::task_review_setup_body(&mount.report).into_string());
            let _ = mount.root.remove_attribute("hidden");
        }
    });
}

fn mission_approval_sync() {
    mission_page::sync();
    workspace::memory_scope_sync();
    task_review_setup_sync();
    task_prerequisites::sync();
    let Some(nodes) = MissionApprovalNavNodes::current() else {
        MISSION_APPROVAL_NAV.replace(None);
        return;
    };
    let (available, report) = SESSION.with_borrow(|s| (
        view::mission_approval_nav_available(s),
        s.data.as_ref().and_then(|w| view::mission_approval_nav_report(s, w)),
    ));
    let pairing = PAIRING.get();
    let replaced = MISSION_APPROVAL_NAV.with_borrow(|mount| mount.as_ref().is_none_or(|mount|
        mount.root != nodes.root || mount.pairing != pairing || mount.report != report));
    let owned_focus = replaced && document().active_element().is_some_and(|el| nodes.rows.contains(Some(&el)));
    if replaced {
        nodes.rows.set_inner_html(&view::mission_approval_nav_rows(report.as_ref()).into_string());
    }
    if nodes.root.has_attribute("hidden") == available {
        if available { let _ = nodes.root.remove_attribute("hidden"); }
        else { let _ = nodes.root.set_attribute("hidden", ""); }
    }
    let label = view::mission_approval_nav_label(report.as_ref());
    if nodes.label.text_content().as_deref() != Some(&label) {
        nodes.label.set_text_content(Some(&label));
    }
    let buttons = report.as_ref().and_then(|report| nodes.buttons(report));
    let ready = buttons.is_some() && mission_approval_navigation_ready();
    // The native picker may temporarily shield the whole root with inert,
    // then restore it without a readback. Physical visibility and preparing
    // are checked at activation; never strand a logically current cue after
    // that transient cover is released.
    let note = if report.is_none() {
        "Refresh workspace to check Mission approvals."
    } else if report.as_ref().is_some_and(|report| report.rows.is_empty()) {
        "No Mission approvals awaiting a decision."
    } else if ready {
        "Open a Mission to inspect its current approval."
    } else {
        "Mission approval navigation is temporarily unavailable."
    };
    if nodes.note.text_content().as_deref() != Some(note) {
        nodes.note.set_text_content(Some(note));
    }
    if let Some(buttons) = buttons {
        for button in buttons {
            if button.has_attribute("disabled") == ready {
                if ready { let _ = button.remove_attribute("disabled"); }
                else { let _ = button.set_attribute("disabled", ""); }
            }
        }
    }
    if replaced {
        MISSION_APPROVAL_NAV.replace(Some(MissionApprovalNavMount {
            root: nodes.root.clone(), pairing, report,
        }));
    }
    // Only a removed queue-owned focus may fall back to its still-visible
    // disclosure. Do not focus a Mission automatically or steal composer focus.
    if owned_focus && available && !rebind::preparing() && mission_approval_visible(&nodes.summary)
        && document().active_element().is_some_and(|el| el.tag_name() == "BODY")
    {
        if let Some(summary) = nodes.summary.dyn_ref::<HtmlElement>() {
            let opts = web_sys::FocusOptions::new();
            opts.set_prevent_scroll(true);
            let _ = summary.focus_with_options(&opts);
        }
    }
}

fn mission_approval_click(event: &Event, target: &Element) -> bool {
    let Ok(Some(button)) = target.closest("button[data-mission-approval-open]") else { return false; };
    event.prevent_default();
    if !event.is_trusted() || button.has_attribute("disabled")
        || rebind::preparing() || insert::pending() || !mission_approval_visible(&button)
        || !mission_approval_navigation_ready()
    { return true; }
    let Some(nodes) = MissionApprovalNavNodes::current() else { return true; };
    if !nodes.root.has_attribute("open") || !element("nav-history").is_some_and(|el| el.has_attribute("open")) {
        return true;
    }
    let report = SESSION.with_borrow(|s| s.data.as_ref().and_then(|w| view::mission_approval_nav_report(s, w)));
    let Some(report) = report else { return true; };
    let matches = MISSION_APPROVAL_NAV.with_borrow(|mount| mount.as_ref().is_some_and(|mount|
        mount.root == nodes.root && mount.pairing == PAIRING.get() && mount.report.as_ref() == Some(&report)));
    if !matches { return true; }
    let Some(buttons) = nodes.buttons(&report) else { return true; };
    let Some(index) = buttons.iter().position(|node| *node == button) else { return true; };
    let Some(row) = report.rows.get(index) else { return true; };
    let id = row.mission.clone();
    action("mission", Some(id));
    true
}

fn draw() {
    export_view::retire();
    palette::loaded_draw();
    task_review_setup_retire();
    reading_place::before_leave();
    let previous_sort = previous_other_chat_sort_focus();
    let previous_filter = previous_task_filter_focus();
    SESSION.with_borrow_mut(Session::sync_task_status_filter);
    insert::clear();
    picker::clear();
    if !SESSION.with_borrow(|s| s.paired) {
        reading_place::clear_boundary();
        settings::close();
        cockpit::reset();
        let next_pairing = PAIRING.get().wrapping_add(1);
        relay_dom::retire_role_access(next_pairing);
        PAIRING.set(next_pairing);
        chatting::session_info::retire();
        STOPS.replace(PendingStops::default());
    }
    let scroll = element("feed").map(|e| e.scroll_top()).unwrap_or_default();
    let objective_focused = document()
        .active_element()
        .is_some_and(|el| el.id() == "objective");
    mission_draft::capture();
    let question = input_text("question").map(|e| e.value());
    let root = element("app").unwrap_throw();
    SESSION.with_borrow(|s| root.set_inner_html(&s.render()));
    settings::restore_shortcut_hints();
    worktrees::detached();
    workspace::detached();
    palette::activate();
    events::sync(false);
    chatting::sync();
    if let Some(el) = element("feed") {
        el.set_scroll_top(scroll);
    }
    mission_draft::restore(objective_focused && element("mission-search").is_none());
    sync_mission_budget();
    if let (Some(el), Some(value)) = (input_text("question"), question) {
        el.set_value(&value);
    }
    if let Some(el) = element("busy") {
        el.set_text_content(BUSY.get().then_some("Waiting for the server…"));
    }
    palette::reveal_current();
    if let Some(previous) = previous_filter {
        restore_task_filter_focus(previous);
    }
    if SESSION.with_borrow(|s| s.inspect) {
        drawer::sync();
    }
    restore_other_chat_sort_focus(previous_sort);
    reading_place::mounted();
    if BUSY.get() || rebind::preparing() { mission_handoff::retire(); }
    relay_dom::sync_role_controls();
    task_review_setup_mount();
    task_prerequisites::mount();
    mission_approval_sync();
    mark("dreaming:dom-commit");
}

// A receipt that no longer owns navigation may update the rail, but a
// replacement render must not move focus away from the current conversation.
// Never refocus through an overlay or move focus from another active control.
fn draw_retaining_conversation() {
    // Resume the old conversation's native focus and caret before taking
    // the preservation witness. Closing inside draw() would restore them
    // to a node about to be replaced, after the capture saw a modal control.
    if palette::loaded_mode_active() {
        palette::loaded_draw();
    }
    let previous = document()
        .active_element()
        .map(|el| el.id())
        .filter(|id| matches!(id.as_str(), "feed" | "message"));
    chatting::remember_selection();
    draw();
    if let Some(id) = previous {
        if document()
            .active_element()
            .is_some_and(|el| el.tag_name() == "BODY")
        {
            if let Some(control) = element(&id)
                .filter(|el| el.closest("[inert], [hidden]").ok().flatten().is_none())
                .and_then(|el| el.dyn_into::<HtmlElement>().ok())
                .filter(|el| el.offset_width() > 0)
            {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(true);
                let _ = control.focus_with_options(&options);
            }
        }
    }
    chatting::restore_selection();
}

// Limit only the browser's wait, not the server operation. Hold this guard
// until the response body settles. Drop disarms early completions, including
// superseded Starts and Stops, without cancelling any other request.
struct ReadbackDeadline {
    signal: AbortSignal,
    controller: AbortController,
    timer: i32,
    _abort: Closure<dyn FnMut()>,
}

impl ReadbackDeadline {
    fn arm() -> Result<Self, JsValue> {
        let controller = AbortController::new()?;
        let signal = controller.signal();
        let timer_controller = controller.clone();
        let abort = Closure::wrap(Box::new(move || timer_controller.abort()) as Box<dyn FnMut()>);
        let timer = web_sys::window()
            .unwrap_throw()
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                abort.as_ref().unchecked_ref(),
                10_000,
            )?;
        Ok(Self {
            signal,
            controller,
            timer,
            _abort: abort,
        })
    }
}

impl Drop for ReadbackDeadline {
    fn drop(&mut self) {
        if let Some(window) = web_sys::window() {
            window.clear_timeout_with_handle(self.timer);
        }
    }
}

async fn fetch(path: &str, body: Option<String>) -> Result<Response, JsValue> {
    send(path, body, None).await
}

async fn send(
    path: &str,
    body: Option<String>,
    deadline: Option<&ReadbackDeadline>,
) -> Result<Response, JsValue> {
    // Any other authenticated native API can rotate access or change the
    // accepted workspace. The two existing Chat GET owners retire before
    // dispatch and alone may establish a new loaded-search read witness.
    if path.starts_with("/api/") && !(path == "/api/v1/chat" && body.is_none()) {
        palette::retire_loaded_read();
    }
    let init = RequestInit::new();
    if let Some(deadline) = deadline {
        init.set_signal(Some(&deadline.signal));
    }
    let desktop = SESSION.with_borrow(|s| s.desktop);
    init.set_credentials(if desktop {
        RequestCredentials::Omit
    } else {
        RequestCredentials::SameOrigin
    });
    init.set_cache(RequestCache::NoStore);
    init.set_mode(RequestMode::SameOrigin);
    init.set_redirect(RequestRedirect::Error);
    if let Some(text) = body.as_deref() {
        init.set_method("POST");
        init.set_body_opt_str(Some(text));
    }
    let request = Request::new_with_str_and_init(path, &init)?;
    if desktop {
        // Non-secret request marker, never an access credential. The native
        // adapter owns the actual session outside the renderer.
        request.headers().set("x-dreaming-view", "workspace")?;
    }
    if body.is_none() && path == "/api/v1/chat" {
        // A read hint, never an access credential. Both transports still
        // authorize each read and send full command receipts.
        SESSION.with_borrow(|s| {
            let key = s
                .chat
                .snapshot
                .as_ref()
                .and_then(chat::Snapshot::prefix_request);
            request
                .headers()
                .set("x-dreaming-chat-prefix", key.as_deref().unwrap_or("v1"))
        })?;
    }
    if body.is_some() {
        request.headers().set("Content-Type", "application/json")?;
    }
    let future = JsFuture::from(web_sys::window().unwrap_throw().fetch_with_request(&request));
    if path == "/api/v1/messages/role" {
        // The browser now owns the network bytes. Do not retain Rust body or
        // JS request/init handles in the role callback while waiting. Aborting
        // this wait is not a guarantee that the host did not receive/commit it.
        drop(body);
        drop(init);
        drop(request);
        return future.await?.dyn_into();
    }
    future.await?.dyn_into()
}

enum Failure {
    Denied(u16),
    OutOfDate,
    Rejected,
    Invalid,
    Unconfirmed,
}

async fn readback(action: &str, body: Option<String>) -> Result<Workspace, Failure> {
    let desktop = SESSION.with_borrow(|s| s.desktop);
    let bounded = desktop || matches!(action, "start" | "stop" | "mission.approval");
    let deadline = bounded
        .then(ReadbackDeadline::arm)
        .transpose()
        .map_err(|_| Failure::Unconfirmed)?;
    let response = match action {
        "refresh" => send("/api/v1/workspace", None, deadline.as_ref()).await,
        "pair" => {
            let p = fetch("/api/v1/pair", body)
                .await
                .map_err(|_| Failure::Unconfirmed)?;
            if !p.ok() {
                return Err(Failure::Denied(403));
            }
            fetch("/api/v1/workspace", None).await
        }
        _ => send("/api/v1/commands", body, deadline.as_ref()).await,
    }
    .map_err(|_| Failure::Unconfirmed)?;
    match response.status() {
        status @ (401 | 403) => Err(Failure::Denied(status)),
        409 => Err(Failure::OutOfDate),
        422 => Err(Failure::Rejected),
        200 => {
            // A 200 header alone cannot confirm Start or Stop.
            let unreadable = |_| {
                if deadline.is_some() {
                    Failure::Unconfirmed
                } else {
                    Failure::Invalid
                }
            };
            let promise = response.text().map_err(unreadable)?;
            let text = JsFuture::from(promise)
                .await
                .map_err(unreadable)?
                .as_string()
                .ok_or(Failure::Invalid)?;
            serde_json::from_str(&text).map_err(|_| Failure::Invalid)
        }
        // Only a transport failure or a retired native service may retry.
        other if desktop && action == "refresh" && other != 503 => Err(Failure::Invalid),
        _ => Err(Failure::Unconfirmed),
    }
}

// Local optional budget controls only. No route, request, provider or grant.
const BUDGET_FIELDS: [&str; 3] = [
    "mission-budget-time", "mission-budget-turns", "mission-budget-depth",
];

fn budget_unique(id: &str) -> Option<Element> {
    let elements = document().query_selector_all(&format!("#{id}")).ok()?;
    if elements.length() != 1 { return None; }
    let node = elements.item(0)?.dyn_into::<Element>().ok()?;
    (node.is_connected() && element(id).as_ref() == Some(&node)).then_some(node)
}

fn budget_start_form() -> Option<Element> {
    let forms = document().query_selector_all("#conversation form[data-action='start']").ok()?;
    if forms.length() != 1 { return None; }
    let form = forms.item(0)?.dyn_into::<Element>().ok()?;
    let objective = budget_unique("objective")?;
    (form.is_connected()
        && objective.closest("form[data-action='start']").ok()?? == form).then_some(form)
}

fn budget_slot() -> Option<Element> {
    let slot = budget_unique("mission-budget-slot")?;
    let form = budget_start_form()?;
    let dock = form.parent_element()?;
    (slot.parent_element().as_ref() == Some(&dock)
        && slot.closest("form").ok()?.is_none()
        && slot.closest("#conversation").ok()?.is_some()
        && form.is_connected()).then_some(slot)
}

fn budget_owned(id: &str) -> Option<Element> {
    let slot = budget_slot()?;
    let panel = budget_unique("mission-budget")?;
    let control = budget_unique(id)?;
    (slot.contains(Some(&panel)) && panel.contains(Some(&control))
        && control.closest("form").ok()?.is_none()
        && !control.has_attribute("form")).then_some(control)
}

fn budget_controls_available() -> bool {
    !BUSY.get() && !rebind::preparing()
        && document().query_selector("dialog[open]").is_ok_and(|dialog| dialog.is_none())
        && SESSION.with_borrow(|s| s.paired && !s.chat.open && s.mission().is_none()
            && !s.menu && !s.nav && (!s.inspect || !overlays_main()))
}

fn budget_interactive(control: &Element, id: &str) -> bool {
    budget_owned(id).as_ref() == Some(control)
        && budget_controls_available()
        && budget_unique("mission-budget").is_some_and(|panel| panel.has_attribute("open"))
        && !control.has_attribute("disabled")
        && control.closest("[inert], [hidden]").is_ok_and(|parent| parent.is_none())
}

fn sync_mission_budget() {
    if element("mission-budget-slot").is_none() { return; }
    let Some(slot) = budget_slot() else { return };
    let show = SESSION.with_borrow_mut(|s| {
        s.invalidate_budget_if_needed();
        s.budget_visible()
    });
    if show {
        let _ = slot.remove_attribute("hidden");
        if budget_unique("mission-budget").is_none() {
            slot.set_inner_html(&SESSION.with_borrow(|s| view::mission_budget_panel(s).into_string()));
        }
    } else {
        let _ = slot.set_attribute("hidden", "");
        if slot.first_child().is_some() { slot.set_text_content(None); }
    }
    if show {
        let (limits, summary, message, apply, dirty) = SESSION.with_borrow(|s| (
            s.mission_budget.limits, s.budget_summary(), s.budget_message(),
            s.budget_can_apply(), s.mission_budget.dirty(),
        ));
        let editable = budget_controls_available();
        for (id, value) in BUDGET_FIELDS.into_iter().zip([
            limits.time.value(), limits.turns.value(), limits.depth.value()
        ]) {
            if let Some(select) = budget_owned(id).and_then(|el| el.dyn_into::<HtmlSelectElement>().ok()) {
                if select.form().is_none() {
                    if select.value() != value { select.set_value(&value); }
                    select.set_disabled(!editable);
                }
            }
        }
        for (id, text) in [("mission-budget-summary", summary), ("mission-budget-status", message)] {
            if let Some(node) = budget_owned(id) {
                if node.text_content().as_deref() != Some(text) {
                    node.set_text_content(Some(text));
                }
            }
        }
        for (id, enabled) in [("mission-budget-apply", editable && apply), ("mission-budget-off", editable && dirty)] {
            if let Some(button) = budget_owned(id) {
                if enabled { let _ = button.remove_attribute("disabled"); }
                else { let _ = button.set_attribute("disabled", ""); }
            }
        }
    }
    if let Ok(Some(button)) = document().query_selector("form[data-action=start] button.primary") {
        let ready = SESSION.with_borrow(|s| s.start_submit_ready()
            && !(BUSY.get() && s.mission_budget.dirty()));
        if ready { let _ = button.remove_attribute("disabled"); }
        else { let _ = button.set_attribute("disabled", ""); }
        let _ = button.set_attribute("aria-describedby",
            if show { "start-info mission-budget-status" } else { "start-info" });
    }
}

fn budget_lead_matches() -> bool {
    let Some(form) = budget_start_form() else { return false };
    let Some(lead) = budget_unique("lead").and_then(|node| node.dyn_into::<HtmlSelectElement>().ok()) else { return false };
    let selected = lead.value();
    lead.form().is_some_and(|owner| owner.unchecked_ref::<Element>() == &form)
        && SESSION.with_borrow(|s| s.profile.as_deref() == Some(selected.as_str()))
}

fn budget_values_match(limits: MissionBudgetLimits) -> bool {
    BUDGET_FIELDS.into_iter().zip([
        limits.time.value(), limits.turns.value(), limits.depth.value()
    ]).all(|(id, value)| budget_owned(id)
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
        .is_some_and(|select| select.form().is_none() && select.value() == value))
}

const BUDGET_CONTROL_MISMATCH: &str =
    "Check the current Mission budget controls, then Apply or choose Off before Start. Refresh if they are unavailable.";

fn budget_start_witness() -> bool {
    if !budget_controls_available() || !budget_lead_matches() { return false; }
    let (limits, summary, message) = SESSION.with_borrow(|s| (
        s.mission_budget.limits, s.budget_summary(), s.budget_message()
    ));
    let Some(panel) = budget_unique("mission-budget") else { return false };
    if !panel.closest("[inert], [hidden]").is_ok_and(|parent| parent.is_none())
        || budget_owned("mission-budget-summary").and_then(|n| n.text_content()).as_deref() != Some(summary)
        || budget_owned("mission-budget-status").and_then(|n| n.text_content()).as_deref() != Some(message)
    {
        return false;
    }
    budget_values_match(limits)
}

fn budget_change(target: &Element, trusted: bool) -> bool {
    let id = target.id();
    if !BUDGET_FIELDS.contains(&id.as_str()) { return false; }
    if trusted && budget_interactive(target, &id) {
        if let Some(control) = target.dyn_ref::<HtmlSelectElement>() {
            if !control.disabled() && control.form().is_none() {
                SESSION.with_borrow_mut(|s| { s.mission_budget.edit(&id, &control.value()); });
            }
        }
    }
    sync_mission_budget();
    true
}

fn budget_action(button: &Element, name: &str, trusted: bool) {
    let id = match name {
        "mission-budget.apply" => "mission-budget-apply",
        "mission-budget.off" => "mission-budget-off",
        _ => return,
    };
    if trusted && budget_interactive(button, id) && button.tag_name() == "BUTTON"
        && button.get_attribute("type").as_deref() == Some("button")
    {
        let matches_visible = name == "mission-budget.off" ||
            (budget_lead_matches() && budget_values_match(SESSION.with_borrow(|s| s.mission_budget.limits)));
        SESSION.with_borrow_mut(|s| {
            let changed = if name == "mission-budget.apply" {
                if matches_visible {
                    s.apply_budget()
                } else {
                    s.mission_budget.mode = MissionBudgetMode::Pending;
                    s.mission_budget.invalidate();
                    s.notice = Some(BUDGET_CONTROL_MISMATCH.into());
                    false
                }
            } else {
                s.mission_budget = MissionBudgetDraft::default();
                true
            };
            if changed && s.notice.as_deref().is_some_and(|n|
                n == BUDGET_PENDING || n == BUDGET_INVALID || n == BUDGET_CONTROL_MISMATCH)
            {
                s.notice = None;
            }
        });
        if let Some(notices) = element("notices") {
            notices.set_inner_html(&SESSION.with_borrow(|s| view::notice(s).into_string()));
        }
    }
    sync_mission_budget();
}

fn update_start_info() {
    runtime_activity::sync();
    if SESSION.with_borrow(|s| s.start_stale || s.pending_revision.is_some()) {
        palette::retire_loaded_read();
        mission_handoff::retire();
    }
    if SESSION.with_borrow(|s| s.start_stale) {
        palette::decisions_changed();
    }
    if SESSION.with_borrow_mut(|s| s.start_stale && s.chat.invalidate_local()) {
        chatting::render_controls();
    }
    // Never replace the composer or its pending input on a profile change.
    SESSION.with_borrow(|s| {
        if s.start_stale {
            picker::invalidate();
            profile_check::invalidate();
            insert::clear();
            skills::invalidate();
            changes::clear();
        }
        // A revision hint may be a revocation. Remove the old sample nodes
        // immediately, using the same rule as full and scoped rerenders. Do
        // not rebuild the editor, overwrite drafts or interrupt scoped Stop.
        if s.start_stale {
            if let Some(watch) = element("mission-watch") {
                let markup = s
                    .advisor_panel()
                    .map(|p| observation::section(s, p).into_string())
                    .unwrap_or_default();
                watch.set_outer_html(&markup);
            }
        }
        if let Some(info) = element("start-info") {
            info.set_inner_html(&view::start_info(s).into_string());
        }
        if let Ok(Some(button)) =
            document().query_selector("form[data-action=start] button.primary")
        {
            if s.start_submit_ready() {
                let _ = button.remove_attribute("disabled");
            } else {
                let _ = button.set_attribute("disabled", "");
            }
        }
    });
    relay_dom::sync_role_controls();
    mission_approval_sync();
    sync_mission_budget();
}

// Keep the editing node, its value and selection while displaying a rejected
// Start. Only a successful workspace readback or lost authorization replaces it.
fn composer_warning() -> bool {
    let Some(node) = element("notices").filter(|_| element("objective").is_some()) else {
        return false;
    };
    if !SESSION.with_borrow(|s| s.paired && s.data.is_some() && s.notice.is_some()) {
        return false;
    }
    SESSION.with_borrow(|s| node.set_inner_html(&view::notice(s).into_string()));
    if let Some(busy) = element("busy") {
        busy.set_text_content(None);
    }
    update_start_info();
    true
}

// In-memory witness for one Ask only. Pairing is the local owner epoch, never a credential.
#[derive(PartialEq, Eq)]
struct AskDraftScope {
    pairing: u32,
    project: String,
    private: (String, String, u64),
}

impl AskDraftScope {
    fn current(s: &Session) -> Option<Self> {
        if !s.paired { return None; }
        Some(Self {
            pairing: PAIRING.get(),
            project: s.data.as_ref()?.project_id.clone(),
            private: s.private_binding()?,
        })
    }
}

struct SubmittedAsk {
    scope: AskDraftScope,
    text: String,
}

impl SubmittedAsk {
    fn clear_on_ack(&self, current: Option<&AskDraftScope>, draft: &str) -> bool {
        // Never carry old private input across a rebind or revocation. Within the
        // same binding the ACK consumes only the exact untrimmed submitted text.
        current != Some(&self.scope) || draft == self.text
    }
}

#[cfg(test)]
#[test]
fn ask_ack_keeps_replacement_only_on_same_private_binding() {
    let scope = || AskDraftScope {
        pairing: 4, project: "project".into(),
        private: ("source".into(), "conversation".into(), 7),
    };
    let sent = SubmittedAsk { scope: scope(), text: " A🦀 ".into() };
    assert!(sent.clear_on_ack(Some(&scope()), " A🦀 "));
    for draft in ["B", "A🦀", "", " A🦀  "] {
        assert!(!sent.clear_on_ack(Some(&scope()), draft));
    }
    assert!(sent.clear_on_ack(None, "B"));
    for changed in [
        AskDraftScope { pairing: 5, ..scope() },
        AskDraftScope { project: "other".into(), ..scope() },
        AskDraftScope { private: ("other".into(), "conversation".into(), 7), ..scope() },
        AskDraftScope { private: ("source".into(), "other".into(), 7), ..scope() },
        AskDraftScope { private: ("source".into(), "conversation".into(), 8), ..scope() },
    ] {
        assert!(sent.clear_on_ack(Some(&changed), "B"));
    }
}

fn submit(action: String, body: Option<String>) {
    submit_with_page_refresh(action, body, None);
}

fn submit_with_page_refresh(
    action: String,
    body: Option<String>,
    page_refresh: Option<mission_page::RefreshWitness>,
) {
    submit_with_witness(action, body, page_refresh, None);
}

fn submit_with_witness(
    action: String,
    body: Option<String>,
    page_refresh: Option<mission_page::RefreshWitness>,
    submitted_ask: Option<SubmittedAsk>,
) {
    // A Stop can supersede pending readback. Late responses must not resurrect state.
    if rebind::preparing() || (BUSY.get() && action != "stop") {
        return;
    }
    let check_target = (action == "profile.preflight")
        .then(|| SESSION.with_borrow(|s| s.profile.clone()))
        .flatten();
    let submitted_objective = (action == "start").then(mission_draft::submitted).flatten();
    if action == "start" && SESSION.with_borrow(|s| s.mission_budget.applied().is_some())
        && submitted_objective.is_none()
    {
        return;
    }
    let start_view = (action == "start").then(|| (PAIRING.get(), NAVIGATION.get()));
    let sequence = SEQUENCE.get().wrapping_add(1);
    // Check before advancing SEQUENCE: a duplicate must not take ownership
    // of the first Stop's pending indicator or its authenticated response.
    if action == "stop"
        && !SESSION.with_borrow(|s| STOPS.with_borrow_mut(|p| p.reserve(s, sequence)))
    {
        return;
    }
    BUSY.set(true);
    sync_mission_budget();
    palette::retire_loaded_read();
    mission_handoff::retire();
    relay_dom::sync_role_controls();
    mission_approval_sync();
    let role_read_stamp = relay_dom::role_access_stamp();
    SEQUENCE.set(sequence);
    if let Some(el) = element("busy") {
        let opening = action == "refresh" && SESSION.with_borrow(|s| s.desktop && !s.paired);
        el.set_text_content(Some(if opening {
            "Opening workspace…"
        } else {
            "Waiting for the server…"
        }));
    }
    spawn_local(async move {
        let observation = cockpit::begin();
        let (mut reply, uncertain) = recovery::request(sequence, &action, body).await;
        // Release even on transport errors and superseded responses. Only
        // the latest sequence can still affect the displayed workspace.
        if action == "stop" {
            STOPS.with_borrow_mut(|p| p.release(sequence));
        }
        if SEQUENCE.get() != sequence
            || start_view.is_some_and(|(paired, _)| PAIRING.get() != paired)
        {
            mission_approval_sync();
            return;
        }
        let owns_view = start_view.is_some_and(|(_, opened)| NAVIGATION.get() == opened);
        BUSY.set(false);
        if matches!(&reply, Err(Failure::Denied(_))) {
            // Some non-refresh 403s retain Session.paired. Retire the role
            // epoch before processing that denial as well as unpaired draw.
            relay_dom::retire_role_access(PAIRING.get());
        }
        if let Ok(snapshot) = reply.as_mut() {
            if SESSION.with_borrow(|s| {
                s.data.as_ref().is_none_or(|w| {
                    w.project_id == snapshot.project_id && w.revision <= snapshot.revision
                })
            }) {
                observation.observe(snapshot.router.get_or_insert(Value::Null), false);
            }
        }
        let refreshed = action == "refresh" && reply.is_ok();
        // Preserve open receipts, focus and the inspector only after the
        // authenticated GET returned the entire unchanged view. Still run
        // receive(), reconnect the event channel and mark the real readback.
        let keep_view = refreshed
            && reply
                .as_ref()
                .is_ok_and(|snapshot| SESSION.with_borrow(|s| s.unchanged_refresh(snapshot)))
            && element("workspace").is_some();
        // An earlier SSE hint may already have disabled and removed the
        // trigger. Never steal focus back from a draft or a different Lead.
        let restore_check = check_target.is_some()
            && !uncertain
            && reply.is_ok()
            && document()
                .active_element()
                .is_some_and(|el| el.id() == "check-lead" || el.tag_name() == "BODY");
        let mut handoff_fresh = false;
        let mut role_workspace_accepted = false;
        let mut accepted_objective = false;
        let mut ask_ack = false;
        let mut retain_refresh_chat = false;
        let mut late_insert = None;
        let mut reading_lost = SESSION.with_borrow(|s| {
            reading_place::workspace_before(s, if uncertain { None } else { reply.as_ref().ok() })
        });
        let page_refresh_selection = (!uncertain).then(||page_refresh.as_ref().and_then(|witness| mission_page::refresh_selection(witness, sequence, &action))).flatten();
        SESSION.with_borrow_mut(|s| {
            let binding = s.private_binding();
            s.ready = true;
            if matches!(reply, Err(Failure::OutOfDate | Failure::Invalid | Failure::Unconfirmed)) {
                s.start_stale = true;
                s.mission_budget.invalidate();
            }
            match reply {
                Ok(snapshot) => {
                    // Capture the chat currently displayed *now*, not the
                    // conversation that was selected when a delayed read began.
                    let chat_before_refresh = if refreshed && !keep_view {
                        s.chat_readback_view()
                    } else {
                        None
                    };
                    let budgeted = action == "start" && submitted_objective.as_ref().is_some_and(|sent| sent.budgeted());
                    let started = if action == "start" && !uncertain {
                        if let Some(sent) = submitted_objective.as_ref().filter(|sent| sent.budgeted()) {
                            sent.confirmed_budget_start(s, &snapshot)
                        } else {
                            snapshot.missions.iter().find(|m|
                                !s.data.as_ref().is_some_and(|d|d.missions.iter().any(|prev|prev.id==m.id))
                            ).map(|m|m.id.clone())
                        }
                    } else { None };
                    let budget_unconfirmed = budgeted && started.is_none();
                    // An explicit refresh may discover the first Mission while
                    // the owner is still composing a different objective.
                    let editing = (uncertain || budget_unconfirmed || matches!(action.as_str(),"refresh"|"profile.preflight"))
                        && input_text("objective").is_some_and(|el| uncertain || budget_unconfirmed || !el.value().is_empty());
                    let insert = if !owns_view && late_start::can_retain(s) {
                        started.as_ref().and_then(|id| {
                            late_start::only_inserted(s.data.as_ref()?, &snapshot, id)
                        })
                    } else { None };
                    if s.receive(snapshot) {
                        if let Some(previous) = page_refresh_selection.as_ref() {
                            view::mission_page::preserve_refresh_selection(s, previous);
                        }
                        role_workspace_accepted = !uncertain;
                        handoff_fresh = !uncertain;
                        ask_ack = submitted_ask.is_some() && !uncertain;
                        retain_refresh_chat =
                            s.same_current_chat_readback_view(chat_before_refresh.as_ref());
                        if uncertain { s.notice=Some(recovery::warning(&action)); }
                        if budget_unconfirmed {
                            // A returned workspace may be accepted while the
                            // exact limited Start is still unconfirmed. Retire
                            // both freshness witnesses before publication.
                            role_workspace_accepted = false;
                            handoff_fresh = false;
                            s.mission_budget.invalidate();
                            s.start_stale = true;
                            s.notice = Some("No confirmation for the requested limited Start. Refresh and check the Mission list before starting again.".into());
                        }
                        if !s.start_stale { late_insert = insert; }
                        if editing { s.drafting=true; }
                        if let Some(id) = started {
                            accepted_objective = true;
                            if owns_view {
                                s.drafting=false;
                                s.chat.open=false;
                                s.supervisor_mission=None;
                                s.selected=Some(id);
                            }
                        }
                        if s.drafting { s.selected=None; }
                    }
                }
                Err(Failure::Denied(status)) => s.deny_access(&action,status),
                Err(Failure::Rejected) => {
                    if action == "start" { s.mission_budget.invalidate(); }
                    s.notice=Some("This action is unavailable. Check profile settings and the connected runtime.".into());
                }
                Err(Failure::OutOfDate) if action=="start" => s.notice=Some("The workspace changed. Refresh the workspace before starting a mission.".into()),
                Err(Failure::OutOfDate) => s.notice=Some("The workspace changed. Refresh before trying again.".into()),
                Err(Failure::Invalid) => s.notice=Some("The server returned an unsupported response.".into()),
                Err(Failure::Unconfirmed) if action=="start" => {
                    // Keep an open composer, even if the owner cleared its text
                    // while waiting. Never bind a guessed Mission to this draft.
                    if input_text("objective").is_some() { s.drafting=true; }
                    s.notice=Some("No confirmation for Start. Refresh the workspace and check the mission list before starting again.".into());
                }
                Err(Failure::Unconfirmed) if action=="stop" => s.notice=Some("No confirmation for Stop. Showing the last known state. Refresh to check whether Stop took effect before retrying.".into()),
                Err(Failure::Unconfirmed) => s.notice=Some("No confirmation from the server. Refresh to check the current state before trying again.".into()),
            }
            reading_lost |= !s.paired || s.data.is_none() || s.start_stale
                || s.pending_revision.is_some();
            if binding != s.private_binding() {
                if let Some(input) = input_text("question") { input.set_value(""); }
            } else if ask_ack {
                if let (Some(sent), Some(input)) = (submitted_ask.as_ref(), input_text("question")) {
                    if sent.clear_on_ack(AskDraftScope::current(s).as_ref(), &input.value()) {
                        input.set_value("");
                    }
                }
            }
        });
        if role_workspace_accepted { relay_dom::role_workspace_read(role_read_stamp); }
        if reading_lost { reading_place::clear(); }
        chatting::session_info::observed_workspace();
        if accepted_objective {
            mission_draft::consume(submitted_objective);
        }
        let problem = SESSION.with_borrow(|s| s.notice.clone().filter(|_| s.paired));
        let mut reading_remount = false;
        if keep_view {
            if let Some(busy) = element("busy") {
                busy.set_text_content(None);
            }
        } else if let Some(message) = problem
            .filter(|_| action.starts_with("profile.") && element("profile-editor").is_some())
        {
            editor_dom::report(&message);
            update_start_info();
            if let Some(busy) = element("busy") {
                busy.set_text_content(None);
            }
        } else if !SESSION.with_borrow(|s| s.start_stale) || !composer_warning() {
            if late_insert.and_then(late_start::update_rail).is_some() {
                // Identical authorized snapshot apart from one added Mission.
                // Current composer, Find and tool disclosures own their nodes.
            } else if retain_refresh_chat || (accepted_objective && !owns_view) {
                // A changed, accepted workspace readback can remount the
                // same chat without throwing away its local draft caret.
                draw_retaining_conversation();
                reading_remount = true;
            } else {
                draw();
            }
        }
        if restore_check
            && SESSION.with_borrow(|s| {
                s.profile == check_target && !s.menu && !s.nav && (!s.inspect || !overlays_main())
            })
        {
            focus("check-lead");
        }
        if reading_remount { reading_place::restore_mount(false); }
        if handoff_fresh {
            mission_handoff::enable_closed();
        } else {
            mission_handoff::retire();
        }
        if refreshed {
            events::sync(true);
            chatting::request("chat.refresh");
        }
        if let Some(witness) = page_refresh.as_ref() {
            mission_page::workspace_result(witness, sequence, &action, refreshed && role_workspace_accepted && !uncertain);
        }
        relay_dom::sync_role_controls();
        mission_approval_sync();
        sync_mission_budget();
        mark("dreaming:readback-dom");
    });
}

// On a direct tab activation the browser already focused the right button.
// Keep that focus (and the tab strip) intact. Replace all live panel content,
// including its scroll position, rather than caching an old workspace view.
fn switch_detail_tab(name: &str) -> Option<()> {
    if !matches!(name, "tasks" | "profiles" | "supervisor" | "router")
        || element("question").is_some()
    {
        return None;
    }
    let active = document().active_element()?;
    if active.id() != format!("detail-tab-{name}")
        || active.get_attribute("aria-pressed").as_deref() != Some("false")
    {
        return None;
    }
    let panel = active.closest("#inspector:not([inert])").ok()??;
    let previous = panel
        .query_selector(".tabs button[aria-pressed=true]")
        .ok()??;
    // Rebuild the whole inspector after resolving or reverting a dirty
    // Supervisor draft, so no stale discard destination can survive.
    if previous.id() == "detail-tab-supervisor"
        && element("detail-unsaved").is_some_and(|el| !el.has_attribute("hidden"))
    {
        return None;
    }
    let body = panel.query_selector("#detail-content").ok()??;
    SESSION.with_borrow_mut(Session::sync_task_status_filter);
    let html =
        SESSION.with_borrow(|s| Some(view::panel_content(s, s.data.as_ref()?).into_string()))?;
    previous.set_attribute("aria-pressed", "false").ok()?;
    active.set_attribute("aria-pressed", "true").ok()?;
    body.set_outer_html(&html);
    relay_dom::sync_role_controls();
    mission_approval_sync();
    mark("dreaming:dom-commit");
    Some(())
}

// UI-only panel changes must not replace the composer, read feed.scrollTop,
// reset selection/IME, or touch the authoritative workspace projection.
fn update_inspector() -> Option<()> {
    let shell = element("workspace")?;
    let toggle = element("toggle-inspector")?;
    SESSION.with_borrow_mut(Session::sync_task_status_filter);
    let (visible, markup) = SESSION.with_borrow(|s| {
        let workspace = s.data.as_ref()?;
        Some((s.inspect, view::inspector(s, workspace).into_string()))
    })?;
    // The caller discarded private input if a local scope switch changed its binding.
    let draft = input_text("question").map(|e| e.value());
    if let Some(prev) = element("inspector") {
        prev.remove();
    }
    let value = if visible { "true" } else { "false" };
    shell.set_attribute("data-inspect", value).ok()?;
    shell.set_attribute("data-nav", "false").ok()?;
    element("toggle-nav")?
        .set_attribute("aria-expanded", "false")
        .ok()?;
    toggle.set_attribute("aria-expanded", value).ok()?;
    if visible {
        shell.insert_adjacent_html("beforeend", &markup).ok()?;
        if let (Some(field), Some(question)) = (input_text("question"), draft) {
            field.set_value(&question);
        }
        if let Some(active) = element("inspector")?
            .query_selector("button[aria-pressed=true]")
            .ok()?
            .and_then(|el| el.dyn_into::<HtmlElement>().ok())
        {
            let _ = active.focus();
        }
    }
    drawer::sync();
    relay_dom::sync_role_controls();
    mission_approval_sync();
    if !visible {
        focus("toggle-inspector");
    }
    mark("dreaming:dom-commit");
    Some(())
}

// Mirrors the overlay breakpoint in app.css. A docked inspector can stay open;
// an overlay must not steal the selected mission or the new composer's focus.
fn overlays_main() -> bool {
    web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|n| n.as_f64())
        .is_some_and(|w| w <= 980.0)
}

// A sidebar toggle must not replace the composer, reset focus in an editor,
// or destroy a draft because the owner's project list is long.
fn toggle_navigation(desktop: bool) {
    let was_mobile = SESSION.with_borrow(|s| s.nav);
    if !desktop && !was_mobile {
        reading_place::navigation_opening();
    }
    let (collapsed, mobile) = SESSION.with_borrow_mut(|s| {
        if desktop {
            s.collapsed = !s.collapsed;
            s.nav = false;
        } else {
            s.nav = !s.nav;
        }
        (s.collapsed, s.nav)
    });
    let (Some(shell), Some(rail), Some(nav)) = (
        element("workspace"),
        element("toggle-rail"),
        element("toggle-nav"),
    ) else {
        return draw();
    };
    let flag = |v: bool| if v { "true" } else { "false" };
    let _ = shell.set_attribute("data-collapsed", flag(collapsed));
    let _ = shell.set_attribute("data-nav", flag(mobile));
    let _ = rail.set_attribute("aria-expanded", flag(!collapsed));
    let _ = nav.set_attribute("aria-expanded", flag(mobile));
    // Keep keyboard and pointer events out of the dimmed workspace. The
    // command palette is a sibling dialog, so shortcuts still work.
    for background in ["mission-workspace", "inspector"]
        .into_iter()
        .filter_map(element)
    {
        if mobile {
            let _ = background.set_attribute("inert", "");
        } else {
            let _ = background.remove_attribute("inert");
        }
    }
    let details = element("inspector").is_some();
    if mobile && details {
        drawer::sync();
    }
    // A hidden rail has no layout metrics at selection time.
    if mobile || (desktop && !collapsed) {
        palette::reveal_current();
    }
    if !desktop {
        focus(if mobile { "close-nav" } else { "toggle-nav" });
    }
    if !mobile && details {
        drawer::sync();
    }
    if was_mobile && !mobile {
        reading_place::navigation_closed();
    }
    relay_dom::sync_role_controls();
    mission_approval_sync();
    mark("dreaming:dom-commit");
}

fn action(name: &str, id: Option<String>) {
    if !workspace::guard_panel_change(name) {
        perform_action(name, id);
    }
    mission_approval_sync();
    sync_mission_budget();
}

fn perform_action(name: &str, id: Option<String>) {
    // A loaded-result slot is not a generic palette or mission action.
    if palette::loaded_mode_active() && matches!(name, "mission" | "new" | "palette.chat" | "palette.start" | "chat.open" | "chat.new") {
        return;
    }
    reading_place::cancel_input();
    mark("dreaming:handler");
    // A disabled Start must also be inert on Ctrl/Command+Enter. Do not
    // replace a pending indicator or a specific readback warning with a
    // generic stale-workspace message. A plain SSE hint still gets guidance.
    if name == "start"
        && (BUSY.get() || SESSION.with_borrow(|s| s.start_stale && s.notice.is_some()))
    {
        return;
    }
    if name == "start"
        && SESSION.with_borrow(|s| s.start_submit_ready() && s.budget_visible())
        && !budget_start_witness()
    {
        SESSION.with_borrow_mut(|s| {
            if !s.mission_budget.dirty() {
                s.mission_budget.mode = MissionBudgetMode::Pending;
            }
            s.mission_budget.invalidate();
            s.notice = Some(BUDGET_CONTROL_MISMATCH.into());
        });
        composer_warning();
        return;
    }
    if name.starts_with("relay.") {
        return relay_dom::action(name);
    }
    if name == "cockpit.refresh" {
        return chatting::refresh_router();
    }
    if name == "cockpit.chat" {
        if !cockpit::check()
            || element("router-result").is_none()
            || !SESSION.with_borrow(|s| {
                s.paired && !s.desktop && s.data.as_ref().is_some_and(chat::offers_route)
            })
        {
            return;
        }
        SESSION.with_borrow_mut(|s| {
            if !s.desktop {
                s.chat.local = chat::Local::default();
                s.chat.route = s
                    .data
                    .as_ref()
                    .and_then(|w| w.router.as_ref())
                    .and_then(|r| r["instanceId"].as_str())
                    .map(str::to_owned);
                s.chat.model.clear();
                s.chat.effort.clear();
                s.chat.provider = "codex".into();
                s.chat.confirm_provider = false;
            }
        });
        chatting::action("chat.new", None);
        focus("chat-model");
        return;
    }
    if name.starts_with("chat.") {
        return chatting::action(name, id);
    }
    if matches!(name, "new" | "mission") {
        reading_place::before_leave();
        record_navigation();
        chatting::remember_selection();
    }
    let binding = SESSION.with_borrow(Session::private_binding);
    let switch_only =
        matches!(name, "mission" | "new") && SESSION.with_borrow(|s| switch::eligible(s, name));
    let panel_only = SESSION.with_borrow(|s| {
        !s.menu
            && (matches!(
                name,
                "tasks"
                    | "supervisor"
                    | "profiles"
                    | "router"
                    | "inspect"
                    | "scope-primary"
                    | "scope-mission"
            ) || (name == "dismiss" && s.inspect && !s.nav))
    });
    match name {
        "workspace.open" => return workspace::open(),
        "workspace.close" => return workspace::close(),
        "workspace.go" => return workspace::go(id.as_deref()),
        "settings.open" => return settings::open(),
        "worktree-manager" => return worktrees::open(),
        "rail" => return toggle_navigation(true),
        "nav" => return toggle_navigation(false),
        "dismiss" if SESSION.with_borrow(|s| !s.menu && s.nav) => return toggle_navigation(false),
        "dismiss" if SESSION.with_borrow(|s| !s.menu && !s.inspect) => return,
        "refresh" => return submit(name.into(), None),
        "palette" => return palette::toggle(false),
        "palette.clear" => return palette::clear(),
        "palette.waiting" => return palette::toggle(true),
        "palette.chat" => return palette::open_chat(id),
        "palette.start" => return palette::start(id),
        "close-editor" => return editor_dom::close(),
        "add-grant" | "add-skill" => return editor_dom::add(name),
        "skill.list" => return skills::list(),
        "skill.use" => return skills::add(),
        "workspace-preset" => return picker::workspace_preset(),
        "profile.discover-local" => return picker::discover_local(),
        "profile.create" | "profile.edit" | "profile.archive" | "profile.duplicate" => {
            return editor_dom::open(name, id.as_deref().unwrap_or_default());
        }
        "pair" => {
            if SESSION.with_borrow(|s| s.desktop) {
                return;
            }
            if let Some(e) = element("token").and_then(|e| e.dyn_into::<HtmlInputElement>().ok()) {
                let token = e.value();
                e.set_value("");
                return submit(name.into(), Some(json!({"token":token.trim()}).to_string()));
            }
        }
        "profile.preflight"
        | "start"
        | "stop"
        | "mission.approval"
        | "supervisor.attach"
        | "supervisor.ask"
        | "supervisor.disable"
        | "supervisor.enable"
        | observation::ACTION => {
            let input = if name == "start" {
                "objective"
            } else {
                "question"
            };
            let text = if name == observation::ACTION || name == "mission.approval" {
                id
            } else if name == "profile.preflight" {
                None
            } else if name == "supervisor.attach" {
                element("adviser")
                    .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
                    .map(|e| e.value())
            } else {
                input_text(input).map(|e| e.value())
            }
            .unwrap_or_default();
            let Ok(crypto) = web_sys::window().unwrap_throw().crypto() else {
                return;
            };
            let command = SESSION.with_borrow(|s| s.command(crypto.random_uuid(), name, &text));
            match command {
                Ok(c) => {
                    let body = Some(serde_json::to_string(&c).unwrap_throw());
                    if name == "supervisor.ask" {
                        let sent = SESSION.with_borrow(AskDraftScope::current)
                            .map(|scope| SubmittedAsk { scope, text });
                        return submit_with_witness(name.into(), body, None, sent);
                    }
                    return submit(name.into(), body);
                }
                Err(message) => SESSION.with_borrow_mut(|s| s.notice = Some(message.to_owned())),
            }
        }
        _ => SESSION.with_borrow_mut(|s| match name {
            "scope-primary" => s.supervisor_mission = None,
            "scope-mission" => {
                if let Some(m) = s.mission() {
                    s.supervisor_mission = Some(m.id.clone());
                }
            }
            "mission" | "new" => {
                s.chat.open = false;
                s.supervisor_mission = None;
                s.selected = id;
                s.drafting = name == "new";
                s.menu = false;
                s.nav = false;
                if overlays_main() {
                    s.inspect = false;
                }
            }
            "inspect" => {
                s.inspect = !s.inspect;
                s.nav = false;
            }
            "dismiss" => {
                if s.menu {
                    s.menu = false;
                } else {
                    s.inspect = false;
                }
            }
            "tasks" | "supervisor" | "profiles" | "router" => {
                s.panel = match name {
                    "supervisor" => Panel::Supervisor,
                    "profiles" => Panel::Profiles,
                    "router" => Panel::Router,
                    _ => Panel::Tasks,
                };
                s.inspect = true;
                s.nav = false;
            }
            _ => {}
        }),
    }
    if name == "start" && composer_warning() {
        // Eligibility belongs to the selected profile, not the workspace.
        // Do not resurrect the old alert after a profile change or redraw.
        SESSION.with_borrow_mut(|s| {
            if view::inline_start_alert(s) {
                s.notice = None;
            }
        });
        return;
    }
    if binding != SESSION.with_borrow(Session::private_binding) {
        if let Some(input) = input_text("question") {
            input.set_value("");
        }
    }
    if name == "supervisor"
        && SESSION.with_borrow(|s| {
            !s.desktop && (s.chat.open || s.mission().is_some_and(|m| m.execution.is_some()))
        })
    {
        chatting::request("chat.refresh");
    }
    if panel_only && switch_detail_tab(name).or_else(update_inspector).is_some() {
        if matches!(name, "scope-primary" | "scope-mission") {
            focus(name);
        }
        return;
    }
    if !switch_only || switch::update().is_none() {
        draw();
    } else {
        task_review_setup_mount();
        task_prerequisites::mount();
    }
    if name == "mission" {
        focus("feed");
    }
    if name == "new" {
        focus("objective");
    }
    if matches!(name, "new" | "mission") {
        if let Some(feed) = element("feed") {
            feed.set_scroll_top(0);
        }
    }
}

fn on(event: &str, cb: impl FnMut(Event) + 'static) -> Result<(), JsValue> {
    let listener = Closure::wrap(Box::new(cb) as Box<dyn FnMut(Event)>);
    document().add_event_listener_with_callback(event, listener.as_ref().unchecked_ref())?;
    listener.forget();
    Ok(())
}

#[wasm_bindgen(start)]
pub fn mount() -> Result<(), JsValue> {
    mark("dreaming:wasm-ready");
    // Only the shell's exact WebView origin uses local recovery and no SSE.
    // As in the browser, the first real readback still has to succeed.
    let origin = web_sys::window().unwrap_throw().location().origin()?;
    let desktop = origin == "https://dreaming.localhost";
    SESSION.with_borrow_mut(|s| s.desktop = desktop);
    settings::load(desktop);
    if SESSION.with_borrow(|s| s.desktop) {
        mission_page::listen_native_preflight()?;
        rebind::listen()?;
        export_view::listen()?;
        // A native menu grant is outside the renderer. Becoming active
        // re-reads it; we never carry or mint the grant here.
        let resume = Closure::wrap(Box::new(|| {
            if SESSION.with_borrow(|s| s.paired && s.chat.open) {
                chatting::request("chat.refresh");
            }
        }) as Box<dyn FnMut()>);
        web_sys::window()
            .unwrap_throw()
            .add_event_listener_with_callback("focus", resume.as_ref().unchecked_ref())?;
        resume.forget();
    }
    // A mobile drawer cannot keep a wider viewport inert after a resize.
    let resize = Closure::wrap(Box::new(|| {
        reading_place::cancel_input();
        tail::check_position();
        if SESSION.with_borrow(|s| s.nav)
            && web_sys::window()
                .and_then(|w| w.inner_width().ok())
                .and_then(|n| n.as_f64())
                .is_some_and(|width| width > 720.0)
        {
            toggle_navigation(false);
            focus("toggle-rail");
        }
        if SESSION.with_borrow(|s| s.inspect) {
            drawer::sync();
        }
    }) as Box<dyn FnMut()>);
    web_sys::window()
        .unwrap_throw()
        .add_event_listener_with_callback("resize", resize.as_ref().unchecked_ref())?;
    resize.forget();
    if SESSION.with_borrow(|s| s.desktop) {
        // One-way wakeup from the private app window, not a command bus.
        // No event data, path or authority is consumed. The normal guarded
        // readback and pairing/sequence checks remain the sole data source.
        let notify = Closure::wrap(Box::new(chatting::invalidated) as Box<dyn FnMut()>);
        web_sys::window()
            .unwrap_throw()
            .add_event_listener_with_callback(
                "dreaming:chat-changed",
                notify.as_ref().unchecked_ref(),
            )?;
        notify.forget();
    }
    // A details toggle does not bubble. Reveal explicitly expanded
    // decisions, reported diffs or a model catalog, not every stream append.
    let disclose = Closure::wrap(Box::new(|ev: Event| {
        picker::reveal_catalog(&ev);
        chatting::reveal_receipt(ev);
    }) as Box<dyn FnMut(Event)>);
    document().add_event_listener_with_callback_and_bool(
        "toggle",
        disclose.as_ref().unchecked_ref(),
        true,
    )?;
    disclose.forget();
    let close_dialog = Closure::wrap(Box::new(|ev: Event| {
        mission_page::closed(&ev);
        workspace::closed(&ev);
        settings::closed(&ev);
        worktrees::closed(&ev);
        chatting::close_title_dialog(&ev);
        chatting::fork_draft::closed(&ev);
        find_text::quote::closed(ev);
        mission_approval_sync();
        sync_mission_budget();
    }) as Box<dyn FnMut(Event)>);
    document().add_event_listener_with_callback_and_bool(
        "close",
        close_dialog.as_ref().unchecked_ref(),
        true,
    )?;
    close_dialog.forget();
    // Capture the non-bubbling scroll on the current feed, not an older
    // detached transcript or an independently scrollable command receipt.
    let scroll = Closure::wrap(Box::new(|ev: Event| {
        if ev
            .target()
            .is_some_and(|e| e.dyn_ref::<Element>().is_some_and(|el| el.id() == "feed"))
        {
            tail::check_position();
        }
    }) as Box<dyn FnMut(Event)>);
    document().add_event_listener_with_callback_and_bool(
        "scroll",
        scroll.as_ref().unchecked_ref(),
        true,
    )?;
    scroll.forget();
    on("wheel", |ev| reading_place::reader_input(&ev, false))?;
    on("click", |ev| {
        // A click can trigger native layout/focus even without data-action
        // (for example a details summary). It is not a wheel/key sample.
        if ev.is_trusted() {
            reading_place::cancel_input();
        }
        let Some(target) = ev.target().and_then(|e| e.dyn_into::<Element>().ok()) else {
            return;
        };
        if mission_page::click(&ev, &target) { return; }
        if palette::loaded_click(&ev, &target) { return; }
        if mission_approval_click(&ev, &target) { return; }
        if mission_handoff::click(&ev, &target) { return; }
        if task_prerequisites::click(&ev, &target) { return; }
        if target.id() == "chat-file" {
            if !ev.is_trusted() || !insert::choose() {
                ev.prevent_default();
            }
            return;
        }
        if target.id() == "workspace" && (SESSION.with_borrow(|s| s.nav) || drawer::covering()) {
            action("dismiss", None);
            return;
        }
        if target.has_attribute("data-diff-step") && diff_find::click(&target) {
            ev.prevent_default();
            return;
        }
        if let Ok(Some(button)) = target.closest("button[data-action]") {
            if let Some(name) = button.get_attribute("data-action") {
                ev.prevent_default();
                if name.starts_with("quote.") {
                    if ev.is_trusted() {
                        find_text::quote::click(&button);
                    }
                } else if name.starts_with("fork-draft.") {
                    if ev.is_trusted() {
                        chatting::fork_draft::click(&name, &button);
                    }
                } else if name == relay::ROLE_DIRECT_ACTION {
                    relay_dom::role_click(&button, ev.is_trusted());
                } else if name == "chat.send" {
                    composer_input::send_button(&button);
                } else if name.starts_with("mission-budget.") {
                    budget_action(&button, &name, ev.is_trusted());
                } else if name.starts_with("worktree-manager.") {
                    if ev.is_trusted() {
                        worktrees::click(&name, &button);
                    }
                } else if name == "worktree.create" {
                    picker::create();
                } else if name == "profile.worktree-bases" {
                    if ev.is_trusted() { picker::read_worktree_bases(&button); }
                } else if name == "profile.worktree-create-base" {
                    if ev.is_trusted() { picker::create_from_worktree_base(&button); }
                } else if name == "profile.models-page" {
                    if ev.is_trusted() {
                        picker::filter_models(Some(&button));
                    }
                } else if name == "profile.choose-model" {
                    if ev.is_trusted() {
                        picker::choose_model(&button);
                    }
                } else if name == "profile.check-desktop" {
                    profile_check::start(button);
                } else if name == "remove-entry" {
                    editor_dom::remove(&button);
                } else if name.starts_with("settings.") && name != "settings.open" {
                    settings::action(&button, &name, ev.is_trusted());
                } else if name == "details.keep" {
                    workspace::keep_editing();
                } else if name == "details.discard" {
                    if ev.is_trusted() {
                        workspace::discard_panel_draft(&button);
                    }
                } else {
                    action(&name, button.get_attribute("data-id"));
                    return;
                }
            }
            mission_approval_sync();
        }
    })?;
    on("submit", |ev| {
        ev.prevent_default();
        if let Some(name) = ev
            .target()
            .and_then(|e| e.dyn_into::<Element>().ok())
            .and_then(|e| e.get_attribute("data-action"))
        {
            if name.starts_with("profile.") {
                editor_dom::save(&name);
            } else if name == "start" && SESSION.with_borrow(|s| s.budget_visible())
                && (!ev.is_trusted() || ev.target().and_then(|e| e.dyn_into::<Element>().ok())
                    .as_ref() != budget_start_form().as_ref())
            {
                return;
            } else if name != "chat.send" && name != relay::ROLE_DIRECT_ACTION {
                // A model-ID input is allowed to receive native Enter, not to
                // implicitly activate Send (including when an IME commits).
                action(&name, None);
            }
        }
    })?;
    on("change", |ev| {
        if let Some(target) = ev.target().and_then(|el| el.dyn_into::<Element>().ok()) {
            if budget_change(&target, ev.is_trusted()) { return; }
            if target.id() == TASK_FILTER_ID {
                return change_task_status_filter(&target);
            }
            if target.id() == chat::OTHER_CHAT_SORT_ID {
                let _ = change_other_chat_sort(&target, ev.is_trusted());
                return;
            }
            if settings::change(&ev, &target) {
                return;
            }
            if target.id() == "chat-provider" && chatting::direct_provider_change(&target, ev.is_trusted()) {
                return;
            }
            if target.id() == "worktree-base-ref" {
                return worktrees::base_changed();
            }
            if target.id() == "worktree-status-filter" {
                return worktrees::filter_changed(&target);
            }
            if target.id() == "chat-file" {
                if let Some(el) = target.dyn_ref::<HtmlInputElement>() {
                    insert::picked(el);
                }
                return;
            }
            if target.id() == "profile-worktree-base-ref" {
                if ev.is_trusted() { picker::choose_worktree_base(&target); }
                return;
            }
            picker::change(&target);
            chatting::change(&target);
        }
        if let Some(el) = ev
            .target()
            .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
            .filter(|e| e.id() == "lead")
        {
            SESSION.with_borrow_mut(|s| s.profile = Some(el.value()));
            update_start_info();
        }
    })?;
    on("cancel", |ev| {
        if ev
            .target()
            .and_then(|e| e.dyn_into::<Element>().ok())
            .is_some_and(|e| e.id() == "chat-file")
        {
            insert::clear();
        }
    })?;
    on("input", |ev| {
        if let Some(target) = ev.target().and_then(|e| e.dyn_into::<Element>().ok()) {
            // Field sizing of the actual composer can move the viewport.
            if ev.is_trusted() && target.id() == "message"
                && target.dyn_ref::<HtmlTextAreaElement>().is_some()
                && element("message").as_ref() == Some(&target)
            {
                reading_place::cancel_input();
            }
            if settings::search_input(&target) {
                return;
            }
            if target.matches(".diff-find input").unwrap_or(false) {
                return diff_find::input(&target);
            }
            if target.id() == "worktree-filter" {
                return worktrees::filter_changed(&target);
            }
            if target.id() == "profile-model-search" {
                return picker::filter_models(None);
            }
            if target.id() == "thread-query" {
                return find_text::action("input");
            }
            chatting::input(&target);
            skills::input(&target);
        }
        if let Some(prompt) = ev
            .target()
            .and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
            .filter(|e| e.id() == "profile-prompt")
        {
            let _ = prompt.set_attribute("data-edited", "true");
            return;
        }
        if let Some(input) = ev
            .target()
            .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            .filter(|e| e.id() == "search")
        {
            if palette::loaded_mode_active() {
                palette::loaded_input_changed(&input);
            } else {
                palette::filter(&input.value());
            }
        }
    })?;
    on("keydown", |ev| {
        let Some(key) = ev.dyn_ref::<KeyboardEvent>() else {
            return;
        };
        // A later non-reader key can move focus/layout before an earlier
        // wheel sample runs. Only a genuine current-feed scroll-key candidate
        // can leave that pending sample alive; all existing handlers and
        // native defaults (including Tab and IME) still run as before.
        if ev.is_trusted() {
            let reader_key = !ev.default_prevented()
                && !key.is_composing() && key.key_code() != 229 && !key.repeat()
                && !key.ctrl_key() && !key.alt_key() && !key.meta_key() && !key.shift_key()
                && matches!(key.key().as_str(),
                    "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" | "Home" | "End" | " ")
                && element("feed").is_some_and(|feed| {
                    key.target().and_then(|e| e.dyn_into::<Element>().ok()).as_ref() == Some(&feed)
                        && document().active_element().as_ref() == Some(&feed)
                });
            if !reader_key {
                reading_place::cancel_input();
            }
        }
        if mission_page::modal_key(key) {
            return;
        }
        if chatting::title_key(key) {
            return;
        }
        if find_text::quote::modal() {
            if key.key() == "Escape" && !key.is_composing() {
                ev.prevent_default();
                find_text::cancel_quote();
            }
            return;
        }
        if !key.is_composing()
            && key.key_code() != 229
            && key
                .target()
                .and_then(|e| e.dyn_into::<Element>().ok())
                .is_some_and(|el| el.id() == "profile-model-search")
        {
            match key.key().as_str() {
                "Enter" => {
                    ev.prevent_default();
                    return;
                }
                "Escape" => {
                    ev.prevent_default();
                    if let Some(catalog) = element("profile-catalog") {
                        let _ = catalog.remove_attribute("open");
                        focus("profile-catalog-toggle");
                    }
                    return;
                }
                _ => {}
            }
        }
        if key.is_composing()
            || (key.repeat() && key.key() != "Tab")
            || !SESSION.with_borrow(|s| s.paired)
        {
            return;
        }
        if settings::active() {
            if key.key() == "Escape" {
                key.prevent_default();
                settings::close();
            }
            return;
        }
        if worktrees::modal() {
            worktrees::escape(key);
            return;
        }
        if element("workspace-actions").is_some() {
            if key.key() == "Escape" {
                key.prevent_default();
                workspace::close();
            }
            return;
        }
        if element("mission-search").is_some() {
            palette::key(key);
            return;
        }
        if element("profile-editor").is_some() {
            if key.key() == "Escape" {
                ev.prevent_default();
                editor_dom::close();
            }
            return;
        }
        if key.key() == "Tab" && drawer::covering() {
            drawer::wrap(key);
            return;
        }
        if key.key() == "Tab" && SESSION.with_borrow(|s| s.nav) {
            if let Some(active) = document().active_element() {
                if !key.shift_key()
                    && active.get_attribute("data-action").as_deref() == Some("router")
                {
                    key.prevent_default();
                    focus("close-nav");
                } else if key.shift_key() && active.id() == "close-nav" {
                    key.prevent_default();
                    focus("nav-cockpit");
                }
            }
        }
        if other_chat_sort_native_key(key) {
            return;
        }
        if diff_find::key(key) || find_text::key(key) {
            reading_place::cancel_input();
            ev.prevent_default();
            return;
        }
        if !key.alt_key() && !key.meta_key() && !key.shift_key()
            && key.key_code() != 229
            && matches!(key.key().as_str(), "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" | "Home" | "End" | " ")
        {
            reading_place::reader_input(&ev, true);
        }
        let name = match key.key().as_str() {
            "z" | "Z"
                if (key.meta_key() || key.ctrl_key())
                    && !key.shift_key()
                    && !key.alt_key()
                    && document()
                        .active_element()
                        .is_some_and(|e| e.id() == "message")
                    && insert::undo() =>
            {
                ev.prevent_default();
                return;
            }
            "k" | "K" if settings::default_quick_switch(key) => "palette",
            "F8" if settings::workspace_f8(key) => "palette",
            "a" | "A"
                if key.alt_key()
                    && !key.ctrl_key()
                    && !key.meta_key()
                    && !key.shift_key()
                    && element("chat-awaiting").is_some_and(|el| !el.has_attribute("hidden")) =>
            {
                "palette.waiting"
            }
            "n" | "N" if key.alt_key() => "new",
            "c" | "C" if key.alt_key() => "chat.new",
            "Enter" => {
                let Some(intent) = composer_input::shortcut(key) else {
                    return;
                };
                if intent == "start" && SESSION.with_borrow(|s| s.budget_visible())
                    && !ev.is_trusted()
                {
                    return;
                }
                intent
            }
            "Escape" if {
                // Escape may close the patch and synchronously restore its
                // origin/focus/scroll before returning. Cancel stale input
                // before asking, even when no patch was open.
                reading_place::cancel_input();
                patch::escape()
            } => {
                ev.prevent_default();
                mission_approval_sync();
                return;
            }
            "Escape" => "dismiss",
            _ => return,
        };
        ev.prevent_default();
        action(name, None);
    })?;
    draw();
    submit("refresh".into(), None);
    Ok(())
}
