//! Explicit owner enrollment subview on the exact existing Project actions
//! modal. No global action, automatic read, provider, durable client state
//! or raw enrollment identifier in the DOM. The host owns the actual CAS.
use super::*;
mod memory;
use crate::view::workspace::agent_enrollment::{self as view_enrollment, Change, Context, Display, Model, Review};
use dreaming_ui_contract::agent_enrollment::ROUTE;

const CHANGED: &str = "Project or conversation changed. Close and reopen Project actions to check enrollment.";
const UNCONFIRMED: &str = "Enrollment change not confirmed. It may have been committed. Check enrollment before deciding whether to try again.";
const CHANGED_UNCONFIRMED: &str = "Project or conversation changed. The enrollment change was not confirmed. Close and reopen, then check enrollment before another change.";
const OPEN: &str = "agent-enrollment-open";
const ENTRY: &str = "agent-enrollment-entry";
const PANEL: &str = "agent-enrollment-panel";
const BACK: &str = "agent-enrollment-back";
const CHECK: &str = "agent-enrollment-check";
const ENROLL: &str = "agent-enrollment-review-enroll";
const REVOKE: &str = "agent-enrollment-review-revoke";
const CANCEL: &str = "agent-enrollment-confirm-cancel";
const CONFIRM: &str = "agent-enrollment-confirm-action";
const BUTTONS: [&str; 7] = [OPEN, BACK, CHECK, ENROLL, REVOKE, CANCEL, CONFIRM];
const STATUS: &str = "agent-enrollment-status";
const ENTRY_STATUS: &str = "agent-enrollment-entry-status";
const SELECTED: &str = "agent-enrollment-selected";
const EPOCH: &str = "agent-enrollment-epoch";
const REVIEW: &str = "agent-enrollment-confirm";
const REVIEW_MESSAGE: &str = "agent-enrollment-confirm-message";
type EnrollmentListener = Closure<dyn FnMut(Event)>;

// Exact accepted snapshot, not the transient LOADING/DIRTY candidate
// suppression used for a new C1c Inspect. C2c checks this same witness
// during incremental state sync; unrelated in-flight progress alone does
// not discard a draft or last-checked authorized statement.
fn accepted_context()->Option<Context>{
    if rebind::preparing(){return None;}
    SESSION.with_borrow(|s|{
        if !view_enrollment::available(s){return None;}
        let w=s.data.as_ref()?;let selected=view_enrollment::visible_selection(s)?;
        Some(Context{project:w.project_id.clone(),revision:w.revision,pairing:PAIRING.get(),navigation:NAVIGATION.get(),selected})
    })
}
fn context() -> Option<Context> {
    let base = knowledge_scope()?;
    SESSION.with_borrow(|s| {
        if !view_enrollment::available(s) { return None; }
        let mut selected = view_enrollment::visible_selection(s)?;
        // Existing helper reports the actual chat LOADING/DIRTY readback
        // gate. A busy local view is not an eligible enrollment candidate;
        // still permit an explicit check/revoke of the owner ledger.
        if chatting::role_transport_busy() { selected.candidate = None; selected.title = None; }
        Some(Context { project: base.project, revision: base.revision, pairing: base.pairing,
            navigation: NAVIGATION.get(), selected })
    })
}

fn unique(dialog: &HtmlDialogElement, id: &str) -> Option<Element> {
    let rows = dialog.query_selector_all(&format!("#{id}")).ok()?;
    if rows.length() != 1 { return None; }
    rows.item(0)?.dyn_into::<Element>().ok()
}

