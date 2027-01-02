//! L1-122 mounted adapter. Volatile, authorized, completed conversations only.
//! Neither a raw scroll event nor a server revision hint is a reading intent.
//! This module never retains a DOM node, transcript, hash, or network authority.
use super::*;
use super::reading_place::{Anchor, Capture, Place, ReadingPlaces, Restore, Row, Scope, View};
use web_sys::Node;

impl Row for chat::Message {
    fn role(&self) -> &str { &self.role }
    fn text(&self) -> &str { self.text.as_str() }
}

#[derive(Clone, PartialEq, Eq)]
struct Mounted {
    scope: Scope,
    provider: String,
    view: View,
    revision: u64,
}

#[derive(Clone, Copy)]
struct Input {
    ticket: Capture,
    view: View,
    revision: u64,
    top: i32,
    direction: i32,
}

#[derive(Default)]
pub(super) struct ReadPlan {
    pub(super) restore: Option<Restore>,
    pub(super) protect_reader: bool,
}

// No archive command/receipt or message is stored here. The existing archive
// controller owns dispatch and reconciliation; this is a bounded local
// suspension of reading places only. Overflow cannot silently evict a
// pending target and must fail closed until an actual scope boundary.
const ARCHIVE_LIMIT: usize = 32;

struct ArchiveSuspensions {
    pairing: u32,
    project: String,
    targets: Vec<String>,
    overflow: bool,
}

impl ArchiveSuspensions {
    fn new(pairing: u32, project: &str) -> Self {
        Self { pairing, project: project.into(), targets: Vec::new(), overflow: false }
    }

    fn blocks(&self, id: &str) -> bool {
        self.overflow || self.targets.iter().any(|t| t == id)
    }

    fn launch(&mut self, id: &str) {
        if self.blocks(id) { return; }
        if self.targets.len() == ARCHIVE_LIMIT {
            self.overflow = true;
        } else {
            self.targets.push(id.into());
        }
    }

    // Only an already accepted current read with a positive, reconciled
    // control may supply proof. Absence is never clearance for this target.
    fn release(&mut self, id: &str, proof: bool) -> bool {
        if !self.blocks(id) { return true; }
        if !proof || self.overflow { return false; }
        self.targets.retain(|target| target != id);
        true
    }
}

#[derive(Default)]
struct Ledger {
    places: ReadingPlaces,
    // These checked counters survive all clear/reset paths in this WebView.
    pair_clock: u64,
    revision_clock: u64,
    binding: Option<(u32, String, u64)>,
    revision: Option<u64>,
    mounted: Option<Mounted>,
    // A one-shot witness of the already validated visible mount, before
    // the mobile rail makes its feed inert. Never save a hidden position.
    navigation_witness: Option<Mounted>,
    input: Option<Input>,
    archives: Option<ArchiveSuspensions>,
}

thread_local! {
    static LEDGER: RefCell<Ledger> = RefCell::new(Ledger::default());
}

impl Ledger {
    fn clear(&mut self) {
        self.places.clear();
        self.binding = None;
        self.revision = None;
        self.mounted = None;
        self.navigation_witness = None;
        self.input = None;
    }

    // A rejected or uncertain read clears positions but not outstanding
    // archive suspensions. Only an actual host/project lifecycle boundary
    // can remove a different scope's suspension state.
    fn clear_boundary(&mut self) {
        self.clear();
        self.archives = None;
    }

    fn archive_context(&mut self, pairing: u32, project: &str) {
        if self.archives.as_ref().is_some_and(|a| a.pairing != pairing || a.project != project) {
            self.archives = None;
        }
    }

    fn archive_blocked(&self, project: &str, id: &str) -> bool {
        self.archives.as_ref().is_some_and(|a| {
            a.pairing == PAIRING.get() && a.project == project && a.blocks(id)
        })
    }

    fn bind(&mut self, project: &str) -> Option<u64> {
        self.archive_context(PAIRING.get(), project);
        if let Some((pair, old, epoch)) = &self.binding {
            if *pair == PAIRING.get() && old == project {
                return Some(*epoch);
            }
        }
        self.clear();
        self.pair_clock = self.pair_clock.checked_add(1)?;
        self.binding = Some((PAIRING.get(), project.to_owned(), self.pair_clock));
        Some(self.pair_clock)
    }

    fn next_revision(&mut self) -> Option<u64> {
        match self.revision_clock.checked_add(1) {
            Some(next) => {
                self.revision_clock = next;
                self.revision = Some(next);
                Some(next)
            }
            None => {
                self.clear();
                None
            }
        }
    }

    fn retire(&mut self, project: &str, id: &str) {
        if let Some((pair, bound, epoch)) = &self.binding {
            if *pair == PAIRING.get() && bound == project {
                let scope = Scope { pairing_epoch: *epoch, project: project.into(), chat: id.into() };
                self.places.forget(&scope);
                if self.navigation_witness.as_ref().is_some_and(|m| m.scope == scope) {
                    self.navigation_witness = None;
                }
                if self.mounted.as_ref().is_some_and(|m| m.scope == scope) {
                    self.mounted = None;
                    self.input = None;
                }
            }
        }
    }

    fn cancel_pending(&mut self) {
        self.input = None;
    }

