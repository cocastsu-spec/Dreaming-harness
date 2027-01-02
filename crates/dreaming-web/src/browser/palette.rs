//! Native modal focus return; a single editable combobox drives the result list.
use super::*;
use web_sys::{HtmlDialogElement, Node};

const SESSION_QUERY_HINT: &str = "Title + status";

// No transport or persistent index: this is a short-lived witness for the
// desktop's complete accepted loaded Chat GET. A command reply, same title,
// cached snapshot, renderer query, or attempted read cannot qualify it.
use crate::palette_query::content as loaded;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct LoadedRead {
    project: String,
    revision: u64,
    pairing: u32,
    navigation: u32,
    epoch: u64,
}

struct LoadedMode {
    dialog: HtmlDialogElement,
    input: HtmlInputElement,
    list: Element,
    epoch: u64,
    titles_query: String,
    hits: Option<loaded::Results>,
    nodes: Vec<LoadedResultNode>,
}

struct LoadedResultNode {
    button: Element,
    label: String,
    // Keep exact actual descendants as well as the button. Clearing the
    // container alone would leave derived labels in detached owned handles.
    descendants: Vec<Node>,
}

fn capture_descendants(root: &Node, owned: &mut Vec<Node>) -> Option<()> {
    let mut child = root.first_child();
    while let Some(node) = child {
        // Fixed result markup has fewer than 16 descendants. Never retain
        // an unbounded changed DOM tree as a search presentation.
        if owned.len() >= 16 { return None; }
        child = node.next_sibling();
        owned.push(node.clone());
        capture_descendants(&node, owned)?;
    }
    Some(())
}

impl LoadedResultNode {
    fn capture(button: Element) -> Option<Self> {
        let mut result = Self {
            label: button.text_content().unwrap_or_default(),
            button, descendants: Vec::new(),
        };
        if !result.button.is_connected() || result.label.is_empty()
            || capture_descendants(result.button.unchecked_ref(), &mut result.descendants).is_none()
        {
            result.scrub();
            return None;
        }
        Some(result)
    }

    fn scrub(&mut self) {
        // Retire activation before wiping. Clear retained text nodes even
        // if they were detached from their original button/element.
        let _ = self.button.set_attribute("disabled", "");
        let _ = self.button.set_attribute("hidden", "");
        for node in &self.descendants {
            if node.node_type() == Node::TEXT_NODE {
                node.set_node_value(Some(""));
            } else {
                node.set_text_content(None);
            }
        }
        self.button.set_text_content(None);
        self.button.remove();
        self.label.clear();
        self.descendants.clear();
    }
}

thread_local! {
    static LOADED_EPOCH: Cell<u64> = const { Cell::new(0) };
    static LOADED_READ: RefCell<Option<LoadedRead>> = const { RefCell::new(None) };
    static LOADED_MODAL: Cell<u64> = const { Cell::new(0) };
    static LOADED_MODE: RefCell<Option<LoadedMode>> = const { RefCell::new(None) };
}

fn read_scope(s: &Session) -> Option<LoadedRead> {
    let w = s.data.as_ref()?;
    let epoch = LOADED_EPOCH.get();
    (epoch != u64::MAX && s.desktop && s.paired && s.ready
        && !s.start_stale && s.pending_revision.is_none() && s.notice.is_none()
        && !w.project_id.trim().is_empty()).then(|| LoadedRead {
        project: w.project_id.clone(), revision: w.revision,
        pairing: PAIRING.get(), navigation: NAVIGATION.get(), epoch,
    })
}

// A separate advisory for a deliberate native pull. No search state,
// authority, or generic read/acceptance gate changes. The caller must
// independently check the visible selected view and host custody.
pub(super) fn export_read_current(s: &Session) -> bool {
    let Some(stamp) = read_scope(s) else { return false; };
    s.chat.threads().len() <= 256
        && !BUSY.get() && !rebind::preparing() && !insert::pending()
        && !chatting::role_transport_busy() && !chatting::loaded_metadata_pending(s)
        && !patch::reviewing()
        && LOADED_READ.with_borrow(|read| read.as_ref() == Some(&stamp))
}

fn unique(id: &str) -> Option<Element> {
    let nodes = document().query_selector_all(&format!("#{id}")).ok()?;
    if nodes.length() != 1 { return None; }
    nodes.item(0)?.dyn_into::<Element>().ok().filter(|el| el.is_connected())
}

fn visible(el: &Element) -> bool {
    el.is_connected()
        && el.closest("[hidden], [inert]").ok().is_some_and(|x| x.is_none())
        && el.dyn_ref::<HtmlElement>().is_some_and(|x| x.offset_width() > 0 && x.offset_height() > 0)
}

fn modal() -> Option<HtmlDialogElement> {
    let dialog = unique("mission-search")?.dyn_into::<HtmlDialogElement>().ok()?;
    let opened = document().query_selector_all("dialog[open], [aria-modal=true]").ok()?;
    (dialog.open() && opened.length() == 1
        && opened.item(0)?.dyn_into::<Element>().ok().as_ref() == Some(dialog.unchecked_ref())
        && visible(dialog.unchecked_ref())).then_some(dialog)
}

fn status(text: &str) {
    if let Some(node) = unique("no-matches") {
        node.set_text_content(Some(text));
        let _ = node.remove_attribute("hidden");
    }
}

// A separate, local filter of the already rendered Mission options. The
// selected phase is a last accepted Workspace report, not a scheduler state.
const BLOCKED_CONTROL: &str = "reported-blocked-filter";
const BLOCKED_CONTROLS: &str = "reported-blocked-controls";
const BLOCKED_UNAVAILABLE: &str = "Mission phase unavailable. Close Quick switch and refresh workspace.";

#[derive(Clone, PartialEq, Eq)]
struct BlockedScope {
    project: String,
    revision: u64,
    pairing: u32,
    navigation: u32,
}

#[derive(Clone)]
struct BlockedMode {
    dialog: HtmlDialogElement,
    input: HtmlInputElement,
    list: Element,
    button: Element,
    scope: Option<BlockedScope>,
    retired: bool,
}

thread_local! {
    static BLOCKED_MODE: RefCell<Option<BlockedMode>> = const { RefCell::new(None) };
}

fn blocked_mode_active() -> bool {
    BLOCKED_MODE.with_borrow(|slot| slot.is_some())
}

fn blocked_mode() -> Option<BlockedMode> {
    BLOCKED_MODE.with_borrow(|slot| slot.clone())
}

fn blocked_missions_unique(rows: &[MissionRow]) -> bool {
    let mut ids = std::collections::BTreeSet::new();
    rows.iter().all(|row| !row.id.trim().is_empty() && ids.insert(row.id.as_str()))
}

fn reported_blocked(row: &MissionRow) -> bool {
    matches!(row.status.as_str(), "planning" | "running" | "integrating" | "stopping")
        && row.execution.as_ref().is_some_and(|run| run.phase == "blocked")
}

