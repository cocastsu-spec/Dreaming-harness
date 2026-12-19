//! Small owned Win32 dialog, entirely outside WebView2. The preview puts
//! destination and literal provider input in separate scrollable, read-only
//! EDIT controls; the note is never interpolated into a script or a caption.
//! Uses the ordinary Win32 multiline EDIT/IME, not key interception.
use crate::controller::owner_rule::modal::{Slot, WindowSeal};
use std::{cell::Cell, ffi::c_void};
thread_local! {static MODAL:Slot<Data>=const {Slot::new()};}
use windows::Win32::Foundation::HWND;

type Handle = *mut c_void;
type Proc = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;
#[link(name = "user32")]
extern "system" {
    fn DialogBoxIndirectParamW(
        instance: Handle,
        template: *const u32,
        parent: Handle,
        proc: Proc,
        param: isize,
    ) -> isize;
    fn GetParent(hwnd: Handle) -> Handle;
    fn SetWindowTextW(hwnd: Handle, text: *const u16) -> i32;
    fn SetDlgItemTextW(hwnd: Handle, id: i32, text: *const u16) -> i32;
    fn GetDlgItem(hwnd: Handle, id: i32) -> Handle;
    fn GetWindowTextLengthW(hwnd: Handle) -> i32;
    fn GetWindowTextW(hwnd: Handle, text: *mut u16, max: i32) -> i32;
    fn SetFocus(hwnd: Handle) -> Handle;
    fn SendMessageW(hwnd: Handle, msg: u32, wp: usize, lp: isize) -> isize;
    fn EndDialog(hwnd: Handle, result: isize) -> i32;
}
const INFO: i32 = 101;
const TEXT: i32 = 102;
const CANCEL: i32 = 2;
const OK: i32 = 1;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn crlf(s: &str) -> Vec<u16> {
    wide(&s.replace('\n', "\r\n"))
}
struct Data {
    title: Vec<u16>,
    intro: Vec<u16>,
    body: Vec<u16>,
    button: Vec<u16>,
    editing: bool,
    seal: WindowSeal,
    result: Cell<Option<String>>,
}

