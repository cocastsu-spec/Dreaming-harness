//! Rust-host-owned label, not a provider-session command or a local alias.
use super::*;
use maud::html;
use web_sys::HtmlDialogElement;

const DIALOG: &str = "thread-name-dialog";
const TITLE_RULE: &str = "Use 1–80 printable characters on one line.";

fn valid_title(raw: &str) -> bool {
    let title = raw.trim();
    // Match the host's native/title.rs rule: count Unicode scalar values
    // after trimming, but inspect the original value for forbidden text.
    !title.is_empty()
        && title.chars().take(81).count() <= 80
        && !raw.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' |
                        '\u{2066}'..='\u{2069}' | '\u{feff}'
                )
        })
}

fn dialog() -> Option<HtmlDialogElement> {
    element(DIALOG)?.dyn_into().ok()
}

fn pending(d: &HtmlDialogElement) -> bool {
    d.has_attribute("aria-busy")
}

fn eligible(s: &Session) -> Option<&chat::Thread> {
    if !s.paired
        || s.nav
        || s.menu
        || s.start_stale
        || s.pending_revision.is_some()
        || rebind::preparing()
    {
        return None;
    }
    let w = s.data.as_ref()?;
    chat::can_rename(&s.chat, w).then_some(s.chat.thread()?)
}

fn open(id: Option<&str>) -> Option<()> {
    if dialog().is_some() || drawer::covering() {
        return None;
    }
    let markup = SESSION.with_borrow(|s| {
        let t = eligible(s)?;
        let project = &s.data.as_ref()?.project_id;
        (Some(t.id.as_str()) == id).then(|| html! {
            dialog #thread-name-dialog aria-labelledby="thread-name-heading" aria-describedby="thread-name-description"
                data-project=(project) data-thread=(t.id) data-turn=(t.turn_id) data-title-revision=(t.title_revision) data-archive-revision=(t.archive_revision) {
                h2.title #thread-name-heading { "Rename chat" }
                p #thread-name-description {
                    "Change this name in your project without changing the conversation. "
                    (TITLE_RULE) " Count Unicode code points after trimming surrounding whitespace."
                }
                label for="thread-name" { "Chat name" }
                input #thread-name value=(t.title) autocomplete="off" dir="auto" autofocus aria-describedby="thread-name-description";
                p #thread-name-status role="status" {}
                div.thread-name-actions {
                    button #thread-name-cancel type="button" data-action="chat.rename-cancel" { "Cancel" }
                    button.primary #thread-name-save type="button" data-action="chat.rename-save" { "Save name" }
                }
            }
        })
    })?;
    element("conversation")?
        .insert_adjacent_html("beforeend", &markup.into_string())
        .ok()?;
    let d = dialog()?;
    if d.show_modal().is_err() {
        d.remove();
        return None;
    }
    element("thread-name")?
        .dyn_into::<HtmlInputElement>()
        .ok()?
        .select();
    Some(())
}

fn dismiss(d: &HtmlDialogElement) {
    d.close();
    d.remove();
    focus("thread-rename");
}

fn status(text: &str) {
    if let Some(node) = element("thread-name-status") {
        node.set_text_content(Some(text));
    }
}

fn interactive(saved: bool, failed: bool) {
    for (id, disabled) in [
        ("thread-name", saved),
        ("thread-name-cancel", saved),
        ("thread-name-save", saved || failed),
    ] {
        if let Some(el) = element(id) {
            let _ = el.toggle_attribute_with_force("disabled", disabled);
        }
    }
}