fn blocked_scope(s: &Session) -> Option<BlockedScope> {
    let w = s.data.as_ref()?;
    (s.menu && !s.waiting_only && s.ready && s.paired
        && !s.start_stale && s.pending_revision.is_none() && s.notice.is_none()
        && !w.project_id.trim().is_empty()
        && !rebind::preparing() && can_navigate()
        && (!s.inspect || s.panel == Panel::Tasks)
        // A normal Mission navigation may draw and run chatting::sync().
        // Require the existing current Chat readback instead of initiating
        // a new one as a consequence of this filter.
        && !s.chat.pending && s.chat.error.is_none()
        && s.chat.snapshot.as_ref().is_some_and(|view| view.project_id == w.project_id))
        .then(|| BlockedScope {
            project: w.project_id.clone(), revision: w.revision,
            pairing: PAIRING.get(), navigation: NAVIGATION.get(),
        })
}

fn blocked_mounted(mode: &BlockedMode) -> bool {
    mode.dialog.open()
        && unique("mission-search").as_ref() == Some(mode.dialog.unchecked_ref())
        && unique("search").as_ref() == Some(mode.input.unchecked_ref())
        && unique("matches").as_ref() == Some(&mode.list)
        && unique(BLOCKED_CONTROL).as_ref() == Some(&mode.button)
        && mode.dialog.contains(Some(mode.input.unchecked_ref()))
        && mode.dialog.contains(Some(&mode.list))
        && mode.dialog.contains(Some(&mode.button))
        && mode.button.get_attribute("aria-pressed").as_deref() == Some("true")
        && mode.input.get_attribute("role").as_deref() == Some("combobox")
        && mode.list.get_attribute("role").as_deref() == Some("listbox")
}

fn blocked_live(mode: &BlockedMode) -> bool {
    !mode.retired && blocked_mounted(mode)
        && SESSION.with(|slot| slot.try_borrow().is_ok_and(|s| {
            mode.scope.as_ref().is_some_and(|scope| blocked_scope(&s).as_ref() == Some(scope))
                && s.data.as_ref().is_some_and(|w| blocked_missions_unique(&w.missions))
        }))
}

fn blocked_control_mount() -> Option<()> {
    if loaded_messages_active() { return None; }
    // Mounting a static filter doesn't need geometry reads. Activation
    // separately proves the actual visible native modal.
    let dialog = unique("mission-search")?.dyn_into::<HtmlDialogElement>().ok()?;
    if !dialog.open() { return None; }
    if !blocked_mode_active() && !SESSION.with_borrow(|s| {
        s.menu && !s.waiting_only && s.paired
            && s.data.as_ref().is_some_and(|w| !w.missions.is_empty())
    }) {
        if let Some(control) = unique(BLOCKED_CONTROLS).filter(|el| dialog.contains(Some(el))) {
            control.remove();
        }
        return None;
    }
    let list = unique("matches")?;
    if !dialog.contains(Some(&list)) { return None; }
    if element(BLOCKED_CONTROLS).is_none() {
        list.insert_adjacent_html("beforebegin", concat!(
            r#"<div class="search-bar" id="reported-blocked-controls">"#,
            r#"<button type="button" id="reported-blocked-filter" aria-pressed="false" aria-describedby="reported-blocked-note">Reported blocked missions</button>"#,
            r#"<span class="meta" id="reported-blocked-note">Last reported phase, not live execution.</span></div>"#
        )).ok()?;
    }
    Some(())
}

fn retire_blocked_mode() {
    let mode = BLOCKED_MODE.with_borrow_mut(|slot| {
        let mode = slot.as_mut()?;
        mode.retired = true;
        Some(mode.clone())
    });
    let Some(mode) = mode else { return; };
    // Retire the exact owned rows and active descendant, including when
    // detached. No automatic fallback to a different Mission.
    let _ = mode.input.remove_attribute("aria-activedescendant");
    let mut row = mode.list.first_element_child();
    while let Some(el) = row {
        let _ = el.set_attribute("hidden", "");
        let _ = el.set_attribute("aria-selected", "false");
        row = el.next_element_sibling();
    }
    let _ = mode.button.set_attribute("aria-disabled", "true");
    if blocked_mounted(&mode) {
        status(BLOCKED_UNAVAILABLE);
    }
}

fn blocked_boundary() {
    if let Some(mode) = blocked_mode() {
        if !mode.retired && !blocked_live(&mode) {
            retire_blocked_mode();
        }
    }
}

fn clear_blocked_mode() {
    BLOCKED_MODE.with_borrow_mut(|slot| *slot = None);
}

fn close_blocked_boundary() {
    let Some(mode) = blocked_mode() else { return; };
    retire_blocked_mode();
    if unique("mission-search").as_ref() == Some(mode.dialog.unchecked_ref()) {
        toggle(false);
    } else {
        clear_blocked_mode();
        SESSION.with_borrow_mut(|s| {
            s.menu = false;
            s.waiting_only = false;
            s.offer_starters = false;
        });
        if mode.dialog.open() { mode.dialog.close(); }
        mode.dialog.remove();
    }
}

// Validate the DOM option's existing index and displayed identity against
// the admitted Workspace. Never interpret a title, phase string, or another
// row's marker as its destination.
fn blocked_row<'a>(button: &Element, w: &'a Workspace) -> Option<(usize, &'a MissionRow)> {
    let id = button.id();
    let index: usize = id.strip_prefix("mission-result-")?.parse().ok()?;
    let row = w.missions.get(index)?;
    if id != format!("mission-result-{index}")
        || button.get_attribute("data-action").as_deref() != Some("mission")
        || button.get_attribute("data-id").as_deref() != Some(row.id.as_str())
        || button.get_attribute("title").as_deref() != Some(row.objective.as_str())
        || button.get_attribute("aria-description").as_deref() != Some(row.status.as_str())
        || button.get_attribute("role").as_deref() != Some("option")
        || button.get_attribute("type").as_deref() != Some("button")
        || button.tag_name() != "BUTTON"
    {
        return None;
    }
    let title = button.query_selector(":scope > span[dir=auto]").ok()??;
    let state = button.query_selector(":scope > small[data-state]").ok()??;
    (title.text_content().as_deref() == Some(row.objective.as_str())
        && state.get_attribute("data-state").as_deref() == Some(row.status.as_str()))
        .then_some((index, row))
}

fn blocked_query_matches(row: &MissionRow, terms: &[&str]) -> bool {
    reported_blocked(row)
        && crate::palette_query::matches(terms, &search_key(&row.objective), || search_key(&row.status))
}

