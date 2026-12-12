import { describe, expect, it } from "vite-plus/test";

import { workflowAgentIds } from "./WorkflowAgentThreads.ts";

describe("workflowAgentIds", () => {
  it("preserves the digest and ID format of existing workflow turns", () => {
    const key = "abc";
    const id = "workflow:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    expect(workflowAgentIds(key)).toEqual({ commandId: id, messageId: id, threadId: id });
    expect(workflowAgentIds(key)).toEqual(workflowAgentIds(key));
    expect(workflowAgentIds("abcd").commandId).not.toBe(id);
  });
});
