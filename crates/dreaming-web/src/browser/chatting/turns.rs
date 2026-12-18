//! Navigate only within the current admitted transcript. The native picker
//! can be browsed with arrows; no movement until the explicit Jump button.
use super::*;
use web_sys::FocusOptions;

enum Destination {
    Start,
    Latest,
    Row(u32, &'static str),
}

pub(in crate::browser) fn sync() {
    let Some(find) = element("thread-find") else {
        return;
    };
    let unavailable = !SESSION.with_borrow(|s| {
        s.paired
            && s.data
                .as_ref()
                .is_some_and(|w| chat::find::allowed(&s.chat, w))
    });
    let _ = find.toggle_attribute_with_force("disabled", unavailable);
    let busy = unavailable || element("thread-search").is_some();
    for id in ["thread-jump", "thread-go"] {
        if let Some(el) = element(id) {
            let _ = el.toggle_attribute_with_force("disabled", busy);
        }
    }
}

pub(super) fn jump(id: Option<&str>) -> Option<()> {
    if drawer::covering() || element("thread-search").is_some() {
        return None;
    }
    let select = element("thread-jump")?
        .dyn_into::<HtmlSelectElement>()
        .ok()?;
    if select.disabled() {
        return None;
    }
    let value = select.value();
    let (count, target) = SESSION.with_borrow(|s| {
        if !s.paired || s.nav || s.menu || !chat::find::allowed(&s.chat, s.data.as_ref()?) {
            return None;
        }
        let t = s.chat.thread()?;
        if t.id != id? || t.turn_id != select.get_attribute("data-turn")? {
            return None;
        }
        let target = match value.as_str() {
            "oldest" if !t.messages.is_empty() => Destination::Start,
            "latest" => Destination::Latest,
            other => {
                let index = other.parse::<u32>().ok()?;
                let selector = match t.messages.get(index as usize)?.role.as_str() {
                    "user" => "p.objective",
                    "assistant" => "div.answer",
                    "tool" => "details.tool",
                    _ => return None,
                };
                Destination::Row(index, selector)
            }
        };
        Some((t.messages.len(), target))
    })?;
    let history = element("chat-history")?;
    let feed = element("feed")?;
    if history.child_element_count() as usize != count || !feed.contains(Some(&history)) {
        return None;
    }
    match target {
        Destination::Start => {
            // Focus the reader without moving ancestors, then scroll its
            // own viewport to the beginning, even before its first row.
            let options = FocusOptions::new();
            options.set_prevent_scroll(true);
            feed.dyn_ref::<HtmlElement>()?
                .focus_with_options(&options)
                .ok()?;
            feed.set_scroll_top(0);
        }
        Destination::Row(index, selector) => {
            let row = history.children().item(index)?;
            if !row.matches(selector).ok()? {
                return None;
            }
            focus("feed");
            let delta =
                row.get_bounding_client_rect().top() - feed.get_bounding_client_rect().top();
            feed.set_scroll_top(feed.scroll_top().saturating_add(scroll_units(&feed, delta)));
        }
        Destination::Latest => {
            bottom();
            focus("feed");
        }
    }
    Some(())
}
