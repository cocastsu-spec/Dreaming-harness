import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";
import {
  Digest,
  Id,
  Kind as KindSchema,
  RecordRef,
  Revision,
  SourceRef,
  decodeNote,
  digest,
  encodeNote,
  failure,
  type MemoryAction,
  type MemoryAuthority,
  type MemoryBackend,
  type MemoryScope,
} from "./MemoryTypes.ts";

type Actor = SlpAuthenticatedContext;
type Kind = typeof KindSchema.Type;

interface MutationInput {
  readonly scopeId: string;
  readonly operationKey: string;
  readonly content: string;
  readonly sourceIds: readonly string[];
  readonly observedAt: number;
  readonly effectiveFrom?: number;
  readonly effectiveTo?: number;
}

interface IngestInput extends MutationInput {
  readonly kind: Kind;
  readonly conflictKey?: string;
}

interface CorrectInput extends MutationInput {
  readonly recordId: string;
  readonly expectedVersion: number;
}

interface Query {
  readonly scopeId: string;
  readonly asOf?: number;
  readonly knownAt?: number;
  readonly conflictKey?: string;
}

interface Adjudication {
  readonly scopeId: string;
  readonly operationKey: string;
  readonly conflictKey: string;
  readonly asOf: number;
  readonly candidates: readonly RecordRef[];
  readonly winner: RecordRef;
}

interface Receipt extends Revision {
  readonly operationId: string;
  readonly acceptedDigest: string;
  readonly recordedAt: number;
  readonly manifestRevision: number;
}

interface RevisionRow {
  readonly revisionJson: string;
  readonly acceptedDigest: string;
  readonly operationId: string;
  readonly recordedAt: number;
  readonly manifestRevision: number;
}

interface IntentRow {
  readonly expectedVersion: number;
  readonly requestDigest: string;
  readonly revisionJson: string;
  readonly abandoned: 0 | 1;
}

interface AbandonmentReceipt {
  readonly operationId: string;
  readonly reason: "NOT_FOUND" | "DIGEST_MISMATCH" | "STALE_SOURCE_GRANT";
  readonly scopeRevision: number;
  readonly recordedAt: number;
}

interface Decision {
  readonly conflictKey: string;
  readonly candidateDigest: string;
  readonly recordId: string;
  readonly version: number;
  readonly recordedAt: number;
}

const canonical = (data: unknown) => JSON.stringify(data);
const isId = Schema.is(Id);
const isKind = Schema.is(KindSchema);
const isDigest = Schema.is(Digest);
const isRef = Schema.is(RecordRef);
const isSource = Schema.is(SourceRef);
const instant = (value: number) => Number.isSafeInteger(value) && value >= 0;
const decodeRevision = Schema.decodeUnknownEffect(Schema.fromJsonString(Revision));
const sourceIdentity = (ref: SourceRef) =>
  [
    ref.artifactId,
    ref.sourceDigest,
    ref.locator,
    ref.capturedAt,
    ref.grantRevision,
    ref.producerRunId ?? null,
  ] as const;
const compareRef = (a: RecordRef, b: RecordRef) =>
  (a.recordId < b.recordId ? -1 : a.recordId > b.recordId ? 1 : 0) || a.version - b.version;
const refOf = ({ recordId, version }: RecordRef): RecordRef => ({ recordId, version });
const refDigest = (refs: readonly RecordRef[]) =>
  digest(canonical(refs.map(({ recordId, version }) => [recordId, version])));
const operation = (actor: Actor, scopeId: string, key: string) =>
  digest(
    canonical([
      "slp-memory-operation-v1",
      actor.projectId,
      actor.stableOperationOwnerId,
      scopeId,
      key,
    ]),
  );
const contentRef = (scopeId: string, operationId: string, version: number) =>
  `slp-notes/${digest(scopeId).slice(7)}/${operationId.slice(7)}-${version}.md`;

const decode = (json: string) =>
  decodeRevision(json).pipe(Effect.mapError(() => failure("STORE_ERROR")));

