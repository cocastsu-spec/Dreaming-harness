// @effect-diagnostics nodeBuiltinImport:off - Browser authority binds the manifest bytes written by the runbox.
import * as HostProcess from "@t3tools/shared/HostProcess";
import { createHash } from "node:crypto";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";

import * as ServerConfig from "../../config.ts";
import type { PersistentBrowserControlState } from "../../preview/SessionControl.ts";
import * as SlpResourceReservations from "./SlpResourceReservations.ts";

interface BrowserPermit {
  readonly threadId: string;
  readonly projectId: string;
  readonly missionId: string;
  readonly generation: number;
  readonly environmentId: string;
  readonly bindingId: string;
  readonly resourceLeaseRef: string;
  readonly accountUseGrantRef: string;
  readonly grantRevision: number;
  readonly principal: string;
}

export interface SlpBrowserTarget {
  readonly permit: BrowserPermit;
  readonly allocationId: string;
  readonly fencingToken: number;
  readonly storageRoot: string;
  readonly storageRootKey: string;
  readonly allowedOrigin: string;
  readonly tabId: string;
  readonly targetNonce: string;
  readonly control: PersistentBrowserControlState;
}

const Manifest = Schema.Struct({
  manifestDigest: Schema.String,
  handle: Schema.Struct({
    leaseId: Schema.String,
    allocationId: Schema.String,
    hostEpoch: Schema.Int,
    fencingToken: Schema.Int,
  }),
  paths: Schema.Struct({ browser: Schema.String }),
});
const decodeManifest = Schema.decodeUnknownEffect(Schema.fromJsonString(Manifest));
const digest = (value: string) => createHash("sha256").update(value).digest("hex");
const allowedOriginFromKey = (key: string, allocationId: string) => {
  const prefix = `browser-origin:${digest(allocationId)}:`;
  if (!key.startsWith(prefix)) return;
  const value = key.slice(prefix.length);
  const url = URL.parse(value);
  if (url?.origin === value && url.protocol === "http:" && url.hostname === "127.0.0.1" && url.port) {
    return value;
  }
};

