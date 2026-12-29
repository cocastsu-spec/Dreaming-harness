//! Local navigation within one admitted, actually mounted Mission task list.
//! The prerequisite relation is host-reported, not inferred readiness.
use super::*;
use view::task_prerequisites::{navigation_mission, destinations};

const LIST: &str = "#mission-prerequisite-tasks";
const MAIN: &str = "#app #workspace #mission-workspace #conversation > #feed > .column > section.mission-thread > ol#mission-prerequisite-tasks";
const BUTTON: &str = "button[data-prerequisite-target]";

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    pairing: u32,
    navigation: u32,
    project: String,
    revision: u64,
    mission: String,
    generation: u64,
    mission_revision: u64,
}

impl Scope {
    fn current(s: &Session) -> Option<Self> {
        let w = s.data.as_ref()?;
        let m = navigation_mission(s)?;
        Some(Self {
            pairing: PAIRING.get(), navigation: NAVIGATION.get(),
            project: w.project_id.clone(), revision: w.revision,
            mission: m.id.clone(), generation: m.generation, mission_revision: m.revision,
        })
    }
}

#[derive(Clone, PartialEq)]
struct Link {
    button: Element,
    source: usize,
    target: usize,
}

#[derive(Clone, PartialEq)]
struct Mount {
    scope: Scope,
    feed: Element,
    list: Element,
    rows: Vec<Element>,
    ids: Vec<String>,
    links: Vec<Link>,
}

thread_local! {
    static MOUNT: RefCell<Option<Mount>> = const { RefCell::new(None) };
}

fn unique(selector: &str) -> Option<Element> {
    let nodes = document().query_selector_all(selector).ok()?;
    if nodes.length() != 1 { return None; }
    nodes.item(0)?.dyn_into::<Element>().ok().filter(|node| node.is_connected())
}

fn direct_text(row: &Element, selector: &str) -> Option<String> {
    let nodes = row.query_selector_all(selector).ok()?;
    if nodes.length() != 1 { return None; }
    nodes.item(0)?.text_content()
}

impl Mount {
    fn current(s: &Session) -> Option<Self> {
        let scope = Scope::current(s)?;
        let mission = navigation_mission(s)?;
        let feed = unique("#feed")?;
        let list = unique(LIST)?;
        if !list.matches(MAIN).ok()? || !feed.contains(Some(&list))
            || feed.get_attribute("aria-label").as_deref() != Some("Mission")
            || list.child_element_count() as usize != mission.tasks.len()
        {
            return None;
        }
        let mut rows = Vec::new();
        let mut links = Vec::new();
        for (index, task) in mission.tasks.iter().enumerate() {
            let row = list.children().item(index as u32)?;
            if row.tag_name() != "LI" || row.parent_element().as_ref() != Some(&list)
                || row.get_attribute("tabindex").as_deref() != Some("-1")
                || row.get_attribute("data-prerequisite-row")? != index.to_string()
                || direct_text(&row, ":scope > div.title > strong")? != task.title
                || direct_text(&row, ":scope > div.title > span.status")? != task.status
                || direct_text(&row, ":scope > div.meta")?
                    != format!("{} · {}", task.id, task.owner.as_deref().unwrap_or("Unassigned"))
            {
                return None;
            }
            let choices = destinations(mission, index);
            let buttons = row.query_selector_all(":scope > button[data-prerequisite-target]").ok()?;
            if buttons.length() as usize != choices.len() { return None; }
            for (i, target) in choices.into_iter().enumerate() {
                let button = buttons.item(i as u32)?.dyn_into::<Element>().ok()?;
                if button.parent_element().as_ref() != Some(&row)
                    || button.get_attribute("type").as_deref() != Some("button")
                    || button.has_attribute("data-action") || button.has_attribute("data-id")
                    || button.get_attribute("data-prerequisite-target")? != target.to_string()
                    || button.text_content()? != format!("Go to prerequisite task: {}", mission.tasks[target].id)
                {
                    return None;
                }
                links.push(Link { button, source: index, target });
            }
            rows.push(row);
        }
        if links.is_empty() || list.query_selector_all(BUTTON).ok()?.length() as usize != links.len() {
            return None;
        }
        let ids = mission.tasks.iter().map(|task| task.id.clone()).collect();
        Some(Self { scope, feed, list, rows, ids, links })
    }

