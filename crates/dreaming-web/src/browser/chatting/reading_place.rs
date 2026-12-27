//! L1-122: volatile reading-place bookkeeping, with no DOM or request effects.
//!
//! The future caller is responsible for admitting the existing ordinary visible
//! settled conversation, and for mapping its exact rendered paragraph to the
//! authorized message ordinal/UTF-16 offset. A read's acceptance and its right
//! to repaint the current view are distinct. Feed every accepted snapshot
//! replacement (even a late full-project read) through `replace`, BEFORE losing
//! the previous authorized rows. Return None for any scope whose continuity or
//! eligibility cannot be proved. Never fetch rows for this helper. Clear it on
//! pairing loss/replacement or a project boundary (even if no chat is mounted),
//! and forget a scope on withdrawal/archive/missing.
//!
//! Snapshot revisions are caller-maintained, checked, non-reused local epochs,
//! advanced once per accepted replacement, not a server revision, REQUEST or
//! NAVIGATION counter. The pairing epoch is similarly local/non-reused; clear
//! on every pairing lifecycle change even if a browser counter repeats. View
//! and reader tokens below have their own checked generation, never wrapping.
//!
//! Obtain a restore token at the originating mount/read, and resolve only on
//! an accepted CURRENT-view paint immediately before a synchronous scroll.
//! Re-resolve before any later callback. DOM witness, scalar-to-text-node
//! mapping, actual layout/inset, and existing Find/Latest/focus/unread/draft
//! policy remain caller responsibilities. Raw scroll events (including trusted
//! events from layout) are not reader input. Only explicitly witnessed reader
//! intent may call `reader_intent`; record its actual place once against the
//! same mounted snapshot. There is no capture on remount/programmatic scroll.

use std::collections::VecDeque;

const CAPACITY: usize = 32;

/// Identifiers from an already admitted scope, never conversation content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Scope {
    pub(super) pairing_epoch: u64,
    pub(super) project: String,
    pub(super) chat: String,
}

impl Scope {
    fn valid(&self) -> bool {
        !self.project.is_empty() && !self.chat.is_empty()
    }
}

