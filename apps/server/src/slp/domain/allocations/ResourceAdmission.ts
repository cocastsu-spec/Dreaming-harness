const capacityKeys = ["cpuUnits", "ramMiB", "diskMiB", "pids", "gpuSlots"] as const;
type CapacityKey = (typeof capacityKeys)[number];
type Capacity = Readonly<Record<CapacityKey, number>>;

const profiles = ["WORKTREE", "PROCESS", "CONTAINER", "DESKTOP_GUEST"] as const;
type IsolationProfile = (typeof profiles)[number];

const capabilities = ["filesystem", "network", "credentials", "desktop-input"] as const;
type IsolationCapability = (typeof capabilities)[number];

const priorities = ["high", "normal", "background"] as const;
type Priority = (typeof priorities)[number];

export const rolePreparationPhase = "SLP_ROLE_PREPARATION";
export const initialAssignmentPreparationPhase = "SLP_INITIAL_ASSIGNMENT_PREPARATION";

interface ResourceRequirements {
  readonly profile: IsolationProfile;
  readonly capabilities: readonly IsolationCapability[];
  readonly enforceLimits?: readonly CapacityKey[];
  readonly capacity: Capacity;
  readonly resourceKeys: readonly string[];
  readonly portRange?: readonly [first: number, last: number];
  readonly hostExclusive?: boolean;
}

export interface AccountGrantRef {
  readonly accountId: string;
  readonly grantId: string;
  readonly policyRevision: number;
  readonly permissionGeneration: number;
}

export interface ResourceRequest {
  readonly jobId: string;
  readonly missionId: string;
  readonly taskId: string | null;
  readonly attemptId: string | null;
  readonly phase: string;
  readonly baseCommit: string;
  readonly candidateDigest: string;
  readonly jobGeneration: number;
  readonly authorityRevision: number;
  readonly operationKey: string;
  readonly deadline: number;
  readonly priority: Priority;
  readonly requirements: ResourceRequirements;
  readonly accountGrantRef?: AccountGrantRef;
}

// Resolve authority outside the decision from current owner state, never from request fields.
export interface ResourceAuthority {
  readonly principal: string;
  readonly hostEpoch: number;
  readonly jobGeneration: number;
  readonly authorityRevision: number;
  readonly accountGrant?: {
    readonly ref: AccountGrantRef;
    readonly expiresAt: number;
    readonly maxConcurrent: number;
    readonly writerKey?: string;
  };
}

interface EnforcementProbe {
  readonly profile: IsolationProfile;
  readonly digest: string;
  readonly capabilities: readonly IsolationCapability[];
  readonly enforceableLimits: readonly CapacityKey[];
}

export interface HostBudget {
  readonly hostId: string;
  readonly hostEpoch: number;
  readonly capacity: Capacity;
  readonly reservedForUser: Capacity;
  readonly maxBackgroundLeases: number;
  readonly observedAt: number;
  readonly validUntil: number;
  readonly leaseDurationMs: number;
  readonly probes: readonly EnforcementProbe[];
}

export interface LeaseHandle {
  readonly leaseId: string;
  readonly allocationId: string;
  readonly hostEpoch: number;
  readonly fencingToken: number;
}

export interface AllocationReadback extends LeaseHandle {
  readonly profile: IsolationProfile;
  readonly enforcementProbeDigest: string | null;
  readonly manifestDigest: string;
  readonly effectiveCapabilities: readonly IsolationCapability[];
  readonly effectiveLimits: Readonly<Partial<Capacity>>;
}

export interface DrainEvidence extends LeaseHandle {
  readonly digest: string;
  readonly provisioningFenced: boolean;
  readonly processesStopped: boolean;
  readonly inputFenced: boolean;
  readonly artifactsRetained: boolean;
}

export interface ResourceLease {
  readonly id: string;
  readonly principal: string;
  readonly request: ResourceRequest;
  readonly hostId: string;
  readonly hostEpoch: number;
  readonly allocationId: string;
  readonly resourceKeys: readonly string[];
  readonly capacity: Capacity;
  readonly enforcementProbeDigest: string | null;
  readonly fencingToken: number;
  readonly expiry: number;
  readonly leaseDurationMs: number;
  readonly lastAuthorityAt: number;
  readonly heartbeatAt: number;
  readonly state: "RESERVED" | "PROVISIONING" | "ACTIVE" | "DRAINING" | "QUARANTINED" | "RELEASED";
  readonly allocationEvidence?: AllocationReadback;
  readonly drainEvidence?: DrainEvidence;
}