const make = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const reservations = yield* SlpResourceReservations.SlpResourceReservations;
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const config = yield* ServerConfig.ServerConfig;
  const hostId = "local:" + (yield* HostProcess.Hostname);

  const authorize = Effect.fn("SlpBrowserSurfaces.authorize")(function* (
    threadId: string,
    environmentId: string,
  ) {
    const [binding] = yield* sql<{ bindingId: string }>`
      SELECT binding_id AS bindingId FROM slp_runtime_bindings
      WHERE thread_id = ${threadId}
    `;
    if (binding === undefined) return { kind: "ordinary" } as const;
    const [permit] = yield* sql<BrowserPermit>`
      SELECT binding.thread_id AS threadId, binding.project_id AS projectId,
        binding.mission_id AS missionId, binding.generation, binding.environment_id AS environmentId,
        binding.binding_id AS bindingId, binding.resource_lease_ref AS resourceLeaseRef,
        binding.account_use_grant_ref AS accountUseGrantRef, binding.grant_revision AS grantRevision,
        resource.principal
      FROM slp_runtime_bindings AS binding
      JOIN slp_missions AS mission ON mission.project_id = binding.project_id
        AND mission.mission_id = binding.mission_id AND mission.generation = binding.generation
      JOIN slp_resource_reservations AS resource ON resource.lease_id = binding.resource_lease_ref
        AND resource.binding_id = binding.binding_id
      WHERE binding.binding_id = ${binding.bindingId} AND binding.environment_id = ${environmentId}
        AND binding.revoked = 0 AND binding.native_run_id IS NOT NULL AND mission.status = 'RUNNING'
    `;
    if (permit === undefined || !(yield* reservations.canDispatch(permit))) {
      return { kind: "blocked" } as const;
    }
    const lease = yield* reservations.inspectOwned(permit, permit.resourceLeaseRef, permit.principal);
    if (
      lease?.allocationEvidence === undefined ||
      lease.state !== "ACTIVE" ||
      lease.hostId !== hostId
    ) {
      return { kind: "blocked" } as const;
    }
    const allowedOrigins = lease.resourceKeys.flatMap((key) => {
      const origin = allowedOriginFromKey(key, lease.allocationId);
      return origin === undefined ? [] : [origin];
    });
    if (allowedOrigins.length !== 1) return { kind: "blocked" } as const;
    return { kind: "owned", permit, lease, allowedOrigin: allowedOrigins[0]! } as const;
  });

  const generation = Effect.fn("SlpBrowserSurfaces.generation")(function* (
    threadId: string,
    environmentId: string,
  ) {
    const grant = yield* authorize(threadId, environmentId);
    if (grant.kind !== "owned") return grant;
    const [row] = yield* sql<{ generation: number }>`
      SELECT generation FROM slp_browser_surfaces WHERE binding_id = ${grant.permit.bindingId}
    `;
    return { kind: "owned", generation: row?.generation ?? 0 } as const;
  });

  const claim = Effect.fn("SlpBrowserSurfaces.claim")(function* (
    threadId: string,
    environmentId: string,
    tabId: string,
    nonce: string,
    generation: number,
  ) {
    const grant = yield* authorize(threadId, environmentId);
    if (grant.kind !== "owned") return;
    const { permit, lease, allowedOrigin } = grant;
    const allocationName = digest(JSON.stringify([
      permit.projectId, permit.missionId, permit.environmentId, permit.generation, lease.id,
      lease.allocationId,
    ])).slice(0, 24);
    const allocationPath = path.join(config.stateDir, "slp-runboxes", allocationName);
    const storageRoot = yield* fs.realPath(path.join(allocationPath, "browser"));
    const runboxRoot = yield* fs.realPath(path.join(config.stateDir, "slp-runboxes"));
    if (path.relative(path.join(runboxRoot, allocationName, "browser"), storageRoot) !== "") return;
    const manifestText = yield* fs.readFileString(path.join(allocationPath, "manifest.json"));
    const manifest = yield* decodeManifest(manifestText);
    const raw: Record<string, unknown> = JSON.parse(manifestText);
    delete raw.manifestDigest;
    if (
      manifest.manifestDigest !== `sha256:${digest(JSON.stringify(raw))}` ||
      lease.allocationEvidence?.manifestDigest !== manifest.manifestDigest ||
      manifest.handle.leaseId !== lease.id ||
      manifest.handle.allocationId !== lease.allocationId ||
      manifest.handle.fencingToken !== lease.fencingToken ||
      manifest.handle.hostEpoch !== lease.hostEpoch ||
      path.relative(manifest.paths.browser, storageRoot) !== ""
    ) return;

    const storageRootKey = digest(path.normalize(storageRoot).toLowerCase());
    if (!lease.resourceKeys.includes(`browser-root:${storageRootKey}`)) return;
    const [control] = yield* sql.withTransaction(Effect.gen(function* () {
      const currentGrant = yield* authorize(threadId, environmentId);
      if (
        currentGrant.kind !== "owned" ||
        currentGrant.permit.bindingId !== permit.bindingId ||
        currentGrant.lease.allocationId !== lease.allocationId ||
        currentGrant.lease.fencingToken !== lease.fencingToken
      ) return [];
      return yield* sql<PersistentBrowserControlState>`
        INSERT INTO slp_browser_surfaces (
          allocation_id, binding_id, host_id, storage_root_key, tab_id, target_nonce, generation
        ) SELECT
          ${lease.allocationId}, ${permit.bindingId}, ${lease.hostId},
          ${storageRootKey}, ${tabId}, ${nonce}, 0
        WHERE ${generation} = 0 OR EXISTS (
          SELECT 1 FROM slp_browser_surfaces WHERE allocation_id = ${lease.allocationId}
        )
        ON CONFLICT (allocation_id) DO UPDATE SET
          tab_id = excluded.tab_id, target_nonce = excluded.target_nonce,
          generation = slp_browser_surfaces.generation + 1
        WHERE slp_browser_surfaces.tab_id IS NULL
          AND slp_browser_surfaces.generation = ${generation}
          AND slp_browser_surfaces.binding_id = excluded.binding_id
          AND slp_browser_surfaces.host_id = excluded.host_id
          AND slp_browser_surfaces.storage_root_key = excluded.storage_root_key
        RETURNING generation, human_session_id AS humanSessionId
      `;
    }));
    if (control === undefined) return;
    return {
      permit, allocationId: lease.allocationId, fencingToken: lease.fencingToken,
      storageRoot, storageRootKey, allowedOrigin, tabId, targetNonce: nonce, control,
    } satisfies SlpBrowserTarget;
  });

  const confirm = Effect.fn("SlpBrowserSurfaces.confirm")(function* (
    target: SlpBrowserTarget,
    webContentsId: number,
    storageRoot: string,
  ) {
    if (webContentsId <= 0 || path.relative(target.storageRoot, storageRoot) !== "") return false;
    const rows = yield* sql`
      UPDATE slp_browser_surfaces SET web_contents_id = ${webContentsId}
      WHERE allocation_id = ${target.allocationId} AND target_nonce = ${target.targetNonce}
        AND web_contents_id IS NULL
      RETURNING allocation_id
    `;
    return rows.length === 1;
  });

  const current = Effect.fn("SlpBrowserSurfaces.current")(function* (
    target: SlpBrowserTarget,
    expected?: PersistentBrowserControlState,
  ) {
    const grant = yield* authorize(target.permit.threadId, target.permit.environmentId);
    if (
      grant.kind !== "owned" ||
      grant.permit.bindingId !== target.permit.bindingId ||
      grant.lease.allocationId !== target.allocationId ||
      grant.lease.fencingToken !== target.fencingToken
    ) return false;
    const [row] = yield* sql<PersistentBrowserControlState>`
      SELECT generation, human_session_id AS humanSessionId FROM slp_browser_surfaces
      WHERE allocation_id = ${target.allocationId} AND tab_id = ${target.tabId}
        AND target_nonce = ${target.targetNonce} AND web_contents_id IS NOT NULL
    `;
    return row !== undefined && (expected === undefined ||
      (row.generation === expected.generation && row.humanSessionId === expected.humanSessionId));
  });

  const persist = Effect.fn("SlpBrowserSurfaces.persist")(function* (
    target: SlpBrowserTarget, previous: PersistentBrowserControlState, next: PersistentBrowserControlState,
  ) {
    return yield* sql.withTransaction(Effect.gen(function* () {
      if (!(yield* current(target, previous))) return false;
      const rows = yield* sql`
        UPDATE slp_browser_surfaces SET generation = ${next.generation},
          human_session_id = ${next.humanSessionId}
        WHERE allocation_id = ${target.allocationId} AND target_nonce = ${target.targetNonce}
          AND generation = ${previous.generation} AND human_session_id IS ${previous.humanSessionId}
        RETURNING allocation_id
      `;
      return rows.length === 1;
    }));
  });

  const release = Effect.fn("SlpBrowserSurfaces.release")(function* (target: SlpBrowserTarget) {
    yield* sql`
      UPDATE slp_browser_surfaces SET tab_id = NULL, target_nonce = NULL, web_contents_id = NULL
      WHERE allocation_id = ${target.allocationId} AND target_nonce = ${target.targetNonce}
    `;
  });

  return { generation, claim, confirm, current, persist, release };
});

export class SlpBrowserSurfaces extends Context.Service<
  SlpBrowserSurfaces,
  Effect.Success<typeof make>
>()("t3/slp/persistence/SlpBrowserSurfaces") {}

export const layer = Layer.effect(SlpBrowserSurfaces, make);
