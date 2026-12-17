//! Archive/Restore owns no provider operation. A key belongs to the paired
//! project and view; reconcile an accepted write only against that readback.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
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

fn viewed(s: &Session) -> Option<(Key, &chat::Thread)> {
    if !s.paired || s.menu || s.nav || rebind::preparing() {
        return None;
    }
    let w = s.data.as_ref()?;
    if !chat::can_archive(&s.chat, w) {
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
    if let Some(node) = element("thread-archive-status") {
        node.set_text_content(Some(text));
    }
}

pub(super) fn sync() {
    PENDING.with_borrow_mut(|items| items.retain(|k, _| k.pairing == PAIRING.get()));
    let Some(button) = element("thread-archive") else {
        return;
    };
    let disabled = SESSION.with_borrow(|s| {
        viewed(s).is_none_or(|(key, _)| {
            button.get_attribute("data-id").as_ref() != Some(&key.thread)
                || PENDING.with_borrow(|items| items.contains_key(&key))
        })
    });
    if disabled {
        let _ = button.set_attribute("aria-disabled", "true");
    } else {
        let _ = button.remove_attribute("aria-disabled");
    }
}

pub(super) fn reconcile(c: &chat::Chat, pairing: u32) {
    let Some(scope) = &c.snapshot else { return };
    PENDING.with_borrow_mut(|items| {
        items.retain(|key, phase| {
            key.pairing == pairing
                && (scope.project_id != key.project
                    || match phase {
                        Phase::Sending => true,
                        Phase::Readback(None) => false,
                        Phase::Readback(Some(min)) => scope
                            .threads
                            .iter()
                            .find(|t| t.id == key.thread)
                            .is_some_and(|t| t.archive_revision < *min),
                    })
        })
    });
}

pub(super) fn toggle() -> Option<()> {
    let button = element("chat-archive-toggle")?;
    let list = element("chat-archived-list")?;
    let open = SESSION.with_borrow_mut(|s| {
        let snapshot = s.chat.snapshot.as_ref()?;
        if s.menu
            || !s.paired
            || !snapshot.thread_archive_v1
            || s.data.as_ref()?.project_id != snapshot.project_id
        {
            return None;
        }
        s.chat.archive_open = !s.chat.archive_open;
        Some(s.chat.archive_open)
    })?;
    let _ = button.set_attribute("aria-expanded", if open { "true" } else { "false" });
    let _ = list.toggle_attribute_with_force("hidden", !open);
    Some(())
}

pub(super) fn action(id: Option<&str>) -> Option<()> {
    if drawer::covering() {
        return None;
    }
    let button = element("thread-archive")?;
    let (key, turn, title, pin, before, archived) = SESSION.with_borrow(|s| {
        let (key, t) = viewed(s)?;
        (id == Some(key.thread.as_str())
            && button.get_attribute("data-id").as_ref() == Some(&key.thread))
        .then(|| {
            (
                key,
                t.turn_id.clone(),
                t.title_revision,
                t.pin_revision,
                t.archive_revision,
                !t.archived,
            )
        })
    })?;
    let expected = before.checked_add(1)?;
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
    show(if archived {
        "Archiving chat…"
    } else {
        "Restoring chat…"
    });
    sync();
    let payload = json!({
        "projectId":key.project,"threadId":key.thread,"turnId":turn,
        "titleRevision":title,"pinRevision":pin,"archiveRevision":before,"archived":archived
    })
    .to_string();
    spawn_local(async move {
        let (confirmed, notice) =
            match send("/api/v1/chat/archive", Some(payload), Some(&deadline)).await {
                Ok(r) if matches!(r.status(), 401 | 403) => {
                    PENDING.with_borrow_mut(|items| items.remove(&key));
                    return editor_dom::denied(key.pairing, r.status());
                }
                Ok(r) if r.ok() => {
                    let receipt = match r.text() {
                        Ok(p) => JsFuture::from(p)
                            .await
                            .ok()
                            .and_then(|v| v.as_string())
                            .and_then(|v| serde_json::from_str::<Value>(&v).ok()),
                        Err(_) => None,
                    };
                    if receipt.is_some_and(|v| {
                        v["projectId"] == key.project
                            && v["threadId"] == key.thread
                            && v["turnId"] == turn
                            && v["titleRevision"] == title
                            && v["pinRevision"] == pin
                            && v["archiveRevision"] == expected
                            && v["archived"] == archived
                    }) {
                        (
                            Some(expected),
                            if archived {
                                "Archived. Find this chat under Archived chats."
                            } else {
                                "Restored to the chat list. Nothing was sent."
                            },
                        )
                    } else {
                        (
                            None,
                            "Archive change not confirmed. Checking the chat list.",
                        )
                    }
                }
                Ok(r) if r.status() == 409 => (None, "This chat changed. Checking the chat list."),
                _ => (
                    None,
                    "Archive change not confirmed. Checking the chat list.",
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
        // The successful SSE may have already changed the current action
        // to Restore. Scope the notice to the same thread, not its label.
        if SESSION.with_borrow(|s| {
            viewed(s).is_some_and(|(active, row)| active == key && row.turn_id == turn)
        }) {
            show(notice);
        }
        if SESSION.with_borrow(|s| s.data.as_ref().is_some_and(|w| w.project_id == key.project)) {
            invalidated();
        } else {
            PENDING.with_borrow_mut(|items| items.remove(&key));
        }
    });
    Some(())
}
