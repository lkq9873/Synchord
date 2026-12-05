import { describe, expect, it } from "vitest";
import { shortDuration, taskKind, taskState } from "./taskPresentation";

describe("what a task is and how it stands", () => {
  it("names a subagent, a workflow and a schedule from what the Agent reported; the rest are commands", () => {
    expect(taskKind({ kind: "subagent" })).toBe("subagent");
    expect(taskKind({ kind: "local_agent" })).toBe("subagent");
    // A task that takes words or names its model speaks for itself.
    expect(taskKind({ kind: "local_bash", acceptsMessages: true })).toBe("subagent");
    expect(taskKind({ model: "grok-4.5" })).toBe("subagent");
    expect(taskKind({ kind: "local_workflow" })).toBe("workflow");
    expect(taskKind({ workflowName: "audit-routes" })).toBe("workflow");
    expect(taskKind({ kind: "loop" })).toBe("schedule");
    expect(taskKind({ kind: "local_bash" })).toBe("command");
    expect(taskKind({})).toBe("command");
  });

  it("says running from what the service observes, and otherwise what the Agent last said", () => {
    expect(taskState({ status: "completed", exitCode: 0 }, true)).toBe("running");
    expect(taskState({ status: "completed", exitCode: 0 }, false)).toBe("done");
    // A command that completed with a failing exit code failed.
    expect(taskState({ status: "completed", exitCode: 1 }, false)).toBe("failed");
    expect(taskState({ status: "failed" }, false)).toBe("failed");
    expect(taskState({ exitCode: 2 }, false)).toBe("failed");
    expect(taskState({ error: "boom" }, false)).toBe("failed");
    // A stop is a stop, though the Agent words it as an error.
    expect(taskState({ status: "cancelled", error: "Child task cancelled" }, false)).toBe("stopped");
    expect(taskState({ status: "killed" }, false)).toBe("stopped");
    expect(taskState({ status: "waitingApproval" }, false)).toBe("waiting");
    expect(taskState({ exitCode: 0 }, false)).toBe("done");
    // Nothing reported, or a status not known yet, is unknown, never done.
    expect(taskState({}, false)).toBe("unknown");
    expect(taskState({ status: "vendor_future_state" }, false)).toBe("unknown");
  });

  it("says a duration in seconds, minutes or hours", () => {
    const words = { seconds: (n: number) => `${n} s`, minutes: (n: number) => `${n} min`, hours: (n: number) => `${n} h` };
    expect(shortDuration(400, words)).toBe("0 s");
    expect(shortDuration(48_000, words)).toBe("48 s");
    expect(shortDuration(720_000, words)).toBe("12 min");
    expect(shortDuration(5_400_000, words)).toBe("1.5 h");
  });
});
