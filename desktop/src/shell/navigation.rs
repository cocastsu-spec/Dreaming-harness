//! The shell chooses both endpoints. The page may block leaving or say that
//! drafts exist; neither its text nor an arbitrary label ever reaches native.
use super::*;

const PREFLIGHT: &str = r#"(() => {
    const root = document.getElementById('app');
    if (!root) return document.querySelector('main#workspace-unavailable') ? 'unavailable' : 'blocked';
    window.dispatchEvent(new Event('dreaming:project-preflight'));
    const state = root.getAttribute('data-project-change');
    return state === 'eligible' ? 'eligible' : state === 'draft' ? 'draft' : 'blocked';
})()"#;
const CANCEL: &str = "window.dispatchEvent(new Event('dreaming:project-cancel'))";

fn busy(hwnd: HWND) {
    // SAFETY: a checked live parent and static UTF-16 strings.
    unsafe {
        MessageBoxW(Some(hwnd),w!("Project unchanged. Finish pending work or close open editors. Check the selected folder and try again."),w!("Dreaming"),MB_ICONWARNING|MB_OK);
    }
}
pub(super) fn menu(
    window: &tauri::Window,
    controller: Arc<Controller>,
    projects: Arc<recent::Projects>,
    id: &str,
) {
    if window.label() != WINDOW {
        return;
    }
    let Ok(hwnd) = window.hwnd() else { return };
    let original = hwnd.0 as usize;
    let Some(origin) = controller.origin().map(Arc::new) else {
        busy(hwnd);
        return;
    };
    // Reserve the same slot as provider changes BEFORE the picker pumps messages.
    let Some(pending) = Pending::begin(origin.clone()) else {
        return;
    };
    let folder = if id == "choose" {
        let Ok(path) = picker(hwnd, Pick::Folder) else {
            return;
        };
        Some(path)
    } else {
        None
    };
    let app = window.app_handle().clone();
    let Some(view) = app.get_webview_window(WINDOW) else {
        return;
    };
    if view.hwnd().ok() != Some(hwnd) {
        return;
    }
    if !controller
        .origin()
        .is_some_and(|active| origin.same(&active))
    {
        busy(hwnd);
        return;
    }
    let selection = match id {
        "choose" | "home" => origin.choose(folder),
        _ => projects.select(&origin, id),
    };
    let next = match selection {
        Ok(Some(next)) => Arc::new(next),
        Ok(None) => return, // Reopening the same folder must not discard any draft.
        Err(_) => {
            busy(hwnd);
            return;
        }
    };
    let choice = pending.clone();
    let callback = app.clone();
    let result = view.eval_with_callback(PREFLIGHT, move |raw| {
        let state = if raw == r#""unavailable""# && origin.unavailable() {
            Some(Preflight::Clear)
        } else {
            Preflight::parse(&raw)
        };
        let choice = choice.clone();
        let next = next.clone();
        let controller = controller.clone();
        let projects = projects.clone();
        let app = callback.clone();
        let _ = callback.run_on_main_thread(move || {
            let Some((source, _hold)) = choice.take() else {
                return;
            };
            let Some(view) = app.get_webview_window(WINDOW) else {
                return;
            };
            let Ok(hwnd) = view.hwnd() else { return };
            if hwnd.0 as usize != original {
                return;
            }
            let cancel = || {
                let _ = view.eval(CANCEL);
            };
            let Some(state) =
                state.filter(|_| controller.origin().is_some_and(|x| source.same(&x)))
            else {
                cancel();
                busy(hwnd);
                return;
            };
            let message = HSTRING::from(next.prompt(state));
            // SAFETY: the matching HWND and owned string live through this call.
            if unsafe {
                MessageBoxW(
                    Some(hwnd),
                    &message,
                    w!("Switch project?"),
                    MB_ICONWARNING | MB_OKCANCEL | MB_DEFBUTTON2,
                )
            } != IDOK
            {
                cancel();
                return;
            }
            if app.get_webview_window(WINDOW).and_then(|v| v.hwnd().ok()) != Some(hwnd) {
                return;
            }
            if !controller.navigate(&source, &next) {
                cancel();
                busy(hwnd);
            } else {
                projects.visited(next);
                if view.reload().is_err() {
                    let _ = view.close();
                }
            }
        });
    });
    let release = move || {
        let Some((_source, _hold)) = pending.take() else {
            return;
        };
        let Some(view) = app.get_webview_window(WINDOW) else {
            return;
        };
        let Ok(hwnd) = view.hwnd() else {
            return;
        };
        if hwnd.0 as usize != original {
            return;
        }
        let _ = view.eval(CANCEL);
        busy(hwnd);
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
}