interface QueuedResourceRequest {
  readonly request: ResourceRequest;
  readonly enqueuedAt: number;
  readonly ordinal: number;
}

export type AdmissionDecision =
  | { readonly state: "RESERVED" | "REPLAYED"; readonly lease: ResourceLease }
  | { readonly state: "QUEUED"; readonly reason: "RESOURCE_UNAVAILABLE" | "BACKGROUND_LIMIT" }
  | {
      readonly state: "BLOCKED";
      readonly reason:
        | "VALIDATION_ERROR"
        | "IDEMPOTENCY_CONFLICT"
        | "DEADLINE_EXPIRED"
        | "STALE_GENERATION"
        | "SCOPE_DENIED"
        | "BLOCKED_ENVIRONMENT"
        | "RESOURCE_LIMIT_UNENFORCEABLE";
    };

interface AdmissionSnapshot {
  readonly request: ResourceRequest;
  readonly authority: ResourceAuthority;
  readonly host: HostBudget;
  readonly leases: readonly ResourceLease[];
  readonly now: number;
  readonly leaseId: string;
  readonly allocationId: string;
}

const isNonNegativeInt = (value: number) => Number.isSafeInteger(value) && value >= 0;
const isPositiveInt = (value: number) => isNonNegativeInt(value) && value > 0;
const isKey = (value: string) =>
  typeof value === "string" && value.length > 0 && value.length <= 256 && value.trim() === value;
const isDigest = (value: string) =>
  typeof value === "string" && /^sha256:[a-f0-9]{64}$/.test(value);
const isCommit = (value: string) =>
  typeof value === "string" && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(value);

function requiredLimits(requirements: ResourceRequirements): readonly CapacityKey[] {
  return [
    ...(requirements.profile === "WORKTREE" ? [] : (["cpuUnits", "ramMiB", "pids"] as const)),
    ...(requirements.enforceLimits ?? []),
  ];
}

function requiredCapabilities(request: ResourceRequest): readonly IsolationCapability[] {
  const { requirements, accountGrantRef } = request;
  // The Worktree grant authorizes a later native handoff. It supplies no Runbox credentials.
  const nativeHandoff =
    [initialAssignmentPreparationPhase, rolePreparationPhase].includes(request.phase) &&
    requirements.profile === "WORKTREE";
  return [
    ...requirements.capabilities,
    ...(requirements.profile === "DESKTOP_GUEST" ? (["desktop-input"] as const) : []),
    ...(accountGrantRef === undefined || nativeHandoff ? [] : (["credentials"] as const)),
  ];
}

const isPort = (port: number) => isPositiveInt(port) && port <= 65_535;
const hasResourceKey = (keys: readonly string[], prefix: string) =>
  keys.some((key) => key.startsWith(prefix) && key.length > prefix.length);

function validRequest(request: ResourceRequest): boolean {
  const { requirements, accountGrantRef } = request;
  const { capacity, portRange } = requirements;
  return (
    [
      request.jobId,
      request.missionId,
      ...(request.phase === rolePreparationPhase &&
      request.taskId === null &&
      request.attemptId === null
        ? []
        : [request.taskId, request.attemptId]),
      request.phase,
      request.operationKey,
    ].every((key) => key !== null && isKey(key)) &&
    isCommit(request.baseCommit) &&
    isDigest(request.candidateDigest) &&
    isNonNegativeInt(request.jobGeneration) &&
    isNonNegativeInt(request.authorityRevision) &&
    isPositiveInt(request.deadline) &&
    priorities.includes(request.priority) &&
    profiles.includes(requirements.profile) &&
    (![initialAssignmentPreparationPhase, rolePreparationPhase].includes(request.phase) ||
      (requirements.profile === "WORKTREE" && accountGrantRef !== undefined)) &&
    requirements.capabilities.every((capability) => capabilities.includes(capability)) &&
    (requirements.enforceLimits ?? []).every((key) => capacityKeys.includes(key)) &&
    capacityKeys.every((key) => isNonNegativeInt(capacity[key])) &&
    [capacity.cpuUnits, capacity.ramMiB, capacity.pids].every(isPositiveInt) &&
    requiredLimits(requirements).every((key) => isPositiveInt(capacity[key])) &&
    requirements.resourceKeys.every(isKey) &&
    (requirements.profile !== "DESKTOP_GUEST" ||
      hasResourceKey(requirements.resourceKeys, "desktop:")) &&
    (portRange === undefined ||
      (portRange.length === 2 &&
        isPort(portRange[0]) &&
        isPort(portRange[1]) &&
        portRange[0] <= portRange[1])) &&
    (requirements.hostExclusive === undefined || typeof requirements.hostExclusive === "boolean") &&
    (accountGrantRef === undefined ||
      (isKey(accountGrantRef.accountId) &&
        isKey(accountGrantRef.grantId) &&
        isNonNegativeInt(accountGrantRef.policyRevision) &&
        isNonNegativeInt(accountGrantRef.permissionGeneration) &&
        hasResourceKey(requirements.resourceKeys, "provider-profile:")))
  );
}

