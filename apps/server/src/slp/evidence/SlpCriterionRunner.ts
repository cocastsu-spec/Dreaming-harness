// @effect-diagnostics-next-line nodeBuiltinImport:off -- The Codex shell is installed in the OS user's runtime cache.
import { userInfo } from "node:os";
// @effect-diagnostics-next-line nodeBuiltinImport:off -- Select the native shell's exact path syntax.
import * as path from "node:path";
import { SlpCommandError, SlpPrepareAssignmentInput, SlpId, type SlpCommand, type SlpEvidencePublication } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import { slpProofDigest } from "../domain/missions/MissionProof.ts";
import type { SlpAuthenticatedContext } from "../persistence/SlpCommandUow.ts";
import { readFrozenSlpPacket } from "../persistence/SlpIntentStore.ts";
import type { makeSlpMissionReviewStore } from "../persistence/SlpMissionReviewStore.ts";
import { makeSlpMissionProofStore } from "../persistence/SlpMissionProofStore.ts";
import { createEvidenceBundle, type ExecutionDetails } from "./EvidenceBundle.ts";

const task = SlpPrepareAssignmentInput.fields.target;
const commit = Schema.String.check(Schema.isPattern(/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/u));
export const SlpCriterionInput = Schema.Struct({
  target: task, criterionId: SlpId,
  kind: Schema.Literals(["stage-handback", "task-review", "mission-integration"]),
  candidateCommit: Schema.optionalKey(commit),
});
export const SlpStageMergeInput = Schema.Struct({ target: task });
const evidence = Schema.Struct({ criterionId: SlpId, evidenceRef: SlpId, environmentRef: SlpId,
  command: Schema.String, verdict: Schema.Literals(["PASS", "FAIL"]) });
export const SlpCriterionOutcome = Schema.Union([
  Schema.Struct({ state: Schema.Literal("RUN_IN_NATIVE_SHELL"), shellCommand: Schema.String,
    cwd: Schema.String, expected: Schema.String }),
  Schema.Struct({ state: Schema.Literal("OBSERVED"), reviewId: Schema.NullOr(SlpId),
    checkoutRef: SlpId, outputsRef: SlpId, criterionEvidence: evidence, expected: Schema.String, actual: Schema.String }),
]);
export const SlpStageMergeOutcome = Schema.Union([
  Schema.Struct({ state: Schema.Literal("RUN_IN_NATIVE_SHELL"), shellCommand: Schema.String, cwd: Schema.String,
    source: commit, position: Schema.Number }),
  Schema.Struct({ state: Schema.Literal("MERGES_ATTEMPTED"), acceptedHeads: Schema.Array(commit) }),
]);
type Input = typeof SlpCriterionInput.Type;
type Target = Input["target"];
type ReviewStore = ReturnType<typeof makeSlpMissionReviewStore>;
type Observation = { id: string; input: string; exitCode: number; output: string; started: string; ended: string; ordinal: number };
type Subject = SlpEvidencePublication["subject"];
const deny = (code: SlpCommandError["code"], detail?: string) => new SlpCommandError(detail ? {code, detail} : {code});
const mapError = (error: unknown) => Schema.is(SlpCommandError)(error) ? error : deny("STORE_ERROR");
const key = (data: unknown) => slpProofDigest(JSON.stringify(data)).slice(7);
const displayCommand = (argv: readonly string[]) => argv.join(" ");

function criterionArgs(ref: string): readonly string[] | undefined {
  try {
    const argv: unknown = JSON.parse(ref);
    if (Array.isArray(argv) && argv.length > 0 && argv.length <= 64 &&
        argv.every((arg): arg is string => typeof arg === "string" && arg.length > 0 && !/[\x00-\x1f]/u.test(arg)))
      return argv;
  } catch { /* Older declarative refs remain readable. An executor needs a pinned argv. */ }
  return undefined;
}

