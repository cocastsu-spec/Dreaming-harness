# Dreaming for Windows

With Microsoft Edge WebView2 Runtime installed, extract the **entire** trusted build into a private folder and double-click **Dreaming.exe**. Keep any supplied WebView2Loader.dll beside it. No terminal, server setup, port, pairing code or browser sign-in is needed. This is a portable app, not an installer.

- The first window opens a local workspace. For a provider-free planning check, choose **New mission** (Alt+N), select **Local planning**, enter an objective and press **Ctrl+Enter**. Wait for **Planning** before using **Stop mission**.
- Choose **Project → Open project folder…** (**Ctrl+O**) to switch to a trusted local folder. The switch discards unsaved drafts after confirmation. A Git project with a commit is needed for linked worktrees; opening the folder does not initialize Git.
- Close the app and reopen it. The last successfully opened project and its saved missions return when the same physical folder is still at the saved path. No pairing code is needed. **Project → Local workspace** returns to the first workspace. If the saved folder is missing or replaced, restore the original folder at its saved path and select **Try again**, or choose a different trusted folder. Dreaming will not reopen the old history against a replacement at the same path. If another copy holds the data, close it first.
- After upgrading from a version that saved only a folder path, use **Project → Open project folder…** (or **Local workspace** for the built-in folder) and confirm the one-time native warning only if you know this is the original folder. Cancel leaves the old preference and database unchanged. This is a folder identity confirmation, not a login, token, or routine pairing step. A malformed saved preference is not treated as a legacy path; restore a known-good private backup instead of guessing.
- Local planning is not model execution. Browser pairing, remote access and provider authorization are separate. No public URL is created.

## One project rule for one new Direct chat (Windows desktop)

Open a trusted project folder, then choose **Project → Project rule → View or edit project rule…**. Write a private rule (up to 2,048 UTF-8 bytes) and select **Save rule**. Saving is local; normal **Send** never uses this note.

1. Start a **new**, read-only Direct chat. Select a configured local Codex or Claude Code provider, a specific model (not the CLI default), and optional reasoning. Type your request and finish any IME composition. Existing chats, profiles, workspace edits and Cockpit are intentionally excluded.
2. Choose **Project → Project rule → Preview rule with current Direct draft…**. The native window shows the project, provider, model, reasoning and complete provider input. **Cancel** sends nothing. **Send once** starts a separate fresh Direct chat. An admission message is not a provider reply; check **Chats** for the result. Your original draft is left unchanged.
3. To stop future use, choose **Enable or disable project rule…** or **Forget project rule…**. This cannot recall an already admitted turn. A stale preview, changed project or disabled rule requires a new preview. If admission is uncertain, check Chats before retrying.

## Direct coding without a Mission

1. Configure a trusted, signed-in native Codex CLI outside the project, using the [supported policy](../crates/providers/README.md). Choose **Providers → Choose Codex executable…** in the open project, or set `DREAMING_CODEX_BIN` to its absolute executable path before launching Dreaming. A configured executable is not proof of an authenticated model.
2. Open a trusted project with **Ctrl+O**, then choose **Project → Allow project edits…**. Confirm the exact folder in the native dialog. The built-in private workspace cannot receive this grant. No browser or web request can enable it.
3. Start a direct Codex conversation with workspace edits selected. You can use a saved workspace Engineer profile instead of separate model/effort overrides. Required skills must be present and match the pinned digest. Start a new chat to change modes or profiles.
4. Review output and file changes before committing. To revoke access, finish or interrupt active turns, then choose **Project → Disable project edits**. Switching projects or reopening the service also clears edit access. Reconfirm before continuing a saved editing chat.

The grant permits editing, creating and deleting project files and running local commands under the provider's workspace sandbox. It **does not isolate reads to the project**: files accessible to your account may be read and their contents may be sent to the provider. Use a dedicated, trusted workspace. Command network access and requests for higher sandbox privileges are denied. No write grant is supplied to browser preview, Claude, Cockpit, Supervisor or peer exchanges through this flow.

## Which folder does chat use?

Direct chat uses the folder open in the desktop app. A direct workspace profile
must use **Current project · direct desktop chat**, not a named worktree.
Changing a profile choice never switches the open folder or grants access.

**New profile worktree…** → **Create worktree** creates a separate Git checkout under Dreaming’s
private storage. You cannot open that checkout with **Ctrl+O**. To code
directly in a different checkout, save your work first, then use **Ctrl+O**
to open a trusted project folder outside the app’s storage. Review the new
folder and authorize it separately. A mission role’s isolated worktree is
another, separate option.