function currentGrant(
  ref: AccountGrantRef | undefined,
  authority: ResourceAuthority,
  now: number,
): boolean {
  if (ref === undefined) return true;
  const grant = authority.accountGrant;
  return (
    grant !== undefined &&
    grant.ref.accountId === ref.accountId &&
    grant.ref.grantId === ref.grantId &&
    grant.ref.policyRevision === ref.policyRevision &&
    grant.ref.permissionGeneration === ref.permissionGeneration &&
    isPositiveInt(grant.maxConcurrent) &&
    isPositiveInt(grant.expiresAt) &&
    grant.expiresAt > now
  );
}

export function normalizeResourceRequest(request: ResourceRequest): ResourceRequest {
  const { requirements, accountGrantRef } = request;
  const { cpuUnits, ramMiB, diskMiB, pids, gpuSlots } = requirements.capacity;
  return {
    jobId: request.jobId,
    missionId: request.missionId,
    taskId: request.taskId,
    attemptId: request.attemptId,
    phase: request.phase,
    baseCommit: request.baseCommit,
    candidateDigest: request.candidateDigest,
    jobGeneration: request.jobGeneration,
    authorityRevision: request.authorityRevision,
    operationKey: request.operationKey,
    deadline: request.deadline,
    priority: request.priority,
    requirements: {
      profile: requirements.profile,
      capabilities: [...new Set(requirements.capabilities)].sort(),
      enforceLimits: [...new Set(requirements.enforceLimits ?? [])].sort(),
      capacity: { cpuUnits, ramMiB, diskMiB, pids, gpuSlots },
      resourceKeys: [...new Set(requirements.resourceKeys)].sort(),
      ...(requirements.portRange === undefined
        ? {}
        : { portRange: [...requirements.portRange] as const }),
      hostExclusive: requirements.hostExclusive ?? false,
    },
    ...(accountGrantRef === undefined
      ? {}
      : {
          accountGrantRef: {
            accountId: accountGrantRef.accountId,
            grantId: accountGrantRef.grantId,
            policyRevision: accountGrantRef.policyRevision,
            permissionGeneration: accountGrantRef.permissionGeneration,
          },
        }),
  };
}

export function resourceRequestIdentity(request: ResourceRequest): string {
  const { requirements, accountGrantRef } = request;
  return JSON.stringify([
    request.jobId,
    request.missionId,
    request.taskId,
    request.attemptId,
    request.phase,
    request.baseCommit,
    request.candidateDigest,
    request.deadline,
    request.priority,
    requirements.profile,
    requirements.capabilities,
    requirements.enforceLimits,
    capacityKeys.map((key) => requirements.capacity[key]),
    requirements.resourceKeys,
    requirements.portRange,
    requirements.hostExclusive,
    accountGrantRef === undefined
      ? null
      : [
          accountGrantRef.accountId,
          accountGrantRef.grantId,
          accountGrantRef.policyRevision,
          accountGrantRef.permissionGeneration,
        ],
  ]);
}

function orderQueueBand(entry: QueuedResourceRequest, now: number, ageIntervalMs: number): number {
  const band = priorities.indexOf(entry.request.priority);
  return Math.max(0, band - Math.floor((now - entry.enqueuedAt) / ageIntervalMs));
}

export function orderAdmissionQueue(
  queue: readonly QueuedResourceRequest[],
  now: number,
  ageIntervalMs: number,
): readonly QueuedResourceRequest[] {
  if (!isNonNegativeInt(now) || !isPositiveInt(ageIntervalMs)) return [];
  return queue
    .filter(
      (entry) =>
        isPositiveInt(entry.ordinal) &&
        isNonNegativeInt(entry.enqueuedAt) &&
        entry.enqueuedAt <= now &&
        now < entry.request.deadline &&
        priorities.includes(entry.request.priority),
    )
    .sort(
      (a, b) =>
        orderQueueBand(a, now, ageIntervalMs) - orderQueueBand(b, now, ageIntervalMs) ||
        a.ordinal - b.ordinal,
    );
}