    fn take_input(&mut self, ticket: Capture) -> Option<Input> {
        let input = self.input.filter(|i| i.ticket == ticket)?;
        self.input = None;
        Some(input)
    }

    fn discard_mounted(&mut self) {
        self.input = None;
        self.navigation_witness = None;
        if let Some(m) = self.mounted.take() {
            self.places.forget(&m.scope);
        }
    }

    // Only the already verified pre-overlay mount can authorize preserving
    // its existing bookmark. This consumes the witness even on rejection.
    // No new reader intent, DOM observation, scope or position is created.
    fn leave_navigation(&mut self, pair: u32, project: &str, id: &str, provider: &str) -> bool {
        let Some(witness) = self.navigation_witness.take() else { return false; };
        let Some(m) = self.mounted.as_ref() else { return false; };
        let Some((bound_pair, bound_project, epoch)) = self.binding.as_ref() else { return false; };
        if &witness != m || *bound_pair != pair || bound_project != project
            || m.scope.pairing_epoch != *epoch || m.scope.project != project
            || m.scope.chat != id || m.provider != provider
            || self.revision != Some(m.revision)
        {
            return false;
        }
        self.input = None;
        if let Some(m) = self.mounted.take() {
            self.places.leave(m.view);
        }
        true
    }
}

pub(in crate::browser) fn clear() {
    LEDGER.with_borrow_mut(Ledger::clear);
}

pub(in crate::browser) fn clear_boundary() {
    LEDGER.with_borrow_mut(Ledger::clear_boundary);
}

pub(in crate::browser) fn cancel_input() {
    LEDGER.with_borrow_mut(Ledger::cancel_pending);
}

/// Not the supervisor private_binding, not the server workspace revision.
/// Absence, stale workspace, or a changed capability projection fails closed.
pub(in crate::browser) fn workspace_before(s: &Session, next: Option<&Workspace>) -> bool {
    let lost = !s.paired || s.start_stale || s.pending_revision.is_some()
        || next.is_none()
        || s.data.as_ref().zip(next).is_none_or(|(old, new)| {
            old.project_id != new.project_id
                || old.revision > new.revision
                || old.capabilities != new.capabilities
        });
    LEDGER.with_borrow_mut(|l| {
        l.input = None;
        if !lost {
            if let Some((w, t)) = current(s) { validate(l, w, t); }
            else { l.discard_mounted(); }
        }
    });
    lost
}

fn settled<'a>(snapshot: &'a chat::Snapshot, id: &str) -> Option<&'a chat::Thread> {
    let mut matches = snapshot.threads.iter().filter(|t| t.id == id);
    let t = matches.next()?;
    (matches.next().is_none()
        && t.supervisor_for.is_none()
        && t.cockpit_pin.is_none()
        && !t.archived
        && !t.stopping
        && t.approval.is_none()
        && t.status == "completed"
        && matches!(t.mode.as_str(), "read-only" | "workspace-write")
        && !t.provider.is_empty())
        .then_some(t)
}

fn blocked(inspector_overlay: bool) -> bool {
    rebind::preparing()
        || inspector_overlay
        || settings::active()
        || worktrees::modal()
        || ["thread-search", "thread-quote-dialog", "fork-draft-dialog",
            "profile-editor", "workspace-actions", "mission-search",
            "thread-name-dialog"].iter().any(|id| element(id).is_some())
}

pub(super) fn unobscured(s: &Session) -> bool {
    !s.menu && !s.nav && !blocked(s.inspect && !s.nav && overlays_main())
}

// This only selects the exact authorized ordinary scope. The usual
// current() also excludes a hidden mobile navigation feed. The sole
// exception is the no-DOM departure of a prequalified overlay witness.
fn scoped_current<'a>(s: &'a Session) -> Option<(&'a Workspace, &'a chat::Thread)> {
    if !s.paired || s.start_stale || s.pending_revision.is_some() || s.menu
        || !s.chat.open || s.chat.pending || s.chat.error.is_some()
        || !s.chat.held.empty()
        || blocked(s.inspect && !s.nav && overlays_main())
    {
        return None;
    }
    let w = s.data.as_ref()?;
    let snapshot = s.chat.snapshot.as_ref()?;
    if snapshot.project_id != w.project_id || !chat::find::allowed(&s.chat, w) {
        return None;
    }
    Some((w, settled(snapshot, s.chat.selected.as_deref()?)?))
}

fn current<'a>(s: &'a Session) -> Option<(&'a Workspace, &'a chat::Thread)> {
    if s.nav { return None; }
    scoped_current(s)
}

fn matches_mount(m: &Mounted, w: &Workspace, t: &chat::Thread, epoch: u64) -> bool {
    m.scope.pairing_epoch == epoch
        && m.scope.project == w.project_id
        && m.scope.chat == t.id
        && m.provider == t.provider
}

