use crate::{
    controller::Controller,
    local::provider::{Pending, Preflight},
};
use dreaming_providers::Provider;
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
                Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, FOS_DONTADDTORECENT,
                FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_NODEREFERENCELINKS,
                FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                MessageBoxW, IDOK, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING,
                MB_OK, MB_OKCANCEL,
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

#[derive(Clone, Copy)]
enum Pick {
    Folder,
    Program(Provider),
    Skill,
}

// On the WebView's STA, using a trusted native picker, never renderer input.
fn picker(hwnd: HWND, choice: Pick) -> windows::core::Result<PathBuf> {
    // SAFETY: The parent handle belongs to this live window; GetDisplayName
    // supplies an allocated UTF-16 string released here even on decode errors.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | if !matches!(choice, Pick::Folder) {
                    FOS_FILEMUSTEXIST | FOS_NODEREFERENCELINKS
                } else {
                    FOS_PICKFOLDERS
                }
                | FOS_FORCEFILESYSTEM
                | FOS_NOCHANGEDIR
                | FOS_DONTADDTORECENT,
        )?;
        if let Pick::Program(provider) = choice {
            dialog.SetTitle(match provider {
                Provider::Codex => w!("Choose the trusted local Codex CLI"),
                Provider::Claude => w!("Choose the trusted local Claude Code CLI"),
            })?;
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("Windows executable"),
                pszSpec: w!("*.exe"),
            }])?;
        } else if matches!(choice, Pick::Skill) {
            dialog.SetTitle(w!("Choose a Markdown skill you trust"))?;
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("Markdown skill (UTF-8)"),
                pszSpec: w!("*.md"),
            }])?;
        } else {
            dialog.SetTitle(w!("Choose a trusted local project folder"))?;
        }
        dialog.Show(Some(hwnd))?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(PathBuf::from(text?))
    }
}

