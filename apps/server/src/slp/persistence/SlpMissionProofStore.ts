import { SlpTaskReviewCheckout, type SlpEvidencePublication } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { SqlClient } from "effect/sql/SqlClient";

import { slpProofDigest } from "../domain/missions/MissionProof.ts";
import { openEvidenceBundle } from "../evidence/EvidenceBundle.ts";

type Subject = SlpEvidencePublication["subject"];
type Scope = Pick<SlpEvidencePublication, "projectId" | "missionId" | "generation">;
type Execution = ReturnType<typeof openEvidenceBundle>["execution"];
type Proof = {
  readonly subject: Subject;
  readonly execution: Execution;
  readonly checkoutCwd: string | undefined;
};

class SlpMissionProofError extends Schema.TaggedError<SlpMissionProofError>()(
  "SlpMissionProofError",
  { cause: Schema.Defect() },
) {}

const proofJson = Schema.fromJsonString(Schema.Unknown);
const encodeProofJson = Schema.encodeEffect(proofJson);
const decodeProofJson = Schema.decodeEffect(proofJson);
const decodeCheckout = Schema.decodeUnknownSync(Schema.fromJsonString(SlpTaskReviewCheckout), {
  onExcessProperty: "error",
});

function readBundle(
  publisher: string,
  target: Scope & { readonly subject: Subject },
  bytes: Uint8Array,
  digest: string,
) {
  const bundle = openEvidenceBundle(
    { principalId: publisher, role: "TEST_CONTROLLER" },
    bytes,
    digest,
  );
  // A bundle reader cannot publish a controller's proof under a different identity.
  const envelope: { controller?: unknown } = JSON.parse(Buffer.from(bytes).toString("utf8"));
  if (envelope.controller !== publisher || bundle.execution.verdict !== "PASS") {
    throw new Error("Independent PASS publication required");
  }
  const { subject } = target;
  let checkoutCwd: string | undefined;
  if (subject.kind === "task-review") {
    const checkoutArtifact = bundle.artifacts.get(subject.checkoutRef);
    if (
      !checkoutArtifact ||
      checkoutArtifact.producer !== publisher ||
      !bundle.artifacts.has(subject.outputsRef)
    ) {
      throw new Error("Independent checkout and output evidence required");
    }
    const checkout = decodeCheckout(checkoutArtifact.bytes.toString("utf8"));
    if (
      checkout.projectId !== target.projectId ||
      checkout.missionId !== target.missionId ||
      checkout.generation !== target.generation ||
      checkout.taskId !== subject.taskId ||
      checkout.attemptId !== subject.attemptId ||
      checkout.reviewId !== subject.reviewId ||
      checkout.criterionId !== subject.criterionId ||
      checkout.checkoutRef !== subject.checkoutRef ||
      checkout.outputsRef !== subject.outputsRef ||
      !bundle.execution.actions.some(
        (action) => action.exitCode === 0 && action.cwd === checkout.cwd,
      )
    ) {
      throw new Error("Checkout attestation does not match the review scope and execution");
    }
    checkoutCwd = checkout.cwd;
  }
  return { execution: bundle.execution, checkoutCwd };
}

export function makeSlpMissionProofStore(sql: SqlClient) {
  const decodePublication = (publisher: string, input: SlpEvidencePublication) =>
    Effect.try({
      try: () => {
        const bytes = Buffer.from(input.bundleBase64, "base64");
        if (bytes.toString("base64") !== input.bundleBase64)
          throw new Error("Noncanonical bundle encoding");
        return { bytes, ...readBundle(publisher, input, bytes, input.bundleDigest) };
      },
      catch: (cause) => new SlpMissionProofError({ cause }),
    });

  const record = Effect.fn("SlpMissionProofStore.record")(function* (
    publisher: string,
    input: SlpEvidencePublication,
    bytes: Uint8Array,
  ) {
    const { projectId, missionId, generation, subject, bundleDigest } = input;
    const wireSubject = yield* encodeProofJson(subject);
    const digestInput = yield* encodeProofJson([
      projectId,
      missionId,
      generation,
      publisher,
      wireSubject,
      bundleDigest,
    ]);
    const evidenceRef = "slp:proof:" + slpProofDigest(digestInput).slice(7);
    yield* sql`
      INSERT INTO slp_mission_proofs (
        project_id, mission_id, generation, proof_id, publisher_id, bundle_digest, subject_json, bundle_bytes
      ) VALUES (${projectId}, ${missionId}, ${generation}, ${evidenceRef}, ${publisher}, ${bundleDigest}, ${wireSubject}, ${bytes})
      ON CONFLICT (project_id, mission_id, proof_id) DO NOTHING
    `;
    return { evidenceRef, bundleDigest };
  });

  const read = Effect.fn("SlpMissionProofStore.read")(function* (
    scope: Scope,
    evidenceRef: string,
  ) {
    const [entry] = yield* sql<{
      publisher: string;
      digest: string;
      subject: string;
      bytes: Uint8Array;
    }>`
      SELECT publisher_id AS publisher, bundle_digest AS digest, subject_json AS subject, bundle_bytes AS bytes
      FROM slp_mission_proofs
      WHERE project_id = ${scope.projectId} AND mission_id = ${scope.missionId}
        AND generation = ${scope.generation} AND proof_id = ${evidenceRef}
    `;
    if (!entry) return undefined;
    return yield* decodeProofJson(entry.subject).pipe(
      Effect.flatMap((value) => {
        const subject = value as Subject;
        return Effect.try({
          try: (): Proof => ({
            subject,
            ...readBundle(entry.publisher, { ...scope, subject }, entry.bytes, entry.digest),
          }),
          catch: (cause) => new SlpMissionProofError({ cause }),
        });
      }),
      Effect.orElseSucceed(() => undefined),
    );
  });

  return { decodePublication, record, read };
}

export function matchesExecutedCriterion(
  execution: Execution,
  evidence: { readonly environmentRef: string; readonly command: string },
  checkoutRef?: string,
) {
  return (
    execution.environment?.hostAlias === evidence.environmentRef &&
    execution.actions.some(
      (action) =>
        action.exitCode === 0 &&
        (checkoutRef === undefined || action.cwd === checkoutRef) &&
        action.argv.join(" ") === evidence.command,
    )
  );
}
