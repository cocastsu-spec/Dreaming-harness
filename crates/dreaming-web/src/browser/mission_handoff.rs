//! Local display only. A mounted, closed scaffold holds a fence but no text.
//! No deferred computation, session copy, transport or clipboard access.
use super::*;

const ROOT: &str = "#mission-handoff";
const BUTTON: &str = "#mission-handoff-toggle";
const PACKET: &str = "#mission-handoff-packet";
const STATUS: &str = "#mission-handoff-status";
const CURRENT: &str = "#app #workspace #mission-workspace #conversation > #feed > .column > #mission-handoff";
const SHOW: &str = "Show handoff snapshot";
const HIDE: &str = "Hide handoff snapshot";
const NO_PACKET: &str = "No handoff snapshot is available for this Mission.";
const CAP: usize = 16_384;

fn unique(selector: &str) -> Option<Element> {
    let nodes = document().query_selector_all(selector).ok()?;
    if nodes.length() != 1 { return None; }
    nodes.item(0)?.dyn_into::<Element>().ok().filter(|el| el.is_connected())
}

struct Mount {
    root: Element,
    button: Element,
    packet: Element,
    status: Element,
}

impl Mount {
    fn current() -> Option<Self> {
        let root = unique(ROOT)?;
        if unique(CURRENT).as_ref() != Some(&root) { return None; }
        for ancestor in ["#app", "#workspace", "#mission-workspace", "#conversation", "#feed"] {
            if !unique(ancestor)?.contains(Some(&root)) { return None; }
        }
        let button = unique(BUTTON)?;
        let packet = unique(PACKET)?;
        let status = unique(STATUS)?;
        if root.tag_name() != "SECTION" || button.tag_name() != "BUTTON"
            || packet.tag_name() != "PRE" || status.tag_name() != "P"
            || button.get_attribute("type").as_deref() != Some("button")
            || button.has_attribute("data-action")
            || button.get_attribute("aria-controls").as_deref() != Some("mission-handoff-packet mission-handoff-status")
            || [&button, &packet, &status].iter().any(|el| el.parent_element().as_ref() != Some(&root))
        {
            return None;
        }
        Some(Self { root, button, packet, status })
    }

    fn visible(&self) -> bool {
        self.button.dyn_ref::<HtmlElement>().is_some_and(|b| b.offset_width() > 0 && b.offset_height() > 0)
            && matches!(self.button.closest("[hidden], [inert], [aria-hidden=true]"), Ok(None))
            && matches!(document().query_selector("dialog[open], [aria-modal=true]"), Ok(None))
            && !drawer::covering()
    }

    fn matching<'a>(&self, s: &'a Session) -> Option<view::HandoffRow<'a>> {
        let row = view::handoff_row(s, s.data.as_ref()?)?;
        let u = |name: &str| self.root.get_attribute(name)?.parse::<u64>().ok();
        row.matches(&self.root.get_attribute("data-project")?, u("data-workspace-revision")?,
                    &self.root.get_attribute("data-mission")?, u("data-generation")?,
                    u("data-mission-revision")?).then_some(row)
    }

    // Logical eligibility is independent of a temporary presentation cover.
    // An accepted equal refresh must re-enable a valid closed control even
    // under an overlay. Visibility is still mandatory for every activation.
    fn ready(&self) -> bool {
        !BUSY.get() && !rebind::preparing()
            && SESSION.with_borrow(|s| self.matching(s).is_some())
    }

    fn interactive(&self) -> bool {
        self.visible() && SESSION.with_borrow(|s| !s.nav && !s.menu)
    }

    fn close(&self, disable: bool) {
        // Wipe even when the text is selected but keyboard focus is elsewhere.
        // Do not touch the window selection or an unrelated editor/drawer.
        self.packet.set_text_content(None);
        self.status.set_text_content(None);
        let _ = self.packet.set_attribute("hidden", "");
        let _ = self.status.set_attribute("hidden", "");
        let _ = self.button.set_attribute("aria-expanded", "false");
        self.button.set_text_content(Some(SHOW));
        if disable { let _ = self.button.set_attribute("disabled", ""); }
    }

    fn closed_empty(&self) -> bool {
        self.button.get_attribute("aria-expanded").as_deref() == Some("false")
            && self.packet.has_attribute("hidden") && self.status.has_attribute("hidden")
            && self.packet.first_child().is_none() && self.status.first_child().is_none()
    }
}