fn dom(t: &chat::Thread) -> Option<(Element, Element)> {
    let feed = element("feed")?;
    let history = element("chat-history")?;
    if !feed.is_connected() || !history.is_connected()
        || document().query_selector_all("#feed").ok()?.length() != 1
        || document().query_selector_all("#chat-history").ok()?.length() != 1
        || !feed.contains(Some(&history))
        || feed.closest("[inert],[hidden]").ok()?.is_some()
        || feed.client_height() <= 0
        || history.child_element_count() as usize != t.messages.len()
    {
        return None;
    }
    let rail = element("chat-list")?;
    let rows = rail.query_selector_all(".row[aria-current=true]").ok()?;
    if rows.length() != 1 {
        return None;
    }
    let selected = rows.item(0)?.dyn_into::<Element>().ok()?;
    if selected.get_attribute("data-action").as_deref() != Some("chat.open")
        || selected.get_attribute("data-id").as_deref() != Some(t.id.as_str())
    {
        return None;
    }
    Some((feed, history))
}

/// The DOM is not a source of history. Verify exact ordinal, role, one text
/// node, and original JS string (not a lossy UTF-16-to-Rust conversion).
fn paragraph(t: &chat::Thread, history: &Element, index: usize) -> Option<(Element, Node)> {
    let row = t.messages.get(index)?;
    let root = history.children().item(u32::try_from(index).ok()?)?;
    let p = match row.role.as_str() {
        "user" if root.matches("p.objective").ok()? => root,
        "assistant" if root.matches("div.answer").ok()? => root.query_selector(":scope > p").ok()??,
        _ => return None,
    };
    if p.child_nodes().length() != 1 {
        return None;
    }
    let node = p.first_child()?;
    if node.node_type() != Node::TEXT_NODE
        || js_sys::Reflect::get(&node, &"nodeValue".into()).ok()?
            != JsValue::from_str(row.text.as_str())
    {
        return None;
    }
    Some((p, node))
}

fn boundary(s: &str, offset: u32) -> bool {
    let mut n = 0u32;
    for ch in s.chars() {
        if n == offset { return true; }
        let Some(next) = n.checked_add(ch.len_utf16() as u32) else { return false; };
        if next > offset { return false; }
        n = next;
    }
    n == offset
}

fn inset(feed: &Element, node: &Node, offset: u32) -> Option<f64> {
    let range = document().create_range().ok()?;
    range.set_start(node, offset).ok()?;
    range.collapse_with_to_start(true);
    let rect = range.get_bounding_client_rect();
    let top = rect.top() - feed.get_bounding_client_rect().top().max(0.);
    (rect.height() > 0. && top.is_finite()).then_some(top)
}

fn anchor_inset(t: &chat::Thread, feed: &Element, h: &Element, a: Anchor) -> Option<f64> {
    let (_, node) = paragraph(t, h, a.ordinal)?;
    if !boundary(t.messages.get(a.ordinal)?.text.as_str(), a.utf16) {
        return None;
    }
    inset(feed, &node, a.utf16)
}

fn visible_height(feed: &Element) -> Option<f64> {
    let clip = feed.get_bounding_client_rect();
    let limit = web_sys::window()?.inner_height().ok()?.as_f64()?;
    let height = clip.bottom().min(limit) - clip.top().max(0.);
    (height.is_finite() && height > 0.).then_some(height)
}

fn inside(inset: f64, height: f64) -> bool {
    inset.is_finite() && height.is_finite() && inset >= 0. && inset < height
}

fn same_geometry(t: &chat::Thread, feed: &Element, h: &Element, p: Place) -> bool {
    match p {
        Place::FollowTail => tail::near_end(feed),
        Place::Anchor(a) => anchor_inset(t, feed, h, a).is_some_and(|actual| {
            visible_height(feed).is_some_and(|height| {
                inside(actual, height) && inside(a.inset, height)
                    && (actual - a.inset).abs() <= 2.
            })
        }),
    }
}

fn capture(t: &chat::Thread, feed: &Element, h: &Element) -> Option<Place> {
    if tail::near_end(feed) {
        return Some(Place::FollowTail);
    }
    if !js_sys::Reflect::get(&document(), &"caretPositionFromPoint".into())
        .ok()?.is_function()
    { return None; }
    let clip = feed.get_bounding_client_rect();
    let x = (clip.left() + clip.right()) * 0.5;
    let top = clip.top().max(0.);
    let height = visible_height(feed)?;
    [24., 36., 48.].into_iter().find_map(|dy| {
        if dy >= height { return None; }
        let caret = document().caret_position_from_point(x as f32, (top + dy) as f32)?;
        let node = caret.offset_node()?;
        let p = node.parent_element()?;
        let root = if p.matches("p.objective").ok()? {
            p.clone()
        } else if p.matches(".answer > p").ok()? {
            p.parent_element()?
        } else {
            return None;
        };
        // Exact children, not text matching or selectors built from host IDs.
        let index = (0..h.child_element_count())
            .find(|&i| h.children().item(i).as_ref() == Some(&root))? as usize;
        let (exact, text) = paragraph(t, h, index)?;
        if exact != p || text != node { return None; }
        let utf16 = caret.offset();
        if !boundary(t.messages[index].text.as_str(), utf16) { return None; }
        let y = inset(feed, &node, utf16)?;
        (y >= 0. && y < height).then_some(Place::Anchor(Anchor {
            ordinal: index, utf16, inset: y,
        }))
    })
}

