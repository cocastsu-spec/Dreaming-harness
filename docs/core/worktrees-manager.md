# Project Worktrees

Use **Project actions → Worktrees**. The report reads registered checkouts from
the current project's local Git repository. It shows the primary branch and
commit, linked or detached checkouts, and locked or missing registrations. It
doesn't watch files, inspect cleanliness, expose checkout paths, fetch a remote,
switch the active project, or grant chat access.

**Create worktree…** confirms one new private checkout and branch from the
displayed local commit. The writer rejects a mismatch with its observed
primary HEAD before starting creation. If another Git client advances HEAD
after this observation, the new checkout still starts from the displayed
commit, not the new tip. After success, the manager reads Git again and only marks the
checkout confirmed when it finds the matching registration. Closing does not
undo a dispatched request. After a missing reply, refresh the list; no write is
retried automatically. The original Profile picker is unchanged.

The route runs under the same authenticated project/session checks in the paired
browser and in the private desktop adapter. Only an ordinary local Git
repository is supported. Worktree removal, automatic cleanup, GitHub actions,
remote checkout creation and worktree switching are not part of this increment.

Design references, no copied code or dependency: [T3 Code's Worktree settings
at bc0f04da](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/components/settings/WorktreesSettings.tsx)
shows a distinct Creation surface. [Orca Worktrees](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/docs/site/content/docs/model/worktrees.mdx)
distinguishes primary, external and managed workspaces, and separates browsing
inventory from destructive cleanup. Dreaming doesn't borrow Orca's force removal
or claim settings/remote/multi-repo parity.

Browser driver: `ui/tests/worktrees_manager.py` runs against built
Rust server + WASM and real Git in a disposable local checkout. The listing
must never change staged/unstaged/untracked files. The test advances HEAD via
ordinary Git between confirmation and dispatch, then refreshes and tests a
successful explicit creation. This is not a native Windows qualification.