// DLGTEMPLATE (not extended): every DLGITEMTEMPLATE is DWORD-aligned.
// Keep storage DWORD-aligned too, including on Windows ARM64.
fn template(editing: bool) -> Vec<u32> {
    fn d(v: &mut Vec<u16>, n: u32) {
        v.push(n as u16);
        v.push((n >> 16) as u16);
    }
    fn ctrl(v: &mut Vec<u16>, style: u32, xy: [u16; 4], id: u16, class: u16, title: &str) {
        if v.len() % 2 != 0 {
            v.push(0)
        }
        d(v, style | 0x50000000);
        d(v, 0);
        v.extend_from_slice(&xy);
        v.push(id);
        v.extend_from_slice(&[0xffff, class]);
        v.extend(wide(title));
        v.push(0);
    }
    let mut v = Vec::new();
    // DS_MODALFRAME | DS_SETFONT | DS_CENTER | WS_POPUP | WS_CAPTION | WS_SYSMENU
    d(&mut v, 0x80c808c0);
    d(&mut v, 0);
    v.extend_from_slice(&[6, 0, 0, 302, 215, 0, 0, 0, 9]);
    v.extend(wide("Segoe UI"));
    // Destination/help remains legible via keyboard scrolling even for long paths.
    ctrl(&mut v, 0, [8, 5, 286, 10], 104, 0x82, "Project and action:");
    let multi = 0x00800000 | 0x00200000 | 0x00010000 | 0x0004 | 0x0040;
    ctrl(
        &mut v,
        multi | 0x0800,
        [8, 17, 286, 50],
        INFO as u16,
        0x81,
        "",
    );
    ctrl(
        &mut v,
        0,
        [8, 72, 286, 10],
        105,
        0x82,
        if editing {
            "Project rule:"
        } else {
            "Exact provider input:"
        },
    );
    ctrl(
        &mut v,
        multi | if editing { 0x1000 } else { 0x0800 },
        [8, 84, 286, 102],
        TEXT as u16,
        0x81,
        "",
    );
    ctrl(
        &mut v,
        0x00010000,
        [151, 192, 82, 16],
        OK as u16,
        0x80,
        "Confirm",
    );
    ctrl(
        &mut v,
        0x00010001,
        [238, 192, 56, 16],
        CANCEL as u16,
        0x80,
        "Cancel",
    );
    if v.len() % 2 != 0 {
        v.push(0)
    }
    v.chunks_exact(2)
        .map(|x| u32::from(x[0]) | (u32::from(x[1]) << 16))
        .collect()
}
unsafe fn rendered(hwnd: Handle, id: i32, expected: &[u16]) -> bool {
    let h = GetDlgItem(hwnd, id);
    if h.is_null() {
        return false;
    }
    let mut buf = vec![0u16; expected.len() + 1];
    let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
    n >= 0
        && n as usize + 1 == expected.len()
        && &buf[..n as usize] == &expected[..expected.len() - 1]
}
unsafe extern "system" fn dialog(hwnd: Handle, msg: u32, wp: usize, lp: isize) -> isize {
    let Some(d) = MODAL.with(Slot::current) else {
        return 0;
    };
    let h = hwnd as usize;
    if msg == 0x0082 {
        d.seal.destroy(h);
        return 0;
    } // WM_NCDESTROY
    if !matches!(msg, 0x0110 | 0x0111 | 0x0010) {
        return 0;
    }
    let owner = GetParent(hwnd) as usize;
    match msg {
        0x0110 => {
            // LPARAM is intentionally ignored. Only the active Rust lease and
            // the actual parent of this modal dialog can establish the binding.
            if !d.seal.bind(h, owner) {
                return 0;
            }
            let edit = GetDlgItem(hwnd, TEXT);
            if edit.is_null() {
                EndDialog(hwnd, 0);
                return 1;
            }
            SendMessageW(edit, 0x00c5, if d.editing { 4096 } else { 131072 }, 0);
            if SetWindowTextW(hwnd, d.title.as_ptr()) == 0
                || SetDlgItemTextW(hwnd, INFO, d.intro.as_ptr()) == 0
                || SetDlgItemTextW(hwnd, TEXT, d.body.as_ptr()) == 0
                || SetDlgItemTextW(hwnd, OK, d.button.as_ptr()) == 0
                || !rendered(hwnd, TEXT, &d.body)
                || !rendered(hwnd, INFO, &d.intro)
                || !d.seal.ready(h, GetParent(hwnd) as usize)
            {
                EndDialog(hwnd, 0);
                return 1;
            }
            SetFocus(if d.editing {
                edit
            } else {
                GetDlgItem(hwnd, CANCEL)
            });
            0
        }
        0x0010 | 0x0111 if msg == 0x0010 || wp == CANCEL as usize => {
            if d.seal.finish(h, owner) {
                EndDialog(hwnd, 0);
            }
            1
        }
        0x0111 if wp == OK as usize && lp != 0 && lp as Handle == GetDlgItem(hwnd, OK) => {
            // BN_CLICKED must come from this dialog's actual positive button.
            // Seal first: readback may pump messages. A positive return from
            // the OS alone is insufficient to authorize sending.
            if !d.seal.finish(h, owner) {
                return 0;
            }
            if !rendered(hwnd, INFO, &d.intro) || (!d.editing && !rendered(hwnd, TEXT, &d.body)) {
                EndDialog(hwnd, -2);
                return 1;
            }
            let text = if d.editing {
                let edit = GetDlgItem(hwnd, TEXT);
                let n = GetWindowTextLengthW(edit);
                if !(1..=4096).contains(&n) {
                    EndDialog(hwnd, -2);
                    return 1;
                }
                let mut buf = vec![0u16; n as usize + 1];
                if GetWindowTextW(edit, buf.as_mut_ptr(), n + 1) != n {
                    EndDialog(hwnd, -2);
                    return 1;
                }
                let Ok(body) = String::from_utf16(&buf[..n as usize]) else {
                    EndDialog(hwnd, -2);
                    return 1;
                };
                body.replace("\r\n", "\n")
            } else {
                String::new()
            };
            if GetParent(hwnd) as usize != owner {
                EndDialog(hwnd, -2);
                return 1;
            }
            d.result.set(Some(text));
            EndDialog(hwnd, 1);
            1
        }
        _ => 0,
    }
}
pub enum Answer {
    Cancel,
    Invalid,
    Confirm(String),
}
pub fn show(
    parent: HWND,
    title: &str,
    intro: &str,
    text: &str,
    button: &str,
    editing: bool,
) -> Answer {
    let layout = template(editing);
    MODAL.with(|slot| {
        let Some(lease) = slot.enter(Data {
            seal: WindowSeal::new(parent.0 as usize),
            title: wide(title),
            intro: crlf(intro),
            body: crlf(text),
            button: wide(button),
            editing,
            result: Cell::new(None),
        }) else {
            return Answer::Invalid;
        };
        // SAFETY: the aligned template lives through the synchronous modal
        // call. Data stays in Rust's thread-local Rc; no state crosses FFI.
        let r = unsafe {
            DialogBoxIndirectParamW(std::ptr::null_mut(), layout.as_ptr(), parent.0, dialog, 0)
        };
        match (r, lease.current.result.take()) {
            (1, Some(value)) => Answer::Confirm(value),
            (0, _) => Answer::Cancel,
            _ => Answer::Invalid,
        }
    })
}
