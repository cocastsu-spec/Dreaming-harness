# Read unresolved Git paths without choosing a side

Use the native **Project → Allow local status…** permission in a local
checkout. **Check Git changes** observes only the current project. It does
not stage, resolve, run a merge or ask a provider. Unmerged paths span
both status columns: those letters do not mean staged and unstaged.
The code is the exact unmerged pair from
[Git status, porcelain v1](https://git-scm.com/docs/git-status).

| Code | What the index records |
| --- | --- |
| UU | Both sides modified the path. |
| AA / DD | Both added / both deleted. |
| AU / UA | Side 2 / side 3 added it. |
| DU / UD | Side 2 / side 3 deleted it. |

Side 2 and side 3 denote Git index stages, not people or agent roles.
During a [rebase](https://git-scm.com/docs/git-checkout) the roles may
reverse. The labels do not say which version should win. A legacy conflict
without a code shows “Type unavailable”. An unrecognized code cannot be
used as a valid observation.

A later check can report a status change even if the path remains
unmerged. Comparison still requires the same repository anchor, revision,
grant and two complete observations. Omitted names stay hidden and prevent
comparison. This view is not a content diff or evidence of who made a change.

The server regression builds disposable local Git branches, merges and
rebases to real conflicts, compares index, HEAD and file bytes before and
after the read, and checks that a sensitive filename stays hidden. Fixture
Git operations are never available through the inspection endpoint.
