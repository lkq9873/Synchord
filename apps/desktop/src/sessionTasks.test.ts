import { describe, expect, it } from "vitest";
import { activeBackgroundCount, backgroundableTools, projectSessionTasks, runningCommandTools, toolsInBackground } from "./sessionTasks";
import type { SessionTasks } from "./generated/SessionTasks";
import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { SessionEvent } from "./generated/SessionEvent";

const tasks: SessionTasks = { observing: true, items: [{ id: "foreground", description: "Command", toolCallId: "tool", originTurnId: "turn", backgrounded: false, ambient: false }], liveBackground: [
  { id: "work", description: "Work", ambient: false }, { id: "watch", description: "Watch", ambient: true },
] };
const snapshot: SessionSnapshot = { sessionId: "session", workspaceRoot: "workspace", workspacePath: "/tmp", transport: "native", seq: 10, runtime: "ready", configOptions: [], commands: [], acceptsImagePrompts: false, acceptsTurnSteering: true, turns: [], tasks };

describe("session task state", () => {
  it("counts the authoritative live set and excludes ambient tasks", () => {
    expect(activeBackgroundCount(tasks)).toBe(1);
    expect(activeBackgroundCount({ ...tasks, observing: false })).toBe(0);
    expect(activeBackgroundCount({ ...tasks, liveBackground: [] })).toBe(0);
  });
  it("keeps compacted task data and ignores older or foreign events", () => {
    const replacement: SessionTasks = { observing: true, items: [], liveBackground: [] };
    const change: SessionEvent = { sessionId: "session", seq: 9, event: { type: "tasks_changed", tasks: replacement } };
    expect(projectSessionTasks(snapshot, [change, { ...change, sessionId: "other", seq: 11 }])).toBe(tasks);
    expect(projectSessionTasks(snapshot, [{ ...change, seq: 11 }])).toBe(replacement);
    const disconnected = projectSessionTasks(snapshot, [{ sessionId: "session", seq: 12, event: { type: "agent_exited", exit_code: null } }]);
    expect(disconnected?.items).toEqual(tasks.items);
    expect(activeBackgroundCount(disconnected)).toBe(0);
  });
  it("only offers backgrounding for this turn's registered foreground tool", () => {
    expect([...backgroundableTools(tasks, "turn")]).toEqual(["tool"]);
    expect([...backgroundableTools(tasks, "another-turn")]).toEqual([]);
    expect([...backgroundableTools({ ...tasks, liveBackground: [{ id: "foreground", description: "Command", ambient: false }] }, "turn")]).toEqual([]);
    // Muse Code's own word for an ended task is an ending too.
    expect([...backgroundableTools({ ...tasks, items: [{ ...tasks.items[0], status: "cancelled" }] }, "turn")]).toEqual([]);
  });
  it("names the tools running in the background with their tasks, while observed", () => {
    const muse: SessionTasks = { observing: true, liveBackground: [{ id: "item-1", description: "Run sleep", ambient: false }], items: [
      { id: "item-1", description: "Run sleep", toolCallId: "muse-item-1", originTurnId: "turn", backgrounded: true, status: "running", ambient: false },
      { id: "item-2", description: "Done", toolCallId: "muse-item-2", originTurnId: "turn", backgrounded: true, status: "completed", ambient: false },
    ] };
    expect([...toolsInBackground(muse)]).toEqual([["muse-item-1", "item-1"]]);
    expect(toolsInBackground({ ...muse, observing: false }).size).toBe(0);
    expect(toolsInBackground(undefined).size).toBe(0);
  });

  // Grok Build's Ctrl+B: its running command, by tool call, before it is among its tasks.
  it("finds the commands running in a turn, a later event without its kind or detail still one", () => {
    const tool = (seq: number, turnId: string, id: string, status: "pending" | "in_progress" | "completed", extra: object = {}): SessionEvent =>
      ({ sessionId: "session", seq, turnId, event: { type: "tool_call", tool_call_id: id, title: id, status, ...extra } } as SessionEvent);
    const events = [
      tool(1, "turn", "sleep", "pending", { kind: "execute" }),
      tool(2, "turn", "sleep", "in_progress"),
      tool(3, "turn", "build", "in_progress", { detail: { type: "command", command: "cargo build", cwd: "/repo" } }),
      tool(4, "turn", "read", "in_progress", { kind: "read" }),
      tool(5, "turn", "done", "in_progress", { kind: "execute" }),
      tool(6, "turn", "done", "completed"),
      tool(7, "earlier", "old", "in_progress", { kind: "execute" }),
    ];
    expect(runningCommandTools(events, "turn")).toEqual(["sleep", "build"]);
    expect(runningCommandTools(events, undefined)).toEqual([]);
  });
});
