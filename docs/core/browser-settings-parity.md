# Device settings and shortcut discoverability

In an authenticated workspace, choose **Settings** in the sidebar, or
**Project actions → Settings**. On a narrow window, open the project list
first. The same controls work by mouse and keyboard.

| Surface | Implemented behavior | Deliberate boundary |
| --- | --- | --- |
| Appearance | System / Light / Dark; System / Reduce motion; Standard / Large chat text; Reset appearance. These preferences take effect immediately. The OS can always reduce motion or force system colors. | No custom stylesheet, theme imports, or provider/site-wide settings. |
| Keyboard shortcuts | Search bindings by words or keys. Under **Customize Quick switch**, choose its default Ctrl/Cmd+K, unmodified F8 (focused workspace controls only), or Off. Reset shortcut is separate from Reset appearance. | Only this one command has presets. No keyboard capture, arbitrary bindings, native menu changes or system-wide registration. The clickable launcher and Esc remain available. |
| Persistence | Browser storage holds only enumerated device preferences. Older theme and motion files keep both settings and use Standard chat text. The private Windows adapter stores the same typed fields while retaining its incognito WebView. | Nothing is sent to the paired Rust server from browser Settings. No account, token, workspace identity, draft, skill, or permission is stored by this feature. |

Folder picking, trust and CLI selection remain in the Windows native Project
and Providers menus. Closing Settings never calls a workspace command.

## Design precedents

- [T3 Code appearance at bc0f04da](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/docs/user/appearance.md):
  device-local appearance and context-preserving UI settings. Its
  [typography settings](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/components/settings/TypographySettings.tsx)
  separate interface and message-related text controls. The related
  [T3 Code keybinding guide](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/docs/user/keybindings.md)
  informed putting precise focus context beside each binding. T3 uses
  environment-scoped key rules with conditions, unassign and reset; Dreaming
  keeps this increment device-local and exposes fixed safe choices only.
- [Orca Settings at 6b23e1c8](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/docs/site/content/docs/settings.mdx):
  grouped, searchable settings. The
  [Orca appearance pane](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/src/renderer/src/components/settings/appearance/AppearancePane.tsx)
  distinguishes platform and host; Dreaming displays only shortcuts for the
  current surface. Orca's
  [chat appearance settings](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/src/shared/native-chat/settings/native-chat-appearance-settings.ts)
  give chat text its own bounded default and separate it from code size.
  Dreaming keeps its current 15 px prose when Standard is chosen and offers
  18 px Large without scaling the composer, labels, diffs or actions.
  The [Orca keymap loader](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/src/main/keybindings/keybinding-file.ts)
  applies conflict-checked overrides for registered actions; no general rule
  editor or arbitrary custom command dispatch is added here.

These are behavior/design references. No donor source, assets, or dependencies
are copied into Dreaming. Larger parity gaps remain: arbitrary shortcut remapping and
conflict detection, settings search across other categories, font family and
zoom controls, density and customizable palettes, and usage/status layout.
Those should not be confused with this device-settings increment.

## Verification

`ui/tests/appearance_settings.py`, `ui/tests/chat_text_size.py`, `ui/tests/shortcut_settings.py`, and `ui/tests/shortcut_binding.py`
use a real paired Rust server and WASM build via Chromium; all interactions are
ordinary UI clicks and keystrokes. The desktop controller test
`private_preferences_persist_without_starting_a_workspace`
restarts the controller, confirms typed round trips, and checks request
denials outside its private view. Native Windows launch, WebView2 origin
translation, and the native picker are a separate platform gate, not proved by
Linux Chromium or controller tests.
