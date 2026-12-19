//! Only real native menu events start this flow. There is no IPC command,
//! message handler, HTTP endpoint or web button that can dispatch a rule.
mod dialog;
use super::*;
use crate::controller::owner_rule::{Edit, Open};
use dialog::Answer;

pub(super) fn submenu(app: &tauri::App) -> tauri::Result<Submenu<tauri::Wry>> {
    let item = |id: &str, title: &str| MenuItem::with_id(app, id, title, true, None::<&str>);
    let edit = item("rule-edit", "View or edit project rule…")?;
    let toggle = item("rule-toggle", "Enable or disable project rule…")?;
    let forget = item("rule-forget", "Forget project rule…")?;
    let send = item("rule-direct", "Preview rule with current Direct draft…")?;
    Submenu::with_items(app, "Project rule", true, &[&edit, &toggle, &forget, &send])
}
fn active(app: &tauri::AppHandle, identity: usize) -> Option<(tauri::WebviewWindow, HWND)> {
    let view = app.get_webview_window(WINDOW)?;
    let hwnd = view.hwnd().ok()?;
    (hwnd.0 as usize == identity && view.url().ok()?.as_str() == format!("{ORIGIN}/"))
        .then_some((view, hwnd))
}
fn message(hwnd: HWND, body: &str) {
    let text = HSTRING::from(body);
    // SAFETY: a checked owner window, and UTF-16 buffers alive for this call.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &text,
            w!("Dreaming · Project rule"),
            MB_ICONINFORMATION | MB_OK,
        );
    }
}
fn confirm(hwnd: HWND, text: &str) -> bool {
    let text = HSTRING::from(text);
    // SAFETY: a checked owner window, and UTF-16 buffers alive for this call.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &text,
            w!("Dreaming · Project rule"),
            MB_ICONWARNING | MB_OKCANCEL | MB_DEFBUTTON2,
        ) == IDOK
    }
}
const INELIGIBLE:&str="Nothing sent. Start a new read-only Direct chat in this project, choose an available local provider and a specific model, and type a message. Close other dialogs and finish composing text first. This action does not resume chats, use Cockpit or profiles, or grant extra tools.";
const STALE:&str="The project, rule or service no longer matches this view, or it is busy. Refresh the workspace before retrying.";
const PULL: &str = include_str!("owner_rule/composer.js");
fn start(app: tauri::AppHandle, id: usize, c: Arc<Controller>, open: Open) {
    let Some((view, hwnd)) = active(&app, id) else {
        return;
    };
    if !open.rule.enabled || open.rule.text.is_none() {
        message(hwnd, "Save and enable a project rule first. Nothing sent.");
        return;
    }
    let Some(pending) = Pending::begin(open) else {
        message(hwnd, "Finish the open Dreaming dialog first.");
        return;
    };
    let choice = pending.clone();
    let callback = app.clone();
    let delivered=view.eval_with_callback(PULL,move|raw|{
        let app=callback.clone();
        let c=c.clone();
        let choice=choice.clone();
        let _=callback.run_on_main_thread(move ||{
            let Some((open,hold))=choice.take() else{return};
            let Some((_,hwnd))=active(&app,id) else{return};
            let Some(intent)=c.preview_rule(open,&raw) else{message(hwnd,INELIGIBLE);return};
            let d=intent.preview.draft();
            let info=format!("Project: {}\nProvider: {}  ·  Model: {}  ·  Reasoning: {}\nFresh read-only Direct chat. The exact text below leaves this app for that provider. No project edits, resume, profile or Cockpit. The original draft stays unsent in the composer.",intent.open.project().display(),if d.provider==Provider::Codex{"Codex"}else{"Claude Code"},d.model,d.effort.as_deref().unwrap_or("provider default"));
            match dialog::show(hwnd,"Preview · Send with project rule",&info,intent.preview.provider_input(),"Send once",false){
                Answer::Cancel=>return,Answer::Invalid=>{message(hwnd,"Could not display the complete preview. Nothing sent.");return},Answer::Confirm(_)=>{}
            }
            if active(&app,id).is_none(){return}
            tauri::async_runtime::spawn(async move{
                let outcome=c.send_rule(intent).await;
                let _hold=hold;
                let ui=app.clone();
                let _=app.run_on_main_thread(move ||{
                    let Some((_,hwnd))=active(&ui,id) else{return};
                    // Never include rule or draft text in status or a renderer event.
                    if let Some(thread)=outcome{
                        message(hwnd,&format!("Fresh Direct chat admitted: {thread}\nFind it in Chats. Your original draft was not erased. This confirms admission, not a provider reply."));
                    }else{
                        message(hwnd,"Could not confirm admission. Check Chats before retrying. Dreaming will not send again automatically.");
                    }
                });
            });
        });
    });
    let timeout = move || {
        if pending.take().is_some() {
            if let Some((_, hwnd)) = active(&app, id) {
                message(
                    hwnd,
                    "Could not read the current Direct draft. Nothing sent.",
                )
            }
        }
    };
    if delivered.is_err() {
        timeout()
    } else {
        let ui = view.app_handle().clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let _ = ui.run_on_main_thread(timeout);
        });
    }
}
pub(super) fn menu(window: &tauri::Window, c: Arc<Controller>, command: &str) -> bool {
    if !matches!(
        command,
        "rule-edit" | "rule-toggle" | "rule-forget" | "rule-direct"
    ) {
        return false;
    }
    if window.label() != WINDOW {
        return true;
    }
    let Ok(hwnd) = window.hwnd() else { return true };
    let app = window.app_handle().clone();
    let id = hwnd.0 as usize;
    if active(&app, id).is_none() {
        return true;
    }
    let Some(open) = c.open_rule() else {
        message(hwnd,"Open a trusted project folder first, then try again when the local workspace is ready.");
        return true;
    };
    if command == "rule-direct" {
        start(app, id, c, open);
        return true;
    }
    let Some(pending) = Pending::begin(()) else {
        message(hwnd, "Finish the open Dreaming dialog first.");
        return true;
    };
    let Some((_, _hold)) = pending.take() else {
        return true;
    };
    let path = open.project().display();
    let current = open.rule.text.as_deref();
    let text;
    let edit = match command {
        "rule-edit" => {
            let info=format!("Project: {path}\nA private note for this folder only (up to 2,048 UTF-8 bytes). Saving sends nothing. Normal Send never attaches it. Use Project rule → Preview with current Direct draft to opt in for one new chat. Current state: {}.",if current.is_none(){"no rule"}else if open.rule.enabled{"enabled"}else{"disabled"});
            match dialog::show(
                hwnd,
                "Project rule · View or edit",
                &info,
                current.unwrap_or(""),
                "Save rule",
                true,
            ) {
                Answer::Cancel => return true,
                Answer::Invalid => {
                    message(
                        hwnd,
                        "The note was not saved. Use non-empty text (up to 2,048 UTF-8 bytes).",
                    );
                    return true;
                }
                Answer::Confirm(value) => {
                    text = value;
                    Edit::Save(&text)
                }
            }
        }
        "rule-toggle" if current.is_some() => {
            let to = !open.rule.enabled;
            if !confirm(
                hwnd,
                &format!(
                    "{} the saved rule in this project?\n\n{path}\n\nNo provider request is made.",
                    if to { "Enable" } else { "Disable" }
                ),
            ) {
                return true;
            }
            Edit::Enabled(to)
        }
        "rule-forget" if current.is_some() => {
            if !confirm(hwnd,&format!("Forget this project rule?\n\n{path}\n\nIt will not be available for future selections. This cannot recall text you previously sent to a provider or erase independent backups.")){return true}
            Edit::Forget
        }
        _ => {
            message(
                hwnd,
                "No saved rule. Choose View or edit project rule first.",
            );
            return true;
        }
    };
    if active(&app, id).is_some() {
        if c.change_rule(&open, edit) {
            message(hwnd, "Project rule updated. Nothing sent.")
        } else {
            message(hwnd,&format!("Could not confirm the change. {STALE} Notes must fit 2,048 UTF-8 bytes and contain displayable text."))
        }
    }
    true
}
