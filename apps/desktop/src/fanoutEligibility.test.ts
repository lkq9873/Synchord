import { describe, expect, it } from "vitest";

import type { DurableSession } from "./generated/DurableSession";
import { canOpenFanout, eligibleFanoutSessions } from "./fanoutEligibility";

function session(id: string, path: string, overrides: Partial<DurableSession> = {}): DurableSession {
  return { sessionId: id, workspaceRoot: `root-${id}`, workspacePath: path, agent: "codex", agentVersion: "1", transport: "native", title: id, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 1, ...overrides };
}

describe("fan-out eligibility", () => {
  it("takes idle conversations, running or not, outside workspaces where a turn runs", () => {
    const sessions = [session("a", "/work/a"), session("b", "/work/b"), session("c", "/work/b"), session("d", "/work/d"), session("e", "/work/e")];
    // `a` was never started; `b` and `c` share a workspace; `d` runs a turn
    // and `e` sits beside nothing.
    const live = new Set(["b", "c", "d"]);
    const activity = { b: "ready", c: "ready", d: "running" } as const;
    expect(eligibleFanoutSessions(sessions, live, activity).map((item) => item.sessionId)).toEqual(["a", "b", "c", "e"]);
    expect(canOpenFanout(sessions, live, activity)).toBe(true);
  });

  it("leaves out archived conversations, retired routes and exited Agents", () => {
    const sessions = [
      session("archived", "/work/a", { archived: true }),
      session("retired", "/work/b", { transport: "acp" }),
      session("exited", "/work/c"),
      session("kept", "/work/d"),
    ];
    const eligible = eligibleFanoutSessions(sessions, new Set(["exited"]), { exited: "exited" });
    expect(eligible.map((item) => item.sessionId)).toEqual(["kept"]);
    expect(canOpenFanout(sessions, new Set(["exited"]), { exited: "exited" })).toBe(false);
  });

  it("needs two workspaces", () => {
    const sessions = [session("a", "/work/a"), session("b", "/work/a")];
    expect(canOpenFanout(sessions, new Set(), {})).toBe(false);
    expect(canOpenFanout([...sessions, session("c", "/work/c")], new Set(), {})).toBe(true);
  });
});
