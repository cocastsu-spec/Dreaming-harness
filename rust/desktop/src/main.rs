//! Tauri is a confined client of the same authenticated HTTP service as the web UI.
//! The port is public configuration. Credentials never belong in argv or a URL.
use std::num::NonZeroU16;

fn parse_port(mut args: impl Iterator<Item = String>) -> Result<NonZeroU16, &'static str> {
    let message = "Usage: dreaming-desktop <local Dreaming service port>";
    let value = args.next().ok_or(message)?;
    if args.next().is_some() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(message);
    }
    value.parse().map_err(|_| message)
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use tauri::{webview::NewWindowResponse, Url, WebviewUrl, WebviewWindowBuilder};
    let port = parse_port(std::env::args().skip(1))?;
    let home = Url::parse(&format!("http://127.0.0.1:{port}/"))?;
    tauri::Builder::default()
        .setup(move |app| {
            let allowed = home.clone();
            WebviewWindowBuilder::new(app, "dreaming", WebviewUrl::External(home.clone()))
                .title("Dreaming")
                .inner_size(1280.0, 840.0)
                .min_inner_size(480.0, 450.0)
                .incognito(true)
                .on_navigation(move |url| url == &allowed)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_download(|_, _| false)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    let _ = parse_port(std::env::args().skip(1));
    eprintln!(
        "Dreaming desktop requires Windows and WebView2. Use the browser client on this host."
    );
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_one_explicit_loopback_port_not_a_url_or_credential() {
        assert_eq!(
            parse_port(["65535".into()].into_iter()).unwrap().get(),
            65535
        );
        for value in [
            "0",
            "65536",
            "+12",
            "443/path",
            "https://example.org",
            "80?token=demo",
            "",
        ] {
            assert!(parse_port([value.into()].into_iter()).is_err());
        }
        assert!(parse_port(["443".into(), "extra".into()].into_iter()).is_err());
        assert!(parse_port(std::iter::empty()).is_err());
    }
}
