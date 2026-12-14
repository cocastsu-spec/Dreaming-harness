# SLP domain boundary

This is a pure decision module, not an alternative executor. The authoritative
runtime owns authentication, checkout identity, process slots, filesystem
confinement, history and event delivery. Bind the caller to the authenticated
role (including a distinct reviewer), never a field from the command body.
Canonical worktree handles are platform-owned, not paths or capability grants.

Use one Mission per project-scoped identity. Register the immutable objective and
Lead, then commit applied state **and** emitted intents together under revision
CAS and a namespaced command-id/digest. Dispatch only after commit, against the
current generation and owner. On unknown delivery reconcile the actual process
before retrying. A duplicate operation returns the prior durable receipt, not a
second apply. Persist private aggregates; external projections must omit prompt
bodies, unpublished evidence and out-of-scope tasks.

Actions are tagged by snake-case "type". Flow: start → plan (one Lead-provided
immutable DAG with explicit criteria) → assign → wait/resume as necessary →
submit → request_review → review → revise or accept. One revision keeps the
assignment and worktree and increments the attempt, not the review budget.
After all inputs have receipts: stage → staged → request_integration_review →
review_integration → complete. A negative verdict routes a repair to the same
owner; the sixth forces manual resolution. Changing a criterion or graph in
place is not supported. A receipt must refer to the exact retained artifact and
criteria. The broker, not a model, resolves the actual Git HEAD, retained bytes
and proof hashes. Wait needs a confirmed slot-yield observation. Stop commits
the fence before interrupts; quiesced is an internal runtime command only after
all affected targets have proven idle. A read timeout is not quiescence.

Profile versions are append-only. Use Profiles::resolve with an independently
attested runtime capability set and a canonical resource broker. If exact
confinement cannot be supplied, do not launch. Decisions::authorize receives
the live effective permissions and any independent confirmation requirement;
consent is single-use and cannot enlarge scope. Validate the delivery receipt
against the actual provider context before launch or continuation. Mark
acknowledgement unknown when only transport delivery is observed. Revocation
must reach the persistent decision state and outstanding dispatch permits.

The domain tests check deterministic transitions with synthetic actor names,
receipts and model catalog values; they are not native, filesystem sandbox,
process, broker, browser, MCP or network qualification.

### Broker contract: D03–D05

Use one private ProfileService per authenticated workspace owner. Commit apply
under workspace expectedRevision and a namespaced idempotency key. Payloads:
profile.create/edit {id, name, profileVersion, profile} (0 only for create);
profile.duplicate {id, name, destination, profileVersion}; profile.archive
{id, profileVersion}. The nested Profile uses its strict snake_case schema.
Use rows for lists; detail is owner-only. Do not log raw commands or expose the
service snapshot. Store provider instance/model references, not credentials.

The default local-planning profile has no native model, grants, network, or
provider. Its pin is only for staging a planning record, never a dispatch.
For native work, resolve the exact current profile, role, and trusted host
snapshot and persist the manifest with the intended run. The provider name
must match the adapter runtime (codex or claude). Before first work or any
continuation/recovery, bind the actual actor, provider session and generation
to LaunchScope, set host.context_id to scope.context_id(), reload skill bytes,
and prepare_launch using the saved pin, not the latest profile. Check the
live fence/owner and actual enforcement before every send. A changed session
or context epoch invalidates previous delivery. Send additional_context()
as separate additional-context data via the native protocol, never as argv
or a claimed system prompt. Call receipt only for a confirmed write of those
exact bytes. Without provider acknowledgment, record None, not success. If
the outcome is unknown, reconcile rather than retrying blindly. If context
retention is unknown, force a fresh epoch and redeliver before new work.
This module intentionally supplies no claimed system-level channel.

A local-supervisor advisory template has no grants and never launches a provider.
An authenticated chat may use pin_supervisor, not a Lead pin. An ordinary chat
Supervisor has a real thread and no Mission ID. Moving to a Mission context (or
changing thread/session) needs a new receipt and grants checked by the host.

### Trusted command admission: D06–D09, D17

For user and provider entry points use Mission::apply_as. Operator can only start
(with the profile pin resolved by the server) or stop. Reconciler alone may mark
quiescence after the store and process tree prove all targets idle. Neither can
inject the Lead's graph. A native command requires the current launch context,
its real delivery receipt and, for callbacks, the broker's pending intent ID.
Never deserialize Principal, NativeCommand or Observation from clients. A caller
must hold the correct current owner/turn, checkout lease and generation while
observing and committing the decision, before emitting the next side effect.

Apply a slot yield only after actual process confirmation. The repository broker
must independently resolve the current artifact, every dependency, exact grants
and canonical checkout before assigning or dispatching; only its verified check
receipts count for a passing review. Recheck them on acceptance. Integration
review additionally requires a complete set of per-task criterion checks rerun
on the staged artifact. Preserve them across recovery and recheck at completion.
Mission::apply remains the core deterministic transition for already validated
events, not a public API route. Tests of these types are contract evidence only.