// Restrict the existing title/status matcher to exact admitted blocked
// Mission rows. The ordinary palette retains its own query/selection law.
fn blocked_options() -> Option<std::collections::BTreeSet<String>> {
    let mode = blocked_mode()?;
    if !blocked_live(&mode) { return None; }
    SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        let mut seen = std::collections::BTreeSet::new();
        let mut dom_ids = std::collections::BTreeSet::new();
        let mut allowed = std::collections::BTreeSet::new();
        let mut child = mode.list.first_element_child();
        while let Some(el) = child {
            child = el.next_element_sibling();
            let id = el.id();
            if id.is_empty() || !dom_ids.insert(id) { return None; }
            if el.get_attribute("data-action").as_deref() == Some("mission") {
                let (index, row) = blocked_row(&el, w)?;
                if !seen.insert(index) { return None; }
                if reported_blocked(row) && !el.has_attribute("disabled")
                    && el.get_attribute("aria-disabled").as_deref() != Some("true")
                {
                    allowed.insert(el.id());
                }
            }
        }
        (seen.len() == w.missions.len()).then_some(allowed)
    })
}

fn blocked_toggle(button: &Element) -> Option<()> {
    if !visible(button) || unique(BLOCKED_CONTROL).as_ref() != Some(button)
        || button.get_attribute("aria-disabled").as_deref() == Some("true")
        || loaded_messages_active()
    {
        return None;
    }
    let dialog = modal()?;
    if !dialog.contains(Some(button)) { return None; }
    if let Some(mode) = blocked_mode() {
        if !blocked_live(&mode) || &mode.button != button {
            retire_blocked_mode();
            return None;
        }
        clear_blocked_mode();
        let _ = button.set_attribute("aria-pressed", "false");
        if let Some(entry) = unique("loaded-message-mode") {
            let _ = entry.remove_attribute("hidden");
        }
        refresh();
        focus("search");
        return Some(());
    }
    // Even an unavailable explicit phase query owns an empty retired
    // filter; never leave a generic option behind as the owner's result.
    let scope = SESSION.with_borrow(|s| {
        let scope = blocked_scope(s)?;
        blocked_missions_unique(&s.data.as_ref()?.missions).then_some(scope)
    });
    let input = unique("search")?.dyn_into::<HtmlInputElement>().ok()?;
    let list = unique("matches")?;
    if !dialog.contains(Some(input.unchecked_ref())) || !dialog.contains(Some(&list))
        || input.get_attribute("role").as_deref() != Some("combobox")
        || list.get_attribute("role").as_deref() != Some("listbox")
    {
        return None;
    }
    button.set_attribute("aria-pressed", "true").ok()?;
    if let Some(entry) = unique("loaded-message-mode") {
        let _ = entry.set_attribute("hidden", "");
    }
    let query = input.value();
    BLOCKED_MODE.with_borrow_mut(|slot| *slot = Some(BlockedMode {
        dialog, input, list, button: button.clone(), scope, retired: false,
    }));
    apply(&query, None, false);
    focus("search");
    Some(())
}

fn blocked_target(button: &Element) -> Option<String> {
    let mode = blocked_mode()?;
    if !blocked_live(&mode) || modal().as_ref() != Some(&mode.dialog)
        || !visible(button) || button.has_attribute("disabled")
        || button.get_attribute("aria-disabled").as_deref() == Some("true")
        || button.parent_element().as_ref() != Some(&mode.list)
    {
        return None;
    }
    let query = search_key(mode.input.value().trim());
    let terms: Vec<_> = query.split_whitespace().collect();
    SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        let (index, row) = blocked_row(button, w)?;
        if unique(&format!("mission-result-{index}")).as_ref() != Some(button)
            || !blocked_query_matches(row, &terms)
        {
            return None;
        }
        // Exactly one actual direct option for this admitted identity.
        let options = mode.list.query_selector_all(":scope > button[data-action=mission]").ok()?;
        let mut count = 0;
        for i in 0..options.length() {
            let el = options.item(i)?.dyn_into::<Element>().ok()?;
            if el.get_attribute("data-id").as_deref() == Some(row.id.as_str()) { count += 1; }
        }
        (count == 1).then(|| row.id.clone())
    })
}

fn blocked_choose(button: &Element) -> Option<()> {
    let Some(id) = blocked_target(button) else {
        retire_blocked_mode();
        return None;
    };
    // Native close restores the original input/caret before the same
    // existing local Mission action owns navigation. Clear the modal guard
    // first; no extra readback, mutation, or deferred command.
    toggle(false);
    action("mission", Some(id));
    Some(())
}

fn blocked_click(event: &Event, button: &Element) -> bool {
    if button.id() == BLOCKED_CONTROL {
        event.prevent_default();
        if event.is_trusted() { let _ = blocked_toggle(button); }
        return true;
    }
    if let Some(mode) = blocked_mode() {
        // This pre-dispatch path owns every filtered option activation,
        // including a hidden, detached or invalidated old result.
        if mode.list.contains(Some(button))
            || unique("matches").is_some_and(|list| list.contains(Some(button)))
            || button.get_attribute("role").as_deref() == Some("option")
        {
            event.prevent_default();
            if event.is_trusted() { let _ = blocked_choose(button); }
            return true;
        }
    }
    false
}

fn scrub_mode(mode: &mut LoadedMode, clear_query: bool) {
    mode.hits = None;
    for row in &mut mode.nodes {
        row.scrub();
    }
    mode.nodes.clear();
    if clear_query { mode.input.set_value(""); }
    mode.list.set_text_content(None);
    let _ = mode.input.remove_attribute("aria-activedescendant");
}

fn clear_loaded_mode() {
    if let Some(mut mode) = LOADED_MODE.with_borrow_mut(Option::take) {
        scrub_mode(&mut mode, true);
        mode.titles_query.clear();
    }
}

/// Every admitted read/scope boundary clears the exact old result, including
/// a nonselected message-body change that does not change the chat rail.
pub(super) fn retire_loaded_read() {
    LOADED_EPOCH.set(LOADED_EPOCH.get().saturating_add(1));
    LOADED_READ.with_borrow_mut(|slot| *slot = None);
    let active = LOADED_MODE.with_borrow_mut(|mode| {
        if let Some(mode) = mode.as_mut() {
            scrub_mode(mode, true);
            true
        } else { false }
    });
    if active {
        if let Some(button) = unique("clear-switch") {
            let _ = button.set_attribute("hidden", "");
        }
        status("Chat data changed. Search after the next accepted read, or close and reopen a chat.");
    }
    blocked_boundary();
}

// A full redraw or accepted rebind must not silently remount a generic
// title palette while the owner was choosing a loaded-message result.
fn close_loaded_boundary() {
    let owned = LOADED_MODE.with_borrow(|slot| slot.as_ref().map(|mode| mode.dialog.clone()));
    let Some(dialog) = owned else { return; };
    if unique("mission-search").as_ref() == Some(dialog.unchecked_ref()) {
        // Existing native close returns focus and restores the draft caret.
        toggle(false);
    } else {
        // Even an already detached/replaced owned dialog retires this
        // content lifetime before the next full render. Never reopen Titles.
        clear_loaded_mode();
        SESSION.with_borrow_mut(|s| {
            s.menu = false;
            s.waiting_only = false;
            s.offer_starters = false;
        });
        if dialog.open() { dialog.close(); }
        dialog.remove();
    }
}

