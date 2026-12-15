use super::*;

// Leave keyboard focus alone when a stream only adds output. No composer or
// feed redraw, and no movement unless the reader explicitly chooses a start.
pub(super) fn refresh() {
    let Some(panel) = element("awaiting-commands") else {
        return;
    };
    let body = SESSION
        .with_borrow(|s| Some(chat::awaiting::content(&s.chat, s.data.as_ref()?).into_string()))
        .unwrap_or_default();
    if panel.inner_html() != body {
        panel.set_inner_html(&body);
    }
}

pub(super) fn jump(id: Option<&str>) {
    let Some((row, count)) = SESSION.with_borrow(|s| {
        if !s.paired || !s.desktop || s.nav || s.menu || s.start_stale || drawer::covering() {
            return None;
        }
        chat::awaiting::resolve(&s.chat, s.data.as_ref()?, id?)
    }) else {
        return;
    };
    let Some(history) =
        element("chat-history").filter(|h| h.child_element_count() as usize == count)
    else {
        return;
    };
    let Some(target) = history.children().item(row as u32).filter(|el| {
        el.matches("details.tool[data-kind=command]")
            .unwrap_or(false)
    }) else {
        return;
    };
    let Some(summary) = target
        .query_selector("summary")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };
    let Some(feed) = element("feed") else { return };
    let _ = target.set_attribute("open", "");
    let _ = summary.focus();
    let delta = target.get_bounding_client_rect().top() - feed.get_bounding_client_rect().top();
    feed.set_scroll_top(feed.scroll_top() + delta.round() as i32);
}
