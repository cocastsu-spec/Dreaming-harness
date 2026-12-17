//! Update only the inert activity summary after an existing readback. Do
//! not remount the panel, reset focus, send a request or change navigation.
use super::*;

pub(super) fn sync() {
    let Some(node) = element("runtime-activity-summary") else {
        return;
    };
    let summary = SESSION
        .with_borrow(|s| view::runtime_activity::Activity::from_readbacks(s, s.data.as_ref()?));
    if let Some(summary) = summary {
        let key = summary.display_key();
        if node.get_attribute("data-state").as_ref() != Some(&key) {
            node.set_inner_html(&summary.body().into_string());
            let _ = node.set_attribute("data-state", &key);
        }
    } else if let Some(section) = element("runtime-activity") {
        section.remove();
    }
}
