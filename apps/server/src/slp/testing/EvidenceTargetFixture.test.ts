import assert from "node:assert/strict";
import { it } from "vite-plus/test";

it("M14-T02 target model reads request and committed effect counts separately", async () => {
  const { makeEvidenceTargetFixture } = await import("./EvidenceTargetFixture.ts");
  const target = makeEvidenceTargetFixture();
  assert.equal(target.submit("a"), "COMMITTED");
  assert.equal(target.submit("a"), "REPLAY");
  assert.equal(target.submit("b"), "COMMITTED");
  assert.deepEqual(target.readback(), [
    { businessKey: "a", rawRequests: 2, committed: 1 },
    { businessKey: "b", rawRequests: 1, committed: 1 },
  ]);
});

it("W02C local HTTP distinguishes lost ACK retries from the duplicate-effect mutant", async () => {
  const { makeEvidenceTargetFixture, startEvidenceTargetFixture } =
    await import("./EvidenceTargetFixture.ts");
  const { checkEvidenceOracle } = await import("../evidence/EvidenceOracle.ts");
  const target = makeEvidenceTargetFixture({ duplicateBusinessKey: "mutant" });
  const server = await startEvidenceTargetFixture(target, { loseFirstAck: true });
  console.info("W02C fixture endpoint", new URL(server.url).host);
  try {
    const send = (businessKey: string) =>
      fetch(server.url, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ businessKey }),
      });
    await assert.rejects(send("lost-ack"));
    assert.deepEqual(target.readback(), [
      { businessKey: "lost-ack", rawRequests: 1, committed: 1 },
    ]);
    const retry = await send("lost-ack");
    assert.equal(retry.status, 200);
    assert.deepEqual(await retry.json(), { status: "REPLAY" });
    assert.deepEqual(target.readback(), [
      { businessKey: "lost-ack", rawRequests: 2, committed: 1 },
    ]);

    const owner = { targetId: "mission:fixture", generation: 4, state: "STOPPED" };
    const expected = { ...owner, committed: [{ businessKey: "lost-ack", count: 1 }] };
    assert.deepEqual(
      checkEvidenceOracle(expected, { owner, projection: owner, effects: target.readback() }),
      [],
    );

    for (const _ of [1, 2]) {
      const response = await send("mutant");
      assert.equal(response.status, 200);
      assert.deepEqual(await response.json(), { status: "COMMITTED" });
    }
    assert.deepEqual(target.readback(), [
      { businessKey: "lost-ack", rawRequests: 2, committed: 1 },
      { businessKey: "mutant", rawRequests: 2, committed: 2 },
    ]);
    const expectedWithMutant = {
      ...expected,
      committed: [...expected.committed, { businessKey: "mutant", count: 1 }],
    };
    assert.deepEqual(
      checkEvidenceOracle(expectedWithMutant, {
        owner,
        projection: owner,
        effects: target.readback(),
      }),
      ["COMMITTED_EFFECT_MISMATCH"],
    );
    assert.equal((await fetch(server.url)).status, 404);
  } finally {
    await server.close();
  }
});
