use crate::controller::Controller;
use dreaming_server::embedded::{ORIGIN, WINDOW};
use std::{path::PathBuf, sync::Arc};
use tauri::{
    menu::{Menu, MenuItem, Submenu},
    webview::NewWindowResponse,
    Manager, Url, WebviewUrl, WebviewWindowBuilder,
};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::HWND,
        System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
        UI::{
            Shell::{
                FileOpenDialog, IFileOpenDialog, FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM,
                FOS_NOCHANGEDIR, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                MessageBoxW, IDOK, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_OKCANCEL,
            },
        },
    },
};

pub fn startup_error() {
    // SAFETY: static, NUL-terminated UTF-16 text; no error data or paths.
    unsafe {
        MessageBoxW(None, w!("Dreaming could not open. Check that Microsoft Edge WebView2 is installed and your local application folder is writable."), w!("Dreaming"), MB_ICONERROR | MB_OK);
    }
}

// On the WebView's STA, using a trusted native picker, never renderer input.
fn folder(hwnd: HWND) -> windows::core::Result<PathBuf> {
    // SAFETY: The parent handle belongs to this live window; GetDisplayName
    // supplies an allocated UTF-16 string released here even on decode errors.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_PICKFOLDERS
                | FOS_FORCEFILESYSTEM
                | FOS_NOCHANGEDIR
                | FOS_DONTADDTORECENT,
        )?;
        dialog.SetTitle(w!("Choose a trusted local project folder"))?;
        dialog.Show(Some(hwnd))?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(PathBuf::from(text?))
    }
}

impl Controller {
    fn edit_access(&self, hwnd: HWND, enable: bool) {
        let Some(path) = self.edit_target() else {
            // SAFETY: static NUL-terminated strings and live parent window.
            unsafe {
                MessageBoxW(Some(hwnd), w!("Open a trusted project folder first (Ctrl+O). The private local workspace cannot grant edit access."), w!("Dreaming"), MB_ICONERROR | MB_OK);
            }
            return;
        };
        if enable {
            let message = HSTRING::from(format!(
                "Allow Codex to edit this project?\n\n{}\n\nOnly enable for trusted code. Workspace turns can run sandboxed commands, create, modify or delete project files, and read files accessible to your account. Context can be sent to the provider. No command network access or sandbox escalation.\n\nChoose workspace edits in chat for each coding conversation. Access ends on project change or restart.",
                path.display()
            ));
            // SAFETY: the scoped HSTRING lives through the synchronous dialog.
            if unsafe {
                MessageBoxW(
                    Some(hwnd),
                    &message,
                    w!("Allow project edits?"),
                    MB_ICONWARNING | MB_OKCANCEL | MB_DEFBUTTON2,
                )
            } != IDOK
            {
                return;
            }
        }
        if !self.allow_edits(&path, enable) {
            // SAFETY: static NUL-terminated strings and live parent window.
            unsafe {
                MessageBoxW(Some(hwnd), w!("Access was not changed. Finish or interrupt live turns, verify the folder and try again."), w!("Dreaming"), MB_ICONERROR | MB_OK);
            }
        }
    }

    fn switch(&self, hwnd: HWND, open: bool) -> bool {
        let folder = if open {
            let Ok(path) = folder(hwnd) else {
                return false;
            };
            Some(path)
        } else {
            None
        };
        // SAFETY: the window is live; all text is compile-time UTF-16.
        if unsafe {
            MessageBoxW(Some(hwnd), w!("Switch project? Saved work stays in its own workspace. Unsaved drafts in this window will be discarded."), w!("Dreaming"), MB_OKCANCEL)
        } != IDOK
        {
            return false;
        }
        let ok = self.select(folder);
        if !ok {
            // SAFETY: same live window and static text as above.
            unsafe {
                MessageBoxW(Some(hwnd), w!("Could not switch projects. Wait for pending actions, then choose a local folder outside Dreaming’s private data."), w!("Dreaming"), MB_ICONERROR | MB_OK);
            }
        }
        ok
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("dreaming", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let handle = app.state::<Arc<Controller>>().inner().clone();
            let label = ctx.webview_label().to_owned();
            tauri::async_runtime::spawn(async move {
                let response = handle
                    .dispatch_observing(&label, request, move |mut changes| {
                        // A hint only asks the private view to refetch the currently
                        // selected host. No agent text is evaluated or interpolated.
                        tauri::async_runtime::spawn(async move {
                            while changes.changed().await.is_ok() {
                                let Some(view) = app.get_webview_window(WINDOW) else {
                                    break;
                                };
                                let _ = view.eval(
                                    "window.dispatchEvent(new Event('dreaming:chat-changed'))",
                                );
                                // Collapse bursts rather than enqueue one script per token.
                                tokio::time::sleep(std::time::Duration::from_millis(4)).await;
                            }
                        });
                    })
                    .await;
                responder.respond(response);
            });
        })
        .setup(|app| {
            let root = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&root)?;
            let controller = Arc::new(Controller::new(root.join("Desktop")));
            app.manage(controller.clone());
            let choose =
                MenuItem::with_id(app, "choose", "Open project folder…", true, Some("Ctrl+O"))?;
            let home = MenuItem::with_id(app, "home", "Local workspace", true, None::<&str>)?;
            let allow = MenuItem::with_id(
                app,
                "allow-edits",
                "Allow project edits…",
                true,
                None::<&str>,
            )?;
            let disable = MenuItem::with_id(
                app,
                "disable-edits",
                "Disable project edits",
                true,
                None::<&str>,
            )?;
            let project =
                Submenu::with_items(app, "&Project", true, &[&choose, &home, &allow, &disable])?;
            let menu = Menu::with_items(app, &[&project])?;
            let allowed = Url::parse(&format!("{ORIGIN}/"))?;
            WebviewWindowBuilder::new(
                app,
                WINDOW,
                WebviewUrl::External(Url::parse("dreaming://localhost/")?),
            )
            .title("Dreaming")
            .menu(menu)
            .on_menu_event(move |window, event| {
                if matches!(event.id().as_ref(), "allow-edits" | "disable-edits") {
                    if let Ok(hwnd) = window.hwnd() {
                        controller.edit_access(hwnd, event.id().as_ref() == "allow-edits");
                    }
                    return;
                }
                if !matches!(event.id().as_ref(), "choose" | "home") {
                    return;
                }
                if let (Ok(hwnd), Some(view)) = (window.hwnd(), window.get_webview_window(WINDOW)) {
                    if controller.switch(hwnd, event.id().as_ref() == "choose")
                        && view.reload().is_err()
                    {
                        let _ = view.close();
                    }
                }
            })
            .inner_size(1280.0, 840.0)
            .min_inner_size(480.0, 450.0)
            .incognito(true)
            .devtools(false)
            .use_https_scheme(true)
            .on_navigation(move |url| url == &allowed)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}
