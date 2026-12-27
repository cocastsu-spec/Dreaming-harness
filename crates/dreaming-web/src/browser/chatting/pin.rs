//! Pinning is a metadata request, never a chat command or an optimistic
//! reorder. Keep the current draft, Find, and exact provider turn unchanged.
use super::*;
use std::collections::BTreeMap;

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone)]
struct Key {
    pairing: u32,
    project: String,
    thread: String,
}
enum Phase {
    Sending,
    Readback(Option<u32>),
}
thread_local! {
    static PENDING: RefCell<BTreeMap<Key, Phase>> = const { RefCell::new(BTreeMap::new()) };
}

// This reservation is authoritative even before a chat readback is dirty.
// A same-chat local reuse must not adopt into a destination under mutation.
pub(super) fn pending_for(pairing: u32, project: &str, thread: &str) -> bool {
    PENDING.with_borrow(|items| {
        items.keys().any(|key| key.pairing == pairing
            && key.project == project && key.thread == thread)
    })
}

fn viewed(s: &Session) -> Option<(Key, &chat::Thread)> {
    if !s.paired || s.nav || s.menu || rebind::preparing() {
        return None;
    }
    let w = s.data.as_ref()?;
    if !chat::can_pin(&s.chat, w) {
        return None;
    }
    let t = s.chat.thread()?;
    Some((
        Key {
            pairing: PAIRING.get(),
            project: w.project_id.clone(),
            thread: t.id.clone(),
        },
        t,
    ))
}

fn show(text: &str) {
    if let Some(status) = element("thread-pin-status") {
        status.set_text_content(Some(text));
    }
}

pub(super) fn sync() {
    PENDING.with_borrow_mut(|items| items.retain(|k, _| k.pairing == PAIRING.get()));
    let Some(node) = element("thread-pin") else {
        return;
    };
    if let Some((busy, pinned, id)) = SESSION.with_borrow(|s| {
        let (key, t) = viewed(s)?;
        Some((
            PENDING.with_borrow(|items| items.contains_key(&key)),
            t.pinned,
            key.thread,
        ))
    }) {
        if node.get_attribute("data-id").as_deref() != Some(&id) {
            return;
        }
        // Keep the existing node and focus. No geometry reads on refresh.
        let label = chat::pin_label(pinned);
        if node.text_content().as_deref() != Some(label) {
            node.set_text_content(Some(label));
            let _ = node.set_attribute("aria-label", &format!("{label} chat"));
        }
        if busy {
            let _ = node.set_attribute("aria-disabled", "true");
        } else {
            let _ = node.remove_attribute("aria-disabled");
        }
    } else {
        let _ = node.set_attribute("aria-disabled", "true");
    }
}

/// Consume only a validated readback from this pairing and project. A GET
/// that began before a successful pin cannot re-enable the stale control.
pub(super) fn reconcile(c: &chat::Chat, pairing: u32) {
    let Some(scope) = &c.snapshot else { return };
    PENDING.with_borrow_mut(|items| {
        items.retain(|key, phase| {
            if key.pairing != pairing {
                return false;
            }
            if scope.project_id != key.project {
                return true;
            }
            match phase {
                Phase::Sending => true,
                Phase::Readback(None) => false,
                Phase::Readback(Some(min)) => scope
                    .threads
                    .iter()
                    .find(|t| t.id == key.thread)
                    .is_some_and(|t| t.pin_revision < *min),
            }
        })
    });
}

pub(super) fn restore_rail_focus(list: &Element, id: &str) -> bool {
    let Ok(rows) = list.query_selector_all("button[data-action='chat.open']") else {
        return false;
    };
    let mut matching = (0..rows.length())
        .filter_map(|i| rows.item(i)?.dyn_into::<HtmlElement>().ok())
        .filter(|row| row.get_attribute("data-id").as_deref() == Some(id));
    if let Some(row) = matching.next().filter(|_| matching.next().is_none()) {
        // Focus the same chat even if an independent tab changed its group
        // or moved a different row past it. Never select or reopen a chat.
        if row
            .closest("#chat-archived-list[hidden]")
            .ok()
            .flatten()
            .is_some()
        {
            return false;
        }
        let opts = web_sys::FocusOptions::new();
        opts.set_prevent_scroll(true);
        if row.focus_with_options(&opts).is_ok() {
            if let Some(rail) = element("mission-list") {
                palette::reveal_row(&rail, &row);
            }
            return true;
        }
    }
    false
}

