import { describe, expect, it, vi } from "vitest";

import type { SessionTasks } from "./generated/SessionTasks";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamHead } from "./generated/TeamHead";
import { updateKey } from "./taskShelf";
import { backgroundFailures, loadClearedTasks, loadSeenFailures, markShown, saveClearedTasks, saveSeenFailures, summarizeBackground, withSeenFailures } from "./backgroundWork";

const member = (sessionId: string, status: TeamHead["status"]): TeamHead => ({ handle: `h${sessionId}`, sessionId, agent: "codex", title: sessionId, status, startedAtUnixMs: 1, live: status === "running" });
const team = (heads: TeamHead[]): SessionTeam => ({ leadSessionId: "lead", settings: { enabled: true, members: [{ agent: "codex" }], minutesPerHead: 30, worktrees: false }, leadRoute: "tool", heads });
const tasks: SessionTasks = {
  observing: true,
  items: [
    { id: "build", description: "Build", ambient: false, status: "running" },
    { id: "test", description: "Test", ambient: false, status: "completed", exitCode: 1 },
    { id: "lint", description: "Lint", ambient: false, status: "stopped", exitCode: 130 },
    { id: "deploy", description: "Deploy", ambient: false, status: "failed" },
  ],
  liveBackground: [{ id: "build", description: "Build", ambient: false }, { id: "watch", description: "Watch", ambient: true }],
};

describe("background work", () => {
  it("counts running tasks, not watchers, and members at work", () => {
    const summary = summarizeBackground(tasks, team([member("a", "running"), member("b", "completed")]), new Set(), new Set());
    expect(summary.running).toBe(2);
    expect(summary.any).toBe(true);
    expect(markShown(summary)).toBe(true);
  });

  it("takes a failure, not a stop, and forgets what the user has seen", () => {
    const failures = backgroundFailures(tasks, team([member("a", "failed"), member("b", "interrupted"), member("c", "stopped")]));
    expect(failures).toEqual(["task:deploy", "member:a", "member:b"]);
    const seen = new Set(["task:deploy", "member:a"]);
    expect(summarizeBackground(tasks, team([member("a", "failed"), member("b", "interrupted")]), new Set(), seen).failed).toEqual(["member:b"]);
  });

  it("lists a command's exit but raises only handed-off work that failed", () => {
    const ran: SessionTasks = {
      observing: true,
      liveBackground: [],
      items: [
        { id: "agy", description: "cargo test", ambient: false, kind: "command", status: "failed", exitCode: 101 },
        { id: "grok", description: "npm test", ambient: false, kind: "bash", status: "completed", exitCode: 1 },
        { id: "claude", description: "make", ambient: false, kind: "local_bash", status: "failed" },
        { id: "codex", description: "pytest", ambient: false, status: "failed", cwd: "/work" },
        { id: "helper", description: "Research", ambient: false, kind: "subagent", status: "failed" },
        { id: "flow", description: "Release", ambient: false, kind: "local_workflow", status: "error" },
      ],
    };
    expect(backgroundFailures(ran, undefined)).toEqual(["task:helper", "task:flow"]);
  });

  it("keeps what was looked at across starts, the latest last, and bounded", () => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, value: string) => { store.set(key, value); } });
    try {
      let seen = withSeenFailures({}, "a", ["task:x"]);
      seen = withSeenFailures(seen, "b", ["member:m"]);
      expect(withSeenFailures(seen, "b", ["member:m"])).toBe(seen);
      seen = withSeenFailures(seen, "a", ["task:x", "task:y"]);
      expect(Object.keys(seen)).toEqual(["b", "a"]);
      saveSeenFailures(seen);
      expect(loadSeenFailures()).toEqual({ b: ["member:m"], a: ["task:x", "task:y"] });
      saveSeenFailures(Object.fromEntries(Array.from({ length: 205 }, (_, n) => [`s${n}`, ["task:t"]])));
      const kept = loadSeenFailures();
      expect(Object.keys(kept)).toHaveLength(200);
      expect(kept.s4).toBeUndefined();
      expect(kept.s204).toEqual(["task:t"]);
      store.set("synchord.desktop.seenBackgroundFailures.v1", "not json");
      expect(loadSeenFailures()).toEqual({});
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("names the members waiting for the user", () => {
    const summary = summarizeBackground(undefined, team([member("a", "running"), member("b", "running")]), new Set(["b", "elsewhere"]), new Set());
    expect(summary.waiting).toEqual(["b"]);
  });

  it("keeps the mark while there is anything to see, and none when there never was", () => {
    const quiet = summarizeBackground({ ...tasks, items: [], liveBackground: [] }, team([member("a", "completed")]), new Set(), new Set());
    expect(quiet.running).toBe(0);
    expect(markShown(quiet)).toBe(true);
    const nothing = summarizeBackground(undefined, undefined, new Set(), new Set());
    expect(nothing.any).toBe(false);
    expect(markShown(nothing)).toBe(false);
  });

  // Once what finished is cleared, the mark goes with it.
  it("drops the mark once everything finished is cleared, and keeps it while anything is at hand", () => {
    const done: SessionTasks = { observing: true, liveBackground: [], lastMessage: "All done.", items: [
      { id: "lint", description: "Lint", ambient: false, kind: "local_bash", status: "completed", exitCode: 0 },
      { id: "child", description: "Child", ambient: false, kind: "subagent", status: "failed" },
    ] };
    const cleared = new Set(["task:lint", "task:child", updateKey("All done.")]);
    // The failure is looked at; all of it cleared: nothing left to see.
    const gone = summarizeBackground(done, undefined, new Set(), new Set(["task:child"]), cleared);
    expect(gone.any).toBe(false);
    expect(markShown(gone)).toBe(false);
    // A failure not looked at still warns, cleared or not.
    expect(markShown(summarizeBackground(done, undefined, new Set(), new Set(), cleared))).toBe(true);
    // A member, or the Agent's new word, keeps it.
    expect(summarizeBackground(done, team([member("a", "completed")]), new Set(), new Set(["task:child"]), cleared).any).toBe(true);
    expect(summarizeBackground({ ...done, lastMessage: "One more." }, undefined, new Set(), new Set(["task:child"]), cleared).any).toBe(true);
  });

  it("keeps what was cleared across starts, and bounded", () => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, value: string) => { store.set(key, value); } });
    try {
      expect(loadClearedTasks()).toEqual({});
      saveClearedTasks({ a: ["task:x"], empty: [] });
      expect(loadClearedTasks()).toEqual({ a: ["task:x"] });
      saveClearedTasks(Object.fromEntries(Array.from({ length: 105 }, (_, n) => [`s${n}`, ["task:t"]])));
      expect(Object.keys(loadClearedTasks())).toHaveLength(100);
      store.set("synchord.desktop.clearedBackgroundTasks.v1", "not json");
      expect(loadClearedTasks()).toEqual({});
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