## Return to a folder during this session

After opening an external folder with **Ctrl+O**, use **Project → Recent projects** to return to one of the last five folders you opened in this window. The list shows folder names only. Check the full path at the confirmation, especially if two projects share a name. A switch discards unsent text and ends the old edit and local status permissions. Cancel to copy a draft first. For a moved or replaced saved folder, restore the original object at the saved path or choose a different trusted folder with **Ctrl+O**. A recent shortcut cannot migrate an older path-only preference.

**Clear recent list** forgets these shortcuts only. Closing Dreaming also forgets them. Neither action deletes projects, saved conversations or the last-project preference. The browser has no access to this list.

## Check local changes without granting project edits

1. Use **Ctrl+O** to open a trusted folder with its own ordinary Git checkout. Choose **Project → Allow local status…** and confirm the exact folder. This does not enable an agent, sign in to a provider, grant edits or start a scan.
2. In direct chat, choose **Check Git changes** when the workspace is idle. Compare the staged and unstaged columns with the provider report. Git reads local data, but this view returns only selected relative names, status and the count withheld. It does not prove who made changes. To see which statuses changed, click **Check Git changes** again without leaving that report. **Since last check** compares listed names and the two status columns, never file contents. A file can change again while still marked Modified. “No longer listed” does not mean deleted. There is no comparison across missing entries, a different branch or tip, a replaced checkout, revoked access or a retired view. This is not a live watcher.
3. Choose **Project → Disable local status** to revoke only this access. Editing permission is separate. Switching folders, replacing the service or restarting clears both.

The private built-in workspace and paired browsers cannot request this feature. Missing Git, unsupported layouts (including linked worktrees), racing changes or inspection limits can prevent a result. An unavailable result is **not** a clean checkout.

## Choose a native provider for one project

Use **Providers → Choose Codex executable…** or **Choose Claude Code executable…**. Select a trusted installed CLI on a local drive, not a script, shortcut, file in the current project, or file inside Dreaming data. Inspect both the full program path and target project in the confirmation. This is a native menu only. The browser cannot select an executable and never receives the choice's path. Choosing a CLI does not run it, sign in, grant edit access or prove model availability.

Finish active chats, resolve pending requests, close editors and stop active native Missions before changing the selection. Confirmation reconnects the selected project and clears local status and editing permissions. It applies to future work, including continuations of existing conversations. The independent **Disable … for this project** command clears that slot and prevents an environment fallback. Other projects retain their own settings. When no choice has ever been saved in a project, the existing environment settings still apply.

**Unsent text:** The native dialog warns if it finds a draft. Cancel and copy anything important before continuing. During a provider change, Dreaming can hold up to 64 ordinary chat drafts (1 MiB total UTF-8) in this window only. It doesn't send or store them. Reconnection has to confirm the same project, workspace revision and matching conversation turn. A failed check, lost access, project switch or app restart can lose that text.

Open **Unsent draft · Review before using** in the original chat. Check the recipient, model and access again. **Insert into empty composer** puts text in the editor; it doesn't send, restore a grant or overwrite newer text. On a failed or interrupted turn this editor is unsent-only. Review before choosing **Copy to new chat**. If multiple drafts were held, review each in its own chat before changing provider again.

The private desktop root stores a per-project provider file containing paths, file details and digest, not a token. Selection computes a SHA-256 digest on a worker. On reopen, the cheap availability indicator checks file details only. The first use by the new service verifies the saved bytes before starting the CLI; later use checks for ordinary file drift. Reselect a trusted updated executable after an upgrade. These checks do not authenticate a publisher, protect against a compromised OS account or prevent malicious local races. Only trust installations you control.

## Build from source

