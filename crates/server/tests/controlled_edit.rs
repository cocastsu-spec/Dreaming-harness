//! Linux-only, real disposable edits via a controlled protocol actor.
//! Does not run a native model or start a Tauri window.
#[cfg(target_os = "linux")]
#[path = "controlled_edit/host.rs"]
mod host;

#[cfg(target_os = "linux")]
fn main() {
    host::run();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("NOT_RUN controlled_edit: Linux with /usr/bin/python3 and /usr/bin/git required.");
}