/// Revalidate an already stored place against the actual outgoing mount.
/// None is never a command to scroll. Passive displacement cannot save.
fn validate(l: &mut Ledger, w: &Workspace, t: &chat::Thread) {
    let Some(m) = l.mounted.clone() else { return; };
    let epoch = l.binding.as_ref().map(|b| b.2);
    if l.revision != Some(m.revision)
        || l.archive_blocked(&w.project_id, &t.id)
        || !epoch.is_some_and(|e| matches_mount(&m, w, t, e))
    {
        l.discard_mounted();
        return;
    }
    let Some((feed, h)) = dom(t) else { l.discard_mounted(); return; };
    if let Some(ticket) = l.places.restore_token(m.view) {
        if let Some(place) = l.places.restore(ticket, m.revision, &t.messages) {
            if !same_geometry(t, &feed, &h, place) { l.discard_mounted(); }
        }
    }
}

// The rail toggle calls this before changing s.nav or the feed's inert
// ancestor. Saving a witness never reads a new position; validate can only
// keep an already recorded place at its exact current visible geometry.
pub(in crate::browser) fn navigation_opening() {
    SESSION.with_borrow(|s| {
        LEDGER.with_borrow_mut(|l| {
            l.navigation_witness = None;
            l.input = None;
            if BUSY.get() || patch::reviewing() || insert::pending() { return; }
            if let Some((w, t)) = current(s) {
                validate(l, w, t);
                l.navigation_witness = l.mounted.clone();
            }
        });
    });
}

pub(in crate::browser) fn navigation_closed() {
    SESSION.with_borrow(|s| {
        LEDGER.with_borrow_mut(|l| {
            l.navigation_witness = None;
            // No forced scroll or new mount on closing the rail. If the
            // original visible geometry changed, discard rather than guess.
            if let Some((w, t)) = current(s) { validate(l, w, t); }
        });
    });
}

pub(in crate::browser) fn before_leave() {
    SESSION.with_borrow(|s| {
        LEDGER.with_borrow_mut(|l| {
            l.input = None;
            if s.nav && !BUSY.get() && !patch::reviewing() && !insert::pending() {
                if let Some((w, t)) = scoped_current(s) {
                    if !l.archive_blocked(&w.project_id, &t.id)
                        && l.leave_navigation(PAIRING.get(), &w.project_id, &t.id, &t.provider)
                    {
                        return;
                    }
                }
            }
            l.navigation_witness = None;
            if let Some((w, t)) = current(s) {
                validate(l, w, t);
                if let Some(m) = l.mounted.take() { l.places.leave(m.view); }
            } else {
                l.discard_mounted();
            }
        });
    });
}

/// Confirmed Send retires only its admitted target.
pub(super) fn retire_target(project: &str, id: &str) {
    LEDGER.with_borrow_mut(|l| l.retire(project, id));
}

/// Archive action Some means a launch, not a confirmation. Suspend just its
/// exact target even if there is no reading-place mount/current binding.
pub(super) fn archive_launched(project: &str, id: &str) {
    LEDGER.with_borrow_mut(|l| {
        let pair = PAIRING.get();
        l.archive_context(pair, project);
        let a = l.archives.get_or_insert_with(|| ArchiveSuspensions::new(pair, project));
        a.launch(id);
        if a.overflow {
            l.clear();
        } else {
            l.retire(project, id);
        }
    });
}