    fn live(&self, s: &Session) -> bool {
        Scope::current(s).as_ref() == Some(&self.scope)
            && unique(LIST).as_ref() == Some(&self.list)
            && Mount::current(s).as_ref() == Some(self)
    }

    fn disabled(&self, disabled: bool) {
        for link in &self.links {
            if link.button.has_attribute("disabled") != disabled {
                let _ = link.button.toggle_attribute_with_force("disabled", disabled);
            }
        }
    }
}

pub(super) fn retire() {
    if let Some(mount) = MOUNT.take() {
        mount.disabled(true);
    }
}

// Only genuine full and optimized Mission render edges acquire ownership.
// Sync may temporarily disable a busy, unchanged mount, never remount it.
pub(super) fn mount() {
    retire();
    if rebind::preparing() { return; }
    let current = SESSION.with_borrow(Mount::current);
    MOUNT.replace(current);
    sync();
}

pub(super) fn sync() {
    let live = MOUNT.with_borrow(|slot| slot.as_ref().map(|mount| {
        !rebind::preparing() && SESSION.with_borrow(|s| mount.live(s))
    }));
    match live {
        Some(true) => MOUNT.with_borrow(|slot| {
            if let Some(mount) = slot.as_ref() { mount.disabled(BUSY.get()); }
        }),
        Some(false) => retire(),
        None => {}
    }
}

fn visible(node: &Element) -> bool {
    node.is_connected()
        && matches!(node.closest("[hidden], [inert], [aria-hidden=true]"), Ok(None))
        && node.dyn_ref::<HtmlElement>().is_some_and(|el| el.offset_width() > 0 && el.offset_height() > 0)
}

fn interactive() -> bool {
    !BUSY.get() && !rebind::preparing() && !insert::pending()
        && SESSION.with_borrow(|s| !s.nav && !s.menu)
        && matches!(document().query_selector("dialog[open], [aria-modal=true]"), Ok(None))
        && !drawer::covering()
}

fn destination(button: &Element, owned: &Mount) -> Option<(Element, HtmlElement)> {
    // Rebuild only the bounded witness from current admitted data and actual
    // direct rows; never interpret a task ID as a selector or URL.
    let current = SESSION.with_borrow(Mount::current)?;
    if &current != owned || !MOUNT.with_borrow(|slot| slot.as_ref() == Some(owned)) {
        return None;
    }
    let link = current.links.iter().find(|link| link.button == *button)?;
    let row = current.rows.get(link.target)?.clone();
    if button.has_attribute("disabled") || !visible(button) || !visible(&row)
        || !visible(&current.feed) || !interactive()
    {
        return None;
    }
    Some((current.feed, row.dyn_into::<HtmlElement>().ok()?))
}

pub(super) fn click(event: &Event, target: &Element) -> bool {
    let Ok(Some(button)) = target.closest(BUTTON) else { return false; };
    event.prevent_default();
    if !event.is_trusted() || button.has_attribute("disabled") || !interactive() {
        return true;
    }
    let owned = MOUNT.with_borrow(|slot| slot.as_ref().filter(|mount| {
        mount.links.iter().any(|link| link.button == button)
    }).cloned());
    let Some(owned) = owned else { return true; };
    let Some((feed, row)) = destination(&button, &owned) else {
        retire();
        return true;
    };
    let opts = web_sys::FocusOptions::new();
    opts.set_prevent_scroll(true);
    if row.focus_with_options(&opts).is_err() { return true; }
    // Focus can invoke synchronous handlers. Do not scroll a detached or
    // now-covered row, or affect an ancestor scroller/another Mission.
    if document().active_element().as_ref() != Some(row.as_ref())
        || destination(&button, &owned).as_ref() != Some(&(feed.clone(), row.clone()))
    {
        return true;
    }
    let viewport = feed.get_bounding_client_rect();
    let rect = row.get_bounding_client_rect();
    let above = rect.top() - viewport.top();
    let below = rect.bottom() - viewport.bottom();
    let delta = if above < 0. || rect.height() > viewport.height() {
        above
    } else { below.max(0.) };
    if delta.is_finite() && delta != 0. {
        feed.set_scroll_top(feed.scroll_top().saturating_add(scroll_units(&feed, delta)));
    }
    true
}
