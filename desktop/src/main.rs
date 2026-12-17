//! The WebView never receives a bearer token. Static assets and requests are
//! resolved in the app process; no service listener or child needs managing.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod appearance;
#[cfg(any(windows, test))]
mod controller;
#[cfg(any(windows, test))]
mod local;
#[cfg(windows)]
mod shell;

#[cfg(windows)]
fn main() {
    if shell::run().is_err() {
        shell::startup_error();
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "Dreaming desktop requires Windows and WebView2. Use the browser client on this host."
    );
    std::process::exit(2);
}
