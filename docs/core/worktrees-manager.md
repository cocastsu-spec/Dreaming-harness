# Project Worktrees

Use **Project actions → Worktrees**. The report reads registered checkouts from
the current project's local Git repository. It shows the primary branch and
commit, linked or detached checkouts, and locked or missing registrations. It
doesn't watch files, inspect cleanliness, expose checkout paths, fetch a remote,
switch the active project, or grant chat access.

Use **Find worktrees** to match visible branch names, a commit ID or a listed
status, or use the **Status** selector. The count includes the primary
checkout. Linked branches appear in predictable groups; within each group,
branches are listed alphabetically. Filters apply to the last authorized list
only; they never inspect a folder, fetch branches, or change the separate
**Branch from** picker. They survive Refresh in this dialog, not a workspace
change or reopen. **Clear filters** restores the whole list.

### Review changes after Refresh

Open **Changes since the previous list** after refreshing to see registrations
newly listed, no longer listed, or updated. Updated entries show the previous
and current branch label, commit, and visible lock or stale indicators. The
comparison matches opaque registration keys within this same authorized
project and dialog; it does not match by branch name or commit. Two detached
checkouts at the same commit can be different registrations.

This uses the two ordinary lists already read by Worktrees and adds no Git
command or API request. It ignores filters and cleanup verdicts. Nothing
listed as **No longer listed** proves a checkout was deleted, and unchanged
registrations say nothing about uncommitted files or commit ancestry. The
most recent successful list is the next baseline. If a read fails, your
workspace changes, or you close the dialog, no old comparison is shown.
When more than 24 entries changed, the report shows the total count and
only the first 24 entries.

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
inventory from destructive cleanup. Orca's [worktree row filters at the same pin](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/src/renderer/src/components/sidebar/worktree-list/listing/use-filters.ts#L58-L100)
also distinguish workspace kinds and provide a way to show hidden entries.
Dreaming uses a simpler local inventory filter; it does not borrow force
removal, host/agent activity ranking or remote/multi-repo behavior.

Browser driver: `ui/tests/worktrees_manager.py` runs against built
Rust server + WASM and real Git in a disposable local checkout. The listing
must never change staged/unstaged/untracked files. The test advances HEAD via
ordinary Git between confirmation and dispatch, then refreshes and tests a
successful explicit creation. This is not a native Windows qualification.

## Creation provenance and cleanup preview (follow-up)

A checkout created by this version can have a durable creation receipt in
the current project's SQLite store. The receipt is evidence only, written
after Git confirms a new registration, not inferred from a branch name.
The verifier checks the current registration, reciprocal pointers and native
file identities (including creation times). A stale, moved, replaced,
unsupported or interrupted registration is not adopted. No ownership marker
is written into the repository, its Git admin area or its checkout.

**Preview cleanup** explicitly checks the current idle project, references,
linked checkout status (including ignored files) and whether its tip is
included in the current local base. Normal inventory reads do not scan
uncommitted contents. Explicit file inspection runs in a disposable Git
directory with a bounded copy of the linked index and a generated configuration.
Git parses only the exact bounded capture of configuration with includes
disabled; it never runs status with the source repository's configuration.
Metadata capture currently requires Linux with stable native file identity and
procfs. It rejects symlink components and non-ordinary files before opening an
identified handle for reading. Other platforms, including Windows, report
that safe cleanup preview is unavailable; inventory and creation still work.
A configured filter, include, worktree-specific config or unsupported file
preflight withholds the verdict instead of loading the setting. Preview is
advisory, not a guarantee files cannot change after it runs.

- Cleanup preview: inspection only.
- Checkout directory removal: not implemented.
- Branch or reference removal: not implemented.
- Chat/history removal: not implemented.

Inspection and Git creation are separate effects. A crash after Git creation
but before the SQLite receipt leaves an unverified checkout. It is never
adopted on read or on replay.

## Select a local starting branch (experimental increment)

In **Create worktree…**, **Branch from** defaults to the primary checkout's
displayed HEAD. Choose another listed local branch to see its exact commit.
The branch list is bounded to the first 96 local refs in name order and
only includes direct branch heads that point to commits. It never reads
remote-tracking branches into this picker, fetches, adds tags or accepts
typed refspecs. The profile editor still uses the original HEAD behaviour.

The create request is bound to the authorized project, displayed base OID
and a project-scoped ID for the chosen named ref. The writer verifies the
named ref again and refuses a stale selection; it passes only the displayed
commit to Git. An external change after this observation cannot silently
replace that commit with a newer tip. After an uncertain reply, refresh
and review the actual registration instead of resending the write.

Reference designs only: [T3 Code branch picker at bc0f04da](https://github.com/pingdotgg/t3code/blob/bc0f04da94f64b5e487c598761a43b4cf06b2ac9/apps/web/src/components/WorktreeBaseBranchPicker.tsx)
and [Orca’s Branch from flow at 6b23e1c8](https://github.com/stablyai/orca/blob/6b23e1c82fbc9e962112f6c63138c9788fce6071/docs/site/content/docs/model/worktrees.mdx#L33-L40).
No TypeScript or dependency is imported.