/// The caller already passed the actual request/prefix/receipt gates. Feed
/// every storage replacement before its old rows disappear, even late-view
/// or byte-identical replies. This receives borrowed context, not SESSION.
pub(super) fn replacing(
    paired: bool, stale: bool, unobscured: bool, w: Option<&Workspace>,
    c: &chat::Chat, next: &chat::Snapshot, origin: Option<View>,
) -> ReadPlan {
    LEDGER.with_borrow_mut(|l| {
        let pending = l.input.take();
        let Some(w) = w.filter(|_| paired && !stale) else { l.clear(); return ReadPlan::default(); };
        let Some(old) = c.snapshot.as_ref() else { l.clear(); return ReadPlan::default(); };
        if old.project_id != w.project_id || next.project_id != w.project_id
            || l.binding.as_ref().is_none_or(|(pair, project, _)| {
                *pair != PAIRING.get() || project != &w.project_id
            })
        {
            l.clear();
            return ReadPlan::default();
        }
        let mut protect_reader = false;
        if unobscured && c.open && !c.pending && c.error.is_none()
            && c.held.empty() && chat::find::allowed(c, w)
        {
            if let Some(t) = c.selected.as_deref().and_then(|id| settled(old, id)) {
                // If genuine input moved before its sample callback, use
                // that actual same-mount geometry BEFORE losing old rows.
                if let (Some(input), Some(m), Some(epoch)) =
                    (pending, l.mounted.clone(), l.binding.as_ref().map(|v| v.2))
                {
                    if input.view == m.view && input.revision == m.revision
                        && !l.archive_blocked(&w.project_id, &t.id)
                        && l.revision == Some(m.revision) && matches_mount(&m, w, t, epoch)
                    {
                        if let Some((feed, h)) = dom(t) {
                            let movement = feed.scroll_top().saturating_sub(input.top);
                            let actual = movement.signum() == input.direction;
                            let p = actual.then(|| capture(t, &feed, &h)).flatten();
                            let recorded = l.places.record(input.ticket, m.revision, &t.messages, p);
                            protect_reader = (recorded && matches!(p, Some(Place::Anchor(_))))
                                || (movement == 0 && input.direction < 0);
                        }
                    }
                }
                validate(l, w, t);
                // Reader input already sampled after dispatch is the current
                // place, not the request's earlier anchor; do not force tail.
                if let Some(m) = l.mounted.as_ref() {
                    let rev = m.revision;
                    let valid = l.places.restore_token(m.view)
                        .and_then(|ticket| l.places.restore(ticket, rev, &t.messages));
                    protect_reader |= matches!(valid, Some(Place::Anchor(_)));
                }
            } else {
                l.discard_mounted();
            }
        } else {
            l.discard_mounted();
        }
        // The request carries its checked mount, not an old reader token.
        // Only its STILL current view can preserve the latest recorded
        // position (including actual manual input after request dispatch).
        let ticket = l.mounted.as_ref()
            .filter(|m| Some(m.view) == origin)
            .and_then(|m| l.places.restore_token(m.view));
        let Some(previous) = l.revision else { l.clear(); return ReadPlan::default(); };
        let Some(revision) = l.next_revision() else { return ReadPlan::default(); };
        let epoch = l.binding.as_ref().map(|v| v.2);
        if !l.places.replace(previous, revision, |scope| {
            if Some(scope.pairing_epoch) != epoch || scope.project != w.project_id {
                return None;
            }
            let a = settled(old, &scope.chat)?;
            let b = settled(next, &scope.chat)?;
            (a.provider == b.provider && a.mode == b.mode && a.profile == b.profile
                && a.archive_revision == b.archive_revision)
                .then_some((a.messages.as_slice(), b.messages.as_slice()))
        }) {
            l.mounted = None;
            return ReadPlan::default();
        }
        // Suppression is allowed only while the incoming projection still
        // has the same ordinary completed current scope.
        let preserve = c.selected.as_deref().and_then(|id| {
            let a = settled(old, id)?;
            let b = settled(next, id)?;
            Some(a.provider == b.provider && a.mode == b.mode && a.profile == b.profile
                && a.archive_revision == b.archive_revision)
        }) == Some(true);
        ReadPlan { restore: ticket, protect_reader: protect_reader && preserve }
    })
}

/// Called after the real new feed is mounted; no scroll/focus yet.
pub(in crate::browser) fn mounted() {
    SESSION.with_borrow(|s| {
        LEDGER.with_borrow_mut(|l| {
            l.navigation_witness = None;
            l.input = None;
            if let Some(m) = l.mounted.take() {
                l.places.leave(m.view);
            }
            if !s.paired || s.data.is_none() || s.start_stale || s.pending_revision.is_some() {
                l.clear();
                return;
            }
            let Some((w, t)) = current(s) else {
                // No mounted ordinary chat, but retain other same-project
                // valid places. Any boundary is checked even without a chat.
                if let Some(w) = s.data.as_ref() {
                    let _ = l.bind(&w.project_id);
                    if s.chat.open {
                        if let Some(id) = s.chat.selected.as_deref() {
                            l.retire(&w.project_id, id);
                        }
                    }
                }
                return;
            };
            let Some(epoch) = l.bind(&w.project_id) else { return; };
            if l.archive_blocked(&w.project_id, &t.id) || dom(t).is_none() {
                l.retire(&w.project_id, &t.id);
                return;
            }
            let Some(revision) = l.revision.or_else(|| l.next_revision()) else { return; };
            let scope = Scope { pairing_epoch: epoch, project: w.project_id.clone(), chat: t.id.clone() };
            let Some(view) = l.places.enter(scope.clone(), revision) else { return; };
            l.mounted = Some(Mounted { scope, provider: t.provider.clone(), view, revision });
        });
    });
}

/// After losing the previous view (for example an admitted archive command
/// with an unchanged/conflict readback), only an accepted current-view read
/// plus an exact mounted witness can establish a fresh, EMPTY view. This is
/// not archive confirmation; no previous position or reader token is revived.
fn fresh_witness(l: &mut Ledger, w: &Workspace, t: &chat::Thread, current_read: bool) -> bool {
    if !current_read {
        return false;
    }
    let Some((_, h)) = dom(t) else { return false; };
    // No text searches, hidden disclosures, or inferred identity. All
    // capturable visible rows must still match their authorized raw text.
    if !t.messages.iter().enumerate().all(|(i, m)| {
        !matches!(m.role.as_str(), "user" | "assistant") || paragraph(t, &h, i).is_some()
    }) {
        return false;
    }
    if l.archive_blocked(&w.project_id, &t.id) {
        // Called only after the actual current read, archive::reconcile and
        // archive::sync. A just-rendered, missing, mismatched or disabled
        // control is not clearance. Unrelated chats need no archive control.
        let proof = document().query_selector_all("#thread-archive").ok()
            .filter(|nodes| nodes.length() == 1)
            .and_then(|nodes| nodes.item(0))
            .and_then(|node| node.dyn_into::<Element>().ok())
            .is_some_and(|button| {
                button.is_connected()
                    && button.matches("button[data-action='chat.archive']").ok() == Some(true)
                    && button.get_attribute("data-id").as_deref() == Some(t.id.as_str())
                    && !button.has_attribute("disabled")
                    && !button.has_attribute("aria-disabled")
            });
        if !l.archives.as_mut().is_some_and(|a| a.release(&t.id, proof)) {
            return false;
        }
    }
    l.retire(&w.project_id, &t.id);
    true
}