pub(super) fn loaded_draw() {
    retire_loaded_read();
    close_loaded_boundary();
    close_blocked_boundary();
}

pub(super) fn begin_loaded_read(refresh: bool) -> Option<LoadedRead> {
    retire_loaded_read();
    refresh.then(|| SESSION.with_borrow(read_scope)).flatten()
}

pub(super) fn accept_loaded_read(read: Option<LoadedRead>) {
    let Some(read) = read else { return; };
    if BUSY.get() || rebind::preparing() || chatting::role_transport_busy() {
        return;
    }
    if SESSION.with_borrow(|s| {
        read_scope(s).as_ref() == Some(&read)
            && s.chat.snapshot.as_ref().is_some_and(|v| v.local && v.project_id == read.project)
            && !s.chat.pending && s.chat.error.is_none()
            && !chatting::loaded_metadata_pending(s)
    }) {
        LOADED_READ.with_borrow_mut(|slot| *slot = Some(read));
    }
}

fn current_read(s: &Session) -> Option<LoadedRead> {
    let w = s.data.as_ref()?;
    let stamp = read_scope(s)?;
    (!BUSY.get() && !rebind::preparing() && !insert::pending()
        && !chatting::role_transport_busy() && !chatting::loaded_metadata_pending(s)
        && !s.inspect && can_navigate() && !patch::reviewing()
        && view::loaded_search_scope(s, w)
        && LOADED_READ.with_borrow(|read| read.as_ref() == Some(&stamp))).then_some(stamp)
}

fn loaded_messages_active() -> bool {
    LOADED_MODE.with_borrow(|slot| slot.is_some())
}

// The parent dispatcher and retained draw use this existing modal guard.
// Both scoped option modes must close before navigation or caret capture.
pub(super) fn loaded_mode_active() -> bool {
    loaded_messages_active() || blocked_mode_active()
}

// Native rebind's accepted preparation can make the root inert while a
// top-layer palette is still interactive. Close this mode *before* inert.
pub(super) fn loaded_rebind() {
    retire_loaded_read();
    close_loaded_boundary();
    close_blocked_boundary();
}

fn query_string(input: &HtmlInputElement) -> Result<String, loaded::Unavailable> {
    // Bound the JS string before copying it into Rust. A user can see the
    // text in the field; never silently truncate a candidate query.
    let value = js_sys::Reflect::get(input.as_ref(), &JsValue::from_str("value"))
        .map_err(|_| loaded::Unavailable::InvalidQuery)?;
    if !value.is_string() { return Err(loaded::Unavailable::InvalidQuery); }
    let value: js_sys::JsString = value.unchecked_into();
    if value.length() > 512 { return Err(loaded::Unavailable::OverBudget(loaded::Limit::Query)); }
    Ok(value.into())
}

fn mode_live(mode: &LoadedMode) -> bool {
    modal().as_ref() == Some(&mode.dialog)
        && unique("search").as_ref() == Some(mode.input.unchecked_ref())
        && unique("matches").as_ref() == Some(&mode.list)
        && mode.input.get_attribute("role").as_deref() == Some("searchbox")
        && mode.list.get_attribute("role").as_deref() == Some("group")
        && mode.dialog.contains(Some(&mode.list)) && mode.dialog.contains(Some(mode.input.unchecked_ref()))
        && SESSION.with_borrow(|s| s.menu && s.desktop && s.paired && !s.waiting_only)
}

fn mode_controls(active: bool) {
    for (id, hidden) in [
        ("loaded-message-mode", active), ("loaded-message-run", !active),
        ("loaded-message-back", !active), ("palette-key-help", active),
        ("palette-provenance", active),
        (BLOCKED_CONTROLS, active),
    ] {
        if let Some(node) = unique(id) {
            let _ = node.toggle_attribute_with_force("hidden", hidden);
        }
    }
}

fn loaded_open(button: &Element) -> Option<()> {
    if loaded_mode_active() || !visible(button) || unique("loaded-message-mode").as_ref() != Some(button)
        || !can_navigate() || rebind::preparing()
        || !SESSION.with_borrow(|s| s.menu && !s.inspect && s.data.as_ref().is_some_and(|w| view::loaded_search_offered(s,w)))
    {
        return None;
    }
    let dialog = modal()?;
    if !dialog.contains(Some(button)) { return None; }
    let input = unique("search")?.dyn_into::<HtmlInputElement>().ok()?;
    let list = unique("matches")?;
    if !dialog.contains(Some(&list)) || !dialog.contains(Some(input.unchecked_ref())) {
        return None;
    }
    let epoch = LOADED_MODAL.get().checked_add(1).filter(|v| *v != u64::MAX)?;
    LOADED_MODAL.set(epoch);
    // Do not copy an arbitrarily large previous title-filter value into
    // the private search lifetime or silently discard the existing query.
    let titles_query = match query_string(&input) {
        Ok(query) => query,
        Err(_) => { status("Shorten the title filter before switching search modes."); return None; }
    };
    input.set_value("");
    input.set_placeholder("Find loaded message text…");
    let _ = input.set_attribute("role", "searchbox");
    let _ = input.set_attribute("aria-label","Search loaded message text");
    for key in ["aria-autocomplete", "aria-expanded", "aria-activedescendant", "data-action-retired"] {
        let _ = input.remove_attribute(key);
    }
    list.set_text_content(None);
    let _ = list.set_attribute("role", "group");
    let _ = list.set_attribute("aria-label","Matching loaded chat messages");
    if let Some(title) = unique("palette-title") { title.set_text_content(Some("Search loaded messages")); }
    if let Some(hint) = unique("palette-hint") { hint.set_text_content(Some("Settled read-only chats · user & assistant entries")); }
    if let Some(clear) = unique("clear-switch") { let _ = clear.set_attribute("hidden", ""); }
    mode_controls(true);
    LOADED_MODE.with_borrow_mut(|mode| *mode = Some(LoadedMode {
        dialog, input, list, epoch, titles_query, hits: None, nodes: Vec::new(),
    }));
    status(if SESSION.with_borrow(current_read).is_some() {
        "Enter text and choose Search. Open a matching chat from the result."
    } else { "Close Quick switch and reopen a chat to refresh loaded messages." });
    focus("search");
    Some(())
}

