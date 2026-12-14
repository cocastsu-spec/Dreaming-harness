# Dreaming Windows WebView client

This is an **unbundled Windows Tauri 2 client**, not an installer or an
Electron replacement in the default build. It opens the same Rust service
and WASM UI as the browser. One server owns the data and project; the
desktop never opens the database. No shell, filesystem or arbitrary IPC
permissions are registered. Only a numeric loopback port is accepted.
The server remains independently managed when the client closes.

## Build on Windows

Install Visual Studio C++ Build Tools with a Windows SDK, WebView2 Runtime
and stable Rust MSVC as described by
[Tauri](https://v2.tauri.app/start/prerequisites/). Use a trusted checkout
with both Cargo lockfiles. From the repository root in Developer PowerShell:

```powershell
rustup target add wasm32-unknown-unknown
cargo install --locked --version 0.2.130 wasm-bindgen-cli
cargo build --locked --release --manifest-path rust/Cargo.toml -p dreaming-server
cargo build --locked --release --manifest-path rust/Cargo.toml -p dreaming-web --target wasm32-unknown-unknown
wasm-bindgen rust/target/wasm32-unknown-unknown/release/dreaming_web.wasm --target web --no-typescript --remove-name-section --out-dir rust/ui/dist
Copy-Item rust/ui/index.html,rust/ui/boot.js -Destination rust/ui/dist/
$Styles = 'app','navigation','conversations','settings' | ForEach-Object {
  Get-Content -LiteralPath "rust/ui/$_.css" -Raw -Encoding UTF8 -ErrorAction Stop
}
[IO.File]::WriteAllText((Join-Path (Resolve-Path rust/ui/dist).Path 'app.css'), ($Styles -join ''), [Text.UTF8Encoding]::new($false))
cargo test --locked --manifest-path rust/desktop/Cargo.toml
cargo build --locked --release --manifest-path rust/desktop/Cargo.toml
```

These are default Cargo output paths. Adjust them if CARGO_TARGET_DIR is
set. The independent desktop workspace avoids linking WebView dependencies
into the server or WASM. The app icon is the existing
`assets/dreaming-slp/dreaming-slp.ico`.

## Local launch and smoke

In a private terminal, not a CI job, supply a fresh data root and a test
project. Keep both outside the checkout, separate from each other and
from all T3/live state. Use the trusted built UI directory.

```powershell
$Root = Join-Path $env:TEMP ("Dreaming-" + [guid]::NewGuid())
$Project = Join-Path $Root "Sample project β"
New-Item -Type Directory -Path $Project -Force | Out-Null
git init -q "$Project"
& .\rust\target\release\dreaming-server.exe (Join-Path $Root "Private") "$Project" (Resolve-Path .\rust\ui\dist).Path
```

The service displays its ephemeral URL and single-use pairing code. Keep
the terminal private: do not record its output, pass the code as an argument
or paste it into chat. In another terminal from the same checkout:

```powershell
$Port = Read-Host "Enter only the port printed by your Dreaming server"
& .\rust\desktop\target\release\dreaming-desktop.exe $Port
```

Verify the address came from your own service. Use the pairing code only
in the Connect form. Check the test project name, Profiles, Ctrl+K, Alt+N,
start a local planning mission and stop it. Check the status remains stopped
after restarting the server against the same data and reconnecting with a
fresh code. Close the client, stop your server with Ctrl+C in its terminal
and verify it exited. The WebView uses an ephemeral session; pair a single
client per startup. Reopening a closed session may require a new server
launch and a new code. Do not run the browser and WebView simultaneously
with the same code.

## Evidence boundary

Capture the commit, rustc and SDK versions, WebView2 runtime, build output
and test verdict on Windows. A compile check on Linux targeting Windows
does not test the Windows linker, executable startup, input, WebView2,
process cleanup or interactions with native providers. Browser results
are separate evidence. No public remote access is enabled by this shell.