function nativeShell(cwd: string, branch: string, argv: readonly string[], head?: string, ancestors: readonly string[] = []) {
  // The provider runs these commands with its normal permission/approval policy. The server
  // only reads native command projections. A missing, edited or interrupted command is not a receipt.
  if (process.platform === "win32") {
    const quote = (s: string) => "'" + s.replaceAll("'", "''") + "'";
    const git = "& (Get-Command git.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source";
    const guarded = [
      "$ErrorActionPreference='Stop'", "Set-Location -LiteralPath " + quote(cwd),
      "if ((" + git + " symbolic-ref --short HEAD) -cne " + quote(branch) + ") { exit 125 }",
    ];
    if (head) guarded.push("if ((" + git + " rev-parse HEAD) -cne " + quote(head) + ") { exit 125 }",
      "if ((" + git + " status --porcelain --untracked-files=normal)) { exit 125 }");
    for (const parent of ancestors) guarded.push(git + " merge-base --is-ancestor " + quote(parent) + " HEAD", "if ($LASTEXITCODE -ne 0) { exit 125 }");
    const exe = "& (Get-Command " + quote(argv[0]!) + " -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source";
    const cmd = exe + " " + argv.slice(1).map(quote).join(" ");
    const commands = [...guarded, cmd, "$slpExit=$LASTEXITCODE", ...(head ? guarded : []), "exit $slpExit"];
    return commands.join("; ");
  }
  const quote = (s: string) => "'" + s.replaceAll("'", "'\\''") + "'";
  const prefix = ["cd " + quote(cwd) + " || exit 125", "[ \"$(git symbolic-ref --short HEAD)\" = " + quote(branch) + " ] || exit 125"];
  if (head) prefix.push("[ \"$(git rev-parse HEAD)\" = " + quote(head) + " ] || exit 125",
    "[ -z \"$(git status --porcelain --untracked-files=normal)\" ] || exit 125");
  for (const parent of ancestors) prefix.push("git merge-base --is-ancestor " + quote(parent) + " HEAD || exit 125");
  return [...prefix, argv.map(quote).join(" "), "slpExit=$?", ...(head ? prefix : []), "exit \"$slpExit\""].join("; ");
}

// Codex installs its own PowerShell in the account's runtime cache. Launches can
// override USERPROFILE for the Mission, while the native shell stays in that cache.
const codexPowerShell = (() => {
  if (process.platform !== "win32") return undefined;
  try {
    return path.join(userInfo().homedir, ".cache", "codex-runtimes", "codex-primary-runtime",
      "dependencies", "native", "powershell", "pwsh.exe");
  } catch {
    // A service without a user profile can still verify the other native display forms.
    return undefined;
  }
})();

// Codex renders argv for display, switching quotes around shell metacharacters.
// Render only the trusted expected values. Never parse or execute the observed text.
function codexDisplayArgument(value: string) {
  let quote = "";
  let result = "";
  for (const char of value) {
    const next = "$`!".includes(char) ? "'" : char === "'" ? '"' : quote || '"';
    if (next !== quote) {
      result += quote + next;
      quote = next;
    }
    if (quote === '"' && (char === '"' || char === "\\")) result += "\\";
    result += char;
  }
  return result + quote;
}

export function sameNativeCommand(input: string, expected: string) {
  if (codexPowerShell && input === codexDisplayArgument(codexPowerShell) + " -Command " + codexDisplayArgument(expected)) return true;
  if (input === expected) return true;
  if (codexPowerShell && input === '"' + codexPowerShell + '" -Command "' + expected + '"') return true;
  // Codex can project the complete invocation of the OS shell instead of only its script.
  const safePosix = ["bash", "/bin/bash", "/usr/bin/bash", "sh", "/bin/sh", "zsh", "/bin/zsh"];
  const safeWindows = ["powershell.exe", "pwsh.exe",
    (process.env.SystemRoot ?? "C:\\Windows") + "\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
    (process.env.ProgramFiles ?? "C:\\Program Files") + "\\PowerShell\\7\\pwsh.exe"];
  const bashQuoted = "'" + expected.replaceAll("'", "'\\''") + "'";
  for (const shell of safePosix) {
    if ([" -lc ", " -c "].some((flags) => input === shell + flags + bashQuoted)) return true;
  }
  // Match the full display string. Extra shell commands, variables and redirections are rejected.
  for (const shell of safeWindows) for (const program of [shell, '"' + shell + '"']) {
    for (const flags of [" -Command ", " -NoProfile -Command ", " -NoLogo -NoProfile -Command "]) {
      if ([expected, '"' + expected + '"', "'" + expected.replaceAll("'", "''") + "'"].some(
        (script) => input === program + flags + script)) return true;
    }
  }
  return false;
}

