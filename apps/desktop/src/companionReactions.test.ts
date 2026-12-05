import { describe, expect, it } from "vitest";

import { LONG_WORK_MS, mayDoze, trackAllowances, trackSessions, type TrackedSession } from "./companionReactions";
import type { CompanionSessionState, MachineSessionStatus } from "./machineStatus";

const session = (state: CompanionSessionState, id = "s1"): MachineSessionStatus =>
  ({ sessionId: id, agent: "codex", displayName: "Codex", title: "Fix the build", state });

describe("what the companion says", () => {
  it("says nothing of a conversation it has only just been shown", () => {
    const { bubbles, tracked } = trackSessions(new Map(), [session("approval")], 1000);
    expect(bubbles).toEqual([]);
    expect(tracked.get("s1")).toEqual({ state: "approval", since: 1000 });
  });

  it("says a wait, an error, and a finish after work, once each", () => {
    let tracked: Map<string, TrackedSession> = new Map();
    const step = (state: CompanionSessionState, at: number) => {
      const result = trackSessions(tracked, [session(state)], at);
      tracked = result.tracked;
      return result.bubbles.map((bubble) => [bubble.kind, bubble.workedMinutes]);
    };
    expect(step("idle", 0)).toEqual([]);
    expect(step("thinking", 1000)).toEqual([]);
    expect(step("approval", 2000)).toEqual([["approval", undefined]]);
    expect(step("approval", 3000)).toEqual([]);
    expect(step("tool", 4000)).toEqual([]);
    expect(step("completed", 5000)).toEqual([["completed", undefined]]);
    expect(step("thinking", 6000)).toEqual([]);
    expect(step("error", 7000)).toEqual([["error", undefined]]);
    // A finish with no work before it (seen as such already) says nothing.
    expect(step("completed", 8000)).toEqual([]);
  });

  it("says how long a long piece of work took, counting through its approvals", () => {
    let tracked: Map<string, TrackedSession> = new Map([["s1", { state: "idle", since: 0 }]]);
    tracked = trackSessions(tracked, [session("thinking")], 0).tracked;
    tracked = trackSessions(tracked, [session("approval")], 60_000).tracked;
    tracked = trackSessions(tracked, [session("tool")], 120_000).tracked;
    const { bubbles } = trackSessions(tracked, [session("completed")], LONG_WORK_MS + 61_000);
    expect(bubbles.map((bubble) => [bubble.kind, bubble.workedMinutes])).toEqual([["completed", 6]]);
  });

  it("dozes when the computer is left, sooner at night, never while an Agent works or waits", () => {
    const day = new Date(2026, 9, 26, 14, 0).getTime();
    const night = new Date(2026, 9, 26, 2, 0).getTime();
    expect(mayDoze([session("idle")], 599, day)).toBe(false);
    expect(mayDoze([session("idle")], 600, day)).toBe(true);
    expect(mayDoze([], 130, night)).toBe(true);
    expect(mayDoze([session("tool")], 3600, day)).toBe(false);
    expect(mayDoze([session("approval")], 3600, night)).toBe(false);
    // Outside a desktop host nothing says how long it has been.
    expect(mayDoze([], undefined, night)).toBe(false);
  });

  it("says an allowance once it nearly runs out and again when it does, and again after a reset", () => {
    const codex = (usedPercent: number) => [{ agent: "codex", displayName: "Codex", label: "5h", usedPercent }];
    // What it is first shown is where it starts: nothing old is said.
    let { said, bubbles } = trackAllowances(undefined, codex(90), 0);
    expect(bubbles).toEqual([]);
    const step = (usedPercent: number) => {
      const result = trackAllowances(said, usedPercent < 0 ? [] : codex(usedPercent), 1);
      said = result.said;
      return result.bubbles.map((bubble) => [bubble.kind, bubble.usedPercent]);
    };
    expect(step(95)).toEqual([]);
    expect(step(100)).toEqual([["allowance", 100]]);
    expect(step(100)).toEqual([]);
    // Not read this time: what was said of it stays.
    expect(step(-1)).toEqual([]);
    expect(step(100)).toEqual([]);
    // It reset; the next time it nearly runs out is said.
    expect(step(10)).toEqual([]);
    expect(step(81)).toEqual([["allowance", 81]]);
  });
});