impl Controller {
    fn edit_access(&self, window: &tauri::Window, enable: bool) {
        let Ok(hwnd) = window.hwnd() else { return };
        let same_owner = || {
            window.label() == WINDOW
                && window
                    .get_webview_window(WINDOW)
                    .and_then(|view| view.hwnd().ok())
                    == Some(hwnd)
        };
        if !same_owner() {
            return;
        }
        let Some(target) = self.edit_target() else {
            // SAFETY: static NUL-terminated strings and live parent window.
            unsafe {
                MessageBoxW(Some(hwnd), w!("Open a trusted project folder first (Ctrl+O). The private workspace or an unverified folder cannot grant edit access."), w!("Dreaming"), MB_ICONERROR | MB_OK);
            }
            return;
        };
        if enable {
            let message = HSTRING::from(format!(
                "Allow Codex to edit this project?\n\n{}\n\nOnly enable for trusted code. Workspace turns can run sandboxed commands, create, modify or delete project files, and read files accessible to your account. Context can be sent to the provider. No command network access or sandbox escalation.\n\nChoose workspace edits in chat for each coding conversation. Access ends on project change or restart.",
                target.project().display()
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
        // A modal dialog may pump messages. Do not apply a reply to a
        // different window, or to a new service at the same path.
        if !same_owner() {
            return;
        }
        if !self.allow_edits(&target, enable) {
            // SAFETY: static NUL-terminated strings and live parent window.
            unsafe {
                MessageBoxW(Some(hwnd), w!("Access was not changed. Finish or interrupt live turns, verify the folder and try again."), w!("Dreaming"), MB_ICONERROR | MB_OK);
            }
        }
    }

    fn switch(&self, hwnd: HWND, open: bool) -> bool {
        let folder = if open {
            let Ok(path) = picker(hwnd, Pick::Folder) else {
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

fn status_menu(window: &tauri::Window, controller: &Controller, enable: bool) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    if window.label() != WINDOW {
        return;
    }
    let Some(target) = controller.status_target() else {
        // SAFETY: live native window, static UTF-16 labels.
        unsafe {
            MessageBoxW(Some(hwnd),w!("Choose a trusted project folder with Ctrl+O first. The private local workspace cannot share Git status."),w!("Dreaming"),MB_ICONERROR|MB_OK);
        }
        return;
    };
    if enable {
        let prompt=HSTRING::from(format!("Allow local Git status for this folder?\n\n{}\n\nWhen you check changes, Git reads local files to compare them. Dreaming shows relative names and status in this desktop window. No file contents or changes are sent to an agent by this check.\n\nThis does not grant or revoke project edits. Access ends on project change or restart.",target.project().display()));
        // SAFETY: both labels live through the synchronous owner dialog.
        if unsafe {
            MessageBoxW(
                Some(hwnd),
                &prompt,
                w!("Allow local status?"),
                MB_ICONWARNING | MB_OKCANCEL | MB_DEFBUTTON2,
            )
        } != IDOK
        {
            return;
        }
    }
    if window
        .get_webview_window(WINDOW)
        .and_then(|view| view.hwnd().ok())
        != Some(hwnd)
    {
        return;
    }
    if !controller.allow_status(target, enable) {
        // SAFETY: reconfirmed native parent, static UTF-16 labels.
        unsafe {
            MessageBoxW(Some(hwnd),w!("Status access could not be changed. Check the selected folder and retry when idle."),w!("Dreaming"),MB_ICONERROR|MB_OK);
        }
    }
}

fn install_skill(window: &tauri::Window, controller: &Controller) {
    let Ok(hwnd) = window.hwnd() else { return };
    if window.label() != WINDOW {
        return;
    }
    let Some(scope) = controller.provider_scope() else {
        // SAFETY: the native parent is live and the strings are static.
        unsafe {
            MessageBoxW(
                Some(hwnd),
                w!("Open the target project first."),
                w!("Dreaming"),
                MB_ICONERROR | MB_OK,
            );
        }
        return;
    };
    let Ok(path) = picker(hwnd, Pick::Skill) else {
        return;
    };
    let Ok(import) = scope.prepare_skill(path) else {
        // SAFETY: live window, static text, no source body is interpolated.
        unsafe {
            MessageBoxW(Some(hwnd),w!("Choose a non-empty UTF-8 .md file up to 64 KiB on a local drive, outside Dreaming data. Links and shortcuts are not supported."),w!("Dreaming"),MB_ICONERROR|MB_OK);
        }
        return;
    };
    let prompt = HSTRING::from(import.prompt());
    // SAFETY: this synchronous dialog borrows the owned UTF-16 string.
    if unsafe {
        MessageBoxW(
            Some(hwnd),
            &prompt,
            w!("Install project skill?"),
            MB_ICONWARNING | MB_OKCANCEL | MB_DEFBUTTON2,
        )
    } != IDOK
    {
        return;
    }
    let Some(view) = window.get_webview_window(WINDOW) else {
        return;
    };
    if !view.hwnd().is_ok_and(|current| current == hwnd) {
        return;
    }
    let Some(digest) = controller.install_skill(import) else {
        // SAFETY: same window; static text.
        unsafe {
            MessageBoxW(Some(hwnd),w!("Not installed. Finish pending work, check the selected project and source file, then try again. Existing files are never overwritten."),w!("Dreaming"),MB_ICONERROR|MB_OK);
        }
        return;
    };
    let message=HSTRING::from(format!("Installed in this project:\n{digest}\n\nIn Profiles, create or edit a profile, choose Installed skills, then select this digest. If more than 256 files are installed, use + Skill and enter the full digest. Ctrl+C copies this dialog. Nothing was sent."));
    // SAFETY: live window; message lives through this synchronous call.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &message,
            w!("Dreaming"),
            MB_ICONINFORMATION | MB_OK,
        );
    }
}

fn provider_menu(
    window: &tauri::Window,
    controller: Arc<Controller>,
    provider: Provider,
    enable: bool,
) {
    let Ok(hwnd) = window.hwnd() else { return };
    if window.label() != WINDOW {
        return;
    }
    let original = hwnd.0 as usize;
    let Some(scope) = controller.provider_scope() else {
        // SAFETY: the native window is live and both strings are static.
        unsafe {
            MessageBoxW(
                Some(hwnd),
                w!("Open a local workspace or project first."),
                w!("Dreaming"),
                MB_ICONERROR | MB_OK,
            );
        }
        return;
    };
    let selected = if enable {
        let Ok(path) = picker(hwnd, Pick::Program(provider)) else {
            return;
        };
        Some(path)
    } else {
        None
    };
    // Hashing a large CLI must not block WebView2 input. Revalidate both the
    // live window and the project that opened this dialog after the work.
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = scope.prepare(provider, selected);
        let dispatch = app.clone();
        let _=dispatch.run_on_main_thread(move||{
            let Some(view)=app.get_webview_window(WINDOW) else{return};
            let Ok(hwnd)=view.hwnd() else{return};
            let Ok(change)=result else {
                // SAFETY: the native window is live and both strings are static.
                unsafe{MessageBoxW(Some(hwnd),w!("Choose an installed .exe on a local drive, outside this project and Dreaming data. Shortcuts, scripts and links are not supported."),w!("Dreaming"),MB_ICONERROR|MB_OK);}
                return;
            };
            if hwnd.0 as usize != original { return; }
            // Only an enum crosses the callback. The host never accepts
            // a prompt, path, command or provider choice from the renderer.
            let Some(pending) = Pending::begin(change) else {return;};
            let preflight_choice = pending.clone();
            let preflight = r#"(() => {
               window.dispatchEvent(new Event('dreaming:provider-preflight'));
               const state = document.getElementById('app')?.getAttribute('data-provider-change');
               return state === 'eligible' ? 'eligible' : state === 'draft' ? 'draft' : 'blocked';
            })()"#;
            let callback = app.clone();
            let result = view.eval_with_callback(preflight, move |raw| {
                let choice = preflight_choice.clone();
                let app = callback.clone();
                let controller = controller.clone();
                let state = Preflight::parse(&raw);
                let _ = callback.run_on_main_thread(move || {
                    let Some((change, _hold)) = choice.take() else {return;};
                    let Some(view) = app.get_webview_window(WINDOW) else {return;};
                    let Ok(hwnd) = view.hwnd() else {return;};
                    if hwnd.0 as usize != original {return;}
                    let cancel = || {
                        let _ = view.eval("window.dispatchEvent(new Event('dreaming:provider-cancel'))");
                    };
                    let Some(state) = state else {
                        cancel();
                        // SAFETY: matching live HWND, static UTF-16 message.
                        unsafe { MessageBoxW(Some(hwnd), w!("Provider unchanged. Finish pending work, close editors and review unsent text before retrying."),w!("Dreaming"),MB_ICONWARNING|MB_OK); }
                        return;
                    };
                    let message=HSTRING::from(change.prompt(state));
                    // SAFETY: message is live during this synchronous native prompt.
                    if unsafe{MessageBoxW(Some(hwnd),&message,w!("Change project provider?"),MB_ICONWARNING|MB_OKCANCEL|MB_DEFBUTTON2)}!=IDOK{
                        cancel();
                        return;
                    }
                    if app.get_webview_window(WINDOW).and_then(|w|w.hwnd().ok()) != Some(hwnd) {
                        return;
                    }
                    if !controller.change_provider(change) {
                        cancel();
                        // SAFETY: the native window is live and both strings are static.
                        unsafe{MessageBoxW(Some(hwnd),w!("Provider unchanged. Finish pending actions or stop active native work, verify the current project and choose the executable again."),w!("Dreaming"),MB_ICONERROR|MB_OK);}
                    } else if state == Preflight::Draft && view.eval(
                        "window.dispatchEvent(new Event('dreaming:provider-committed'))"
                    ).is_ok() {
                        // No full navigation. Only a fresh, matching host read
                        // can make held text available to the owner.
                    } else if view.reload().is_err() {
                        let _=view.close();
                    }
                });
            });
            // Some WebView2 failures deliver no callback. Bound only that
            // wait. The deadline cannot win after the owner dialog opened.
            let release = move || {
                let Some((_change, _hold)) = pending.take() else { return; };
                let Some(view) = app.get_webview_window(WINDOW) else { return; };
                let Ok(hwnd) = view.hwnd() else { return; };
                if hwnd.0 as usize != original {return;}
                let _ = view.eval("window.dispatchEvent(new Event('dreaming:provider-cancel'))");
                // SAFETY: static UTF-16 labels, rechecked native parent.
                unsafe{MessageBoxW(Some(hwnd),w!("Could not check unsent text. Provider unchanged."),w!("Dreaming"),MB_ICONWARNING|MB_OK);}
            };
            if result.is_err() {
                release();
            } else {
                let dispatch = view.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    let _ = dispatch.run_on_main_thread(release);
                });
            }
        });
    });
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
            let status = MenuItem::with_id(
                app,
                "allow-status",
                "Allow local status…",
                true,
                None::<&str>,
            )?;
            let off = MenuItem::with_id(
                app,
                "disable-status",
                "Disable local status",
                true,
                None::<&str>,
            )?;
            let install = MenuItem::with_id(
                app,
                "install-skill",
                "Install Markdown skill…",
                true,
                None::<&str>,
            )?;
            let project = Submenu::with_items(
                app,
                "&Project",
                true,
                &[&choose, &home, &install, &status, &off, &allow, &disable],
            )?;
            let codex = MenuItem::with_id(
                app,
                "pick-codex",
                "Choose Codex executable…",
                true,
                None::<&str>,
            )?;
            let no_codex = MenuItem::with_id(
                app,
                "off-codex",
                "Disable Codex for this project…",
                true,
                None::<&str>,
            )?;
            let claude = MenuItem::with_id(
                app,
                "pick-claude",
                "Choose Claude Code executable…",
                true,
                None::<&str>,
            )?;
            let no_claude = MenuItem::with_id(
                app,
                "off-claude",
                "Disable Claude Code for this project…",
                true,
                None::<&str>,
            )?;
            let providers = Submenu::with_items(
                app,
                "Pro&viders",
                true,
                &[&codex, &no_codex, &claude, &no_claude],
            )?;
            let menu = Menu::with_items(app, &[&project, &providers])?;
            let allowed = Url::parse(&format!("{ORIGIN}/"))?;
            WebviewWindowBuilder::new(
                app,
                WINDOW,
                WebviewUrl::External(Url::parse("dreaming://localhost/")?),
            )
            .title("Dreaming")
            .menu(menu)
            .on_menu_event(move |window, event| {
                if matches!(event.id().as_ref(), "allow-status" | "disable-status") {
                    status_menu(window, &controller, event.id().as_ref() == "allow-status");
                    return;
                }
                if event.id().as_ref() == "install-skill" {
                    install_skill(window, &controller);
                    return;
                }
                let choice = match event.id().as_ref() {
                    "pick-codex" => Some((Provider::Codex, true)),
                    "pick-claude" => Some((Provider::Claude, true)),
                    "off-codex" => Some((Provider::Codex, false)),
                    "off-claude" => Some((Provider::Claude, false)),
                    _ => None,
                };
                if let Some((provider, enable)) = choice {
                    provider_menu(window, controller.clone(), provider, enable);
                    return;
                }
                if matches!(event.id().as_ref(), "allow-edits" | "disable-edits") {
                    controller.edit_access(window, event.id().as_ref() == "allow-edits");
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
