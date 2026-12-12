import * as Effect from "effect/Effect";
import {
  AuthEvidenceReadScope,
  decodeSlpEvidenceReadRequest,
  decodeSlpEvidenceReadResponse,
  ProjectId,
} from "@t3tools/contracts";

import type { AuthenticatedSession } from "../../auth/EnvironmentAuth.ts";
import { createEvidenceArchive } from "./EvidenceArchive.ts";

import {
  slpEvidenceArchiveRoot,
  slpEvidencePrincipalId,
  slpEvidenceReaders,
} from "./EvidenceAuthority.ts";

const unavailable = { schemaVersion: 1, status: "unavailable" } as const;

export function makeSlpEvidenceReader<E>({
  secretsDir,
  environmentId,
  readersJson,
  isActiveProject,
}: {
  readonly secretsDir: string;
  readonly environmentId: string;
  readonly readersJson: string | undefined;
  readonly isActiveProject: (projectId: ProjectId) => Effect.Effect<boolean, E>;
}) {
  const readers = slpEvidenceReaders(readersJson);
  return (session: AuthenticatedSession | undefined, input: unknown) => {
    if (
      session?.method !== "dpop-access-token" ||
      !session.proofKeyThumbprint ||
      !session.scopes.includes(AuthEvidenceReadScope)
    ) {
      return Effect.succeed(unavailable);
    }

    const principalId = slpEvidencePrincipalId(session.proofKeyThumbprint);
    return Effect.tryPromise({
      try: async () => {
        const { projectId, executionId, artifactId } = decodeSlpEvidenceReadRequest(input);
        const archive = createEvidenceArchive({
          privateRoot: slpEvidenceArchiveRoot(secretsDir),
          canaries: [],
          hasProjectAccess: (candidate, environment, project) =>
            environment === environmentId &&
            readers(project).includes(candidate) &&
            Effect.runPromise(isActiveProject(ProjectId.make(project))),
        });
        const { digest: archiveDigest, execution, artifacts } = await archive.read(
          { principalId, role: "REVIEWER" },
          { environmentId, projectId, executionId },
        );
        const available = { schemaVersion: 1, status: "available", archiveDigest };
        const artifactRef = ({ id, digest, mediaType }: (typeof execution.evidenceRefs)[number]) => {
          const bytes = artifacts.get(id)?.bytes;
          if (bytes === undefined) throw new Error("Missing verified artifact");
          return { id, digest, mediaType, sizeBytes: bytes.byteLength };
        };

        if (artifactId !== undefined) {
          const ref = execution.evidenceRefs.find(({ id }) => id === artifactId);
          const bytes = artifacts.get(artifactId)?.bytes;
          if (ref === undefined || bytes === undefined) return unavailable;
          return decodeSlpEvidenceReadResponse({
            ...available,
            kind: "artifact",
            artifact: artifactRef(ref),
            contentBase64: bytes.toString("base64"),
          });
        }

        const { caseId, requirementIds, scope, verdict, capabilityState, expected, actual } =
          execution;
        return decodeSlpEvidenceReadResponse({
          ...available,
          kind: "manifest",
          manifest: {
            executionId,
            caseId,
            requirementIds,
            scope,
            verdict,
            capabilityState,
            expected,
            actual,
            artifacts: execution.evidenceRefs.map(artifactRef),
          },
        });
      },
      catch: () => unavailable,
    }).pipe(Effect.orElseSucceed(() => unavailable));
  };
}