### D08/D09 Git readback

The host supplies the trusted absolute Git binary and canonical registered
repository/worktree paths plus actor, intent, Mission and current generation.
Use Checkout::capture for an exact task or independent review checkout and
Checkout::staging for a nonempty authoritative map of all accepted heads.
Retain patches privately. No arbitrary commands or ref expressions are accepted.
The patch format, 8 MiB cap and ordered v1 manifest mirror SlpGitArtifact.ts.
The scoped receipt additionally binds parent IDs, checkout, identity and inputs.
Only registered clean worktrees qualify; ignored files are not evidence. Sparse,
submodule or filter-dependent checkouts are unsupported. The broker never
commits, merges, stashes, checks out, removes or cleans the supplied repository.

This is a bounded observation before/after readback, not a Git transaction lock.
Require a trusted local repository with a separately enforced exclusive lease
covering worktree, metadata and refs through admission. If that is unavailable,
fail closed rather than claiming R1 live ref fencing. Run on a blocking worker
outside the database transaction. The domain still requires current independent
verification and per-task check receipts on the integrated candidate.

### D04 narrowly delegated file operations

HeldFile is an optional local broker for **one** already-open, exclusively
owned regular file with an opaque, unique resource ID. It accepts no pathname,
directory listing, shell or tool calls. The trusted host must provision the
descriptor itself, bind an independently resolved actor/run/manifest and grant
only read or bounded append rights. Decline mixed enforcement manifests rather
than presenting this as containment for an agent's other tools.

Record each proposal, decision and effect in the trusted owner's outbox before
dispatch. The host supplies a live grant check and the claimed request, never a
client approval flag. Under the same serialized lock, revoke on Stop or policy
change. Recheck the operator decision against the exact target, run, generation,
pre-append length and payload digest. Consume before I/O. Unknown writes require
reconciliation; restart drops the descriptor and all approvals. Never auto-open
a path, auto-replay a write, or log content. The tests exercise private temporary
files, not access to a real user's data or confinement of a native provider.

### Migration decisions and research pins

The execution model takes selected constraints from these revisions, not their
runtime owners. No source or daemon from them is vendored here.