pub(super) fn retire() {
    // This hook can run with SESSION borrowed. Never depend on a valid
    // toggle or unique status sibling to erase already-disclosed text.
    // Destructive cleanup is confined to these reserved scaffold children.
    for (selector, is_button) in [
        ("#app #mission-workspace #conversation > #feed > .column > #mission-handoff > pre#mission-handoff-packet", false),
        ("#app #mission-workspace #conversation > #feed > .column > #mission-handoff > p#mission-handoff-status", false),
        ("#app #mission-workspace #conversation > #feed > .column > #mission-handoff > button#mission-handoff-toggle", true),
    ] {
        if let Ok(nodes) = document().query_selector_all(selector) {
            for i in 0..nodes.length() {
                if let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    if is_button {
                        let _ = el.set_attribute("disabled", "");
                        let _ = el.set_attribute("aria-expanded", "false");
                        el.set_text_content(Some(SHOW));
                    } else {
                        el.set_text_content(None);
                        let _ = el.set_attribute("hidden", "");
                    }
                }
            }
        }
    }
}

pub(super) fn enable_closed() {
    if let Some(mount) = Mount::current() {
        if mount.closed_empty() && mount.ready() {
            let _ = mount.button.remove_attribute("disabled");
        }
    }
}

pub(super) fn click(event: &Event, target: &Element) -> bool {
    let Some(button) = target.closest(BUTTON).ok().flatten() else { return false; };
    // Always consume matching IDs before generic action dispatch, even on
    // duplicate, detached, stale, foreign, untrusted or disabled elements.
    event.prevent_default();
    if !event.is_trusted() { return true; }
    let Some(mount) = Mount::current() else { return true; };
    if button != mount.button || button.has_attribute("disabled") { return true; }
    if !mount.ready() {
        mount.close(true);
        return true;
    }
    if !mount.interactive() {
        // Never disclose through a cover, and do not permanently disable a
        // logically eligible closed control merely because it is covered.
        mount.close(false);
        return true;
    }
    let expanded = mount.button.get_attribute("aria-expanded").as_deref() == Some("true");
    if !expanded && !mount.closed_empty() { mount.close(true); return true; }
    // No await or other event between checking the fence and building a
    // packet, and no invocation of snapshot on the Hide branch.
    let change = SESSION.with_borrow(|s| mount.matching(s)
        .map(|row| view::handoff_toggle(expanded, || row.snapshot())));
    let Some(change) = change else { mount.close(true); return true; };
    let view::HandoffToggle::Show(packet) = change else {
        // On platforms that do not focus a clicked button, return keyboard
        // focus only when the region being hidden actually held it.
        let owned = document().active_element().is_some_and(|el| mount.packet.contains(Some(&el)));
        mount.close(false);
        if owned && mount.ready() && mount.interactive() {
            if let Some(control) = button.dyn_ref::<HtmlElement>() {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(true);
                let _ = control.focus_with_options(&options);
            }
        }
        return true;
    };
    if let Some(text) = packet.filter(|text| text.len() <= CAP) {
        mount.packet.set_text_content(Some(&text));
        let _ = mount.packet.remove_attribute("hidden");
    } else {
        mount.status.set_text_content(Some(NO_PACKET));
        let _ = mount.status.remove_attribute("hidden");
    }
    let _ = mount.button.set_attribute("aria-expanded", "true");
    mount.button.set_text_content(Some(HIDE));
    true
}