/// Requalify only the already mounted feed after the existing renderer has
/// finished. A replaced scope must not claim a mount from a different chat.
pub(super) fn painted(current_read: bool) {
    let new_projection = SESSION.with_borrow(|s| {
        LEDGER.with_borrow_mut(|l| {
            let Some((w, t)) = current(s) else { l.discard_mounted(); return false; };
            let Some(m) = l.mounted.clone() else {
                return fresh_witness(l, w, t, current_read);
            };
            let Some(epoch) = l.binding.as_ref().map(|v| v.2) else {
                l.discard_mounted();
                return fresh_witness(l, w, t, current_read);
            };
            if l.archive_blocked(&w.project_id, &t.id) {
                l.discard_mounted();
                return fresh_witness(l, w, t, current_read);
            }
            if !matches_mount(&m, w, t, epoch) || dom(t).is_none() {
                l.discard_mounted();
                return false;
            }
            if l.places.restore_token(m.view).is_none() {
                l.discard_mounted();
                return fresh_witness(l, w, t, current_read);
            }
            let Some(rev) = l.revision else { l.discard_mounted(); return false; };
            if let Some(m) = l.mounted.as_mut() { m.revision = rev; }
            false
        })
    });
    if new_projection { mounted(); }
}

pub(super) fn read_origin() -> Option<View> {
    SESSION.with_borrow(|s| {
        let (w, t) = current(s)?;
        LEDGER.with_borrow_mut(|l| {
            validate(l, w, t);
            let m = l.mounted.as_ref()?;
            Some(m.view)
        })
    })
}

/// Local element references are used only in this synchronous call, never
/// retained in the ledger or across an await/callback.
fn target(token: Option<Restore>, anchor_only: bool) -> Option<(Element, i32)> {
    SESSION.with_borrow(|s| {
        let (w, t) = current(s)?;
        LEDGER.with_borrow_mut(|l| {
            let m = l.mounted.as_ref()?;
            let revision = l.revision?;
            let epoch = l.binding.as_ref()?.2;
            if revision != m.revision || l.archive_blocked(&w.project_id, &t.id)
                || !matches_mount(m, w, t, epoch) { return None; }
            let ticket = token.or_else(|| l.places.restore_token(m.view))?;
            let (feed, h) = dom(t)?;
            let place = l.places.restore(ticket, revision, &t.messages)?;
            match place {
                Place::FollowTail if !anchor_only => {
                    let top = feed.scroll_height();
                    Some((feed, top))
                }
                Place::FollowTail => None,
                Place::Anchor(a) => {
                    if !inside(a.inset, visible_height(&feed)?) { return None; }
                    let y = anchor_inset(t, &feed, &h, a)?;
                    let top = feed.scroll_top().checked_add(scroll_units(&feed, y - a.inset))?;
                    if top < 0 || top > feed.scroll_height().saturating_sub(feed.client_height()) {
                        return None;
                    }
                    Some((feed, top))
                }
            }
        })
    })
}

/// Query before the original open-chat bottom. Only a valid saved interior
/// anchor may replace that default; None never introduces a bottom fallback.
pub(super) fn has_mount_anchor() -> bool { target(None, true).is_some() }

pub(in crate::browser) fn restore_mount(anchor_only: bool) {
    if let Some((feed, top)) = target(None, anchor_only) {
        if feed.scroll_top() != top { feed.set_scroll_top(top); }
    }
}

pub(super) fn restore_read(ticket: Option<Restore>) {
    let Some(ticket) = ticket else { return; };
    if let Some((feed, top)) = target(Some(ticket), true) {
        if feed.scroll_top() != top { feed.set_scroll_top(top); }
    }
}

/// Only after an admitted explicit Jump/Latest performed its own navigation.
/// Failure to sample clears the previous place instead of guessing.
pub(in crate::browser) fn explicit_position() {
    SESSION.with_borrow(|s| {
        LEDGER.with_borrow_mut(|l| {
            l.input = None;
            let Some((w, t)) = current(s) else {
                l.discard_mounted();
                if let (Some(w), Some(id)) = (s.data.as_ref(), s.chat.selected.as_deref()) {
                    l.retire(&w.project_id, id);
                }
                return;
            };
            let Some(m) = l.mounted.clone() else { l.retire(&w.project_id, &t.id); return; };
            if l.revision != Some(m.revision) || l.archive_blocked(&w.project_id, &t.id)
                || !l.binding.as_ref().is_some_and(|b| matches_mount(&m, w, t, b.2))
            { l.discard_mounted(); return; }
            let Some(ticket) = l.places.reader_intent(m.view) else { return; };
            let p = dom(t).and_then(|(feed, h)| capture(t, &feed, &h));
            l.places.record(ticket, m.revision, &t.messages, p);
        });
    });
}