export function makeSlpMemory(sql: SqlClient, backend: MemoryBackend, authority: MemoryAuthority) {
  const store = Effect.mapError(() => failure("STORE_ERROR"));

  const authorize = Effect.fn("SlpMemory.authorize")(function* (
    actor: Actor,
    scopeId: string,
    action: MemoryAction,
  ) {
    if (![scopeId, actor.projectId, actor.principalId, actor.stableOperationOwnerId].every(isId)) {
      return yield* failure("VALIDATION_ERROR");
    }
    const grant = yield* authority.scope(actor, scopeId, action);
    if (
      !grant ||
      grant.id !== scopeId ||
      grant.projectId !== actor.projectId ||
      !Number.isSafeInteger(grant.revision) ||
      grant.revision < 1 ||
      (grant.audience === "private"
        ? grant.ownerPrincipalId !== actor.principalId
        : grant.audience !== "project" || grant.ownerPrincipalId !== null)
    ) {
      return yield* failure("SCOPE_DENIED");
    }
    const [saved] = yield* sql<{ projectId: string; audience: string; principalId: string | null }>`
      SELECT project_id AS projectId, audience, principal_id AS principalId
      FROM slp_memory_scopes WHERE scope_id = ${scopeId}
    `.pipe(store);
    if (
      saved &&
      (saved.projectId !== grant.projectId ||
        saved.audience !== grant.audience ||
        saved.principalId !== grant.ownerPrincipalId)
    ) {
      return yield* failure("SCOPE_DENIED");
    }
    return grant;
  });

  const reauthorize = Effect.fn("SlpMemory.reauthorize")(function* (
    actor: Actor,
    scope: MemoryScope,
    action: MemoryAction,
  ) {
    const latest = yield* authorize(actor, scope.id, action);
    if (
      latest.revision !== scope.revision ||
      latest.audience !== scope.audience ||
      latest.ownerPrincipalId !== scope.ownerPrincipalId
    )
      return yield* failure("SCOPE_DENIED");
  });

  const currentSources = Effect.fn("SlpMemory.currentSources")(function* (
    actor: Actor,
    scope: MemoryScope,
    action: MemoryAction,
    ids: readonly string[],
  ) {
    return yield* Effect.forEach(ids, (id) =>
      Effect.gen(function* () {
        const source = yield* authority.source(actor, id, scope, action);
        if (!source || !isSource(source) || source.artifactId !== id)
          return yield* failure("SCOPE_DENIED");
        return source;
      }),
    );
  });

  const sourceCurrent = (
    actor: Actor,
    scope: MemoryScope,
    action: MemoryAction,
    revision: Revision,
  ) =>
    currentSources(
      actor,
      scope,
      action,
      revision.sourceRefs.map((source) => source.artifactId),
    ).pipe(
      Effect.flatMap((current) =>
        canonical(current.map(sourceIdentity)) ===
        canonical(revision.sourceRefs.map(sourceIdentity))
          ? Effect.void
          : Effect.fail(failure("SCOPE_DENIED")),
      ),
    );

  const ensureScope = (scope: MemoryScope) =>
    sql`
      INSERT INTO slp_memory_scopes (scope_id, project_id, audience, principal_id)
      VALUES (${scope.id}, ${scope.projectId}, ${scope.audience}, ${scope.ownerPrincipalId})
      ON CONFLICT (scope_id) DO NOTHING
    `.pipe(store, Effect.asVoid);

  const readIntent = (id: string) =>
    sql<IntentRow>`
      SELECT expected_version AS expectedVersion, request_digest AS requestDigest,
        revision_json AS revisionJson, 0 AS abandoned
      FROM slp_memory_mutations WHERE operation_id = ${id}
      UNION ALL
      SELECT expected_version, request_digest, revision_json, 1
      FROM slp_memory_abandonments WHERE operation_id = ${id}
    `.pipe(
      store,
      Effect.map((rows) => rows[0]),
    );

  const revisionColumns = sql`revision_json AS revisionJson, accepted_digest AS acceptedDigest,
    operation_id AS operationId, recorded_at AS recordedAt, manifest_revision AS manifestRevision`;
  const rowReceipt = (row: RevisionRow) =>
    decode(row.revisionJson).pipe(
      Effect.map((revision): Receipt => ({
        ...revision,
        operationId: row.operationId,
        acceptedDigest: row.acceptedDigest,
        recordedAt: row.recordedAt,
        manifestRevision: row.manifestRevision,
      })),
    );

  const receipt = (id: string) =>
    sql<RevisionRow>`SELECT ${revisionColumns} FROM slp_memory_revisions WHERE operation_id = ${id}`.pipe(
      store,
      Effect.flatMap((rows) => (rows[0] ? rowReceipt(rows[0]) : Effect.undefined)),
    );

  const archivePending = Effect.fn("SlpMemory.archivePending")(function* (
    actor: Actor,
    scope: MemoryScope,
    id: string,
    reason: AbandonmentReceipt["reason"],
    now: number,
  ) {
    const [archived] = yield* sql<AbandonmentReceipt>`
      INSERT INTO slp_memory_abandonments
        (operation_id, scope_id, record_id, expected_version, request_digest, revision_json,
          reason, actor_principal, scope_revision, recorded_at)
      SELECT operation_id, scope_id, record_id, expected_version, request_digest,
        revision_json, ${reason}, ${actor.principalId}, ${scope.revision}, ${now}
      FROM slp_memory_mutations WHERE operation_id = ${id} AND phase = 'PENDING'
      RETURNING operation_id AS operationId, reason, scope_revision AS scopeRevision, recorded_at AS recordedAt
    `.pipe(store);
    if (!archived) return yield* failure("STORE_ERROR");
    yield* sql`DELETE FROM slp_memory_mutations WHERE operation_id = ${id} AND phase = 'PENDING'`.pipe(
      store,
    );
    return archived;
  });

  const latest = (id: string, scopeId: string) =>
    sql<RevisionRow>`
      SELECT ${revisionColumns} FROM slp_memory_revisions
      WHERE scope_id = ${scopeId} AND record_id = ${id} ORDER BY version DESC LIMIT 1
    `.pipe(
      store,
      Effect.flatMap((rows) => (rows[0] ? rowReceipt(rows[0]) : Effect.undefined)),
    );

  const verify = Effect.fn("SlpMemory.verify")(function* (
    revision: Revision,
    acceptedDigest?: string,
  ) {
    const accepted = yield* backend.read(revision.contentRef);
    if (!accepted) return yield* failure("NOT_FOUND");
    const content = decodeNote(accepted.note);
    if (
      content === undefined ||
      !isDigest(accepted.acceptedDigest) ||
      digest(accepted.note) !== revision.contentDigest ||
      (acceptedDigest !== undefined && accepted.acceptedDigest !== acceptedDigest)
    ) {
      return yield* failure("DIGEST_MISMATCH");
    }
    return { content, acceptedDigest: accepted.acceptedDigest };
  });

  // Never compose sidecar I/O into a caller's SQL transaction.
  const requireOutsideTransaction = Effect.gen(function* () {
    if (Option.isSome(yield* Effect.serviceOption(sql.transactionService)))
      return yield* failure("STORE_ERROR");
  });

  const activate = Effect.fn("SlpMemory.activate")(function* (
    actor: Actor,
    scope: MemoryScope,
    id: string,
    intent: IntentRow,
  ) {
    const revision = yield* decode(intent.revisionJson);
    if (revision.scopeId !== scope.id || revision.scopeRevision > scope.revision)
      return yield* failure("SCOPE_DENIED");
    yield* reauthorize(actor, scope, "write");
    if (intent.abandoned) return yield* failure("OPERATION_ABANDONED");
    yield* sourceCurrent(actor, scope, "write", revision);
    const stale = revision.scopeRevision < scope.revision;
    const verification = yield* Effect.result(verify(revision));
    if (
      verification._tag === "Failure" &&
      (!stale ||
        (verification.failure.code !== "NOT_FOUND" &&
          verification.failure.code !== "DIGEST_MISMATCH"))
    ) {
      return yield* verification.failure.code === "DIGEST_MISMATCH"
        ? verification.failure
        : failure("OUTCOME_UNCERTAIN");
    }
    const outcome = yield* sql
      .withTransaction(
        Effect.gen(function* () {
          yield* reauthorize(actor, scope, "write");
          const current = yield* readIntent(id);
          if (!current) return yield* failure("STORE_ERROR");
          if (current.abandoned) return undefined;
          yield* sourceCurrent(actor, scope, "write", revision);
          const prior = yield* receipt(id);
          if (prior) {
            if (verification._tag === "Failure")
              return yield* verification.failure.code === "DIGEST_MISMATCH"
                ? verification.failure
                : failure("OUTCOME_UNCERTAIN");
            if (prior.acceptedDigest !== verification.success.acceptedDigest)
              return yield* failure("DIGEST_MISMATCH");
            return prior;
          }
          const previous = yield* latest(revision.recordId, scope.id);
          const now = yield* Clock.currentTimeMillis;
          if ((previous?.version ?? 0) !== intent.expectedVersion)
            return yield* failure("VERSION_CONFLICT");
          if (previous && now < previous.recordedAt) return yield* failure("OUTCOME_UNCERTAIN");
          if (stale && previous) yield* sourceCurrent(actor, scope, "write", previous);
          if (verification._tag === "Failure") {
            const reason = verification.failure.code;
            if (reason !== "NOT_FOUND" && reason !== "DIGEST_MISMATCH")
              return yield* failure("OUTCOME_UNCERTAIN");
            yield* archivePending(actor, scope, id, reason, now);
            return undefined;
          }
          const activeJson = stale
            ? canonical({ ...revision, scopeRevision: scope.revision })
            : intent.revisionJson;
          yield* sql`
        INSERT INTO slp_memory_revisions
          (scope_id, record_id, version, operation_id, revision_json, accepted_digest, recorded_at)
        VALUES (${scope.id}, ${revision.recordId}, ${revision.version}, ${id},
          ${activeJson}, ${verification.success.acceptedDigest}, ${now})
      `.pipe(store);
          yield* sql`UPDATE slp_memory_mutations SET phase = 'COMMITTED' WHERE operation_id = ${id}`.pipe(
            store,
          );
          return (yield* receipt(id)) ?? (yield* failure("STORE_ERROR"));
        }),
      )
      .pipe(
        Effect.mapError((error) =>
          error._tag === "SlpMemoryError" ? error : failure("STORE_ERROR"),
        ),
      );
    return outcome ?? (yield* failure("OPERATION_ABANDONED"));
  });

  const mutate = Effect.fn("SlpMemory.mutate")(function* (
    actor: Actor,
    input: IngestInput | CorrectInput,
  ) {
    yield* requireOutsideTransaction;
    if (
      !isId(input.operationKey) ||
      typeof input.content !== "string" ||
      !input.content.trim() ||
      Buffer.byteLength(input.content) > 32768 ||
      !instant(input.observedAt) ||
      !Array.isArray(input.sourceIds) ||
      input.sourceIds.length < 1 ||
      input.sourceIds.length > 16 ||
      !input.sourceIds.every(isId) ||
      new Set(input.sourceIds).size !== input.sourceIds.length
    ) {
      return yield* failure("VALIDATION_ERROR");
    }
    const correction = "expectedVersion" in input;
    if (
      correction
        ? !isRef({ recordId: input.recordId, version: input.expectedVersion })
        : !isKind(input.kind) || (input.conflictKey !== undefined && !isId(input.conflictKey))
    ) {
      return yield* failure("VALIDATION_ERROR");
    }
    const from = input.effectiveFrom ?? null;
    const to = input.effectiveTo ?? null;
    if (
      (from !== null && !instant(from)) ||
      (to !== null && (from === null || !instant(to) || from >= to))
    ) {
      return yield* failure("VALIDATION_ERROR");
    }
    const scope = yield* authorize(actor, input.scopeId, "write");
    const id = operation(actor, scope.id, input.operationKey);
    const recordId = correction ? input.recordId : digest(canonical(["slp-memory-record-v1", id]));
    const expectedVersion = correction ? input.expectedVersion : 0;
    const note = encodeNote(input.content);
    const ids = [...input.sourceIds].sort();
    const requestDigest = digest(
      canonical([
        recordId,
        expectedVersion,
        digest(note),
        ids,
        input.observedAt,
        from,
        to,
        correction ? null : input.kind,
        correction ? null : (input.conflictKey ?? null),
      ]),
    );
    const prepared = yield* sql
      .withTransaction(
        Effect.gen(function* () {
          yield* ensureScope(scope);
          yield* reauthorize(actor, scope, "write");
          const prior = yield* readIntent(id);
          if (prior) {
            if (prior.requestDigest !== requestDigest)
              return yield* failure("IDEMPOTENCY_CONFLICT");
            return prior;
          }
          const [decision] =
            yield* sql`SELECT operation_id FROM slp_memory_adjudications WHERE operation_id = ${id}`.pipe(
              store,
            );
          if (decision) return yield* failure("IDEMPOTENCY_CONFLICT");
          const previous = yield* latest(recordId, scope.id);
          if ((previous?.version ?? 0) !== expectedVersion)
            return yield* failure("VERSION_CONFLICT");
          if (
            previous?.effectiveFrom != null &&
            (from === null || from <= previous.effectiveFrom)
          ) {
            return yield* failure("VALIDATION_ERROR");
          }
          const [pending] = yield* sql`
        SELECT operation_id FROM slp_memory_mutations
        WHERE scope_id = ${scope.id} AND record_id = ${recordId} AND phase = 'PENDING'
      `.pipe(store);
          if (pending) return yield* failure("VERSION_CONFLICT");
          if (correction && !previous) return yield* failure("VERSION_CONFLICT");
          if (previous) yield* sourceCurrent(actor, scope, "write", previous);
          const sourceRefs = yield* currentSources(actor, scope, "write", ids);
          const version = expectedVersion + 1;
          const revision: Revision = {
            recordId,
            version,
            scopeId: scope.id,
            kind: correction ? previous!.kind : input.kind,
            conflictKey: correction ? previous!.conflictKey : (input.conflictKey ?? null),
            sourceRefs,
            observedAt: input.observedAt,
            effectiveFrom: from,
            effectiveTo: to,
            scopeRevision: scope.revision,
            supersedesVersion: previous?.version ?? null,
            contentRef: contentRef(scope.id, id, version),
            contentDigest: digest(note),
          };
          const revisionJson = canonical(revision);
          yield* sql`
        INSERT INTO slp_memory_mutations
          (operation_id, scope_id, record_id, expected_version, request_digest, revision_json, phase)
        VALUES (${id}, ${scope.id}, ${recordId}, ${expectedVersion}, ${requestDigest}, ${revisionJson}, 'PENDING')
      `.pipe(store);
          return { expectedVersion, revisionJson, requestDigest, abandoned: 0 as const };
        }),
      )
      .pipe(
        Effect.mapError((error) =>
          error._tag === "SlpMemoryError" ? error : failure("STORE_ERROR"),
        ),
      );
    const revision = yield* decode(prepared.revisionJson);
    yield* reauthorize(actor, scope, "write");
    if (prepared.abandoned) return yield* failure("OPERATION_ABANDONED");
    yield* sourceCurrent(actor, scope, "write", revision);
    const done = yield* receipt(id);
    if (done) return done;
    if (revision.scopeRevision !== scope.revision)
      return yield* activate(actor, scope, id, prepared);
    // A timeout or create advisory error can follow a committed backend write.
    // Reconcile the deterministic ref even after that failure, with no overwrite.
    yield* backend.write(revision.contentRef, note).pipe(Effect.ignore);
    return yield* activate(actor, scope, id, prepared);
  });

  const reconcile = Effect.fn("SlpMemory.reconcile")(function* (
    actor: Actor,
    scopeId: string,
    operationKey: string,
  ) {
    yield* requireOutsideTransaction;
    if (!isId(operationKey)) return yield* failure("VALIDATION_ERROR");
    const scope = yield* authorize(actor, scopeId, "write");
    const id = operation(actor, scopeId, operationKey);
    const pending = yield* readIntent(id);
    if (!pending) return yield* failure("NOT_FOUND");
    return yield* activate(actor, scope, id, pending);
  });

  const abandon = Effect.fn("SlpMemory.abandon")(function* (
    actor: Actor,
    scopeId: string,
    operationKey: string,
  ) {
    yield* requireOutsideTransaction;
    if (!isId(operationKey)) return yield* failure("VALIDATION_ERROR");
    const scope = yield* authorize(actor, scopeId, "write");
    const id = operation(actor, scope.id, operationKey);
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          yield* reauthorize(actor, scope, "write");
          const [prior] = yield* sql<AbandonmentReceipt>`
        SELECT operation_id AS operationId, reason,
          scope_revision AS scopeRevision, recorded_at AS recordedAt
        FROM slp_memory_abandonments WHERE operation_id = ${id}
      `.pipe(store);
          if (prior) return prior;
          const intent = yield* readIntent(id);
          if (!intent) return yield* failure("NOT_FOUND");
          const revision = yield* decode(intent.revisionJson);
          if (revision.scopeId !== scope.id || revision.scopeRevision > scope.revision)
            return yield* failure("SCOPE_DENIED");
          const previous = yield* latest(revision.recordId, scope.id);
          if (!previous || previous.version !== intent.expectedVersion)
            return yield* failure("VERSION_CONFLICT");
          const pendingSource = yield* Effect.result(
            sourceCurrent(actor, scope, "write", revision),
          );
          if (pendingSource._tag === "Success") return yield* failure("VALIDATION_ERROR");
          if (pendingSource.failure.code !== "SCOPE_DENIED") return yield* pendingSource.failure;
          yield* sourceCurrent(actor, scope, "write", previous);
          yield* reauthorize(actor, scope, "write");
          const now = yield* Clock.currentTimeMillis;
          if (now < previous.recordedAt) return yield* failure("OUTCOME_UNCERTAIN");
          // Releasing the reservation never reads, publishes, or rewrites the orphan bytes.
          return yield* archivePending(actor, scope, id, "STALE_SOURCE_GRANT", now);
        }),
      )
      .pipe(
        Effect.mapError((error) =>
          error._tag === "SlpMemoryError" ? error : failure("STORE_ERROR"),
        ),
      );
  });

  const read = Effect.fn("SlpMemory.read")(function* (
    actor: Actor,
    scopeId: string,
    recordId: string,
  ) {
    yield* requireOutsideTransaction;
    if (!isId(recordId)) return yield* failure("VALIDATION_ERROR");
    const scope = yield* authorize(actor, scopeId, "read");
    const item = yield* latest(recordId, scopeId);
    if (!item) return yield* failure("NOT_FOUND");
    yield* sourceCurrent(actor, scope, "read", item);
    const accepted = yield* verify(item, item.acceptedDigest);
    yield* reauthorize(actor, scope, "read");
    yield* sourceCurrent(actor, scope, "read", item);
    return {
      ...item,
      content: accepted.content,
      temporalStatus: item.effectiveFrom === null ? ("UNSPECIFIED" as const) : ("SPECIFIED" as const),
    };
  });

  const select = Effect.fn("SlpMemory.select")(function* (query: Query) {
    const rows = yield* sql<RevisionRow>`
      SELECT ${revisionColumns} FROM slp_memory_revisions
      WHERE scope_id = ${query.scopeId} AND recorded_at <= ${query.knownAt ?? Number.MAX_SAFE_INTEGER}
      ORDER BY record_id, version DESC LIMIT 501
    `.pipe(store);
    if (rows.length > 500) return yield* failure("QUERY_LIMIT");
    const records = yield* Effect.forEach(rows, rowReceipt);
    const selected = new Map<string, Receipt>();
    const followingStart = new Map<string, number>();
    for (const item of records) {
      if (selected.has(item.recordId)) continue;
      if (query.asOf === undefined) {
        selected.set(item.recordId, item);
      } else if (item.effectiveFrom === null) {
        if (!followingStart.has(item.recordId)) selected.set(item.recordId, item);
      } else {
        const to = Math.min(
          item.effectiveTo ?? Infinity,
          followingStart.get(item.recordId) ?? Infinity,
        );
        if (item.effectiveFrom <= query.asOf && query.asOf < to) {
          selected.set(item.recordId, { ...item, effectiveTo: to === Infinity ? null : to });
        }
        followingStart.set(item.recordId, item.effectiveFrom);
      }
    }
    return [...selected.values()].filter(
      (item) => query.conflictKey === undefined || item.conflictKey === query.conflictKey,
    );
  });

  const authorizedRows = Effect.fn("SlpMemory.authorizedRows")(function* (
    actor: Actor,
    scope: MemoryScope,
    action: MemoryAction,
    rows: readonly Receipt[],
  ) {
    const results = yield* Effect.forEach(rows, (item) =>
      sourceCurrent(actor, scope, action, item).pipe(
        Effect.as(item),
        Effect.catch((error) =>
          error.code === "SCOPE_DENIED" ? Effect.undefined : Effect.fail(error),
        ),
      ),
    );
    return results.filter((item): item is Receipt => item !== undefined);
  });

  const query = Effect.fn("SlpMemory.query")(function* (actor: Actor, input: Query) {
    yield* requireOutsideTransaction;
    if (
      (input.asOf !== undefined && !instant(input.asOf)) ||
      (input.knownAt !== undefined && !instant(input.knownAt)) ||
      (input.conflictKey !== undefined && !isId(input.conflictKey))
    )
      return yield* failure("VALIDATION_ERROR");
    const scope = yield* authorize(actor, input.scopeId, "read");
    const asOf = input.asOf ?? (yield* Clock.currentTimeMillis);
    const eligible = yield* authorizedRows(actor, scope, "read", yield* select({ ...input, asOf }));
    const hits = yield* Effect.forEach(eligible, (item) =>
      verify(item, item.acceptedDigest).pipe(
        Effect.map(({ content }) => ({
          ...item,
          content,
          temporalStatus:
            item.effectiveFrom === null ? ("UNSPECIFIED" as const) : ("SPECIFIED" as const),
        })),
      ),
    );
    const decisions = yield* sql<Decision>`
      SELECT conflict_key AS conflictKey, candidate_digest AS candidateDigest,
        winner_id AS recordId, winner_version AS version, recorded_at AS recordedAt
      FROM slp_memory_adjudications WHERE scope_id = ${scope.id}
        AND recorded_at <= ${input.knownAt ?? Number.MAX_SAFE_INTEGER}
      ORDER BY recorded_at DESC, rowid DESC
    `.pipe(store);
    yield* reauthorize(actor, scope, "read");
    const allowed = new Set(
      (yield* authorizedRows(actor, scope, "read", hits)).map((item) => item.recordId),
    );
    const live = hits.filter((item) => allowed.has(item.recordId));
    const groups = new Map<string, RecordRef[]>();
    for (const hit of live) {
      if (hit.conflictKey === null || hit.effectiveFrom === null) continue;
      const items = groups.get(hit.conflictKey) ?? [];
      items.push(refOf(hit));
      groups.set(hit.conflictKey, items);
    }
    const hidden = new Set<string>();
    const conflicts: Array<{
      readonly conflictKey: string;
      readonly candidates: readonly RecordRef[];
    }> = [];
    for (const [conflictKey, candidates] of groups) {
      if (candidates.length < 2) continue;
      candidates.sort(compareRef);
      const fingerprint = refDigest(candidates);
      const decision = decisions.find(
        (row) => row.conflictKey === conflictKey && row.candidateDigest === fingerprint,
      );
      if (!decision) conflicts.push({ conflictKey, candidates });
      else
        for (const item of candidates)
          if (compareRef(item, decision) !== 0) hidden.add(item.recordId);
    }
    return { hits: live.filter((item) => !hidden.has(item.recordId)), conflicts };
  });

  const adjudicate = Effect.fn("SlpMemory.adjudicate")(function* (
    actor: Actor,
    input: Adjudication,
  ) {
    yield* requireOutsideTransaction;
    if (
      !isId(input.operationKey) ||
      !isId(input.conflictKey) ||
      !instant(input.asOf) ||
      !Array.isArray(input.candidates) ||
      input.candidates.length < 2 ||
      input.candidates.length > 500 ||
      !input.candidates.every(isRef) ||
      !isRef(input.winner)
    )
      return yield* failure("VALIDATION_ERROR");
    const scope = yield* authorize(actor, input.scopeId, "adjudicate");
    const id = operation(actor, scope.id, input.operationKey);
    const candidateDigest = refDigest([...input.candidates].sort(compareRef));
    return yield* sql
      .withTransaction(
        Effect.gen(function* () {
          yield* reauthorize(actor, scope, "adjudicate");
          if (yield* readIntent(id)) return yield* failure("IDEMPOTENCY_CONFLICT");
          const [prior] = yield* sql<Decision>`
        SELECT conflict_key AS conflictKey, candidate_digest AS candidateDigest,
          winner_id AS recordId, winner_version AS version, recorded_at AS recordedAt
        FROM slp_memory_adjudications WHERE operation_id = ${id}
      `.pipe(store);
          const eligible = yield* authorizedRows(actor, scope, "adjudicate", yield* select(input));
          const refs = eligible
            .filter((item) => item.effectiveFrom !== null)
            .map(refOf)
            .sort(compareRef);
          if (
            refs.length < 2 ||
            refDigest(refs) !== candidateDigest ||
            !refs.some((item) => compareRef(item, input.winner) === 0)
          )
            return yield* failure("VERSION_CONFLICT");
          if (prior) {
            if (
              prior.candidateDigest !== candidateDigest ||
              prior.conflictKey !== input.conflictKey ||
              compareRef(prior, input.winner) !== 0
            )
              return yield* failure("IDEMPOTENCY_CONFLICT");
            return { operationId: id, winner: refOf(prior), recordedAt: prior.recordedAt };
          }
          const now = yield* Clock.currentTimeMillis;
          yield* sql`
        INSERT INTO slp_memory_adjudications
          (operation_id, scope_id, conflict_key, actor_principal, scope_revision, candidate_digest, winner_id, winner_version, recorded_at)
        VALUES (${id}, ${scope.id}, ${input.conflictKey}, ${actor.principalId}, ${scope.revision}, ${candidateDigest},
          ${input.winner.recordId}, ${input.winner.version}, ${now})
      `.pipe(store);
          return { operationId: id, winner: refOf(input.winner), recordedAt: now };
        }),
      )
      .pipe(
        Effect.mapError((error) =>
          error._tag === "SlpMemoryError" ? error : failure("STORE_ERROR"),
        ),
      );
  });

  return {
    ingest: (actor: Actor, input: IngestInput) => mutate(actor, input),
    correct: (actor: Actor, input: CorrectInput) => mutate(actor, input),
    reconcile,
    abandon,
    read,
    query,
    adjudicate,
  };
}