function expiryAt(
  now: number,
  durationMs: number,
  request: ResourceRequest,
  authority: ResourceAuthority,
): number {
  return Math.min(
    now + durationMs,
    request.deadline,
    request.accountGrantRef === undefined
      ? request.deadline
      : (authority.accountGrant?.expiresAt ?? now),
  );
}

function sharesResource(held: ResourceRequirements, requested: ResourceRequirements): boolean {
  const writer = held.resourceKeys.find((key) => key.startsWith("provider-writer:"));
  const sameWriter = writer !== undefined && requested.resourceKeys.includes(writer);
  return (
    held.hostExclusive === true ||
    requested.hostExclusive === true ||
    held.resourceKeys.some(
      (key) =>
        requested.resourceKeys.includes(key) &&
        !(
          sameWriter &&
          (key === writer ||
            key.startsWith("provider-profile:") ||
            key.startsWith("provider-home:"))
        ),
    ) ||
    (held.portRange !== undefined &&
      requested.portRange !== undefined &&
      held.portRange[0] <= requested.portRange[1] &&
      requested.portRange[0] <= held.portRange[1])
  );
}

// Persist this decision and its capacity reservation in the same owner transaction as the snapshot read.
export function planResourceAdmission(snapshot: AdmissionSnapshot): AdmissionDecision {
  const { authority, host, leases, now, leaseId, allocationId } = snapshot;
  if (!isNonNegativeInt(now) || !isKey(authority.principal) || !validRequest(snapshot.request)) {
    return { state: "BLOCKED", reason: "VALIDATION_ERROR" };
  }
  const request = normalizeResourceRequest(snapshot.request);
  const previous = leases.find(
    (lease) =>
      lease.principal === authority.principal &&
      lease.request.operationKey === request.operationKey,
  );
  if (previous !== undefined) {
    return resourceRequestIdentity(previous.request) === resourceRequestIdentity(request)
      ? { state: "REPLAYED", lease: previous }
      : { state: "BLOCKED", reason: "IDEMPOTENCY_CONFLICT" };
  }
  if (now >= request.deadline) return { state: "BLOCKED", reason: "DEADLINE_EXPIRED" };
  if (
    authority.hostEpoch !== host.hostEpoch ||
    authority.jobGeneration !== request.jobGeneration ||
    authority.authorityRevision !== request.authorityRevision
  ) {
    return { state: "BLOCKED", reason: "STALE_GENERATION" };
  }
  if (!currentGrant(request.accountGrantRef, authority, now)) {
    return { state: "BLOCKED", reason: "SCOPE_DENIED" };
  }
  if (
    !isKey(host.hostId) ||
    !isPositiveInt(host.hostEpoch) ||
    !isNonNegativeInt(host.observedAt) ||
    !isPositiveInt(host.validUntil) ||
    host.observedAt > now ||
    now >= host.validUntil ||
    leases.some((lease) => lease.hostId === host.hostId && lease.lastAuthorityAt > now) ||
    !isPositiveInt(host.leaseDurationMs) ||
    !isNonNegativeInt(host.maxBackgroundLeases) ||
    !capacityKeys.every(
      (key) =>
        isNonNegativeInt(host.capacity[key]) &&
        isNonNegativeInt(host.reservedForUser[key]) &&
        host.reservedForUser[key] <= host.capacity[key],
    )
  ) {
    return { state: "BLOCKED", reason: "BLOCKED_ENVIRONMENT" };
  }
  if (
    ![leaseId, allocationId].every(isKey) ||
    leases.some((lease) => lease.id === leaseId || lease.allocationId === allocationId)
  ) {
    return { state: "BLOCKED", reason: "VALIDATION_ERROR" };
  }

  const { requirements, accountGrantRef } = request;
  const writerKeys = requirements.resourceKeys.filter((key) => key.startsWith("provider-writer:"));
  const shared =
    writerKeys.length === 1 &&
    writerKeys[0] === authority.accountGrant?.writerKey &&
    [initialAssignmentPreparationPhase, rolePreparationPhase].includes(request.phase);
  if (writerKeys.length && !shared) return { state: "BLOCKED", reason: "SCOPE_DENIED" };
  const requestedCapabilities = requiredCapabilities(request);
  const requestedLimits = requiredLimits(requirements);
  const probe = host.probes.find(
    (candidate) =>
      candidate.profile === requirements.profile &&
      isDigest(candidate.digest) &&
      requestedCapabilities.every((capability) => candidate.capabilities.includes(capability)) &&
      requestedLimits.every((key) => candidate.enforceableLimits.includes(key)),
  );
  if (
    (requirements.profile !== "DESKTOP_GUEST" && requestedCapabilities.includes("desktop-input")) ||
    (requirements.profile === "WORKTREE"
      ? requestedCapabilities.length > 0 || requestedLimits.length > 0
      : probe === undefined)
  ) {
    return { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" };
  }

  const held = leases.filter((lease) => lease.state !== "RELEASED");
  const heldHere = held.filter((lease) => lease.hostId === host.hostId);
  if (
    request.priority === "background" &&
    heldHere.filter((lease) => lease.request.priority === "background").length >=
      host.maxBackgroundLeases
  ) {
    return { state: "QUEUED", reason: "BACKGROUND_LIMIT" };
  }
  if (
    held.some(
      (lease) =>
        lease.principal === authority.principal &&
        lease.request.jobId === request.jobId &&
        lease.request.jobGeneration === request.jobGeneration,
    ) ||
    heldHere.some((lease) => sharesResource(lease.request.requirements, requirements)) ||
    capacityKeys.some(
      (key) =>
        requirements.capacity[key] >
        heldHere.reduce(
          (free, lease) => free - lease.capacity[key],
          host.capacity[key] - host.reservedForUser[key],
        ),
    ) ||
    (!shared &&
      accountGrantRef !== undefined &&
      authority.accountGrant !== undefined &&
      held.filter((lease) => lease.request.accountGrantRef?.accountId === accountGrantRef.accountId)
        .length >= authority.accountGrant.maxConcurrent)
  ) {
    return { state: "QUEUED", reason: "RESOURCE_UNAVAILABLE" };
  }

  return {
    state: "RESERVED",
    lease: {
      id: leaseId,
      principal: authority.principal,
      request,
      hostId: host.hostId,
      hostEpoch: host.hostEpoch,
      allocationId,
      resourceKeys: requirements.resourceKeys,
      capacity: requirements.capacity,
      enforcementProbeDigest: requirements.profile === "WORKTREE" ? null : (probe?.digest ?? null),
      fencingToken: 1,
      expiry: expiryAt(now, host.leaseDurationMs, request, authority),
      leaseDurationMs: host.leaseDurationMs,
      lastAuthorityAt: now,
      heartbeatAt: now,
      state: "RESERVED",
    },
  };
}

function matchesHandle(lease: ResourceLease, handle: LeaseHandle): boolean {
  return (
    lease.id === handle.leaseId &&
    lease.allocationId === handle.allocationId &&
    lease.hostEpoch === handle.hostEpoch &&
    lease.fencingToken === handle.fencingToken
  );
}

function copyHandle({ leaseId, allocationId, hostEpoch, fencingToken }: LeaseHandle): LeaseHandle {
  return { leaseId, allocationId, hostEpoch, fencingToken };
}

function currentLease(
  lease: ResourceLease,
  authority: ResourceAuthority,
  handle: LeaseHandle,
  now: number,
): boolean {
  return (
    isNonNegativeInt(now) &&
    now >= lease.lastAuthorityAt &&
    now < lease.expiry &&
    matchesHandle(lease, handle) &&
    authority.principal === lease.principal &&
    authority.hostEpoch === lease.hostEpoch &&
    authority.jobGeneration === lease.request.jobGeneration &&
    authority.authorityRevision === lease.request.authorityRevision &&
    currentGrant(lease.request.accountGrantRef, authority, now)
  );
}

export function startProvisioning(
  lease: ResourceLease,
  authority: ResourceAuthority,
  handle: LeaseHandle,
  now: number,
): ResourceLease | undefined {
  if (!currentLease(lease, authority, handle, now) || lease.state !== "RESERVED") return undefined;
  return { ...lease, state: "PROVISIONING", lastAuthorityAt: now };
}

type ActivationDecision =
  | { readonly state: "ACTIVE"; readonly lease: ResourceLease }
  | {
      readonly state: "BLOCKED";
      readonly reason: "STALE_GENERATION" | "RESOURCE_LIMIT_UNENFORCEABLE";
    };

export function activateLease(
  lease: ResourceLease,
  authority: ResourceAuthority,
  readback: AllocationReadback,
  now: number,
): ActivationDecision {
  if (lease.state !== "PROVISIONING" || !currentLease(lease, authority, readback, now)) {
    return { state: "BLOCKED", reason: "STALE_GENERATION" };
  }
  const { requirements } = lease.request;
  if (
    readback.profile !== requirements.profile ||
    !isDigest(readback.manifestDigest) ||
    readback.enforcementProbeDigest !== lease.enforcementProbeDigest ||
    (readback.profile === "WORKTREE" &&
      (readback.effectiveCapabilities.length > 0 ||
        Object.keys(readback.effectiveLimits).length > 0)) ||
    !readback.effectiveCapabilities.every((capability) => capabilities.includes(capability)) ||
    (readback.profile !== "DESKTOP_GUEST" &&
      readback.effectiveCapabilities.includes("desktop-input")) ||
    !requiredCapabilities(lease.request).every((capability) =>
      readback.effectiveCapabilities.includes(capability),
    ) ||
    !requiredLimits(requirements).every(
      (key) => readback.effectiveLimits[key] === lease.capacity[key],
    ) ||
    !Object.entries(readback.effectiveLimits).every(([key, limit]) =>
      capacityKeys.some(
        (capacityKey) =>
          capacityKey === key && isPositiveInt(limit) && limit <= lease.capacity[capacityKey],
      ),
    )
  ) {
    return { state: "BLOCKED", reason: "RESOURCE_LIMIT_UNENFORCEABLE" };
  }
  return {
    state: "ACTIVE",
    lease: {
      ...lease,
      state: "ACTIVE",
      lastAuthorityAt: now,
      heartbeatAt: now,
      allocationEvidence: {
        ...copyHandle(readback),
        profile: readback.profile,
        enforcementProbeDigest: readback.enforcementProbeDigest,
        manifestDigest: readback.manifestDigest,
        effectiveCapabilities: [...readback.effectiveCapabilities],
        effectiveLimits: { ...readback.effectiveLimits },
      },
    },
  };
}

export function canUseLease(
  lease: ResourceLease,
  authority: ResourceAuthority,
  handle: LeaseHandle,
  now: number,
): boolean {
  return lease.state === "ACTIVE" && currentLease(lease, authority, handle, now);
}

export function renewLease(
  lease: ResourceLease,
  authority: ResourceAuthority,
  handle: LeaseHandle,
  now: number,
  boundAssignment = false,
): ResourceLease | undefined {
  if (!canUseLease(lease, authority, handle, now) || now <= lease.heartbeatAt) return undefined;
  return {
    ...lease,
    expiry:
      boundAssignment &&
      authority.accountGrant &&
      [initialAssignmentPreparationPhase, rolePreparationPhase].includes(lease.request.phase)
        ? Math.min(now + lease.leaseDurationMs, authority.accountGrant.expiresAt)
        : expiryAt(now, lease.leaseDurationMs, lease.request, authority),
    lastAuthorityAt: now,
    heartbeatAt: now,
  };
}

// Stop and fenced drain rely on ownership and readback even during clock rollback.
export function fenceLease(lease: ResourceLease): ResourceLease {
  if (lease.state === "DRAINING" || lease.state === "QUARANTINED" || lease.state === "RELEASED") {
    return lease;
  }
  return { ...lease, state: "DRAINING", fencingToken: lease.fencingToken + 1 };
}

export function releaseLease(lease: ResourceLease, evidence: DrainEvidence): ResourceLease {
  if (lease.state !== "DRAINING" && lease.state !== "QUARANTINED") return lease;
  if (
    !matchesHandle(lease, evidence) ||
    !isDigest(evidence.digest) ||
    evidence.provisioningFenced !== true ||
    evidence.processesStopped !== true ||
    evidence.inputFenced !== true ||
    evidence.artifactsRetained !== true
  ) {
    return { ...lease, state: "QUARANTINED" };
  }
  return {
    ...lease,
    state: "RELEASED",
    drainEvidence: {
      ...copyHandle(evidence),
      digest: evidence.digest,
      provisioningFenced: true,
      processesStopped: true,
      inputFenced: true,
      artifactsRetained: true,
    },
  };
}