fn loaded_back(button: &Element) -> Option<()> {
    let live = LOADED_MODE.with_borrow(|slot| slot.as_ref().is_some_and(|mode|
        mode_live(mode) && visible(button) && unique("loaded-message-back").as_ref() == Some(button)
        && mode.dialog.contains(Some(button))));
    if !live { return None; }
    let mut mode = LOADED_MODE.with_borrow_mut(Option::take)?;
    scrub_mode(&mut mode, true);
    mode.input.set_value(&mode.titles_query);
    let _ = mode.input.set_attribute("role", "combobox");
    let _ = mode.input.set_attribute("aria-label", "Filter actions, chats and missions");
    let _ = mode.input.set_attribute("aria-autocomplete", "list");
    let _ = mode.input.set_attribute("aria-expanded", "true");
    let _ = mode.list.set_attribute("role", "listbox");
    let _ = mode.list.set_attribute("aria-label", "Matching actions, chats and missions");
    mode.titles_query.clear();
    mode_controls(false);
    refresh();
    if let Some(clear) = unique("clear-switch") {
        let _ = clear.toggle_attribute_with_force("hidden", mode.input.value().is_empty());
    }
    focus("search");
    Some(())
}

pub(super) fn loaded_input_changed(input: &HtmlInputElement) {
    if let Some(mode) = blocked_mode() {
        if &mode.input == input && blocked_live(&mode) {
            filter(&input.value());
        } else {
            retire_blocked_mode();
        }
        return;
    }
    let exact = LOADED_MODE.with_borrow(|slot| slot.as_ref().is_some_and(|mode|
        &mode.input == input && mode_live(mode)));
    if !exact {
        retire_loaded_read();
        return;
    }
    if let Some(button) = unique("clear-switch") {
        let empty = query_string(input).is_ok_and(|query| query.is_empty());
        let _ = button.toggle_attribute_with_force("hidden", empty);
    }
    loaded_query_changed();
}

fn loaded_query_changed() {
    let changed = LOADED_MODE.with_borrow_mut(|slot| {
        let Some(mode) = slot.as_mut() else { return false; };
        if !mode_live(mode) { return false; }
        scrub_mode(mode, false);
        true
    });
    if changed {
        status(if SESSION.with_borrow(current_read).is_some() {
            "Choose Search to check the currently loaded messages."
        } else { "Close Quick switch and reopen a chat to refresh loaded messages." });
    } else {
        retire_loaded_read();
    }
}

fn loaded_view<'a>(stamp: &'a LoadedRead, modal_epoch: u64) -> loaded::View<'a> {
    loaded::View { project: &stamp.project, pairing: stamp.pairing,
        workspace_revision: stamp.revision, readback_epoch: stamp.epoch, modal_epoch }
}

fn loaded_unavailable(error: loaded::Unavailable) -> &'static str {
    match error {
        loaded::Unavailable::BlankQuery => "Enter text to search loaded messages.",
        loaded::Unavailable::InvalidQuery => "The search text is invalid.",
        loaded::Unavailable::InvalidScope => "Close Quick switch and reopen a chat to check the current loaded messages.",
        loaded::Unavailable::OverBudget(loaded::Limit::Query) => "Search text is too long.",
        loaded::Unavailable::OverBudget(_) => "Loaded history exceeds the local search limit. Use Find in a chat.",
    }
}

fn loaded_run() -> Option<()> {
    let (epoch, query) = LOADED_MODE.with_borrow_mut(|slot| {
        let mode = slot.as_mut()?;
        if !mode_live(mode) { return None; }
        scrub_mode(mode, false);
        Some((mode.epoch, query_string(&mode.input)))
    })?;
    let query = match query {
        Ok(query) => query,
        Err(error) => { status(loaded_unavailable(error)); return None; }
    };
    let found = SESSION.with_borrow(|s| {
        let stamp = current_read(s).ok_or(loaded::Unavailable::InvalidScope)?;
        let w = s.data.as_ref().ok_or(loaded::Unavailable::InvalidScope)?;
        let inputs = view::loaded_search_inputs(s, w)?;
        let hits = loaded::search(loaded_view(&stamp, epoch), &query, &inputs)?;
        let markup = view::loaded_search_rows(s, &hits).ok_or(loaded::Unavailable::InvalidScope)?;
        Ok::<_, loaded::Unavailable>((hits, markup.into_string()))
    });
    let (hits, markup) = match found {
        Ok(found) => found,
        Err(error) => {
            status(loaded_unavailable(error));
            return None;
        }
    };
    let count = hits.locators().len();
    let truncated = hits.coverage() == loaded::Coverage::ResultLimit;
    let installed = LOADED_MODE.with_borrow_mut(|slot| {
        let mode = slot.as_mut()?;
        if !mode_live(mode) || mode.epoch != epoch
            || query_string(&mode.input).ok().as_ref() != Some(&query) {
            return None;
        }
        mode.list.set_inner_html(&markup);
        let mounted = (|| {
            let rows = mode.list.query_selector_all(":scope > button[data-loaded-message-result]").ok()?;
            if rows.length() as usize != count { return None; }
            for i in 0..rows.length() {
                let row = rows.item(i)?.dyn_into::<Element>().ok()?;
                mode.nodes.push(LoadedResultNode::capture(row)?);
            }
            Some(())
        })();
        if mounted.is_none() {
            // Scrub even the exact owned subset if a later row failed.
            scrub_mode(mode, false);
            return None;
        }
        mode.hits = Some(hits);
        Some(())
    });
    if installed.is_none() {
        retire_loaded_read();
        return None;
    }
    let message = if truncated {
        "Showing the first 50 matching entries. More matches exist. Choose a chat to open.".to_owned()
    } else if count == 0 {
        "No matches in loaded eligible chats.".to_owned()
    } else {
        format!("{count} matching entries in loaded eligible chats. Choose a chat to open.")
    };
    status(&message);
    Some(())
}

fn loaded_choose(button: &Element) -> Option<()> {
    let target = LOADED_MODE.with_borrow(|slot| {
        let mode = slot.as_ref()?;
        if !mode_live(mode) || !visible(button) || button.has_attribute("disabled")
            || !mode.list.contains(Some(button)) || !button.has_attribute("data-loaded-message-result") {
            return None;
        }
        let rows = mode.list.query_selector_all(":scope > button[data-loaded-message-result]").ok()?;
        if rows.length() as usize != mode.nodes.len() { return None; }
        for (i, owned) in mode.nodes.iter().enumerate() {
            if rows.item(i as u32)?.dyn_into::<Element>().ok().as_ref() != Some(&owned.button)
                || owned.button.text_content().as_ref() != Some(&owned.label)
                || !owned.descendants.iter().all(|node| node.is_connected()
                    && owned.button.contains(Some(node))) { return None; }
        }
        let slot = mode.nodes.iter().position(|owned| &owned.button == button)?;
        let query = query_string(&mode.input).ok()?;
        SESSION.with_borrow(|s| {
            let stamp = current_read(s)?;
            let w = s.data.as_ref()?;
            let inputs = view::loaded_search_inputs(s, w).ok()?;
            let hit = mode.hits.as_ref()?.revalidate(slot, loaded_view(&stamp, mode.epoch), &query, &inputs)?;
            Some(hit.thread.clone())
        })
    });
    let Some(target) = target else {
        retire_loaded_read();
        return None;
    };
    // Single trusted local result activation. No result attribute supplies a
    // destination; the exact revalidated source ID is used only by normal
    // chat navigation, which owns draft capture and its normal readback.
    clear_loaded_mode();
    open_chat(Some(target));
    Some(())
}

