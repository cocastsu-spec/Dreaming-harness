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
    let admitted = || SESSION.with_borrow(|s| {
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
                    "tool" => {
                        // The thread helper returns the first matching ID.
                        // Do not pick a disclosure if the current read is
                        // stale or does not identify one settled thread.
                        if s.start_stale || s.pending_revision.is_some()
                            || t.id.is_empty() || t.turn_id.is_empty()
                            || s.chat.threads().iter()
                                .filter(|r| r.id == t.id || r.turn_id == t.turn_id)
                                .take(2).count() != 1
                        {
                            return None;
                        }
                        "details.tool"
                    }
                    _ => return None,
                };
                Destination::Row(index, selector)
            }
        };
        Some((t.messages.len(), target))
    });
    let (count, target) = admitted()?;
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
            if selector == "details.tool" {
                let go = element("thread-go")?;
                let scope = (PAIRING.get(), NAVIGATION.get());
                let turn = select.get_attribute("data-turn")?;
                let mounted_summary = || {
                    if drawer::covering() || element("thread-search").is_some()
                        || (PAIRING.get(), NAVIGATION.get()) != scope
                        || select.disabled() || select.value() != value
                        || select.get_attribute("data-turn")? != turn
                        || element("thread-jump").as_ref() != Some(select.as_ref())
                        || element("thread-go").as_ref() != Some(&go)
                        || !go.matches("button[data-action='chat.jump']:enabled").ok()?
                        || go.get_attribute("data-id")? != id?
                        || go.parent_element()? != select.parent_element()?
                        || element("feed").as_ref() != Some(&feed)
                        || element("chat-history").as_ref() != Some(&history)
                        || !feed.is_connected() || !history.is_connected()
                        || !go.is_connected() || !select.is_connected()
                        || history.child_element_count() as usize != count
                        || !feed.contains(Some(&history))
                        || row.parent_element()? != history
                        || history.children().item(index)? != row
                        || !row.matches("details.tool").ok()?
                        || !matches!(admitted(), Some((n, Destination::Row(i, "details.tool")))
                            if n == count && i == index)
                    {
                        return None;
                    }
                    for selector in ["#thread-jump", "#thread-go", "#feed", "#chat-history"] {
                        if document().query_selector_all(selector).ok()?.length() != 1 {
                            return None;
                        }
                    }
                    // A reported diff may contain more nested disclosures.
                    // Focus only its own single, first direct native summary.
                    let summary = row.first_element_child()?;
                    if !summary.matches("summary").ok()?
                        || row.query_selector_all(":scope > summary").ok()?.length() != 1
                        || !summary.is_connected()
                        || summary.closest("[hidden], [inert], [aria-hidden=true]").ok()?.is_some()
                    {
                        return None;
                    }
                    let summary = summary.dyn_into::<HtmlElement>().ok()?;
                    (summary.offset_width() > 0 && summary.offset_height() > 0).then_some(summary)
                };
                let summary = mounted_summary()?;
                let options = FocusOptions::new();
                options.set_prevent_scroll(true);
                summary.focus_with_options(&options).ok()?;
                // Focus itself may invoke synchronous handlers. Scroll and
                // report success only if this exact target is still current.
                if document().active_element().as_ref() != Some(summary.as_ref())
                    || mounted_summary()? != summary
                {
                    return None;
                }
            } else {
                focus("feed");
            }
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
