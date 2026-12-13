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