pub(super) fn loaded_click(event: &Event, target: &Element) -> bool {
    let Ok(Some(button)) = target.closest("button") else { return false; };
    if blocked_click(event, &button) { return true; }
    let result = button.has_attribute("data-loaded-message-result");
    let id = button.id();
    if !result && !matches!(id.as_str(), "loaded-message-mode" | "loaded-message-run" | "loaded-message-back") {
        return false;
    }
    event.prevent_default();
    if !event.is_trusted() || !visible(&button) || button.has_attribute("disabled") {
        return true;
    }
    if result {
        let _ = loaded_choose(&button);
    } else {
        match id.as_str() {
            "loaded-message-mode" => { let _ = loaded_open(&button); }
            "loaded-message-back" => { let _ = loaded_back(&button); }
            "loaded-message-run" => {
                if unique(&id).as_ref() == Some(&button) && modal().is_some_and(|d| d.contains(Some(&button))) {
                    let _ = loaded_run();
                }
            }
            _ => {}
        }
    }
    true
}

// Private questions and mission objectives live in the open editor. Do
// not offer a switch that could destroy one. Normal chat drafts have
// their own per-conversation preservation and selection restoration.
fn can_navigate() -> bool {
    !BUSY.get()
        && !["question", "objective"]
            .iter()
            .any(|id| input_text(id).is_some_and(|e| !e.value().is_empty()))
}

pub(super) fn start(id: Option<String>) {
    let Some(name) = id else { return };
    if loaded_mode_active() || !can_navigate()
        || !SESSION.with_borrow(|s| {
            s.menu
                && s.data
                    .as_ref()
                    .is_some_and(|w| view::starters(s, w).any(|entry| entry == name))
        })
    {
        return;
    }
    toggle(false);
    if SESSION.with_borrow(|s| s.nav) {
        toggle_navigation(false);
    }
    // A second New chat while drafting should focus, not reset the
    // chosen profile, access mode, model or text selection.
    if name == "chat.new" && SESSION.with_borrow(|s| s.chat.open && s.chat.selected.is_none()) {
        if drawer::covering() {
            action("dismiss", None);
        }
        focus("message");
    } else {
        action(&name, None);
    }
}

pub(super) fn toggle(waiting: bool) {
    if let Some(dialog) = element("mission-search") {
        clear_loaded_mode();
        clear_blocked_mode();
        SESSION.with_borrow_mut(|s| {
            s.menu = false;
            s.waiting_only = false;
            s.offer_starters = false;
        });
        if let Some(el) = dialog.dyn_ref::<HtmlDialogElement>() {
            el.close();
        }
        restore_selection(&dialog);
        dialog.remove();
        // The viewport may have narrowed since the palette opened.
        if overlays_main()
            && SESSION.with_borrow(|s| s.inspect && !s.nav)
            && !document()
                .active_element()
                .is_some_and(|el| el.closest("#inspector").ok().flatten().is_some())
        {
            if let Ok(Some(tab)) = document().query_selector("#inspector button[aria-pressed=true]")
            {
                if let Some(tab) = tab.dyn_ref::<HtmlElement>() {
                    let _ = tab.focus();
                }
            }
        } else if document()
            .active_element()
            .is_none_or(|el| el.tag_name() == "BODY")
        {
            // Either launcher can disappear when a desktop window narrows.
            // Don't override a valid native return target (especially a draft).
            focus("toggle-nav");
            if document()
                .active_element()
                .is_none_or(|el| el.tag_name() == "BODY")
            {
                focus("toggle-rail");
            }
        }
    } else {
        clear_loaded_mode();
        clear_blocked_mode();
        let markup = SESSION.with_borrow_mut(|s| {
            let w = s.data.as_ref()?;
            if waiting && view::waiting_count(s, w) == 0 {
                return None;
            }
            s.waiting_only = waiting;
            s.offer_starters = !waiting
                && w.missions.is_empty()
                && view::visible_chats(s, w).next().is_none()
                && can_navigate();
            Some(view::palette(s, w).into_string())
        });
        if let (Some(root), Some(markup)) = (element("workspace"), markup) {
            if root.insert_adjacent_html("beforeend", &markup).is_ok() {
                SESSION.with_borrow_mut(|s| s.menu = true);
                activate();
            }
        }
    }
    mark("dreaming:dom-commit");
}

// Chromium returns focus after a native dialog but resets textarea selection.
// Retain only numeric offsets on this modal, never the draft or an old DOM node.
fn save_selection(dialog: &Element) -> Option<()> {
    let field = document()
        .active_element()?
        .dyn_into::<HtmlTextAreaElement>()
        .ok()?;
    dialog.set_attribute("data-origin", &field.id()).ok()?;
    dialog
        .set_attribute("data-start", &field.selection_start().ok()??.to_string())
        .ok()?;
    dialog
        .set_attribute("data-end", &field.selection_end().ok()??.to_string())
        .ok()?;
    dialog
        .set_attribute("data-direction", &field.selection_direction().ok()??)
        .ok()
}

fn restore_selection(dialog: &Element) -> Option<()> {
    let origin = dialog.get_attribute("data-origin")?;
    let field = document()
        .active_element()?
        .dyn_into::<HtmlTextAreaElement>()
        .ok()?;
    if field.id() != origin {
        return None;
    }
    let start = dialog.get_attribute("data-start")?.parse().ok()?;
    let end = dialog.get_attribute("data-end")?.parse().ok()?;
    field
        .set_selection_range_with_direction(start, end, &dialog.get_attribute("data-direction")?)
        .ok()
}

pub(super) fn activate() {
    if let Some(dialog) =
        element("mission-search").and_then(|d| d.dyn_into::<HtmlDialogElement>().ok())
    {
        save_selection(&dialog);
        // The initial view renders the ordinary title/status hint. Use
        // the same label here as on subsequent Quick switch readbacks.
        if let Some(hint) = element("palette-hint")
            .filter(|el| el.text_content().as_deref() == Some("Title or status"))
        {
            hint.set_text_content(Some(SESSION_QUERY_HINT));
        }
        // The first option and empty state are already present in the markup.
        // Let native autofocus place the caret without a second O(n) DOM walk.
        if dialog.show_modal().is_err() {
            dialog.remove();
            SESSION.with_borrow_mut(|s| {
                s.menu = false;
                s.waiting_only = false;
                s.offer_starters = false;
            });
        } else {
            let _ = blocked_control_mount();
        }
    }
}