pub(super) fn action(id: Option<&str>) -> Option<()> {
    if drawer::covering() {
        return None;
    }
    let btn = element("thread-pin")?;
    let (key, turn, previous, archive, pinned) = SESSION.with_borrow(|s| {
        let (key, t) = viewed(s)?;
        (id == Some(key.thread.as_str())
            && btn.get_attribute("data-id").as_ref() == Some(&key.thread))
        .then(|| {
            (
                key,
                t.turn_id.clone(),
                t.pin_revision,
                t.archive_revision,
                !t.pinned,
            )
        })
    })?;
    let deadline = ReadbackDeadline::arm().ok()?;
    if !PENDING.with_borrow_mut(|items| {
        use std::collections::btree_map::Entry;
        match items.entry(key.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(Phase::Sending);
                true
            }
            Entry::Occupied(_) => false,
        }
    }) {
        return None;
    }
    let mut reuse_fence = super::fork_draft::track_metadata(
        &key.project, &key.thread, chat::fork_draft::MetadataKind::Pin, previous,
    );
    show(if pinned {
        "Pinning chat…"
    } else {
        "Unpinning chat…"
    });
    sync();
    let mut body = json!({"projectId":key.project,"threadId":key.thread,"turnId":turn,
        "pinRevision":previous,"pinned":pinned});
    if archive != 0 {
        body["archiveRevision"] = json!(archive);
    }
    let body = body.to_string();
    spawn_local(async move {
        let reply = send("/api/v1/chat/pin", Some(body), Some(&deadline)).await;
        if let Ok(response) = &reply {
            reuse_fence.actual_status(response.status());
        }
        let (confirmed, notice) = match reply
        {
            Ok(r) if matches!(r.status(), 401 | 403) => {
                PENDING.with_borrow_mut(|items| items.remove(&key));
                return editor_dom::denied(key.pairing, r.status());
            }
            Ok(r) if r.ok() => {
                let response = match r.text() {
                    Ok(promise) => JsFuture::from(promise)
                        .await
                        .ok()
                        .and_then(|v| v.as_string())
                        .and_then(|v| serde_json::from_str::<Value>(&v).ok()),
                    Err(_) => None,
                };
                let revision = response.and_then(|v| {
                    (v["projectId"] == key.project
                        && v["threadId"] == key.thread
                        && v["turnId"] == turn
                        && v["pinned"] == pinned)
                        .then(|| {
                            v["pinRevision"]
                                .as_u64()
                                .and_then(|n| u32::try_from(n).ok())
                        })
                        .flatten()
                        .filter(|rev| *rev > previous)
                });
                let message = match revision {
                    Some(_) if pinned => "Pinned to the top of this project’s chats.",
                    Some(_) => "Moved back to this project’s chat list.",
                    None => "Pin change not confirmed. Checking the current chat list.",
                };
                (revision, message)
            }
            Ok(r) if r.status() == 409 => {
                (None, "This chat changed. Checking the current chat list.")
            }
            _ => (
                None,
                "Pin change not confirmed. Checking the current chat list.",
            ),
        };
        if PAIRING.get() != key.pairing {
            PENDING.with_borrow_mut(|items| items.remove(&key));
            return;
        }
        PENDING.with_borrow_mut(|items| {
            if let Some(phase) = items.get_mut(&key) {
                *phase = Phase::Readback(confirmed);
            }
        });
        if SESSION.with_borrow(|s| {
            viewed(s).is_some_and(|(active, t)| active == key && t.turn_id == turn)
        }) {
            show(notice);
        }
        let same_project =
            SESSION.with_borrow(|s| s.data.as_ref().is_some_and(|w| w.project_id == key.project));
        if same_project {
            invalidated();
        } else {
            PENDING.with_borrow_mut(|items| items.remove(&key));
        }
    });
    Some(())
}
