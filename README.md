# Dreaming Harness

[Tiếng Việt](README.vi.md) · [Windows](#windows) · [Linux](#linux) · [First run](#connect) · [Desktop app](desktop/README.md)

Dreaming is a Rust coding workspace with a Rust/WebAssembly interface. Use **New chat** (Alt+C) to work directly with a configured Codex or Claude Code CLI, without a Mission or SLP. **New mission** (Alt+N) is a separate workflow. Its **Local planning** option saves an objective without calling a model.

### First steps in the Windows app

1. Open **Dreaming.exe** and press **Ctrl+O** to choose a trusted project. The desktop embeds its own service. Skip the browser pairing steps below.
2. **No provider yet?** In an ordinary Git checkout, choose **Project → Allow local status…**. Confirm the folder, choose **New chat**, then **Check Git changes**. This is an explicit local read. It grants no editing access. [Limits and revocation](desktop/README.md#check-local-changes-without-granting-project-edits).
3. **Want to chat?** Sign in to your CLI separately. Use **Providers** to choose a trusted executable outside the project. In **New chat**, check the recipient before sending. **Local models** queries the configured Codex CLI. A listing does not guarantee access or quota.
4. **Want Codex to edit?** Read the [permission boundary](docs/core/a3-direct.md#read-edit-and-decide) first. Only the desktop can grant workspace edits. An editing turn can run commands and modify or delete files without per-command approval. Use a test checkout, then compare the actual Git changes and test results with the reported diff.

Windows/WebView2 execution and live-model coding remain separate qualification steps. A cross-built executable, a connected CLI and a completed turn are not evidence that your code passes its tests.

This is an unofficial project derived from T3 Code. It is not affiliated with, endorsed by or maintained by T3 Tools, Inc.

## Get the source

Install [Git](https://git-scm.com/downloads/) and stable [Rust with rustup](https://rustup.rs/). The build needs no JavaScript package manager. Start in a private directory. The commands below use Cargo’s default target directory and build both components from the same revision. Stop on any error.

**Choose one source path.** For the `main` baseline, use the clone below. If you need the pinned Rust WIP, **skip this clone** and follow **Optional: build the pinned Rust WIP from source** in the Windows section.

```sh
git clone --depth 1 --branch main https://github.com/cocastsu-spec/Dreaming-harness.git
cd Dreaming-harness
```

## Windows

**Using a Windows build?** Extract the whole folder, keep any supplied DLL beside **Dreaming.exe**, and double-click it. WebView2 is required. No terminal or code is needed. Choose **Project → Open project folder…** to change folders. On restart Dreaming reopens the last project. See the [desktop guide](desktop/README.md).

Use **Developer PowerShell** with the [MSVC C++ build tools](https://learn.microsoft.com/en-us/windows/dev-environment/rust/setup), the Windows SDK and the stable MSVC Rust toolchain. Browser mode needs **no WSL** and does not build Tauri. These are source build instructions, not evidence of a Windows or WebView2 test.

### Optional: build the pinned Rust WIP from source

The clone above follows the `main` baseline. To build the exact Rust WIP below instead, run this in Developer PowerShell from a private parent directory where `Dreaming-harness-rust-wip` does not exist. The new clone keeps enough history to verify the pin even if the branch has advanced. Do not run these steps in an existing checkout.

```powershell
git clone --no-checkout --single-branch --branch rust-wip https://github.com/cocastsu-spec/Dreaming-harness.git Dreaming-harness-rust-wip
if ($LASTEXITCODE -ne 0) { throw 'Clone failed' }

$Repo = 'Dreaming-harness-rust-wip'
$Pin = '8ea86cd059ca21982e0219f5184500ebe156ca24'
$Branch = git -C $Repo branch --show-current
if ($LASTEXITCODE -ne 0 -or $Branch -ne 'rust-wip') { throw 'Wrong source branch' }
git -C $Repo merge-base --is-ancestor $Pin refs/remotes/origin/rust-wip
if ($LASTEXITCODE -ne 0) { throw 'Pin not reachable from origin/rust-wip' }

git -C $Repo switch --detach $Pin
if ($LASTEXITCODE -ne 0) { throw 'Checkout failed' }
$Commit = git -C $Repo rev-parse --verify HEAD
if ($LASTEXITCODE -ne 0 -or $Commit -ne $Pin) { throw 'Wrong HEAD' }
Set-Location -LiteralPath $Repo
```

The pinned commit is a reproducible source snapshot, not the latest Rust WIP. The branch check runs before pinning. A detached HEAD is expected afterward; it keeps the build at this commit instead of the moving branch tip. Continue with the build steps below only after both checks pass. This pins source only: a successful build here is not a qualified Windows/WebView2 run or a verified Windows release package.

```powershell
$ErrorActionPreference = 'Stop'
rustup target add wasm32-unknown-unknown
if ($LASTEXITCODE) { throw 'rustup failed' }
cargo install --locked --version '=0.2.130' wasm-bindgen-cli
if ($LASTEXITCODE) { throw 'wasm-bindgen-cli install failed' }
cargo build --locked --release --manifest-path .\Cargo.toml -p dreaming-server
if ($LASTEXITCODE) { throw 'Server build failed' }
cargo build --locked --release --manifest-path .\Cargo.toml -p dreaming-web --target wasm32-unknown-unknown
if ($LASTEXITCODE) { throw 'UI build failed' }
wasm-bindgen .\target\wasm32-unknown-unknown\release\dreaming_web.wasm --target web --no-typescript --remove-name-section --out-dir .\ui\dist
if ($LASTEXITCODE) { throw 'WASM binding failed' }
Copy-Item .\ui\index.html,.\ui\boot.js -Destination .\ui\dist\
$Styles = 'app','navigation','conversations','settings' | ForEach-Object {
  Get-Content -LiteralPath ".\ui\$_.css" -Raw -Encoding UTF8
}
[IO.File]::WriteAllText((Join-Path (Resolve-Path .\ui\dist).Path 'app.css'), ($Styles -join ''), [Text.UTF8Encoding]::new($false))
```

**Desktop:** continue with the [desktop build](desktop/README.md#build-from-source) and skip the remaining browser steps.

**Browser only:** start the server in this terminal with a fresh demo project, then [connect](#connect).

```powershell
$Demo = Join-Path $env:LOCALAPPDATA ("Dreaming-demo-" + [guid]::NewGuid())
$Project = Join-Path $Demo 'Sample project'
New-Item -ItemType Directory -Path $Project -Force | Out-Null
git init -q "$Project"
if ($LASTEXITCODE) { throw 'Git init failed' }
git -C "$Project" -c user.name="Local test" -c user.email="test@example.invalid" commit -q --allow-empty -m "Start demo"
if ($LASTEXITCODE) { throw 'Demo commit failed' }
& .\target\release\dreaming-server.exe (Join-Path $Demo 'Private') "$Project" (Resolve-Path .\ui\dist).Path
```

## Linux

Use a shell with a C compiler and linker for bundled SQLite. Run from the checkout root.

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked --version '=0.2.130' wasm-bindgen-cli
cargo build --locked --release --manifest-path Cargo.toml -p dreaming-server
sh ui/build.sh
```

Start the server with a fresh demo project:

```sh
demo="$(mktemp -d "$HOME/.dreaming-demo.XXXXXXXX")" &&
git init -q "$demo/Sample project" &&
git -C "$demo/Sample project" -c user.name="Local test" -c user.email="test@example.invalid" commit -q --allow-empty -m "Start demo" &&
./target/release/dreaming-server "$demo/Private" "$demo/Sample project" "$PWD/ui/dist"
```

## Connect

1. Keep the server terminal private and open the printed `url` on the **same computer**. It points to `127.0.0.1` on a temporary port. Do not open `ui/dist/index.html` directly.
2. Within ten minutes, paste the printed `token` into **Pairing code** and choose **Connect**. The code works once. Never put it in a URL, screenshot, log or chat.
3. Choose **New mission**, then **Local planning**, enter an objective and press **Ctrl+Enter**. Wait for **Planning**, then choose **Stop mission**. Use **Ctrl+K** to reopen it or **Alt+N** to start a new draft.

The demo includes one empty Git commit so you can try worktree creation. The sample identity applies only to that commit. **Create worktree** immediately creates a branch and checkout; canceling profile edits does not undo it. An empty Cockpit catalog does not supply model choices. You can still use **Local models** with a configured Codex CLI.

Stop the server with **Ctrl+C**. To keep history, repeat **only the last launch command** in the same shell and pair again. For your own project, pass an absolute, dedicated data path, the absolute project directory and the trusted UI directory, in that order. Keep data outside the project and separate from any existing application data. The host does not expose a public URL.

## Development and attribution

[Cargo.toml](Cargo.toml) is the service and UI workspace. Run `cargo test --locked --manifest-path Cargo.toml` for its Rust tests. The optional Windows client uses a [separate manifest](desktop/Cargo.toml) and requires WebView2. See [browser checks](ui/README.md), [the local host](crates/server/README.md) and [migration history](MIGRATION.md).

Based on the T3 Code source at `ec6317f6c4c02d7ec77585dac1cae1b098fcc62a`. Copyright (c) 2026 T3 Tools Inc. See [MIT license](LICENSE) and [trademark policy](TRADEMARK.md).