fn choose(row: Option<&Element>) {
    let Some(input) = element("search") else {
        return;
    };
    if let Some(prev) = input
        .get_attribute("aria-activedescendant")
        .and_then(|id| element(&id))
    {
        let _ = prev.set_attribute("aria-selected", "false");
    }
    if let Some(row) = row {
        let _ = input.remove_attribute("data-action-retired");
        let _ = input.set_attribute("aria-activedescendant", &row.id());
        let _ = row.set_attribute("aria-selected", "true");
        if let Some(list) = element("matches") {
            reveal_row(&list, row);
        }
    } else {
        let _ = input.remove_attribute("aria-activedescendant");
    }
}

// Normalize only the visible comparison text, never the ID or saved objective.
// Use the WebView's Unicode tables instead of embedding another set in WASM.
fn search_key(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    js_sys::JsString::from(text)
        .normalize("NFC")
        .to_lower_case()
        .into()
}

fn identity(row: &Element) -> Option<(String, String)> {
    Some((
        row.get_attribute("data-action")?,
        row.get_attribute("data-id")?,
    ))
}

pub(super) fn open_chat(id: Option<String>) {
    if loaded_mode_active() { return; }
    let Some(id) = id else { return };
    if SESSION.with_borrow(|s| {
        s.menu
            && s.data
                .as_ref()
                .is_some_and(|w| view::choices(s, w).any(|t| t.id == id))
    }) {
        // Native close restores the prior draft selection before chat.open
        // captures it. The normal chat action owns access reset and readback.
        toggle(false);
        action("chat.open", Some(id));
    }
}

// Keep a folded toolbar current without recreating its focused button.
pub(super) fn decisions_changed() {
    // A failed Chat read can invalidate the phase scope without a rail redraw.
    blocked_boundary();
    let Some(cue) = element("chat-awaiting") else {
        return;
    };
    let count = SESSION.with_borrow(|s| s.data.as_ref().map_or(0, |w| view::waiting_count(s, w)));
    if let Some(label) = element("waiting-count") {
        label.set_text_content(Some(&count.to_string()));
    }
    let _ = cue.set_attribute("aria-label", &view::waiting_label(count));
    if count == 0 {
        let _ = cue.set_attribute("hidden", "");
    } else {
        let _ = cue.remove_attribute("hidden");
    }
    if SESSION.with_borrow(|s| s.menu && s.waiting_only) {
        refresh();
    }
}

/// A second tab may create, finish or request approval while search is open.
/// Keep the input, IME composition and selected identity, not a stale index.
pub(super) fn refresh() {
    if loaded_messages_active() {
        loaded_query_changed();
        return;
    }
    let Some(input) = element("search").and_then(|e| e.dyn_into::<HtmlInputElement>().ok()) else {
        return;
    };
    let Some(list) = element("matches") else {
        return;
    };
    let keep = input
        .get_attribute("aria-activedescendant")
        .and_then(|key| element(&key))
        .and_then(|el| identity(&el));
    SESSION.with_borrow(|s| {
        if let Some(w) = &s.data {
            list.set_inner_html(&view::palette_rows(s, w).into_string());
            if let Some(title) = element("palette-title") {
                title.set_text_content(Some(view::palette_title(s, w)));
            }
            if !s.waiting_only {
                let actions = view::starters(s, w).next().is_some();
                if let Some(hint) = element("palette-hint") {
                    hint.set_text_content((!actions).then_some(SESSION_QUERY_HINT));
                }
                input.set_placeholder(if actions {
                    "Find an action…"
                } else {
                    "Find a chat or mission…"
                });
            }
            if let Some(note) = element("no-matches") {
                note.set_text_content(Some(view::empty_palette(
                    s,
                    list.first_element_child().is_none(),
                )));
            }
        }
    });
    if let Some(first) = list.first_element_child() {
        let _ = first.set_attribute("aria-selected", "false");
    }
    let _ = blocked_control_mount();
    apply(&input.value(), keep, true);
}

// T3 SidebarThreadHeader: an explicit clear affordance; don't make the
// owner select and erase the previous query to see the full list again.
pub(super) fn clear() {
    if let Some(input) = element("search").and_then(|el| el.dyn_into::<HtmlInputElement>().ok()) {
        if loaded_messages_active() {
            input.set_value("");
            loaded_input_changed(&input);
            focus("search");
        } else if !input.value().is_empty() {
            input.set_value("");
            filter("");
            focus("search");
        }
    }
}

pub(super) fn filter(query: &str) {
    if let Some(button) = element("clear-switch") {
        let _ = button.toggle_attribute_with_force("hidden", query.is_empty());
    }
    if loaded_messages_active() {
        loaded_query_changed();
        return;
    }
    apply(query, None, false);
}

fn apply(query: &str, keep: Option<(String, String)>, live: bool) {
    let blocked = if blocked_mode_active() {
        let Some(options) = blocked_options() else {
            retire_blocked_mode();
            return;
        };
        Some(options)
    } else { None };
    let query = search_key(query.trim());
    let terms: Vec<_> = query.split_whitespace().collect();
    let waiting = SESSION.with_borrow(|s| s.waiting_only);
    let mut row = element("matches").and_then(|e| e.first_element_child());
    let mut first = None;
    let mut matched = false;
    // Compare only visible title and status, never the ID or transcript.
    while let Some(el) = row {
        if blocked.is_some() && el.set_attribute("aria-selected", "false").is_err() {
            retire_blocked_mode();
            return;
        }
        let show = if blocked.as_ref().is_some_and(|options| !options.contains(&el.id())) {
            false
        } else if query.is_empty() {
            true
        } else if !waiting
            && matches!(
                el.get_attribute("data-action").as_deref(),
                Some("mission") | Some("palette.chat")
            )
        {
            // All literal words must occur in the same visible result's
            // title or status. Keep IDs, transcript and metadata out.
            let title = el
                .get_attribute("title")
                .map(|value| search_key(&value))
                .unwrap_or_default();
            crate::palette_query::matches(&terms, &title, || {
                el.get_attribute("aria-description")
                    .map(|value| search_key(&value))
                    .unwrap_or_default()
            })
        } else {
            // Keep pending approvals and first-run actions on their
            // existing literal contiguous-query behavior.
            ["title", "aria-description"].iter().any(|attr| {
                el.get_attribute(attr)
                    .is_some_and(|value| search_key(&value).contains(&query))
            })
        };
        if show {
            if el.has_attribute("hidden") && el.remove_attribute("hidden").is_err() && blocked.is_some() {
                retire_blocked_mode();
                return;
            }
            let exact = keep.is_some() && identity(&el) == keep;
            if first.is_none() || exact {
                matched |= exact;
                first = Some(el.clone());
            }
        } else if !el.has_attribute("hidden") && el.set_attribute("hidden", "").is_err() && blocked.is_some() {
            retire_blocked_mode();
            return;
        }
        row = el.next_element_sibling();
    }
    // Never move Enter to a different pending request after a resolution
    // in another window. A new query or explicit arrow chooses again.
    // If another tab replaces the first-run actions with real threads,
    // keep Enter inert until the user chooses from the new results.
    let was_action = keep
        .as_ref()
        .is_some_and(|(kind, _)| kind == "palette.start");
    let retired = element("search").is_some_and(|el| {
        if !live {
            let _ = el.remove_attribute("data-action-retired");
        } else if was_action && !matched {
            let _ = el.set_attribute("data-action-retired", "");
        }
        el.has_attribute("data-action-retired")
    });
    let lost = live && !matched && first.is_some() && (waiting || retired || blocked.is_some());
    if lost {
        first = None;
    }
    if let Some(note) = element("no-matches") {
        if lost {
            note.set_text_content(Some(if blocked.is_some() {
                "Choose a reported blocked Mission to open."
            } else if waiting {
                "Choose a chat to review."
            } else {
                "Choose a result to open."
            }));
        } else if blocked.is_some() {
            note.set_text_content(Some("No matching reported blocked missions."));
        } else if element("matches").is_some_and(|list| list.first_element_child().is_some()) {
            note.set_text_content(Some("No matches."));
        }
        if first.is_none() {
            let _ = note.remove_attribute("hidden");
        } else {
            let _ = note.set_attribute("hidden", "");
        }
    }
    choose(first.as_ref());
}

