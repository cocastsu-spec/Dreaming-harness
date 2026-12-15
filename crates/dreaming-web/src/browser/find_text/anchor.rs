//! One temporary reading point on the actual message paragraph. Only a
//! deliberate Close consumes it. A new thread/render drops the element.
use super::*;
use web_sys::Node;

const TAG: &str = "data-find-reader";
const PARAGRAPH: &str = "#chat-history > p.objective, #chat-history > .answer > p";

pub(super) struct Point {
    paragraph: Element,
    offset: u32,
    inset: f64,
}

// DOM carets and ranges agree on UTF-16 offsets. Never keep the text
// itself, a range spanning a replaced node, or a reference in app state.
fn top(node: &Node, offset: u32, feed: &Element) -> Option<f64> {
    let range = document().create_range().ok()?;
    range.set_start(node, offset).ok()?;
    range.collapse_with_to_start(true);
    let rect = range.get_bounding_client_rect();
    // Closing with the button can move the outer document to keep focus in
    // view. Preserve distance to the first visible pixel, not a clipped edge.
    (rect.height() > 0.).then(|| rect.top() - feed.get_bounding_client_rect().top().max(0.))
}

pub(super) fn capture(feed: &Element) -> Option<Point> {
    if feed.scroll_top() <= 0
        || !js_sys::Reflect::get(&document(), &"caretPositionFromPoint".into())
            .ok()?
            .is_function()
    {
        return None;
    }
    let clip = feed.get_bounding_client_rect();
    let x = (clip.left() + clip.right()) * 0.5;
    let start = clip.top().max(0.);
    let visible = clip.bottom() - start;
    // Skip small gaps between blocks. Don't scan the transcript or use a
    // nested scrollable tool or a hidden row as an anchor.
    [24., 36., 48.].into_iter().find_map(|dy| {
        if dy >= visible {
            return None;
        }
        let caret = document().caret_position_from_point(x as f32, (start + dy) as f32)?;
        let node = caret.offset_node()?;
        let paragraph = node.parent_element()?;
        if node.node_type() != Node::TEXT_NODE
            || !paragraph.matches(PARAGRAPH).ok()?
            || paragraph.child_nodes().length() != 1
            || !feed.contains(Some(&paragraph))
        {
            return None;
        }
        let offset = caret.offset();
        let inset = top(&node, offset, feed)?;
        (inset >= 0. && inset < visible).then_some(Point {
            paragraph,
            offset,
            inset,
        })
    })
}

impl Point {
    pub(super) fn mark(&self) {
        let values = format!("{} {}", self.offset, self.inset);
        let _ = self.paragraph.set_attribute(TAG, &values);
    }

    pub(super) fn destination(&self, feed: &Element) -> Option<i32> {
        let p = &self.paragraph;
        if !feed.contains(Some(p)) || p.child_nodes().length() != 1 {
            return None;
        }
        // clear_hit has restored a plain text node. The original paragraph
        // survived even when its child was temporarily replaced by a mark.
        let text = p.first_child()?;
        if text.node_type() != Node::TEXT_NODE {
            return None;
        }
        let delta = top(&text, self.offset, feed)? - self.inset;
        Some(feed.scroll_top().saturating_add(scroll_units(feed, delta)))
    }
}

pub(super) fn take() -> Option<Point> {
    let paragraph = element("chat-history")?
        .query_selector("[data-find-reader]")
        .ok()??;
    let values = paragraph.get_attribute(TAG)?;
    paragraph.remove_attribute(TAG).ok()?;
    let mut fields = values.split_whitespace();
    Some(Point {
        paragraph,
        offset: fields.next()?.parse().ok()?,
        inset: fields.next()?.parse().ok()?,
    })
}