Use Windows with [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) including MSVC C++ Build Tools, a Windows SDK, WebView2 and Rust stable MSVC. In a fresh, trusted checkout follow the first [Windows build block](../README.md#windows) to generate the UI assets. Do not start the separate browser server. Then run from the repository root:

```powershell
cargo test --locked --manifest-path .\desktop\Cargo.toml
if ($LASTEXITCODE) { throw 'Desktop tests failed' }
cargo build --locked --release --manifest-path .\desktop\Cargo.toml --bin Dreaming --features tauri/custom-protocol
if ($LASTEXITCODE) { throw 'Desktop build failed' }
```

With default Cargo paths, open `desktop\target\release\Dreaming.exe`. Never point a build at untrusted or stale UI output: the executable embeds the five files from `ui/dist` and the project icon. Rebuild the UI before each desktop build. The desktop workspace has a separate lockfile. The build is unsigned unless a distributor signs it independently.

## Storage and trust boundary

The local shell owns the embedded Rust service. The private root is normally `%LOCALAPPDATA%\dev.dreaming.slp\Desktop`. It holds a process lease, the default Workspace folder, an atomically replaced private versioned last-project record and a separate SQLite store per canonical project path. The record binds the exact canonical spelling to a separate native filesystem identity (volume, complete file ID and birth time on Windows). The app does not display that binding or use it as a login credential. The guard checks the saved last selection before reopening its database; ordinary same-spelling replacement fails closed. It is not a general identity registry for every previously visited Store after switching away, and it does not make path operations atomic against hostile OS-level races. Unsupported filesystem identity checks fail closed. It never reads an old browser or T3 database automatically. Do not share this directory. Close Dreaming before backing it up. No model or shell permission follows from opening a folder.

New project stores are in `Stores/<64 hex digits>`, without the `sha256:` prefix of the project ID. Existing Unix test stores with a prefixed name reopen in place. If both names exist, Dreaming refuses to guess which database to use. When backing up, include the optional `skills` folder. Only pinned `<64 hex digits>.md` skill files belong there; unrelated entries, links and reparse points can prevent reopening.

The shell only accepts a single app-owned WebView label and one local document. On Windows, Wry maps the private protocol to the virtual origin `https://dreaming.localhost` **inside the WebView**. There is no DNS service to visit, server port or background daemon. The native adapter dispatches allowed assets and requests directly to the in-process router. It does not register a login endpoint, an event stream or a general-purpose renderer command. The native menu owns project selection.

The request marker and origin are not credentials. The shell holds the private session, rotates it before expiry under a shared lock and attaches it internally only to an admitted API request. The normal authorization guard and project/revision checks still run. The UI never receives the session or replays writes to recover. Closing the process ends the grant; reopening creates a new one. Browser mode keeps its own one-use code and authenticated event stream.

## Recovery

A failed service is retired in the app process. A trusted workspace read can reopen only the same pinned project and database, with an unchanged valid saved preference. The native renderer retries interrupted reads after 300 ms and 1 s, then stops. If a command reply is lost, it performs one read to reconcile the visible state, never replays the write, and leaves the action unconfirmed. Access denials are not retried. An unavailable folder requires an explicit retry or project selection. A full process exit requires reopening Dreaming.

## Validation boundary

A Windows release check must exercise the actual executable on a Windows machine: first launch, start and stop, folder selection including Unicode, close and reopen, expiry, unavailable-project retry, duplicate launch and exit. Record the Windows build and WebView2 version. Linux controller tests, Chromium tests and a linked Windows binary are not evidence of a Windows/WebView2 run.

### Reopen a recent conversation

From **New chat**, **Reopen last chat** opens the most recently sent direct conversation in this project when its last turn completed, its CLI is still available and the private host can identify its saved session. This is a history shortcut, not a provider login check, resend or restored editing grant. If a draft is already open in New chat, it stays there when you return. No unsent draft is saved across an app restart. Other conversations stay in the chat list. There is no separate recent-item file or browser storage.

### Pin a reviewed Markdown skill

1. Open the intended project. Read the file yourself first: a skill contains instructions that can affect how a provider uses the permissions you already gave it. Keep secrets out of it.
2. Choose **Project → Install Markdown skill…**. Use a non-empty local UTF-8 `.md` file up to 64 KiB, outside Dreaming data. Check the project, source and digest in the native confirmation. Linked paths are not supported. A changed source requires another confirmation. Installing an identical file again does not overwrite it.
3. In **Profiles**, create or edit a profile. Press **Installed skills**, select the matching digest and choose **Add to profile**. Adjust the ID and version, check the required flag and **save**. If more than 256 files are installed, use **+ Skill** and enter the full digest from the native confirmation. Browser preview keeps manual pins, not the desktop list or installer.

Installing makes a private project copy; it neither creates permissions nor dispatches a request. It can satisfy an existing pin, even an optional one. Using a profile with that digest can send the skill body to its provider. A changed file has a different digest: install it separately and explicitly update the profile. Changing or deleting the original does not edit the installed copy.
