# Workbench UX: region, focus and attention boundaries

The project navigation holds Chats and Missions; the workspace is named for
the active conversation; Details names the selected view. Keep the active
conversation, primary action and scope legible at a glance. Put technical
evidence in context, not in a second competing activity feed.

## Layout and keyboard

- Keep the existing docked layout and compact drawers. At narrow widths,
  inert the background and move focus into the foreground drawer only
  when it must own focus. Native dialogs retain their own focus and Escape.
- When Details docks again, return to the exact still-live control it
  temporarily displaced, without scrolling. Do not restore after blur or
  user interaction in the new focus area, or if that control is gone or
  hidden. Closing Details keeps the existing visible launcher fallback.
- Leave ordinary typing, Tab, native activation and IME to their owning
  controls. Focus movement does not select a chat, submit a draft, change
  permission or send a command. Project disclosure and standalone rail
  behavior are out of scope for this change.

## States and evidence

- Distinguish an initial load, an empty successful read, no matching
  result, a stale view and a failed or denied read. Use the relevant
  action label, visible reason and bounded recovery; do not describe access
  loss or an unverified result as an empty success.
- Visible explanatory copy belongs beside its control and may describe it
  without being a live region. Announce an attempted Start rejection once
  as an inline alert, not again through an enclosing status region.
  Background work is status, not a new modal or an assertive announcement.
- A future Evidence route is display-only; bind it to the exact current
  project and source, distinguish provider-reported from host-observed,
  and retire it on stale or ambiguous readback. Opening/closing a route
  is local. An explicit Check Git changes is a separate guarded read,
  and neither that read nor an evidence link grants editing. Thread
  commands and #29 edit preconditions remain with the existing owner.
- Keep #28's existing geometry conversion and reader anchor. Do not use
  video chapter times to claim input-to-paint latency.

## Verify

Run `ui/tests/workbench_ux.py` against release assets and the real paired
Rust/WASM service. The same driver records exact-base and candidate results
for labels, dock/overlay reflow, intentional drawer interaction, native
dialog precedence, the project drawer fallback and stale Start. It uses no
real provider; a second disposable browser tab creates a local-planning
Mission only for the stale Start check. The observed page issues zero POSTs.
Set `DREAMING_RECORD_UX=1` to use the existing video helper, which pairs
outside the recorded context. Keep browser accessibility, navigation,
transcript find/diff zoom and desktop-authority regressions separate.