fn finish_input(ticket: Capture) {
    SESSION.with_borrow(|s| {
        LEDGER.with_borrow_mut(|l| {
            let Some(input) = l.take_input(ticket) else { return; };
            let Some((w, t)) = current(s) else { l.discard_mounted(); return; };
            let Some(m) = l.mounted.clone() else { return; };
            if l.revision != Some(m.revision) || l.archive_blocked(&w.project_id, &t.id)
                || input.view != m.view || input.revision != m.revision
                || !l.binding.as_ref().is_some_and(|b| matches_mount(&m, w, t, b.2))
            { l.discard_mounted(); return; }
            let p = dom(t).and_then(|(feed, h)| {
                (feed.scroll_top().saturating_sub(input.top).signum() == input.direction)
                    .then(|| capture(t, &feed, &h)).flatten()
            });
            l.places.record(ticket, m.revision, &t.messages, p);
        });
    });
}

/// Trusted, qualified reader input opens a one-frame sample window. A raw
/// scroll, a toolbar control, a nested tool receipt, or a zoom gesture cannot
/// mint a reading intent. Only actual movement on the same mount can save.
pub(in crate::browser) fn reader_input(ev: &Event, keyboard: bool) {
    if !ev.is_trusted() || ev.default_prevented()
        || js_sys::Reflect::get(ev, &"ctrlKey".into()).ok().and_then(|v| v.as_bool()) != Some(false)
    { return; }
    let direction = if keyboard {
        let Some(key) = ev.dyn_ref::<KeyboardEvent>() else { return; };
        if key.key_code() == 229 || key.is_composing() || key.alt_key()
            || key.meta_key() || key.shift_key()
        { return; }
        match key.key().as_str() {
            "ArrowUp" | "PageUp" | "Home" => -1,
            "ArrowDown" | "PageDown" | "End" | " " => 1,
            _ => return,
        }
    } else {
        let x = js_sys::Reflect::get(ev, &"deltaX".into()).ok().and_then(|v| v.as_f64());
        let y = js_sys::Reflect::get(ev, &"deltaY".into()).ok().and_then(|v| v.as_f64());
        match (x, y) {
            (Some(x), Some(y)) if x == 0. && y.is_finite() && y != 0. => if y < 0. { -1 } else { 1 },
            _ => return,
        }
    };
    let Some(target) = ev.target().and_then(|x| x.dyn_into::<Element>().ok()) else { return; };
    let ticket = SESSION.with_borrow(|s| {
        let (w, t) = current(s)?;
        let (feed, _) = dom(t)?;
        let allowed = if keyboard {
            target == feed && document().active_element().as_ref() == Some(&feed)
        } else {
            target == feed || (feed.contains(Some(&target))
                && target.closest("#chat-history > p.objective, #chat-history > .answer > p").ok()?.is_some())
        };
        if !allowed { return None; }
        LEDGER.with_borrow_mut(|l| {
            let m = l.mounted.clone()?;
            if l.revision != Some(m.revision) || l.archive_blocked(&w.project_id, &t.id)
                || !l.binding.as_ref().is_some_and(|b| matches_mount(&m, w, t, b.2))
            { return None; }
            let ticket = l.places.reader_intent(m.view)?;
            l.input = Some(Input { ticket, view: m.view, revision: m.revision,
                top: feed.scroll_top(), direction });
            Some(ticket)
        })
    });
    let Some(ticket) = ticket else { return; };
    let callback = Closure::once_into_js(move || finish_input(ticket));
    if web_sys::window().and_then(|w| w.request_animation_frame(callback.unchecked_ref()).ok()).is_none() {
        cancel_input();
    }
}

#[cfg(test)]
mod tests {
    use super::{boundary, inside, Anchor, ArchiveSuspensions, Input, Ledger, Mounted, Place, Scope, ARCHIVE_LIMIT};
    use crate::chat::Message;
    use std::rc::Rc;

    fn reading_fixture() -> (Ledger, Scope, [Message; 1], Place) {
        let mut l = Ledger::default();
        let scope = Scope { pairing_epoch: 11, project: "p".into(), chat: "A".into() };
        l.binding = Some((7, "p".into(), 11));
        l.revision = Some(41);
        let view = l.places.enter(scope.clone(), 41).unwrap();
        l.mounted = Some(Mounted {
            scope: scope.clone(), provider: "codex".into(), view, revision: 41,
        });
        let rows = [Message { role: "user".into(), text: Rc::new("Tiếng Việt 😀".into()) }];
        let place = Place::Anchor(Anchor { ordinal: 0, utf16: 0, inset: 24. });
        let ticket = l.places.reader_intent(view).unwrap();
        assert!(l.places.record(ticket, 41, &rows, Some(place)));
        (l, scope, rows, place)
    }

