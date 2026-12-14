//! A retired embedded host may be reopened by an authenticated read.
//! Never resend a command, retry a denial, overlap another action or poll.
use super::*;

async fn pause(ms: i32) -> bool {
    let delay = js_sys::Promise::new(&mut |resolve, reject| {
        if let Err(e) = web_sys::window()
            .unwrap_throw()
            .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
        {
            let _ = reject.call1(&JsValue::UNDEFINED, &e);
        }
    });
    JsFuture::from(delay).await.is_ok()
}

/// The bool identifies an unconfirmed write, not a successful command.
pub(super) async fn request(
    sequence: u32,
    action: &str,
    body: Option<String>,
) -> (Result<Workspace, Failure>, bool) {
    let first = readback(action, body).await;
    let write = action != "refresh";
    if !SESSION.with_borrow(|s| s.desktop)
        || !(matches!(first, Err(Failure::Unconfirmed))
            || (write && matches!(first, Err(Failure::Invalid))))
    {
        return (first, false);
    }
    for ms in [300, 1000] {
        if SEQUENCE.get() != sequence {
            break;
        }
        if let Some(busy) = element("busy") {
            busy.set_text_content(Some("Reopening local workspace…"));
        }
        if !pause(ms).await || SEQUENCE.get() != sequence {
            break;
        }
        let check = readback("refresh", None).await;
        if write {
            // A read may discover the result of a lost write but cannot
            // attest which request committed it. Keep edits on their original
            // revision fence if an owner is still reviewing the dialog.
            return match check {
                Err(Failure::Denied(_)) => (check, false),
                Ok(_) if element("profile-editor").is_none() => (check, true),
                _ => (Err(Failure::Unconfirmed), false),
            };
        }
        if !matches!(check, Err(Failure::Unconfirmed)) {
            return (check, false);
        }
    }
    (first, false)
}

pub(super) fn warning(action: &str) -> String {
    match action {
        "start" => "Start wasn’t confirmed. Check the updated mission list before starting again.",
        "stop" => "Stop wasn’t confirmed. Check the latest mission status before trying again.",
        _ => "Action not confirmed. Check the updated workspace before trying again.",
    }
    .into()
}