- [T3 durable effects](https://github.com/pingdotgg/t3code/blob/81100db245328093f3e045ddfb18a03878124d9c/apps/server/src/orchestration-v2/EffectWorker.ts): claim effects and reconcile cancellation independently of task state.
- [Orca orchestration scope](https://github.com/stablyai/orca/blob/df3277f6a82e7ddde5250e8f4a9d4e7221f5e97b/src/main/runtime/orchestration/crew/runtime-agent-orchestration-scope.ts): restrict role commands to authenticated actors and current work.
- [Paseo approval routing](https://github.com/getpaseo/paseo/blob/58adf69a50a2543c698d4bb45f661d30f5ecfd62/packages/server/src/server/agent/permission-response.ts): keep request identity separate from agent identity.
- [Hermes skills](https://github.com/NousResearch/hermes-agent/blob/fc72336501d5b7db330bf984ef57c306ae43b944/tools/skills_tool.py): listing a skill is not instruction delivery.
- [Codex approvals](https://github.com/openai/codex/blob/ef5c0178b76343c8727a907f4ea56066b95fc2a7/codex-rs/core/src/tools/approvals.rs) and [Claude Code policy example](https://github.com/anthropics/claude-code/blob/2c55fe5e315d38e9e8c85c6858621949471dbddf/mods/sec-default/hooks/policy/permission-policy-set.ts): do not equate a prompt, policy label or cached permission with a current host grant.

### D17 terminal review interruption

Only the trusted reconciler may close a review without a verdict, after a
terminal turn receipt and verified slot release. A timeout or quota warning
while work is still active is not enough. Pass the exact Mission, generation,
pending intent, reviewer and verified receipt digest to reconcile_review.
The method releases only that reservation, preserves the consumed round and
same assignment/attempt/input evidence, and never creates a verdict or a new
intent. A subsequent explicit Lead request must pass current capacity, grants
and checkout checks and obtains a new intent. Stale replies are denied by the
typed admission path. Six consumed rounds block further review, including
integration review, without blocking independent tasks.

### Owner review history

Only the authenticated owner projection may call Task::review_history for the
selected task and Mission::integration_history for staging. The latter never
collects child tasks. The output includes opaque reviewer/attempt IDs, commit,
artifact digest, findings **as plain text**, and receipt digests, not profiles,
checkout paths, commands, provider frames or prompts. An unresolved review
does not assert an active turn. An interruption consumes a round without a
verdict. Only a recorded Lead acceptance or completion marks the current
matching passed subject accepted. These rows are not command inputs or proof
that a particular provider executed the review.

### D03 planning-only selector and pinned run

An authenticated owner host can join ProfileService::eligibility to the
current visible profile row by its exact id and version. Start still validates
the version, workspace revision and pin inside the write transaction. This
selector is not a native launch grant or a Supervisor attachment decision.
Only planning_only can start a local planning record. Other roles, unavailable
revisions, incompatible local profiles and unbound runtimes stay disabled.

Use ProfileService::lead_view on the authorized Mission. It verifies the saved
manifest digest using the exact original profile revision even after updates or
archival. A valid local record has requested model “unavailable”; effectively
there is no model, provider dispatch, tool grant or skill delivery. Do not
substitute a current profile, mark a model active or hide Stop when a saved
snapshot is missing or unsupported. Current indicates whether the original
revision is still selectable, not whether the Mission is currently running.

### Preflight is a diagnostic, not a launch

ProfileService::preflight checks a current Lead revision against an independently
bound Codex or Claude host and a project-specific exclusive checkout. It uses the
same grant intersection, skill digests and content checks as launch, but refuses
a reduced grant set. A valid diagnostic does not grant Start, upgrade a local
plan, create a Mission, deliver context or authorize execution.

The owner must recheck current identity, lease lifetime, isolated enforcement,
transport, provider/model binding and any separate operator authorization.
Never accept a host or lease from the UI, infer one from PATH, or serialize the
manifest into a public view. A service may report only a safe diagnostic code
or the pin digest. Fresh authorization and resolution are required at dispatch.

### Cooperative linked-worktree custody

Only a local privileged registry can construct checkout::Registration. Require
an administrator-owned, canonical Git executable, non-bare main repository,
distinct registered linked worktree, exact branch (or explicit detached HEAD)
and full commit ID. Use a new durable lease ID per grant, plus a run-scoped task
and its current generation. Journal expected_receipt before acquire. Custody
holds a nonblocking exclusive OS file lock in that worktree's Git admin directory
and syncs a bounded receipt/fence there. It never cleans the worktree, updates
refs or changes the index. Other linked worktrees have independent slots.

Use verify on a blocking worker immediately before admission; live rechecks
only the scope, held marker and deadline under the owner transaction. The host
must still check the current durable task generation, authorization and process
state. Release explicitly after quiescence. Expiry never steals a lock. Drop
or process exit leaves uncertainty: block reuse until the trusted host confirms
the prior process is gone and calls reconcile with its exact prior registration
and receipt. Dirty or moved checkouts, a changed HEAD, or an ambiguous record
require manual resolution. Reconciliation never launches or implies acceptance.

This is a cooperating-host lock on a trusted local filesystem, not distributed
coordination or isolation from other Git programs. The host must protect Git
metadata and refs from independent writers and exclude unsupported filesystems.
No native process containment, Windows execution or force-cleanup claim.

### D08 revision handback

For a Lead revision, set Observation::Dispatch.candidate from a **fresh**
broker read of the retained rejected artifact, not from the command, pending
intent or serialized Mission. Keep custody through admission. The commit and
artifact digest must still match the last independent request for changes on
this attempt; also verify the assigned Engineer, checkout, manifest and exact
dependency pins. This preserves SlpMissionReviewStore's revision admission
check. Stale or missing proof emits no intent and consumes no review round.
A normal wait/resume has no handback and must still use candidate = None.
The host remains responsible for process fencing and session continuity.

### Native mission adapter

The server orchestration module runs a claimed job against the domain above.
A mission uses an exact Lead revision and one eligible Engineer and Reviewer
template each. The host derives unique actor and checkout IDs per mission,
assignment and review. Editing a template preserves pinned runs. Archiving
revokes subsequent sends. Use the Codex instance and runtime, an explicit
model, environment `project` and worktree `mission`. Each role needs identical
read grants of the form `tracked:src/lib.rs`. The Engineer also needs matching
write grants on the files it can edit. In Supervised mode the owner must approve
private checkout creation and any merges of pinned inputs, then approve the exact
patch and commit. The worker releases its slot while waiting. Approval is bound
to the mission generation, actor, intent, candidate and patch digest. A restart
retains that proposal. Decline blocks the job and Stop invalidates the request.
Ask and Full access permit only the named broker operations. This host cannot
expand a grant during a run. Claude SLP remains unavailable because its CLI
cannot confirm session and tool policy before receiving the mission context.
Install skill bytes under the private data root in `skills/<sha256-hex>.md`.

Only authorize trusted repositories and non-sensitive source files. The broker
reads exact regular Git blobs at the pinned commit. Its path and text filters
cannot recognize every secret. It permits no arbitrary shell, repository tests
or model-selected executables. Each criterion references one granted file and
a required literal. The broker runs fixed Git whitespace and literal checks
on the candidate and again before acceptance, including all task criteria on
the staged commit. These checks alone do not establish functional correctness.
Edits and merges stay on generated branches in siblings of the data directory.
Unresolved conflicts, failed checks, stale pins or uncertain provider delivery
require inspection. The host never rewrites the primary branch or cleans these
worktrees. Retain exclusive ownership of the project and its Git metadata while
the host is running. The provider works in a fresh empty directory with tools
disabled and receives only the explicitly assembled context.

The server orchestration tests use fixture responses and real disposable Git.
They do not establish live provider behavior, quota, tool isolation or latency.