interface Run {
  runId: string; threadId: string; messageId: string; actorId: string; leaseId: string; environment: string;
  packet: string; digest: string; originalPacket: string; originalDigest: string; provider: string; mcpSessionId: string;
}

export function makeSlpCriterionRunner(sql: SqlClient, reviews: ReviewStore) {
  const proofs = makeSlpMissionProofStore(sql);
  const currentAttempt = (t: Target) => sql<{
    reviewId: string | null; reviewerId: string | null; owner: string; assignment: string;
    workspace: string; handback: string | null; decision: string | null; stagePlan: string | null; pins: string | null;
    status: string; revision: string | null;
  }>`SELECT r.review_id AS reviewId,r.reviewer_id AS reviewerId,r.engineer_id AS owner,r.assignment_id AS assignment,
    r.workspace_ref AS workspace,r.handback_json AS handback,r.review_decision_json AS decision,t.status,
    p.operation_id AS stagePlan,p.accepted_heads_json AS pins,json_extract(r.revision_json,'$.operationId') AS revision
    FROM slp_mission_review_attempts r JOIN slp_tasks t USING(project_id,mission_id,task_id)
    JOIN slp_missions m USING(project_id,mission_id)
    LEFT JOIN slp_integration_plans p ON p.project_id=r.project_id AND p.mission_id=r.mission_id AND p.task_id=r.task_id AND p.generation=m.generation
    WHERE r.project_id=${t.projectId} AND r.mission_id=${t.missionId} AND r.task_id=${t.taskId}
    AND r.attempt_id=${t.attemptId} AND t.current_attempt_id=r.attempt_id AND m.generation=${t.generation}
    AND m.status='RUNNING' AND t.status<>'STOPPED'`;

  const runFor = (t: Target, operationId: string, actorId: string) => sql<Run>`
    SELECT i.native_run_id AS runId,i.thread_id AS threadId,i.message_id AS messageId,s.actor_id AS actorId,
      b.resource_lease_ref AS leaseId,b.environment_id AS environment,s.provider_instance_id AS provider,s.mcp_session_id AS mcpSessionId,
      i.frozen_json AS packet,i.forward_payload_digest AS digest,
      initial.frozen_json AS originalPacket,initial.forward_payload_digest AS originalDigest
    FROM slp_dispatch_intents i JOIN slp_runtime_bindings b USING(binding_id)
    JOIN slp_dispatch_intents initial ON initial.binding_id=i.binding_id AND initial.action='start' AND initial.state='ACCEPTED'
    JOIN slp_turn_slots s ON s.binding_id=i.binding_id AND s.thread_id=i.thread_id AND s.run_id=i.native_run_id
      AND s.message_id=i.message_id AND s.generation=i.generation AND s.actor_id=${actorId}
    JOIN orchestration_command_receipts cr ON cr.command_id=i.native_receipt_ref AND cr.aggregate_id=i.thread_id
      AND cr.aggregate_kind='thread' AND cr.status='accepted' AND
      ((i.action='start' AND cr.command_type='thread.create' AND cr.command_id=i.command_id)
       OR (cr.command_type='message.dispatch' AND cr.command_id=coalesce(i.related_command_id,i.command_id)))
    JOIN orchestration_v2_projection_messages msg ON msg.thread_id=i.thread_id AND msg.run_id=i.native_run_id
      AND msg.message_id=i.message_id AND msg.role='user' AND msg.streaming=0
    JOIN slp_role_launches l ON l.actor_id=s.actor_id AND l.thread_id=s.thread_id AND l.run_id=s.run_id
      AND l.planned_operation_id=i.operation_id AND l.provider_session_id=s.mcp_session_id AND l.generation=s.generation
    JOIN slp_message_permits p ON p.intent_id=i.intent_id AND p.binding_id=b.binding_id AND p.message_id=i.message_id AND p.enqueue_state='ENQUEUED'
    JOIN orchestration_v2_projection_runs n ON n.run_id=i.native_run_id AND n.thread_id=i.thread_id AND json_extract(n.payload_json,'$.userMessageId')=i.message_id
    WHERE i.project_id=${t.projectId} AND i.mission_id=${t.missionId} AND i.generation=${t.generation}
      AND i.operation_id=${operationId} AND i.action IN ('start','continue') AND i.state='ACCEPTED'
      AND s.state IN ('ENQUEUED','RELEASED')`;

  const workspace = (run: Run) => {
    const original = readFrozenSlpPacket(run.originalPacket,run.originalDigest);
    readFrozenSlpPacket(run.packet,run.digest);
    const { input, plan } = original;
    if (!input?.launch || typeof input.prompt !== "string" || !plan) throw deny("STALE_EVIDENCE");
    const start = { input: { ...input, launch: input.launch }, plan };
    const launch = input.launch.workspace;
    if (launch?.type !== "existing_worktree" || typeof launch.worktreePath !== "string" ||
        !path.isAbsolute(launch.worktreePath) || !launch.branch) throw deny("STALE_EVIDENCE");
    return { cwd: String(launch.worktreePath), branch: String(launch.branch), start };
  };

  const observations = (run: Run, withOutput = true) => sql<Observation>`
    SELECT item.turn_item_id AS id,json_extract(item.payload_json,'$.input') AS input,
      json_extract(item.payload_json,'$.exitCode') AS exitCode,
      CASE WHEN ${withOutput ? 1 : 0}=1 THEN coalesce(json_extract(item.payload_json,'$.output'),'') ELSE '' END AS output,item.ordinal,
      coalesce(json_extract(item.payload_json,'$.startedAt'),item.updated_at) AS started,
      coalesce(json_extract(item.payload_json,'$.completedAt'),item.updated_at) AS ended
    FROM orchestration_v2_projection_turn_items item JOIN orchestration_v2_projection_runs n ON n.run_id=item.run_id AND n.thread_id=item.thread_id
    JOIN orchestration_v2_projection_run_attempts a ON a.attempt_id=json_extract(n.payload_json,'$.activeAttemptId') AND a.run_id=n.run_id
    JOIN orchestration_v2_projection_provider_turns turn ON turn.provider_turn_id=item.provider_turn_id
      AND turn.thread_id=item.thread_id AND turn.run_attempt_id=a.attempt_id AND turn.provider_thread_id=item.provider_thread_id
    WHERE item.run_id=${run.runId} AND item.thread_id=${run.threadId} AND item.type='command_execution'
      AND item.status IN ('completed','failed') AND json_type(item.payload_json,'$.exitCode')='integer'
      AND json_extract(n.payload_json,'$.userMessageId')=${run.messageId}
      AND json_extract(turn.payload_json,'$.nativeTurnRef.strength')='strong'
      AND length(json_extract(turn.payload_json,'$.nativeTurnRef.nativeId'))>0
    ORDER BY item.ordinal`;

  const merge = Effect.fn("SlpCriterionRunner.merge")(function* (t: Target, actor: SlpAuthenticatedContext) {
    const [row] = yield* currentAttempt(t);
    if (!row?.stagePlan || !row.pins || row.owner !== actor.principalId || actor.role !== "Engineer" ||
        !actor.native || !["ASSIGNED","IN_PROGRESS"].includes(row.status)) return yield* deny("SCOPE_DENIED");
    const [run] = yield* runFor(t, row.stagePlan, row.owner);
    if (!run || run.threadId !== actor.native.credential.threadId) return yield* deny("STALE_EVIDENCE");
    const { cwd, branch } = workspace(run);
    const pins: { acceptedCommit: string }[] = JSON.parse(row.pins);
    const shas = pins.map((pin) => pin.acceptedCommit);
    const items = yield* observations(run, false);
    let previous = -1;
    for (const [index, sha] of shas.entries()) {
      const shellCommand = nativeShell(cwd, branch, ["git","-c","core.hooksPath=" + (process.platform === "win32" ? "NUL" : "/dev/null"),"merge","--no-edit","--no-autostash","--",sha], undefined, shas.slice(0,index));
      const item = items.find((candidate) => candidate.ordinal > previous && sameNativeCommand(candidate.input,shellCommand) &&
        (candidate.exitCode === 0 || candidate.exitCode === 1));
      if (!item) return { state: "RUN_IN_NATIVE_SHELL", cwd, shellCommand, source: sha, position: index + 1 } as const;
      previous = item.ordinal;
    }
    return { state: "MERGES_ATTEMPTED", acceptedHeads: shas } as const;
  }, Effect.mapError(mapError));

  const runCriterion = Effect.fn("SlpCriterionRunner.run")(function* (input: Input, actor: SlpAuthenticatedContext) {
    const { target: t, kind, criterionId } = input;
    const [row] = yield* currentAttempt(t);
    const graph = yield* reviews.latestGraph(t);
    const contract = graph?.tasks.find((entry) => entry.taskId === t.taskId);
    const criterion = graph?.criteria.find((entry) => entry.id === criterionId);
    if (!row || !graph || !contract?.criteriaIds.includes(criterionId) || !criterion || !actor.native)
      return yield* deny("SCOPE_DENIED");
    const checkingStage = kind === "stage-handback";
    const publishingMission = kind === "mission-integration";
    if (checkingStage) {
      if (!row.stagePlan || row.owner !== actor.principalId || actor.role !== "Engineer" || !input.candidateCommit ||
          row.handback || !["ASSIGNED","IN_PROGRESS"].includes(row.status))
        return yield* deny("SCOPE_DENIED");
    } else if (publishingMission) {
      if (actor.role !== "Lead" || !row.stagePlan || row.status !== "ACCEPTED" ||
          !graph.integrationCriteria.includes(criterionId) || !row.decision) return yield* deny("SCOPE_DENIED");
    } else if (actor.role !== "Reviewer" || actor.principalId !== row.reviewerId || row.status !== "REVIEWING" ||
        row.decision || row.owner === actor.principalId) return yield* deny("SCOPE_DENIED");

    const handback = row.handback ? JSON.parse(row.handback) : undefined;
    const candidate = checkingStage ? input.candidateCommit : handback?.commit;
    if (!Schema.is(commit)(candidate) || (!checkingStage && input.candidateCommit !== undefined &&
        input.candidateCommit !== candidate)) return yield* deny("STALE_EVIDENCE");
    const operation = checkingStage ? row.revision ?? row.stagePlan : row.reviewId;
    const actorId = checkingStage ? row.owner : row.reviewerId;
    if (!operation || !actorId) return yield* deny("STALE_EVIDENCE");
    const runs = yield* runFor(t, operation, actorId);
    const run = runs[0];
    if (runs.length !== 1 || !run || (!publishingMission && (run.threadId !== actor.native.credential.threadId ||
        run.mcpSessionId !== actor.native.credential.providerSessionId || run.provider !== actor.native.credential.providerInstanceId)))
      return yield* deny("ATTEMPT_ADMISSION_PENDING");
    const { cwd, branch, start } = workspace(run);
    const pinned = checkingStage ? undefined : JSON.parse(start.input.prompt!);
    if (!checkingStage && (!pinned?.checkout?.workspaceRef || pinned.checkout.workspaceRef === row.workspace ||
        pinned.checkout.cwd !== cwd || pinned.checkout.branch !== branch || pinned.checkout.baseCommit !== candidate ||
        pinned.checkout.manifestDigest !== start.plan.effectiveProfileRef || pinned.reviewRequest?.reviewId !== row.reviewId ||
        pinned.handback?.artifactDigest !== handback?.artifactDigest || typeof pinned.outputsPath !== "string" ||
        !path.isAbsolute(pinned.outputsPath) || !path.relative(cwd,pinned.outputsPath).startsWith("..")))
      return yield* deny("STALE_EVIDENCE");
    const argv = criterionArgs(criterion.oracleRef);
    if (!argv) return yield* deny("VALIDATION_ERROR", "A runnable criterion requires a pinned JSON array of executable and arguments in oracleRef.");
    const shellCommand = nativeShell(cwd, branch, argv, candidate);
    const items = yield* observations(run);
    const item = items.findLast((item) => sameNativeCommand(item.input, shellCommand));
    if (!item) {
      if (publishingMission) return yield* deny("PROOF_REQUIRED");
      return { state: "RUN_IN_NATIVE_SHELL", expected: criterion.expectedBehavior, cwd, shellCommand } as const;
    }
    if (item.exitCode === 125) return yield* deny("STALE_EVIDENCE", "Could not verify the exact clean checkout before and after this check.");
    const observation = {
      criterionId, candidateCommit: candidate, runId: run.runId, itemId: item.id, threadId: run.threadId,
      command: displayCommand(argv), exitCode: item.exitCode, outputDigest: slpProofDigest(item.output),
    };
    const verdict = item.exitCode === 0 ? "PASS" as const : "FAIL" as const;
    const actual = "Exit " + item.exitCode + ". Native output " + observation.outputDigest;
    const observationRef = "slp:observation:" + key(observation);
    const checkoutRef = "slp:checkout:" + key([operation, cwd, pinned?.checkout.workspaceRef ?? row.workspace]);
    const outputsRef = "slp:outputs:" + key([operation, pinned?.outputsPath ?? run.leaseId]);
    let evidenceRef = observationRef;
    const command = argv.join(" ");
    if (!checkingStage && verdict === "PASS") {
      if (!row.reviewId || !handback) return yield* deny("STALE_EVIDENCE");
      let subject: Subject = { kind: "task-review", criterionId, taskId: t.taskId, attemptId: t.attemptId,
        reviewId: row.reviewId, checkoutRef, outputsRef };
      let packageDigest: string = handback.artifactDigest;
      if (publishingMission) {
        const manifest = yield* reviews.outputManifest(graph);
        const decision = JSON.parse(row.decision!);
        const previous = decision.criterionEvidence?.find((fact: { criterionId: string }) => fact.criterionId === criterionId);
        const proof = previous?.evidenceRef ? yield* proofs.read(t, previous.evidenceRef) : undefined;
        if (!manifest || !proof || decision.verdict !== "PASS" || !decision.applied ||
            decision.reviewedCommit !== candidate || decision.artifactDigest !== handback.artifactDigest ||
            proof.subject.kind !== "task-review" || proof.subject.reviewId !== row.reviewId ||
            proof.subject.checkoutRef !== checkoutRef || proof.subject.outputsRef !== outputsRef ||
            proof.subject.criterionId !== criterionId || proof.execution.executionId !== observationRef ||
            proof.execution.candidateCommit !== candidate || proof.checkoutCwd !== cwd)
          return yield* deny("STALE_EVIDENCE");
        subject = { kind: "mission-integration", graphVersion: graph.graphVersion,
          outputManifestDigest: manifest.digest, criterionId };
        packageDigest = manifest.digest;
      }
      // This principal is internal to the observer. No credential or principal supplied by
      // the model can sign evidence. It reads immutable T3 native results, never model text.
      const publisher = "slp:controller:" + key([run.environment,t.projectId]);
      const execution: ExecutionDetails = {
        schemaVersion: 1, executionId: observationRef, caseId: criterionId,
        requirementIds: [publishingMission ? "R1-S15" : "R1-S13"], scope: "D1", verdict,
        capabilityState: "SUPPORTED", candidateCommit: candidate, packageDigest,
        specDigest: slpProofDigest(JSON.stringify(criterion)), fixtureDigest: slpProofDigest(JSON.stringify(argv)),
        oracleVersion: "slp-native-command-v1", resourceLeaseId: run.leaseId,
        environment: { os: process.platform, architecture: process.arch, hostAlias: run.environment,
          backend: "t3-orchestration-v2", backendVersion: "2", imageDigest: null, runtimeVersions: [],
          toolchainManifestDigest: slpProofDigest(JSON.stringify([run.provider, start.input.model])),
          permissionManifestDigest: slpProofDigest(JSON.stringify([start.input.launch.runtimeMode, start.input.launch.interactionMode, run.digest])) },
        dependencyModes: [{dependency: "native-command-projection", mode: "LIVE", version: "2"}],
        actions: [{ argv, cwd, exitCode: item.exitCode }], expected: criterion.expectedBehavior,
        actual, independentOracle: "Exact native shell command and completed provider command exit in the pinned checkout",
        startedAt: item.started, endedAt: item.ended, blocker: null,
        limitations: ["Single R1 Mission criterion on the current local candidate."],
      };
      const attachment = (id: string, value: unknown) => {
        const bytes = Buffer.from(JSON.stringify(value));
        return { id, bytes, mediaType: "application/json", digest: slpProofDigest(bytes), producer: publisher, redactionChecked: true };
      };
      // Raw command output remains in the scoped T3 turn. The bundle carries its hash and authoritative item ID.
      const files = [attachment(outputsRef, observation)];
      if (subject.kind === "task-review") files.push(attachment(checkoutRef, {
        projectId: t.projectId, missionId: t.missionId, generation: t.generation, ...subject, cwd }));
      const bundle = yield* Effect.try({
        try: () => createEvidenceBundle({role: "TEST_CONTROLLER", principalId: publisher}, [actor.principalId], execution, files),
        catch: () => deny("PROOF_REQUIRED", "The native observation could not be encoded as criterion evidence."),
      });
      const published = yield* reviews.publishEvidence({ projectId:t.projectId,missionId:t.missionId,
        generation:t.generation,subject,bundleDigest:bundle.digest,bundleBase64:bundle.bytes.toString("base64") },publisher);
      evidenceRef = published.evidenceRef;
    }
    return { state: "OBSERVED", reviewId: row.reviewId, checkoutRef, outputsRef,
      criterionEvidence: {criterionId, evidenceRef, command, environmentRef: run.environment, verdict},
      expected: criterion.expectedBehavior, actual: verdict === "FAIL" ? actual + "\n" + item.output.slice(-2048) : actual,
    } as const;
  }, Effect.mapError(mapError));

  const checkStageHandback = Effect.fn("SlpCriterionRunner.checkStageHandback")(function* (
    command: Extract<SlpCommand,{action:"slp.task.handback"}>, actor: SlpAuthenticatedContext,
  ) {
    const target = command.target;
    const [row] = yield* currentAttempt(target);
    if (!row?.stagePlan) return;
    if (!command.payload.runInstructions?.trim()) return yield* deny("PROOF_REQUIRED", "Supply tested local run instructions.");
    const merges = yield* merge(target,actor);
    if (merges.state !== "MERGES_ATTEMPTED") return yield* deny("PROOF_REQUIRED", "Complete the ordered native merges first.");
    const graph = yield* reviews.latestGraph(target);
    const task = graph?.tasks.find((entry) => entry.taskId === target.taskId);
    if (!task?.criteriaIds.length) return yield* deny("INVALID_GRAPH");
    for (const criterionId of task.criteriaIds) {
      const result = yield* runCriterion({kind:"stage-handback",target,criterionId,candidateCommit:command.payload.commit},actor);
      if (result.state !== "OBSERVED" || result.criterionEvidence.verdict !== "PASS" || !command.payload.evidence.some((fact) =>
          fact.evidenceRef === result.criterionEvidence.evidenceRef && fact.command === result.criterionEvidence.command &&
          fact.environmentRef === result.criterionEvidence.environmentRef))
        return yield* deny("PROOF_REQUIRED", "Missing a native stage check on the submitted commit.");
    }
  }, Effect.mapError(mapError));

  const checkDecision = Effect.fn("SlpCriterionRunner.checkDecision")(function* (
    command: Extract<SlpCommand, { action: "slp.review.record" }>, actor: SlpAuthenticatedContext,
  ) {
    const { target, payload } = command;
    const graph = yield* reviews.latestGraph(target);
    const relevant = graph?.tasks.find((entry) => entry.taskId === target.taskId)?.criteriaIds;
    // Legacy externally enrolled controller publications retain their established owner checks.
    // Native execution criteria bind claimed observations to this assigned review occurrence.
    const nativeCriteria = graph?.criteria.filter((c) => relevant?.includes(c.id) && criterionArgs(c.oracleRef));
    if (!nativeCriteria?.length) return;
    for (const fact of payload.criterionEvidence) {
      if (!["PASS","FAIL"].includes(fact.verdict) || !nativeCriteria.some((c) => c.id === fact.criterionId)) continue;
      const result = yield* runCriterion({ target, criterionId: fact.criterionId, kind: "task-review" }, actor);
      if (result.state !== "OBSERVED" || result.reviewId !== payload.reviewId ||
          result.checkoutRef !== payload.checkoutRef || result.outputsRef !== payload.outputsRef ||
          result.criterionEvidence.evidenceRef !== fact.evidenceRef || result.criterionEvidence.verdict !== fact.verdict ||
          result.criterionEvidence.environmentRef !== fact.environmentRef || result.criterionEvidence.command !== fact.command)
        return yield* deny("STALE_EVIDENCE");
    }
    // A Reviewer may also report independent inspection findings without claiming a command failed.
    // Whenever a finding cites a native failed check, it must refer to the matching criterion.
    for (const finding of payload.findings) {
      if (finding.evidenceRef.startsWith("slp:observation:") && !payload.criterionEvidence.some((fact) =>
          fact.criterionId === finding.criterionId && fact.evidenceRef === finding.evidenceRef && fact.verdict === "FAIL"))
        return yield* deny("STALE_EVIDENCE");
    }
  }, Effect.mapError(mapError));
  return { merge, runCriterion, checkStageHandback, checkDecision };
}

