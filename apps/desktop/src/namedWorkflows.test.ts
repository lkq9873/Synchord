import { describe, expect, it } from "vitest";
import { NAMED_WORKFLOWS_KEY, readNamedWorkflows, writeNamedWorkflows } from "./namedWorkflows";

describe("named workflows", () => {
  it("round trips a bounded reviewed fan-out recipe", () => {
    let raw: string | null = null;
    const workflow = { id: "workflow-1", name: "Implementation review", agentSessionIds: ["one", "two"] };
    expect(writeNamedWorkflows([workflow], { setItem: (key, value) => { expect(key).toBe(NAMED_WORKFLOWS_KEY); raw = value; } })).toBe(true);
    expect(readNamedWorkflows({ getItem: () => raw })).toEqual([workflow]);
  });

  it("rejects unknown fields and undersized recipes", () => {
    expect(readNamedWorkflows({ getItem: () => JSON.stringify({ schemaVersion: 1, workflows: [{ id: "x", name: "x", agentSessionIds: ["one"], command: "rm" }] }) })).toEqual([]);
  });
});
