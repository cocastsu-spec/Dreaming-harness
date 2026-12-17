# Workspace navigation

The project sidebar groups the actual **New chat** and **New mission**
actions under **Create**, and links **Quick switch** and **Project actions**
under **Navigate**. Chats and Missions are now labeled separately even in an
empty project. Pinned and archived Direct chats keep their existing places.
On a narrow window, use the project-list button for the complete sidebar.
The compact toolbar retains a pointer target for Quick switch.

- **Quick switch** still uses the configured Default, F8 or Off preset.
  No new global shortcut, browser permission, or change to text-composition behavior.
  The side button stays available even when the hotkey is Off.
- A chat or a Mission opens through the same scoped selection. Switching
  does not send, start, queue, restore permissions, or persist a draft.
  It preserves the existing unsent draft and selection behavior.
- **Project actions** still owns Worktrees and the other existing
  destinations; Project Knowledge is only on the private desktop.
  Settings and Profiles remain distinct. No additional file or native route.
- Native menus still control trusted folder and provider selection.
  Launcher and document labels don't imply an authorization or availability.

The targeted `ui/tests/workspace_shell.py` uses a disposable local pairing,
the controlled provider fixture, and the real Chromium/Rust/WASM build. It
checks the visible destinations, stable mixed rail, exact draft restoration
and compact pointer/focus paths. Media-query and CSS-zoom tests are not
native Windows rendering or latency measurements.