    #[test]
    fn mobile_rail_departure_keeps_only_the_prequalified_chat_place() {
        let (mut l, a, rows, place) = reading_fixture();
        let old = l.mounted.as_ref().unwrap().view;
        let old_token = l.places.restore_token(old).unwrap();
        l.navigation_witness = l.mounted.clone();
        assert!(l.leave_navigation(7, "p", "A", "codex"));
        assert!(l.mounted.is_none());
        // Hidden departure did not mint a new place or leave a reusable
        // restore ticket. Opening B must not pick up A's reading position.
        assert!(!l.leave_navigation(7, "p", "A", "codex"));
        assert!(l.places.restore(old_token, 41, &rows).is_none());
        let b = Scope { chat: "B".into(), ..a.clone() };
        let b_view = l.places.enter(b, 41).unwrap();
        let b_token = l.places.restore_token(b_view).unwrap();
        assert!(l.places.restore(b_token, 41, &rows).is_none());
        let a_view = l.places.enter(a, 41).unwrap();
        assert_ne!(old, a_view);
        let a_token = l.places.restore_token(a_view).unwrap();
        assert_eq!(l.places.restore(a_token, 41, &rows), Some(place));
    }

    #[test]
    fn mobile_rail_witness_is_single_use_and_rejects_stale_or_changed_scope() {
        for case in 0..7 {
            let (mut l, a, rows, _) = reading_fixture();
            l.navigation_witness = l.mounted.clone();
            let (pair, project, id, provider) = match case {
                0 => (8, "p", "A", "codex"),
                1 => (7, "other", "A", "codex"),
                2 => (7, "p", "B", "codex"),
                3 => (7, "p", "A", "claude"),
                4 => {
                    l.revision = Some(42);
                    (7, "p", "A", "codex")
                }
                5 => {
                    let view = l.places.enter(a.clone(), 41).unwrap();
                    l.mounted.as_mut().unwrap().view = view;
                    (7, "p", "A", "codex")
                }
                _ => {
                    l.binding.as_mut().unwrap().2 = 12;
                    (7, "p", "A", "codex")
                }
            };
            assert!(!l.leave_navigation(pair, project, id, provider));
            assert!(l.navigation_witness.is_none());
            assert!(!l.leave_navigation(7, "p", "A", "codex"));
            // The unchanged ordinary departure fallback discards rather
            // than relabels an unqualified place.
            l.discard_mounted();
            let view = l.places.enter(a, 41).unwrap();
            let token = l.places.restore_token(view).unwrap();
            assert!(l.places.restore(token, 41, &rows).is_none());
        }

        let (mut l, _, _, _) = reading_fixture();
        l.navigation_witness = l.mounted.clone();
        l.clear();
        assert!(l.navigation_witness.is_none());
        assert!(!l.leave_navigation(7, "p", "A", "codex"));
    }

    #[test]
    fn archive_suspension_requires_positive_matching_proof_and_survives_clear() {
        let mut l = Ledger::default();
        let mut a = ArchiveSuspensions::new(1, "p");
        a.launch("A");
        assert!(a.blocks("A"));
        assert!(!a.blocks("B"));
        assert!(!a.release("A", false)); // missing/mismatched/disabled is not proof
        l.archives = Some(a);
        l.clear(); // uncertain read or navigation cannot erase A
        let a = l.archives.as_mut().unwrap();
        assert!(a.blocks("A"));
        assert!(a.release("B", false)); // never-pending chat needs no archive control
        assert!(a.blocks("A"));
        assert!(a.release("A", true));
        assert!(!a.blocks("A"));
        a.launch("A");
        l.clear_boundary();
        assert!(l.archives.is_none());
    }

    #[test]
    fn archive_suspension_overflow_is_bounded_and_fails_closed() {
        let mut a = ArchiveSuspensions::new(1, "p");
        for i in 0..ARCHIVE_LIMIT { a.launch(&i.to_string()); }
        assert_eq!(a.targets.len(), ARCHIVE_LIMIT);
        assert!(!a.blocks("outside"));
        a.launch("outside");
        assert!(a.overflow);
        assert_eq!(a.targets.len(), ARCHIVE_LIMIT);
        assert!(a.blocks("outside"));
        assert!(!a.release("0", true)); // no forgotten overflow target can rearm
    }

    #[test]
    fn layout_cancelled_sample_cannot_consume_a_new_input() {
        let mut l = Ledger::default();
        let v = l.places.enter(Scope {
            pairing_epoch: 1, project: "p".into(), chat: "A".into(),
        }, 1).unwrap();
        let first = l.places.reader_intent(v).unwrap();
        l.input = Some(Input { ticket: first, view: v, revision: 1, top: 200, direction: -1 });
        l.cancel_pending();
        assert!(l.take_input(first).is_none());
        let next = l.places.reader_intent(v).unwrap();
        l.input = Some(Input { ticket: next, view: v, revision: 1, top: 180, direction: -1 });
        assert!(l.take_input(first).is_none());
        assert_eq!(l.take_input(next).map(|i| i.top), Some(180));
        assert!(l.take_input(next).is_none());
    }
    #[test]
    fn resized_inset_must_still_fit_visible_feed() {
        assert!(inside(20.0, 60.0));
        assert!(!inside(60.0, 60.0));
        assert!(!inside(f64::NAN, 60.0));
        assert!(!inside(20.0, f64::INFINITY));
    }
    #[test]
    fn dom_utf16_boundary_does_not_split_surrogate() {
        assert!(boundary("a😀e", 1));
        assert!(!boundary("a😀e", 2));
        assert!(boundary("a😀e", 3));
        assert!(!boundary("a😀e", 5));
    }
}
