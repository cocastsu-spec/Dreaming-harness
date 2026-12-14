use crate::controller::Controller;
use dreaming_server::embedded::{ORIGIN, WINDOW};
use std::{path::PathBuf, sync::Arc};
use tauri::{
    menu::{Menu, MenuItem, Submenu},
    webview::NewWindowResponse,
    Manager, Url, WebviewUrl, WebviewWindowBuilder,
};
use windows::{
    core::w,
    Win32::{
        Foundation::HWND,
        System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
        UI::{
            Shell::{
                FileOpenDialog, IFileOpenDialog, FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM,
                FOS_NOCHANGEDIR, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{MessageBoxW, IDOK, MB_ICONERROR, MB_OK, MB_OKCANCEL},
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
            let handle = ctx.app_handle().state::<Arc<Controller>>().inner().clone();
            let label = ctx.webview_label().to_owned();
            tauri::async_runtime::spawn(async move {
                responder.respond(handle.dispatch(&label, request).await);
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
            let project = Submenu::with_items(app, "&Project", true, &[&choose, &home])?;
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