#[derive(Clone)]
struct Nodes {
    entry: Element,
    panel: Element,
    fields: Vec<(&'static str, Element)>,
    title: Element,
    path: Element,
    panel_hidden: String,
    panel_inert: String,
}
impl Nodes {
    fn capture(dialog: &HtmlDialogElement) -> Option<Self> {
        let entry = unique(dialog, ENTRY)?;
        let panel = unique(dialog, PANEL)?;
        let title = inside(dialog, ":scope > .title")?;
        let path = unique(dialog, "workspace-path")?;
        let parent = |el: &Element| el.parent_element().is_some_and(|p| dialog.is_same_node(Some(&p)));
        if !parent(&entry) || !parent(&panel) || !parent(&title) || !parent(&path)
            || entry.tag_name() != "SECTION" || panel.tag_name() != "SECTION" { return None; }
        let mut fields = Vec::new();
        for id in BUTTONS.into_iter().chain([STATUS, ENTRY_STATUS, SELECTED, EPOCH, REVIEW, REVIEW_MESSAGE]) {
            let el = unique(dialog, id)?;
            let group = if matches!(id, OPEN | ENTRY_STATUS) { &entry } else { &panel };
            if !group.contains(Some(&el)) { return None; }
            if BUTTONS.contains(&id) && (el.tag_name() != "BUTTON"
                || el.get_attribute("type").as_deref() != Some("button") || el.has_attribute("data-action")) {
                return None;
            }
            fields.push((id, el));
        }
        let panel_hidden = panel.get_attribute("hidden")?;
        let panel_inert = panel.get_attribute("inert")?;
        Some(Self { entry, panel, fields, title, path, panel_hidden, panel_inert })
    }
    fn get(&self, id: &str) -> Option<&Element> { self.fields.iter().find(|(key, _)| *key == id).map(|(_, el)| el) }
    fn live(&self, dialog: &HtmlDialogElement) -> bool {
        current_dialog(dialog) && self.entry.is_connected() && self.panel.is_connected()
            && unique(dialog, ENTRY).as_ref() == Some(&self.entry) && unique(dialog, PANEL).as_ref() == Some(&self.panel)
            && inside(dialog, ":scope > .title").as_ref() == Some(&self.title)
            && unique(dialog, "workspace-path").as_ref() == Some(&self.path)
            && [&self.entry, &self.panel, &self.title, &self.path].iter().all(|el|
                el.parent_element().is_some_and(|p| dialog.is_same_node(Some(&p))))
            && self.fields.iter().all(|(id, el)| {
                let group = if matches!(*id, OPEN | ENTRY_STATUS) { &self.entry } else { &self.panel };
                el.is_connected() && unique(dialog, id).as_ref() == Some(el) && group.contains(Some(el))
                    && (!BUTTONS.contains(id) || (el.tag_name() == "BUTTON"
                        && el.get_attribute("type").as_deref() == Some("button") && !el.has_attribute("data-action")))
            })
    }
    fn exact_button(&self, el: &Element) -> bool {
        BUTTONS.contains(&el.id().as_str()) && self.get(&el.id()) == Some(el)
    }
    fn visible_button(&self, el: &Element) -> bool {
        self.exact_button(el) && !el.has_attribute("disabled")
            && matches!(el.closest("[hidden], [inert], [aria-hidden=true]"), Ok(None))
            && el.dyn_ref::<HtmlElement>().is_some_and(|b| b.offset_width() > 0 && b.offset_height() > 0)
    }
    fn enabled(&self, id: &str, enabled: bool) {
        if let Some(el) = self.get(id) {
            let _ = if enabled { el.remove_attribute("disabled") } else { el.set_attribute("disabled", "") };
        }
    }
    fn show(&self, id: &str, visible: bool) {
        if let Some(el) = self.get(id) {
            let _ = if visible { el.remove_attribute("hidden") } else { el.set_attribute("hidden", "") };
        }
    }
    fn text(&self, id: &str, value: &str) {
        if let Some(el) = self.get(id) { el.set_text_content(Some(value)); }
    }
    fn focus(&self, id: &str) {
        if let Some(el) = self.get(id).and_then(|e| e.dyn_ref::<HtmlElement>()) {
            let options = web_sys::FocusOptions::new(); options.set_prevent_scroll(true);
            let _ = el.focus_with_options(&options);
        }
    }
    fn feedback(&self, dialog: &HtmlDialogElement, id: &str, text: &str) {
        self.text(id, text);
        if self.live(dialog) {
            if let Some(el) = self.get(id).filter(|e|
                matches!(e.closest("[hidden], [inert], [aria-hidden=true]"), Ok(None))) {
                reveal_knowledge(dialog, el);
            }
        }
    }
    fn panel_initial(&self) -> bool {
        self.panel.get_attribute("hidden").as_deref() == Some(self.panel_hidden.as_str())
            && self.panel.get_attribute("inert").as_deref() == Some(self.panel_inert.as_str())
    }
    fn reset_panel(&self) -> bool {
        self.panel.set_attribute("hidden", &self.panel_hidden).is_ok()
            && self.panel.set_attribute("inert", &self.panel_inert).is_ok()
    }
    fn scrub(&self) {
        self.text(STATUS, ""); self.text(SELECTED, ""); self.text(EPOCH, "");
        self.text(ENTRY_STATUS, ""); self.text(REVIEW_MESSAGE, "");
        self.text(CONFIRM, "Confirm change"); self.show(REVIEW, false); self.show(EPOCH, false);
        let _ = self.panel.remove_attribute("aria-busy");
        for id in BUTTONS { self.enabled(id, false); }
    }
}

// Keep only exact original mounted siblings/attributes. Never clear an
// inert ancestor or restore a newly mounted replacement by matching an ID.
struct Covered { node: Element, hidden: Option<String>, inert: Option<String> }
fn attr(node: &Element, name: &str, value: &Option<String>) -> bool {
    match value { Some(v) => node.set_attribute(name, v).is_ok(), None => node.remove_attribute(name).is_ok() }
}
impl Covered {
    fn same(&self, dialog: &HtmlDialogElement) -> bool {
        self.node.is_connected() && self.node.parent_element().is_some_and(|p| dialog.is_same_node(Some(&p)))
    }
    fn hidden(&self, dialog: &HtmlDialogElement) -> bool {
        self.same(dialog) && self.node.get_attribute("hidden").as_deref() == Some("")
            && self.node.get_attribute("inert").as_deref() == Some("")
    }
    fn restore(&self, dialog: &HtmlDialogElement) -> bool {
        self.same(dialog) && attr(&self.node, "hidden", &self.hidden) && attr(&self.node, "inert", &self.inert)
    }
}
fn cover(dialog: &HtmlDialogElement, nodes: &Nodes) -> Option<Vec<Covered>> {
    if !nodes.live(dialog) || !nodes.panel_initial() { return None; }
    let children = dialog.children();
    if children.length() > 16 { return None; }
    let mut out: Vec<Covered> = Vec::new();
    for i in 0..children.length() {
        let item = children.item(i)?;
        if item == nodes.title || item == nodes.path || item == nodes.panel { continue; }
        out.push(Covered { hidden: item.get_attribute("hidden"), inert: item.get_attribute("inert"), node: item });
    }
    if !out.iter().any(|c| c.node == nodes.entry) || out.is_empty() { return None; }
    // All collection/identity checks happen before the first DOM change.
    for (i, c) in out.iter().enumerate() {
        if c.node.set_attribute("hidden", "").is_err() || c.node.set_attribute("inert", "").is_err() {
            for original in &out[..=i] { original.restore(dialog); }
            return None;
        }
    }
    if nodes.panel.remove_attribute("hidden").is_err() || nodes.panel.remove_attribute("inert").is_err() {
        nodes.reset_panel();
        for c in &out { c.restore(dialog); }
        return None;
    }
    Some(out)
}

#[derive(Default)]
struct State {
    active: bool,
    context: Option<Context>,
    covered: Vec<Covered>,
    old_scroll: i32,
    model: Model,
    review: Option<Review>,
    mutation: bool,
    memory: Option<memory::Mount>,
}
impl State {
    fn cover_live(&self, dialog: &HtmlDialogElement, nodes: &Nodes) -> bool {
        self.active && !nodes.panel.has_attribute("hidden") && !nodes.panel.has_attribute("inert")
            && self.covered.len() + 3 == dialog.children().length() as usize
            && self.covered.iter().all(|c| c.hidden(dialog))
    }
}

fn controls(nodes: &Nodes, state: &State) {
    let pending = state.model.pending();
    let active = state.active && !state.model.retired();
    let locked = pending || state.review.is_some();
    let _ = if pending { nodes.panel.set_attribute("aria-busy", "true") } else { nodes.panel.remove_attribute("aria-busy") };
    nodes.enabled(OPEN, !state.active && !state.model.retired());
    nodes.enabled(BACK, active && !locked);
    nodes.enabled(CHECK, active && !locked);
    nodes.enabled(ENROLL, active && !locked && state.context.as_ref().is_some_and(|c| state.model.can_review(c, Change::Enroll)));
    nodes.enabled(REVOKE, active && !locked && state.context.as_ref().is_some_and(|c| state.model.can_review(c, Change::Revoke)));
    nodes.show(REVIEW, active && state.review.is_some());
    nodes.enabled(CANCEL, active && !pending && state.review.is_some());
    nodes.enabled(CONFIRM, active && !pending && state.review.is_some());
    if let Some(m)=&state.memory{m.sync_entry(state);}
}
fn clear_display(nodes: &Nodes) { nodes.text(EPOCH, ""); nodes.show(EPOCH, false); }
fn settle_focus(nodes: &Nodes, dialog: &HtmlDialogElement) {
    if !nodes.live(dialog) { return; }
    let lost = document().active_element().is_none_or(|el| el.tag_name() == "BODY"
        || dialog.is_same_node(Some(&el)) || nodes.get(REVIEW).is_some_and(|group| group.contains(Some(&el)))
        || nodes.panel.contains(Some(&el)) && el.has_attribute("disabled"));
    if lost && nodes.get(CHECK).is_some_and(|el| !el.has_attribute("disabled")) { nodes.focus(CHECK); }
}
fn display(nodes: &Nodes, dialog: &HtmlDialogElement, d: Display) {
    nodes.text(EPOCH, &format!("Enrollment revision {} · owner-local record", d.epoch));
    nodes.show(EPOCH, true);
    nodes.feedback(dialog, STATUS, d.message());
}
fn clear_review(nodes: &Nodes) {
    nodes.text(REVIEW_MESSAGE, ""); nodes.text(CONFIRM, "Confirm change"); nodes.show(REVIEW, false);
}
fn retire(nodes: &Nodes, state: &RefCell<State>) {
    if let Some(m)=state.borrow().memory.clone(){m.retire();}
    {
        let mut s = state.borrow_mut();
        s.model.retire(); s.review = None; s.context = None; s.mutation = false;
        // Do not re-expose stale Notes/Knowledge on a forced detach or
        // scope change. Drop the exact covered-node witnesses instead.
        s.covered.clear();
    }
    nodes.scrub();
}
fn current(dialog: &HtmlDialogElement, nodes: &Nodes, expected: &Context, state: &RefCell<State>) -> bool {
    current_with(dialog,nodes,expected,state,context())
}
fn current_accepted(dialog:&HtmlDialogElement,nodes:&Nodes,scope:&view_enrollment::memory::Scope,state:&RefCell<State>)->bool{
    let observed=accepted_context().filter(|c|scope.matches_context(c));
    current_with(dialog,nodes,&scope.context,state,observed)
}
fn current_with(dialog:&HtmlDialogElement,nodes:&Nodes,expected:&Context,state:&RefCell<State>,observed:Option<Context>)->bool{
    let (retired, active, matches, uncertain) = {
        let s = state.borrow(); (s.model.retired(), s.active,
            s.context.as_ref() == Some(expected) && s.cover_live(dialog, nodes), s.mutation)
    };
    if retired || !active { return false; }
    if !nodes.live(dialog) || !matches || observed.as_ref() != Some(expected) {
        retire(nodes, state);
        nodes.feedback(dialog, STATUS, if uncertain { CHANGED_UNCONFIRMED } else { CHANGED });
        return false;
    }
    true
}

struct Binding { dialog: HtmlDialogElement, nodes: Nodes, state: Rc<RefCell<State>>, click: EnrollmentListener,
    input: EnrollmentListener, cover_click: EnrollmentListener, cancel: EnrollmentListener }
impl Drop for Binding {
    fn drop(&mut self) {
        retire(&self.nodes, &self.state);
        for (name, listener) in [("click", &self.click), ("input", &self.input), ("cancel", &self.cancel)] {
            let _ = self.dialog.remove_event_listener_with_callback(name, listener.as_ref().unchecked_ref());
        }
        let _=self.dialog.remove_event_listener_with_callback_and_bool("click",self.cover_click.as_ref().unchecked_ref(),true);
    }
}
thread_local! { static BINDING: RefCell<Option<Binding>> = const { RefCell::new(None) }; }

pub(super) fn bind(dialog: HtmlDialogElement) {
    BINDING.take();
    let Some(nodes) = Nodes::capture(&dialog) else { return; };
    if context().is_none() { nodes.text(ENTRY_STATUS, CHANGED); return; }
    let memory=memory::Mount::bind(&dialog,&nodes);
    let state = Rc::new(RefCell::new(State{memory,..Default::default()}));
    // Dialog-local capture fence only while the nested memory subview is
    // active. Covered old Notes/Knowledge controls must not reach their
    // existing listeners if a sibling visibility marker is disturbed.
    let cover_click={
        let state=Rc::clone(&state);
        Closure::wrap(Box::new(move |event:Event|{
            let Some(target)=event.target().and_then(|e|e.dyn_into::<Element>().ok()) else{return;};
            let s=state.borrow();
            if s.memory.as_ref().is_some_and(|m|m.active()&&(m.covers(&target)||s.covered.iter().any(|c|c.node.contains(Some(&target))))){
                event.prevent_default();event.stop_immediate_propagation();
            }
        }) as Box<dyn FnMut(Event)>)
    };
    let input={
        let (dialog,nodes,state)=(dialog.clone(),nodes.clone(),Rc::clone(&state));
        Closure::wrap(Box::new(move |event:Event|{
            if !event.is_trusted(){return;}
            let Some(field)=event.target().and_then(|e|e.dyn_into::<HtmlTextAreaElement>().ok()) else{return;};
            let memory=state.borrow().memory.clone();
            if let Some(m)=memory{m.input(&dialog,&nodes,&state,&field);}
        }) as Box<dyn FnMut(Event)>)
    };
    let click = {
        let (dialog, nodes, state) = (dialog.clone(), nodes.clone(), Rc::clone(&state));
        Closure::wrap(Box::new(move |event: Event| {
            let Some(button) = event.target().and_then(|e| e.dyn_into::<Element>().ok())
                .and_then(|e| e.closest("button").ok().flatten())
                .filter(|b| nodes.entry.contains(Some(b)) || nodes.panel.contains(Some(b))) else { return; };
            event.prevent_default(); event.stop_propagation();
            if !event.is_trusted() || !nodes.live(&dialog) { return; }
            let memory=state.borrow().memory.clone();
            if let Some(m)=memory{if m.click(&dialog,&nodes,&state,&button){return;}}
            if !nodes.visible_button(&button){return;}
            if button.id() == OPEN { enter(&dialog, &nodes, &state); return; }
            let expected = state.borrow().context.clone();
            let Some(expected) = expected else { return; };
            if current(&dialog, &nodes, &expected, &state) { clicked(&dialog, &nodes, &expected, &state, &button.id()); }
        }) as Box<dyn FnMut(Event)>)
    };
    let cancel = {
        let dialog = dialog.clone();
        Closure::wrap(Box::new(move |event: Event| {
            if event.is_trusted() && guard_close(&dialog) { event.prevent_default(); }
        }) as Box<dyn FnMut(Event)>)
    };
    let binding = Binding { dialog, nodes, state, click, input, cover_click, cancel };
    if [("click", &binding.click), ("input", &binding.input), ("cancel", &binding.cancel)].iter().all(|(name, listener)|
        binding.dialog.add_event_listener_with_callback(name, listener.as_ref().unchecked_ref()).is_ok())
        &&binding.dialog.add_event_listener_with_callback_and_bool("click",binding.cover_click.as_ref().unchecked_ref(),true).is_ok(){
        controls(&binding.nodes, &binding.state.borrow()); BINDING.replace(Some(binding));
    } else {
        let dialog = binding.dialog.clone(); let nodes = binding.nodes.clone();
        drop(binding);
        nodes.feedback(&dialog, ENTRY_STATUS, "Enrollment controls unavailable. Close and reopen Project actions.");
    }
}
pub(super) fn detached() {
    if BINDING.with_borrow(|b| b.as_ref().is_some_and(|b| !b.nodes.live(&b.dialog)
        ||b.state.borrow().memory.as_ref().is_some_and(|m|!m.live(&b.dialog,&b.nodes)))) { BINDING.take(); }
}
pub(super) fn memory_scope_sync(){
    // No repeated DOM lookup/format/allocation for ordinary Chat or Mission
    // state updates. Only an actual active child can own stale note bytes.
    let active=BINDING.with_borrow(|slot|{
        let b=slot.as_ref()?;let m=b.state.borrow().memory.clone()?;
        m.active().then(||(b.dialog.clone(),b.nodes.clone(),Rc::clone(&b.state),m))
    });
    if let Some((dialog,nodes,state,m))=active{m.scope_sync(&dialog,&nodes,&state);}
}
pub(super) fn retire_dialog(dialog: &HtmlDialogElement) {
    if BINDING.with_borrow(|b| b.as_ref().is_some_and(|b| b.dialog == *dialog)) { BINDING.take(); }
}
fn mounted(dialog: &HtmlDialogElement) -> Option<(Nodes, Rc<RefCell<State>>)> {
    BINDING.with_borrow(|b| b.as_ref().filter(|b| b.dialog == *dialog).map(|b| (b.nodes.clone(), Rc::clone(&b.state))))
}
fn fallback_blocked(dialog: &HtmlDialogElement) -> bool {
    // Do not dismiss a visibly pending/under-review subview whose binding
    // was lost. The actual forced-detach path will clear that old node.
    memory::fallback_blocked(dialog)||unique(dialog, PANEL).is_some_and(|p| !p.has_attribute("hidden")
        && (p.has_attribute("aria-busy") || unique(dialog, REVIEW).is_some_and(|r| !r.has_attribute("hidden"))))
}
fn guard(dialog: &HtmlDialogElement, switching: bool) -> bool {
    if !current_dialog(dialog) { return false; }
    let Some((nodes, state)) = mounted(dialog) else { return fallback_blocked(dialog); };
    let memory=state.borrow().memory.clone();
    if memory.is_some_and(|m|m.guard(dialog,&nodes,&state,switching)){return true;}
    let (pending, review) = { let s = state.borrow(); (s.model.pending(), s.review.is_some()) };
    if pending {
        nodes.feedback(dialog, STATUS, "Wait for enrollment to settle. Leaving is not cancellation.");
        return true;
    }
    if review {
        nodes.feedback(dialog, STATUS, if switching { "Cancel the enrollment review before switching project or provider." }
            else { "Cancel the enrollment review before leaving." });
        nodes.focus(CANCEL);
        return true;
    }
    false
}
pub(super) fn guard_close(dialog: &HtmlDialogElement) -> bool { guard(dialog, false) }
pub(super) fn rebind_blocked() -> bool {
    let Some(dialog) = element(ID).and_then(|el| el.dyn_into::<HtmlDialogElement>().ok()) else { return false; };
    guard(&dialog, true)
}
pub(super) fn blocks_navigation(dialog: &HtmlDialogElement) -> bool {
    // A hidden generic destination cannot bypass the explicit Back action.
    mounted(dialog).is_some_and(|(_, state)| state.borrow().active)
        || unique(dialog, PANEL).is_some_and(|p| !p.has_attribute("hidden"))
}

fn enter(dialog: &HtmlDialogElement, nodes: &Nodes, state: &Rc<RefCell<State>>) {
    if state.borrow().active || state.borrow().model.retired() || !nodes.live(dialog) { return; }
    let Some(expected) = context() else { nodes.feedback(dialog, ENTRY_STATUS, CHANGED); return; };
    // Use the existing Notes owner guard: wait for a pending change or
    // finish/explicitly discard its unsaved text and review. Do not auto
    // navigate after that decision. Knowledge's actual in-flight read also
    // owns the same modal scroll; let it settle before covering siblings.
    if project_notes::guard_close(dialog) { return; }
    if knowledge_pending(dialog) {
        nodes.feedback(dialog, ENTRY_STATUS, "Wait for Project knowledge to finish, then open enrollment."); return;
    }
    let old_scroll = dialog.scroll_top();
    let Some(covered) = cover(dialog, nodes) else { nodes.feedback(dialog, ENTRY_STATUS, "Could not open enrollment. Close and reopen Project actions."); return; };
    {
        let mut s = state.borrow_mut(); s.active = true; s.covered = covered; s.old_scroll = old_scroll;
        s.context = Some(expected.clone()); s.model.clear(); s.review = None; s.mutation = false;
    }
    nodes.text(ENTRY_STATUS, ""); clear_review(nodes); clear_display(nodes);
    let selected = if expected.selected.candidate.is_some() {
        expected.selected.title.as_ref().map_or_else(|| "Selected completed Codex conversation (host must verify).".into(),
            |title| format!("Selected conversation: {title} (host must verify)."))
    } else { "No eligible selected conversation identified. You can still check or revoke an existing enrollment.".into() };
    nodes.text(SELECTED, &selected);
    nodes.text(STATUS, "Choose Check enrollment to read the current local record.");
    controls(nodes, &state.borrow()); dialog.set_scroll_top(0); nodes.focus(CHECK);
}
fn back(dialog: &HtmlDialogElement, nodes: &Nodes, state: &RefCell<State>) {
    if guard(dialog, false) { return; }
    let same = { let s = state.borrow(); s.cover_live(dialog, nodes) };
    if !same { retire(nodes, state); nodes.feedback(dialog, STATUS, CHANGED); return; }
    let (covered, scroll) = {
        let mut s = state.borrow_mut(); s.model.clear(); s.review = None; s.context = None;
        s.mutation = false; (std::mem::take(&mut s.covered), s.old_scroll)
    };
    let mut restored = nodes.reset_panel();
    for c in &covered { restored = c.restore(dialog) && restored; }
    if !restored {
        // Attribute errors cannot expose an actionable half-restored view.
        // Keep the exact old siblings covered and require the existing Close.
        for c in &covered { if c.same(dialog) {
            let _ = c.node.set_attribute("hidden", ""); let _ = c.node.set_attribute("inert", "");
        } }
        let _ = nodes.panel.remove_attribute("hidden"); let _ = nodes.panel.remove_attribute("inert");
        retire(nodes, state); nodes.feedback(dialog, STATUS, CHANGED); return;
    }
    state.borrow_mut().active = false;
    clear_review(nodes); clear_display(nodes); nodes.text(STATUS, ""); nodes.text(SELECTED, "");
    controls(nodes, &state.borrow()); dialog.set_scroll_top(scroll); nodes.focus(OPEN);
}

fn clicked(dialog: &HtmlDialogElement, nodes: &Nodes, expected: &Context, state: &Rc<RefCell<State>>, id: &str) {
    if state.borrow().model.pending() { return; }
    if id == BACK { back(dialog, nodes, state); return; }
    if state.borrow().review.is_some() {
        match id {
            CANCEL => {
                let review = state.borrow_mut().review.take(); clear_review(nodes); controls(nodes, &state.borrow());
                if let Some(r) = review { nodes.focus(if r.change == Change::Enroll { ENROLL } else { REVOKE }); }
                if let Some(d) = state.borrow().model.display() { display(nodes, dialog, d); }
                else { nodes.feedback(dialog, STATUS, "Review canceled. No enrollment change was sent."); }
            }
            CONFIRM => {
                let review = state.borrow_mut().review.take(); clear_review(nodes);
                let Some(review) = review else { return; };
                let attempt = state.borrow_mut().model.confirm(expected, review);
                if let Some(sequence) = attempt { dispatch(dialog, nodes, expected, state, sequence, true); }
                else { state.borrow_mut().model.clear(); clear_display(nodes);
                    controls(nodes, &state.borrow()); nodes.feedback(dialog, STATUS, "Enrollment changed. Check again before reviewing.");
                    settle_focus(nodes, dialog); }
            }
            _ => {}
        }
        return;
    }
    match id {
        CHECK => {
            let sequence = state.borrow_mut().model.inspect(expected);
            if let Some(sequence) = sequence { dispatch(dialog, nodes, expected, state, sequence, false); }
        }
        ENROLL | REVOKE => {
            let change = if id == ENROLL { Change::Enroll } else { Change::Revoke };
            let review = state.borrow().model.review(expected, change);
            let Some(review) = review else { return; };
            state.borrow_mut().review = Some(review);
            nodes.text(REVIEW_MESSAGE, if change == Change::Enroll {
                "Create a local enrollment for this exact checked selected conversation? This does not save memory, send a message, start an agent, or grant access."
            } else if memory::supported(){
                "Revoke this project's checked active enrollment only if no live saved statements remain? If there are statements, cancel and use Manage saved statements. A new enrollment needs a separate confirmation. Backups and copies are not erased."
            } else {
                "Revoke this project's checked active enrollment? A new enrollment will need a separate confirmation. Prior backups and copies are not erased."
            });
            nodes.text(CONFIRM, if change == Change::Enroll { "Enroll conversation" } else { "Revoke enrollment" });
            controls(nodes, &state.borrow()); nodes.focus(CANCEL);
            if let Some(group) = nodes.get(REVIEW) { reveal_knowledge(dialog, group); }
        }
        _ => {}
    }
}
fn failure(dialog: &HtmlDialogElement, nodes: &Nodes, state: &RefCell<State>, sequence: u64, mutation: bool, sent: bool) {
    if !state.borrow_mut().model.fail(sequence) { return; }
    state.borrow_mut().mutation = false; clear_display(nodes); controls(nodes, &state.borrow());
    nodes.feedback(dialog, STATUS, if !sent { "No enrollment request was sent. Check enrollment again." }
        else if mutation { UNCONFIRMED } else { "Could not verify enrollment. Check enrollment again." });
    settle_focus(nodes, dialog);
}
fn dispatch(dialog: &HtmlDialogElement, nodes: &Nodes, expected: &Context, state: &Rc<RefCell<State>>, sequence: u64, mutation: bool) {
    state.borrow_mut().mutation = mutation; clear_display(nodes); controls(nodes, &state.borrow());
    nodes.feedback(dialog, STATUS, if mutation { "Waiting for enrollment confirmation…" } else { "Checking the local enrollment…" });
    let (dialog, nodes, expected, state) = (dialog.clone(), nodes.clone(), expected.clone(), Rc::clone(state));
    spawn_local(async move {
        if !current(&dialog, &nodes, &expected, &state) || !state.borrow().model.owns(sequence) { return; }
        // Only the model owns the exact pending ticket/Identity. The task
        // retains the sequence/context, never a second historical identity
        // witness that could be used after a forced detach.
        let wire = state.borrow().model.wire(&expected, sequence);
        let Some(wire) = wire else { failure(&dialog, &nodes, &state, sequence, mutation, false); return; };
        let Ok(deadline) = ReadbackDeadline::arm() else { failure(&dialog, &nodes, &state, sequence, mutation, false); return; };
        let response = send(ROUTE, Some(wire), Some(&deadline)).await;
        // Current-origin denial belongs to the original pairing, even if
        // its modal/selection has gone stale. It cannot sign out a new pair.
        if let Ok(r) = &response {
            if matches!(r.status(), 401 | 403) {
                editor_dom::denied(expected.pairing, r.status());
                retire(&nodes, &state);
                return;
            }
        }
        if !current(&dialog, &nodes, &expected, &state) || !state.borrow().model.owns(sequence) { return; }
        let Ok(response) = response else { failure(&dialog, &nodes, &state, sequence, mutation, true); return; };
        if !response.ok() { failure(&dialog, &nodes, &state, sequence, mutation, true); return; }
        let result = match response.text() {
            Ok(text) => JsFuture::from(text).await.ok().and_then(|v| v.as_string()),
            Err(_) => None,
        };
        if !current(&dialog, &nodes, &expected, &state) || !state.borrow().model.owns(sequence) { return; }
        let Some(reply) = result.as_deref().and_then(view_enrollment::parse_reply) else {
            failure(&dialog, &nodes, &state, sequence, mutation, true); return;
        };
        let outcome = state.borrow_mut().model.accept(&expected, sequence, reply);
        state.borrow_mut().mutation = false; controls(&nodes, &state.borrow());
        if let Some(d) = outcome { display(&nodes, &dialog, d); }
        else { clear_display(&nodes); nodes.feedback(&dialog, STATUS, if mutation { UNCONFIRMED } else { "Could not verify enrollment. Check enrollment again." }); }
        settle_focus(&nodes, &dialog);
    });
}