// A full readback replaces the rail, losing its scroll offset. Reveal only in
// this scroller; scrolling the whole document can displace the editor or feed.
pub(super) fn reveal_current() {
    let Some(list) = element("mission-list") else {
        return;
    };
    let Ok(Some(active)) = list.query_selector("[aria-current=true]:not(:first-child)") else {
        return;
    };
    reveal_row(&list, &active);
}

// Both lists position their rows relative to the scroll container. Keep the
// existing anchor when the user chooses an option already inside its bounds.
pub(super) fn reveal_row(list: &Element, row: &Element) {
    let Some(button) = row.dyn_ref::<HtmlElement>() else {
        return;
    };
    let top = button.offset_top();
    let end = top + button.offset_height();
    let scroll = list.scroll_top();
    if top < scroll {
        list.set_scroll_top(top);
    } else if end > scroll + list.client_height() {
        list.set_scroll_top(end - list.client_height());
    }
}

pub(super) fn key(key: &KeyboardEvent) {
    if blocked_mode_active() && (key.is_composing() || key.key_code() == 229) {
        return;
    }
    if key.key() == "Escape" || settings::default_quick_switch(key) {
        key.prevent_default();
        toggle(false);
        return;
    }
    if loaded_messages_active() {
        if key.is_trusted() && !key.is_composing() && key.key_code() != 229
            && !key.repeat() && !key.ctrl_key() && !key.meta_key()
            && !key.alt_key() && !key.shift_key() && key.key() == "Enter"
            && LOADED_MODE.with_borrow(|slot| slot.as_ref().is_some_and(|mode|
                mode_live(mode) && document().active_element().as_ref() == Some(mode.input.unchecked_ref())))
        {
            key.prevent_default();
            let _ = loaded_run();
        }
        // Native Tab/Enter on the actual result buttons performs the single
        // trusted click; do not invoke the title palette's generic dispatcher.
        return;
    }
    let Some(input) = document().active_element().filter(|e| e.id() == "search") else {
        return;
    };
    let name = key.key();
    if !matches!(name.as_str(), "Enter" | "ArrowUp" | "ArrowDown") {
        return;
    }
    key.prevent_default();
    if let Some(mode) = blocked_mode() {
        if !key.is_trusted() || mode.input.unchecked_ref::<Element>() != &input
            || !blocked_live(&mode)
        {
            retire_blocked_mode();
            return;
        }
    }
    let Some(active) = input
        .get_attribute("aria-activedescendant")
        .and_then(|id| element(&id))
        .filter(|r| !r.has_attribute("hidden"))
    else {
        if name != "Enter" {
            if let Some(row) = element("matches")
                .and_then(|list| list.query_selector("button:not([hidden])").ok().flatten())
            {
                if blocked_mode_active() && blocked_target(&row).is_none() {
                    retire_blocked_mode();
                    return;
                }
                if let Some(note) = element("no-matches") {
                    let _ = note.set_attribute("hidden", "");
                }
                choose(Some(&row));
            }
        }
        return;
    };
    if blocked_mode_active() && (blocked_target(&active).is_none()
        || active.get_attribute("aria-selected").as_deref() != Some("true"))
    {
        retire_blocked_mode();
        return;
    }
    if name == "Enter" {
        if blocked_mode_active() {
            let one = blocked_mode().is_some_and(|mode| mode.list
                .query_selector_all(":scope > button[aria-selected=true]:not([hidden])")
                .ok().is_some_and(|rows| rows.length() == 1));
            if one { let _ = blocked_choose(&active); }
            else { retire_blocked_mode(); }
            return;
        }
        if let Some((name, id)) = identity(&active) {
            if matches!(name.as_str(), "mission" | "palette.chat" | "palette.start") {
                action(&name, Some(id));
            }
        }
        return;
    }
    let Some(list) = element("matches") else {
        return;
    };
    let forward = name == "ArrowDown";
    let mut cursor = active;
    loop {
        let next = if forward {
            cursor
                .next_element_sibling()
                .or_else(|| list.first_element_child())
        } else {
            cursor
                .previous_element_sibling()
                .or_else(|| list.last_element_child())
        };
        let Some(row) = next else { break };
        if !row.has_attribute("hidden") {
            if blocked_mode_active() && blocked_target(&row).is_none() {
                retire_blocked_mode();
                return;
            }
            choose(Some(&row));
            break;
        }
        cursor = row;
    }
}

#[cfg(test)]
mod blocked_tests {
    use super::*;

    #[test]
    fn blocked_palette_requires_exact_phase_and_active_unique_mission_identity() {
        let mission = |id: &str, status: &str, phase: &str| MissionRow {
            id: id.into(), status: status.into(),
            execution: Some(dreaming_ui_contract::ExecutionRow {
                phase: phase.into(), ..Default::default()
            }),
            ..Default::default()
        };
        for status in ["planning", "running", "integrating", "stopping"] {
            assert!(reported_blocked(&mission("a", status, "blocked")));
        }
        for phase in ["blocked.review_limit", "blocked.future", "recovery", "awaiting_approval", "Blocked", ""] {
            assert!(!reported_blocked(&mission("a", "running", phase)));
        }
        for status in ["stopped", "completed", "failed", "blocked", ""] {
            assert!(!reported_blocked(&mission("a", status, "blocked")));
        }
        let a = mission("a", "running", "blocked");
        let b = mission("b", "running", "awaiting_approval");
        assert!(blocked_missions_unique(&[a.clone(), b]));
        assert!(!blocked_missions_unique(&[a.clone(), mission("a", "running", "awaiting_approval")]));
        assert!(!blocked_missions_unique(&[a, mission(" ", "running", "blocked")]));
        let mut missing = mission("b", "running", "blocked");
        missing.execution = None;
        assert!(!reported_blocked(&missing));
    }
}
