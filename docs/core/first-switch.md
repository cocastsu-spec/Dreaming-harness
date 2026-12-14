# The first Ctrl+K

An owner starting from zero conversations should not need to create a Mission
just to find a way into chat. Ctrl+K (Cmd+K) opens **Actions** when the project
has no visible chat or Mission and the current readback permits it.

- **New chat** focuses the direct composer. It never starts a turn or treats
  the search as a prompt. Reopening it keeps the selected model and draft.
- **Project profiles** opens the existing inspector with profile-detail access.
- **New mission** opens a blank objective only with current Start eligibility.
  It is optional, and never an implicit consequence of using a profile.

An unsaved objective or supervisor question, stale or mismatched workspace,
or pending command disables this shortcut list. The waiting-for-approval
picker never offers these actions. When another tab creates the first chat,
the old selection is retired. Choose a real result before pressing Enter.
Once there is history, ordinary title and status matching continues.

## Why change the empty state?

The [T3 release](https://github.com/pingdotgg/t3code/releases/tag/v0.1.13)
at `bc0f04da94f64b5e487c598761a43b4cf06b2ac9` had a useful keyboard palette
even without a computer connected. On the same zero-history query, the
Dreaming browser at `b2dc3817` showed “Missions / No missions yet” even in chat.
Typing “project” still offered no navigation. The contrast motivated real
project-local actions, not placeholders for unavailable T3 features.

The reference was the hosted-static client of the official Linux x64 CLI
archive (SHA-256 `64e0f8446d3f618b157d4e5a0a6808ab3c8bf1a1b3e44eab3100e554be05e5d7`).
Only archived web assets were served from memory in an offline Chromium
context. No native T3 executable, account, API fixture or provider. Dreaming
used a real paired disposable Git project. Compared 1280×800 light and
360×740 dark shells, not connected project functionality or native windows.

To regress, use `ui/tests/palette_start.py` with the release artifacts and
same isolated process fixture as `core_journey.py`. Pairing stays off camera.
The recorded page must issue no writes. A second owner tab sends one prompt
to the controlled process to test replacement of an open action list.
Also run `navigation.py` and `chat_palette.py` against that same release.