/// Borrow the real message role and text from existing authorized snapshots.
/// The eventual caller can implement this for chat::Message with &m.role and
/// m.text.as_str(); no cloning of Rc, strings, digests, or DOM handles.
pub(super) trait Row {
    fn role(&self) -> &str;
    fn text(&self) -> &str;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Anchor {
    pub(super) ordinal: usize,
    pub(super) utf16: u32,
    pub(super) inset: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Place {
    FollowTail,
    Anchor(Anchor),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct View(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Restore {
    view: View,
    reader: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Capture {
    restore: Restore,
    revision: u64,
}

struct Current {
    scope: Scope,
    view: View,
    reader: u64,
    capturing: bool,
}

struct Entry {
    scope: Scope,
    place: Place,
}

/// Front = most recently used. Background replacements do not promote items.
/// Only identifiers, a position, and checked local generations are retained.
#[derive(Default)]
pub(super) struct ReadingPlaces {
    entries: VecDeque<Entry>,
    current: Option<Current>,
    pairing: Option<u64>,
    // Project lifetime survives leave(), so a switch cannot retag an
    // unmounted previous project's places with the same revision.
    project: Option<String>,
    revision: Option<u64>,
    sequence: u64,
}

fn same<R: Row>(a: &R, b: &R) -> bool {
    a.role() == b.role() && a.text() == b.text()
}

fn scalar_boundary(text: &str, offset: u32) -> bool {
    let mut units = 0u32;
    for ch in text.chars() {
        if units == offset {
            return true;
        }
        let Some(next) = units.checked_add(ch.len_utf16() as u32) else {
            return false;
        };
        if next > offset {
            return false;
        }
        units = next;
    }
    units == offset
}

fn anchor_valid<R: Row>(anchor: Anchor, rows: &[R]) -> bool {
    let Some(row) = rows.get(anchor.ordinal) else {
        return false;
    };
    matches!(row.role(), "user" | "assistant")
        && !row.text().is_empty()
        && anchor.inset.is_finite()
        && anchor.inset >= 0.0
        && scalar_boundary(row.text(), anchor.utf16)
        && rows[..=anchor.ordinal].iter().all(|r| r.role() != "peer")
        // These message rows have no durable identity. Do not claim the same
        // occurrence when another authorized row is byte-identical.
        && !rows.iter().enumerate().any(|(i, r)| i != anchor.ordinal && same(r, row))
}

fn place_valid<R: Row>(place: Place, rows: &[R]) -> bool {
    match place {
        Place::FollowTail => true,
        Place::Anchor(anchor) => anchor_valid(anchor, rows),
    }
}

fn retained<R: Row>(place: Place, old: &[R], new: &[R]) -> bool {
    if new.len() < old.len() {
        return false;
    }
    match place {
        Place::FollowTail => true, // no interior row identity to transfer
        Place::Anchor(anchor) => {
            anchor_valid(anchor, old)
                && anchor_valid(anchor, new)
                // Mirror the renderer's exact positional retained-prefix
                // condition, including the stop at a peer row. Never search
                // for matching text at a different ordinal.
                && old.iter().zip(new)
                    .take(anchor.ordinal + 1)
                    .all(|(a, b)| a.role() != "peer" && same(a, b))
        }
    }
}

impl ReadingPlaces {
    /// Drop all authorization-scoped memory, but never recycle old tokens.
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.current = None;
        self.pairing = None;
        self.project = None;
        self.revision = None;
    }

    fn stamp(&mut self) -> Option<u64> {
        let Some(next) = self.sequence.checked_add(1) else {
            self.clear();
            return None;
        };
        self.sequence = next;
        Some(next)
    }

    fn remove(&mut self, scope: &Scope) -> Option<Entry> {
        let i = self.entries.iter().position(|e| &e.scope == scope)?;
        self.entries.remove(i)
    }

    fn touch(&mut self, scope: &Scope) {
        if let Some(e) = self.remove(scope) {
            self.entries.push_front(e);
        }
    }

    pub(super) fn forget(&mut self, scope: &Scope) {
        self.remove(scope);
        if self.current.as_ref().is_some_and(|c| &c.scope == scope) {
            self.current = None;
        }
    }

    /// Every mount (even A→B→A, even identical project/chat) gets a fresh
    /// view. A project/pairing boundary or skipped observation/epoch discards
    /// the previous cache rather than retagging an old anchor.
    pub(super) fn enter(&mut self, scope: Scope, revision: u64) -> Option<View> {
        if !scope.valid() {
            self.clear();
            return None;
        }
        if self.pairing != Some(scope.pairing_epoch)
            || self.project.as_deref() != Some(scope.project.as_str())
            || self.revision != Some(revision)
        {
            self.clear();
            self.pairing = Some(scope.pairing_epoch);
            self.project = Some(scope.project.clone());
            self.revision = Some(revision);
        }
        let view = View(self.stamp()?);
        self.touch(&scope);
        self.current = Some(Current {
            scope,
            view,
            reader: view.0,
            capturing: false,
        });
        Some(view)
    }

    /// Leave without reading the removed/missing DOM or saving a new place.
    /// Keep the project lifetime until clear/enter detects a boundary.
    pub(super) fn leave(&mut self, view: View) {
        if self.current.as_ref().is_some_and(|c| c.view == view) {
            self.current = None;
        }
    }

    /// Advance *all* retained places once for an accepted snapshot replacement.
    /// The evidence callback borrows old/new rows only when the exact same
    /// admitted eligible scope, including pairing/project/chat and ordinary
    /// status, is witnessed in both snapshots. No callback may perform I/O.
    /// A gap/non-monotonic revision clears all state; missing evidence drops
    /// the corresponding entry/current view. This method never restores.
    pub(super) fn replace<'a, R: Row + 'a>(
        &mut self,
        previous: u64,
        next: u64,
        mut evidence: impl FnMut(&Scope) -> Option<(&'a [R], &'a [R])>,
    ) -> bool {
        if self.revision != Some(previous) || previous.checked_add(1) != Some(next) {
            self.clear();
            return false;
        }
        if let Some(c) = self.current.as_mut() {
            if evidence(&c.scope).is_none() {
                self.current = None;
            } else {
                // A sample against a pre-replacement mounted view is not a
                // sample against the newly accepted snapshot.
                c.capturing = false;
            }
        }
        self.entries.retain(|entry| {
            evidence(&entry.scope).is_some_and(|(old, new)| retained(entry.place, old, new))
        });
        self.revision = Some(next);
        true
    }

    pub(super) fn restore_token(&self, view: View) -> Option<Restore> {
        let c = self.current.as_ref()?;
        (c.view == view && !c.capturing).then_some(Restore {
            view,
            reader: c.reader,
        })
    }

    fn matches(&self, token: Restore) -> bool {
        self.current.as_ref().is_some_and(|c| {
            c.view == token.view && c.reader == token.reader
        })
    }

    /// Explicit reader input wins before even an asynchronous sample arrives.
    /// Unknown/invalid capture cannot resurrect a previous reading place.
    pub(super) fn reader_intent(&mut self, view: View) -> Option<Capture> {
        let revision = self.revision?;
        let c = self.current.as_ref()?;
        if c.view != view {
            return None;
        }
        let reader = self.stamp()?;
        let c = self.current.as_mut()?;
        c.reader = reader;
        c.capturing = true;
        let scope = c.scope.clone();
        self.remove(&scope);
        Some(Capture {
            restore: Restore { view, reader },
            revision,
        })
    }

    /// Accept one actual place sampled after the explicit input, with exact
    /// source rows corresponding to the same mounted snapshot revision.
    /// None/invalid geometry leaves no old bookmark. Layout is verified by the
    /// caller; this function checks only finite inset and scalar boundary.
    pub(super) fn record<R: Row>(
        &mut self,
        capture: Capture,
        mounted_revision: u64,
        rows: &[R],
        place: Option<Place>,
    ) -> bool {
        if !self.matches(capture.restore) {
            return false;
        }
        let same_revision = self.revision == Some(capture.revision)
            && mounted_revision == capture.revision;
        let Some(c) = self.current.as_mut() else {
            return false;
        };
        if !c.capturing {
            return false;
        }
        // Even an invalid sample consumes the current input ticket. An old
        // mounted read cannot retry it later under a different DOM.
        c.capturing = false;
        if !same_revision {
            return false;
        }
        let Some(place) = place.filter(|p| place_valid(*p, rows)) else {
            return false;
        };
        let scope = c.scope.clone();
        self.remove(&scope);
        if self.entries.len() == CAPACITY {
            self.entries.pop_back();
        }
        self.entries.push_front(Entry { scope, place });
        true
    }

    /// Resolve against current admitted and mounted state only. The existing
    /// read acceptance/paint guards remain mandatory; no stale read gains
    /// authority via a valid token. A returned place is valid for immediate
    /// synchronous use, not a cached future DOM operation. None never grants
    /// a fallback scroll or lets a stale paint overrule the reader; it means
    /// no effect from this helper.
    pub(super) fn restore<R: Row>(
        &mut self,
        token: Restore,
        mounted_revision: u64,
        rows: &[R],
    ) -> Option<Place> {
        if self.revision != Some(mounted_revision) || !self.matches(token) {
            return None;
        }
        let c = self.current.as_ref()?;
        if c.capturing {
            return None;
        }
        let scope = c.scope.clone();
        let entry = self.remove(&scope)?;
        if !place_valid(entry.place, rows) {
            return None;
        }
        let place = entry.place;
        self.entries.push_front(entry);
        Some(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct Message<'a>(&'a str, &'a str);

    impl Row for Message<'_> {
        fn role(&self) -> &str { self.0 }
        fn text(&self) -> &str { self.1 }
    }

    const OLD: [Message<'static>; 3] = [
        Message("user", "first"),
        Message("assistant", "Tiếng Việt 😀 next"),
        Message("tool", "later"),
    ];

    const APPENDED: [Message<'static>; 4] = [
        OLD[0], OLD[1], OLD[2], Message("assistant", "arrival"),
    ];

    const POINT: Place = Place::Anchor(Anchor { ordinal: 1, utf16: 11, inset: 24.0 });

    fn scope(pair: u64, project: &str, chat: &str) -> Scope {
        Scope { pairing_epoch: pair, project: project.into(), chat: chat.into() }
    }

    fn enter(p: &mut ReadingPlaces, key: &Scope, revision: u64) -> View {
        p.enter(key.clone(), revision).unwrap()
    }

    fn save(p: &mut ReadingPlaces, view: View, revision: u64, place: Place) {
        let capture = p.reader_intent(view).unwrap();
        assert!(p.record(capture, revision, &OLD, Some(place)));
    }

    fn get(p: &mut ReadingPlaces, view: View, revision: u64, rows: &[Message<'_>]) -> Option<Place> {
        let ticket = p.restore_token(view)?;
        p.restore(ticket, revision, rows)
    }

    #[test]
    fn anchor_retains_exact_prefix_on_append_but_never_relocates() {
        let mut p = ReadingPlaces::default();
        let a = scope(1, "project", "A");
        let v = enter(&mut p, &a, 1);
        save(&mut p, v, 1, POINT);
        let ticket = p.restore_token(v).unwrap();
        assert!(p.replace(1, 2, |s| (s == &a).then_some((&OLD[..], &APPENDED[..]))));
        assert_eq!(p.restore(ticket, 2, &APPENDED), Some(POINT));

        // An edit after the anchor retains its exact prefix.
        let suffix = [OLD[0], OLD[1], Message("tool", "corrected"), APPENDED[3]];
        assert!(p.replace(2, 3, |s| (s == &a).then_some((&APPENDED[..], &suffix[..]))));
        assert_eq!(get(&mut p, v, 3, &suffix), Some(POINT));

        let moved = [OLD[1], OLD[0], suffix[2], suffix[3]];
        assert!(p.replace(3, 4, |s| (s == &a).then_some((&suffix[..], &moved[..]))));
        assert_eq!(get(&mut p, v, 4, &moved), None);
    }

    #[test]
    fn correction_truncation_peer_and_identical_twin_fail_closed() {
        let a = scope(1, "project", "A");
        let changed = [Message("user", "edited"), OLD[1], OLD[2]];
        let peer = [Message("peer", "first"), OLD[1], OLD[2]];
        let twin = [OLD[0], OLD[1], OLD[2], OLD[1]];
        let corrected_anchor = [OLD[0], Message("assistant", "corrected"), OLD[2]];
        for new in [&changed[..], &OLD[..2], &peer[..], &twin[..], &corrected_anchor[..]] {
            let mut p = ReadingPlaces::default();
            let v = enter(&mut p, &a, 10);
            save(&mut p, v, 10, POINT);
            assert!(p.replace(10, 11, |s| (s == &a).then_some((&OLD[..], new))));
            assert_eq!(get(&mut p, v, 11, new), None);
        }
        // Even initially ambiguous or peer-prefixed rows cannot be recorded.
        for rows in [&twin[..], &peer[..], &OLD[..1]] {
            let mut p = ReadingPlaces::default();
            let v = enter(&mut p, &a, 10);
            let c = p.reader_intent(v).unwrap();
            assert!(!p.record(c, 10, rows, Some(POINT)));
        }
    }

    #[test]
    fn all_cached_scopes_advance_or_drop_including_unselected_chat() {
        let mut p = ReadingPlaces::default();
        let a = scope(1, "project", "A");
        let b = scope(1, "project", "B");
        let av = enter(&mut p, &a, 1);
        save(&mut p, av, 1, POINT);
        let bv = enter(&mut p, &b, 1);
        save(&mut p, bv, 1, Place::FollowTail);
        // A full snapshot accepted on B also replaces A. A is inaccessible
        // or missing from the admitted rows: never keep an unverified anchor.
        assert!(p.replace(1, 2, |s| (s == &b).then_some((&OLD[..], &APPENDED[..]))));
        let av2 = enter(&mut p, &a, 2);
        assert_eq!(get(&mut p, av2, 2, &OLD), None);
        let bv2 = enter(&mut p, &b, 2);
        assert_eq!(get(&mut p, bv2, 2, &APPENDED), Some(Place::FollowTail));

        // Even if later evidence looks identical, a gap is not continuity.
        assert!(!p.replace(2, 4, |_| Some((&APPENDED[..], &APPENDED[..]))));
        let v = enter(&mut p, &b, 4);
        assert_eq!(get(&mut p, v, 4, &APPENDED), None);
    }

    #[test]
    fn skipped_observation_and_scope_loss_cannot_retag_or_restore() {
        let mut p = ReadingPlaces::default();
        let a = scope(1, "project", "A");
        let v = enter(&mut p, &a, 1);
        save(&mut p, v, 1, POINT);
        let old = p.restore_token(v).unwrap();
        assert!(p.replace::<Message<'_>>(1, 2, |_| None));
        assert_eq!(p.restore(old, 2, &OLD), None);
        let v = enter(&mut p, &a, 2);
        save(&mut p, v, 2, POINT);
        let v2 = enter(&mut p, &a, 3); // missed replacement
        assert_eq!(get(&mut p, v2, 3, &OLD), None);
        save(&mut p, v2, 3, POINT);
        p.forget(&a);
        let v3 = enter(&mut p, &a, 3);
        assert_eq!(get(&mut p, v3, 3, &OLD), None);
    }

    #[test]
    fn current_view_and_reader_intent_win_over_remount_and_delayed_reads() {
        let mut p = ReadingPlaces::default();
        let a = scope(1, "project", "A");
        let b = scope(1, "project", "B");
        let av = enter(&mut p, &a, 1);
        save(&mut p, av, 1, POINT);
        let old_a = p.restore_token(av).unwrap();
        let bv = enter(&mut p, &b, 1);
        save(&mut p, bv, 1, Place::FollowTail);
        let old_b = p.restore_token(bv).unwrap();
        let av2 = enter(&mut p, &a, 1);
        let delayed = p.restore_token(av2).unwrap();
        assert_ne!(av, av2);
        assert_eq!(p.restore(old_a, 1, &OLD), None);
        assert_eq!(p.restore(old_b, 1, &OLD), None);
        // Programmatic remount does not mint reader intent.
        assert_eq!(p.restore(delayed, 1, &OLD), Some(POINT));

        let manual = p.reader_intent(av2).unwrap();
        assert_eq!(p.restore(delayed, 1, &OLD), None);
        assert!(p.restore_token(av2).is_none());
        let y = Place::Anchor(Anchor { ordinal: 0, utf16: 2, inset: 32.0 });
        assert!(p.record(manual, 1, &OLD, Some(y)));
        assert!(!p.record(manual, 1, &OLD, Some(POINT)));
        let trailing = p.restore_token(av2).unwrap();
        assert!(p.replace(1, 2, |_| Some((&OLD[..], &APPENDED[..]))));
        assert_eq!(p.restore(delayed, 2, &APPENDED), None);
        assert_eq!(p.restore(trailing, 2, &APPENDED), Some(y));
        assert_eq!(p.restore(trailing, 1, &OLD), None);
        let bv2 = enter(&mut p, &b, 2);
        assert_eq!(get(&mut p, bv2, 2, &APPENDED), Some(Place::FollowTail));
    }

    #[test]
    fn stale_capture_and_failed_capture_do_not_resurrect_old_anchor() {
        let mut p = ReadingPlaces::default();
        let a = scope(1, "project", "A");
        let v = enter(&mut p, &a, 1);
        save(&mut p, v, 1, POINT);
        let c = p.reader_intent(v).unwrap();
        assert!(p.replace(1, 2, |_| Some((&OLD[..], &APPENDED[..]))));
        assert!(!p.record(c, 1, &OLD, Some(POINT)));
        assert_eq!(get(&mut p, v, 2, &APPENDED), None);
        let c = p.reader_intent(v).unwrap();
        assert!(!p.record(c, 2, &APPENDED, None));
        assert!(!p.record(c, 2, &APPENDED, Some(POINT)));
        assert_eq!(get(&mut p, v, 2, &APPENDED), None);
        let c = p.reader_intent(v).unwrap();
        // Correct current view and intent, but mounted revision was stale:
        // neither this sample nor a later replay of its ticket may save.
        assert!(!p.record(c, 1, &OLD, Some(POINT)));
        assert!(!p.record(c, 2, &APPENDED, Some(POINT)));
        assert_eq!(get(&mut p, v, 2, &APPENDED), None);
    }

    #[test]
    fn lru_bound_within_project_and_pair_isolation() {
        let mut p = ReadingPlaces::default();
        let a = scope(1, "project", "A");
        let v = enter(&mut p, &a, 1);
        save(&mut p, v, 1, POINT);
        for i in 0..31 {
            let k = scope(1, "project", &i.to_string());
            let v = enter(&mut p, &k, 1);
            save(&mut p, v, 1, Place::FollowTail);
        }
        let v = enter(&mut p, &a, 1); // promote the oldest
        assert_eq!(get(&mut p, v, 1, &OLD), Some(POINT));
        let outside = scope(1, "project", "new-chat");
        let v = enter(&mut p, &outside, 1);
        assert_eq!(get(&mut p, v, 1, &OLD), None);
        save(&mut p, v, 1, Place::FollowTail);
        assert_eq!(p.entries.len(), CAPACITY);
        let evicted = scope(1, "project", "0");
        assert!(p.entries.iter().all(|e| e.scope != evicted));
        let v = enter(&mut p, &a, 1);
        assert_eq!(get(&mut p, v, 1, &OLD), Some(POINT));
        let token = p.restore_token(v).unwrap();
        let v = enter(&mut p, &scope(2, "project", "A"), 1);
        assert_eq!(get(&mut p, v, 1, &OLD), None);
        assert_eq!(p.restore(token, 1, &OLD), None);
        assert!(p.entries.is_empty());
    }

    #[test]
    fn project_boundary_discards_all_places_even_after_leave_and_same_revision() {
        for left_first in [false, true] {
            let mut p = ReadingPlaces::default();
            let a = scope(1, "project-A", "same-id");
            let another = scope(1, "project-A", "another-chat");
            let b = scope(1, "project-B", "same-id");
            let v = enter(&mut p, &another, 7);
            save(&mut p, v, 7, Place::FollowTail);
            let v = enter(&mut p, &a, 7);
            save(&mut p, v, 7, POINT);
            let old = p.restore_token(v).unwrap();
            assert_eq!(p.entries.len(), 2);
            if left_first {
                p.leave(v);
            }

            // Same pairing and snapshot revision are insufficient. Both
            // cached chats must be gone, not just the currently mounted one.
            let bv = enter(&mut p, &b, 7);
            assert_ne!(bv, v);
            assert!(p.entries.is_empty());
            assert_eq!(p.restore(old, 7, &OLD), None);
            assert_eq!(get(&mut p, bv, 7, &OLD), None);
            save(&mut p, bv, 7, Place::FollowTail);
            let old_b = p.restore_token(bv).unwrap();

            // A→B→A cannot revive the old bookmark or either view ticket.
            let av = enter(&mut p, &a, 7);
            assert_ne!(av, v);
            assert_ne!(av, bv);
            assert!(p.entries.is_empty());
            assert_eq!(get(&mut p, av, 7, &OLD), None);
            assert_eq!(p.restore(old, 7, &OLD), None);
            assert_eq!(p.restore(old_b, 7, &OLD), None);
            let v = enter(&mut p, &another, 7);
            assert_eq!(get(&mut p, v, 7, &OLD), None);
        }
    }

    #[test]
    fn utf16_scalar_bounds_role_and_finite_inset() {
        let rows = [Message("user", "a😀e\u{301}")];
        assert!(scalar_boundary(rows[0].1, 1));
        assert!(!scalar_boundary(rows[0].1, 2)); // half of surrogate pair
        assert!(scalar_boundary(rows[0].1, 3));
        assert!(scalar_boundary(rows[0].1, 5)); // final combining scalar
        assert!(!scalar_boundary(rows[0].1, 6));
        let a = Anchor { ordinal: 0, utf16: 3, inset: 12.0 };
        assert!(anchor_valid(a, &rows));
        assert!(!anchor_valid(Anchor { utf16: 2, ..a }, &rows));
        for inset in [f64::NAN, f64::INFINITY, -0.1] {
            assert!(!anchor_valid(Anchor { inset, ..a }, &rows));
        }
        assert!(!anchor_valid(a, &[Message("tool", rows[0].1)]));
    }

    #[test]
    fn exhausted_generation_never_recycles_or_restores() {
        let mut p = ReadingPlaces::default();
        let a = scope(1, "project", "A");
        let v = enter(&mut p, &a, 1);
        save(&mut p, v, 1, POINT);
        let ticket = p.restore_token(v).unwrap();
        p.sequence = u64::MAX;
        assert!(p.reader_intent(v).is_none());
        assert!(p.entries.is_empty());
        assert_eq!(p.restore(ticket, 1, &OLD), None);
        assert!(p.enter(a, 1).is_none());
    }
}