fn save() -> Option<()> {
    let d = dialog().filter(|d| d.open() && !pending(d))?;
    let input = element("thread-name")?
        .dyn_into::<HtmlInputElement>()
        .ok()?;
    let title = input.value();
    if title.trim().is_empty() {
        status("Enter a name.");
        let _ = input.focus();
        return None;
    }
    let Some((project, thread, turn, revision, archive, old_title)) = SESSION.with_borrow(|s| {
        let t = eligible(s)?;
        let project = &s.data.as_ref()?.project_id;
        if d.get_attribute("data-project").as_ref() != Some(project)
            || d.get_attribute("data-thread").as_ref() != Some(&t.id)
            || d.get_attribute("data-turn").as_ref() != Some(&t.turn_id)
            || d.get_attribute("data-title-revision")?.parse::<u32>().ok() != Some(t.title_revision)
            || d.get_attribute("data-archive-revision")?
                .parse::<u32>()
                .ok()
                != Some(t.archive_revision)
        {
            return None;
        }
        Some((
            project.clone(),
            t.id.clone(),
            t.turn_id.clone(),
            t.title_revision,
            t.archive_revision,
            t.title.clone(),
        ))
    }) else {
        status("This chat changed. Close and refresh before editing it.");
        interactive(false, true);
        focus("thread-name-cancel");
        return None;
    };
    if !valid_title(&title) {
        status(TITLE_RULE);
        let _ = input.focus();
        return None;
    }
    if title.trim() == old_title {
        dismiss(&d);
        return Some(());
    }
    let mut payload = json!({"projectId":project, "threadId":thread, "turnId":turn,
        "titleRevision":revision, "title":title});
    if archive != 0 {
        payload["archiveRevision"] = json!(archive);
    }
    let deadline = ReadbackDeadline::arm().ok()?;
    let mut reuse_fence = super::fork_draft::track_metadata(
        &project, &thread, chat::fork_draft::MetadataKind::Title, revision,
    );
    let _ = d.set_attribute("aria-busy", "true");
    status("Saving name…");
    interactive(true, false);
    let pairing = PAIRING.get();
    spawn_local(async move {
        let reply = send(
            "/api/v1/chat/title",
            Some(payload.to_string()),
            Some(&deadline),
        ).await;
        if let Ok(response) = &reply {
            reuse_fence.actual_status(response.status());
        }
        let (success, message, uncertain) = match reply
        {
            Ok(r) if matches!(r.status(), 401 | 403) => {
                return editor_dom::denied(pairing, r.status());
            }
            Ok(r) if r.status() == 409 => (
                false,
                "Chat changed. Close and reopen after refreshing.",
                true,
            ),
            Ok(r) if r.status() == 422 => {
                (false, TITLE_RULE, false)
            }
            Ok(r) if r.ok() => {
                let receipt = match r.json() {
                    Ok(promise) => JsFuture::from(promise)
                        .await
                        .ok()
                        .and_then(|v| js_sys::JSON::stringify(&v).ok())
                        .and_then(|v| v.as_string())
                        .and_then(|v| serde_json::from_str::<Value>(&v).ok()),
                    Err(_) => None,
                };
                let exact = receipt.is_some_and(|v| {
                    v["projectId"] == project
                        && v["threadId"] == thread
                        && v["turnId"] == turn
                        && v["title"] == title.trim()
                        && v["titleRevision"]
                            .as_u64()
                            .is_some_and(|next| next == u64::from(revision) + 1)
                });
                (
                    exact,
                    "Name not confirmed. Close and refresh before trying again.",
                    !exact,
                )
            }
            _ => (
                false,
                "Name not confirmed. Close and refresh before trying again.",
                true,
            ),
        };
        if PAIRING.get() != pairing {
            return;
        }
        if dialog().as_ref() == Some(&d) {
            let _ = d.remove_attribute("aria-busy");
            if success {
                dismiss(&d);
            } else {
                interactive(false, uncertain);
                status(message);
                focus(if uncertain {
                    "thread-name-cancel"
                } else {
                    "thread-name"
                });
            }
        }
        if success || uncertain {
            invalidated();
        }
    });
    Some(())
}

pub(super) fn action(name: &str, id: Option<&str>) {
    match name {
        "chat.rename" => {
            let _ = open(id);
        }
        "chat.rename-save" => {
            if element("thread-name-save").is_some_and(|b| !b.has_attribute("disabled")) {
                let _ = save();
            }
        }
        "chat.rename-cancel" => {
            if let Some(d) = dialog().filter(|d| !pending(d)) {
                dismiss(&d);
            }
        }
        _ => {}
    }
}

pub(in crate::browser) fn key(key: &KeyboardEvent) -> bool {
    let Some(d) = dialog().filter(HtmlDialogElement::open) else {
        return false;
    };
    if key.key() == "Escape" && !key.is_composing() && key.key_code() != 229 {
        key.prevent_default();
        if !pending(&d) {
            dismiss(&d);
        }
    }
    true
}

pub(in crate::browser) fn closed(event: &Event) {
    if let Some(d) = dialog().filter(|d| !d.open()) {
        if event
            .target()
            .and_then(|t| t.dyn_into::<HtmlDialogElement>().ok())
            .as_ref()
            == Some(&d)
        {
            // Native or browser Back: never leave a closed modal shadowing
            // another session. An already submitted request is not canceled.
            d.remove();
            focus("thread-rename");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_limit_counts_trimmed_unicode_scalars_and_rejects_raw_controls() {
        let padded = format!(" {} ", "💡".repeat(80));
        assert_eq!(padded.encode_utf16().count(), 162);
        assert!(valid_title(&padded));
        assert!(valid_title(&"e\u{0301}".repeat(40)));
        assert!(valid_title("  Đối chiếu 👩‍💻 <ok>  "));
        assert!(valid_title("\u{00a0}x\u{2003}"));
        assert!(!valid_title(&format!(" {} ", "💡".repeat(81))));
        assert!(!valid_title(&"e\u{0301}".repeat(41)));
        assert!(!valid_title(""));
        assert!(!valid_title("  "));
        for c in [
            '\0', '\t', '\n', '\r', '\u{0085}', '\u{061c}', '\u{200e}', '\u{200f}',
            '\u{2028}', '\u{2029}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}', '\u{feff}',
        ] {
            assert!(!valid_title(&format!("a{c}")));
            assert!(!valid_title(&format!("{c}a")));
        }
    }
}
