import { describe, expect, it } from "vitest";

import { attentionEvents, companionState, machineAllowances, machineApproval, phaseFromEvent, projectMachineStatus, sanitizeMachineStatus } from "./machineStatus";
import type { ApprovalRequest } from "./generated/ApprovalRequest";

describe("machine status projection", () => {
  it("maps live activity and phases without including prompts", () => {
    const status = projectMachineStatus({
      connection: "connected",
      liveSessionIds: ["s1", "s2"],
      activity: { s1: "running", s2: "waiting_approval" },
      phases: { s1: "tool" },
      pendingApprovals: 1,
      sessions: [
        { sessionId: "s1", agent: "codex", displayName: "Work Codex", title: "Implement login" },
        { sessionId: "s2", agent: "claude", displayName: "Claude Code", title: "Review" },
        { sessionId: "s3", agent: "muse", displayName: "Muse Code", title: "idle leftover" },
      ],
    });
    expect(status.liveCount).toBe(2);
    expect(status.sessions.map((item) => item.state)).toEqual(["tool", "approval"]);
    expect(JSON.stringify(status)).not.toContain("password");
    expect(status.sessions.some((item) => item.sessionId === "s3")).toBe(false);
  });

  it("keeps completed and error distinct from idle", () => {
    expect(companionState("ready", "completed")).toBe("completed");
    expect(companionState("ready", "error")).toBe("error");
    expect(companionState("exited", "completed")).toBe("exited");
    expect(phaseFromEvent({ type: "agent_thought_chunk", text: "secret" })).toBe("thinking");
    expect(phaseFromEvent({ type: "turn_completed", status: "failed", stop_reason: "boom" })).toBe("error");
  });

  it("sanitizes unknown states and oversized labels", () => {
    const sanitized = sanitizeMachineStatus({
      connection: "weird" as never,
      liveCount: 99,
      pendingApprovals: 99,
      sessions: [{ sessionId: "ok", agent: "codex", displayName: "x".repeat(200), title: "y".repeat(200), state: "root" as never }],
    });
    expect(sanitized.connection).toBe("disconnected");
    expect(sanitized.liveCount).toBe(8);
    expect(sanitized.sessions[0].displayName).toHaveLength(80);
    expect(sanitized.sessions[0].state).toBe("idle");
  });

  it("emits attention only on approval or error transitions", () => {
    const idle = projectMachineStatus({
      connection: "connected", liveSessionIds: ["s1"], activity: { s1: "ready" }, phases: {}, pendingApprovals: 0,
      sessions: [{ sessionId: "s1", agent: "codex", displayName: "Codex", title: "Task" }],
    });
    const approval = projectMachineStatus({
      connection: "connected", liveSessionIds: ["s1"], activity: { s1: "waiting_approval" }, phases: {}, pendingApprovals: 1,
      sessions: [{ sessionId: "s1", agent: "codex", displayName: "Codex", title: "Task" }],
    });
    expect(attentionEvents(idle, approval)).toEqual(["approval"]);
    expect(attentionEvents(approval, approval)).toEqual([]);
  });

  /**
   * The companion answers approvals too: it is shown the call
   * in one line, and whether anything beyond the call is asked.
   */
  it("says an approval's call in one line, and whether it asks for more than the call", () => {
    const base: ApprovalRequest = { sessionId: "s1", turnId: "t1", approvalId: "a1", title: "Run a command", options: [{ optionId: "allow", label: "Allow once" }] };
    expect(machineApproval({ ...base, detail: { tool: { type: "command", command: "npm test" } } })).toEqual({ sessionId: "s1", approvalId: "a1", title: "Run a command", detail: "npm test", options: base.options, simple: true });
    const files = machineApproval({ ...base, detail: { tool: { type: "file_changes", changes: ["a.ts", "b.ts", "c.ts", "d.ts"].map((path) => ({ path, change: "modified" as const })) } } });
    expect(files.detail).toBe("a.ts, b.ts, c.ts, +1");
    expect(machineApproval({ ...base, detail: { tool: { type: "mcp", server: "github", tool: "create_issue" } } }).detail).toBe("github · create_issue");
    expect(machineApproval({ ...base, detail: { escalations: [{ type: "network", host: "example.com" }] } }).simple).toBe(false);
    expect(machineApproval({ ...base, detail: { plan: "1. Do it" } }).simple).toBe(false);
    expect(machineApproval({ ...base, detail: { feedbackOption: "allow" } }).simple).toBe(false);
  });

  it("keeps only approvals of the conversations it shows, bounded, and an account's most used window", () => {
    const status = projectMachineStatus({
      connection: "connected", liveSessionIds: ["s1"], activity: { s1: "waiting_approval" }, phases: {}, pendingApprovals: 2,
      sessions: [{ sessionId: "s1", agent: "codex", displayName: "Codex", title: "Task" }],
      approvals: [
        { sessionId: "s1", turnId: "t1", approvalId: "a1", title: "Run", options: Array.from({ length: 6 }, (_, index) => ({ optionId: `o${index}`, label: `Option ${index}` })), detail: { tool: { type: "command", command: `echo   ${"x".repeat(300)}` } } },
        { sessionId: "elsewhere", turnId: "t2", approvalId: "a2", title: "Run", options: [{ optionId: "o", label: "Allow" }] },
      ],
      allowances: machineAllowances([
        { agent: "codex", displayName: "Codex", quotas: [{ label: "5h", usedPercent: 40 }, { label: "weekly", remainingPercent: 12 }] },
        { agent: "claude", displayName: "Claude Code", quotas: [] },
      ]),
      reviewing: true,
    });
    expect(status.approvals).toHaveLength(1);
    expect(status.approvals![0].options).toHaveLength(4);
    expect(status.approvals![0].detail).toMatch(/^echo x+$/);
    expect(status.approvals![0].detail).toHaveLength(200);
    expect(status.allowances).toEqual([{ agent: "codex", displayName: "Codex", label: "weekly", usedPercent: 88 }]);
    expect(status.reviewing).toBe(true);
    // Without options there is nothing to choose there.
    expect(sanitizeMachineStatus({ ...status, approvals: [{ ...status.approvals![0], options: [] }] }).approvals![0].simple).toBe(false);
  });

  it("keeps today's tokens an Agent's records report, bounded, and none for one without a reading", () => {
    const status = sanitizeMachineStatus({ connection: "connected", liveCount: 0, pendingApprovals: 0, sessions: [],
      today: [
        { agent: "codex", displayName: "Codex", tokens: 1234567.4, partial: false },
        { agent: "claude", displayName: "Claude Code", tokens: 340000, partial: true },
        { agent: "grok", displayName: "Grok Build", tokens: Number.NaN, partial: false },
      ] });
    expect(status.today).toEqual([
      { agent: "codex", displayName: "Codex", tokens: 1234567, partial: false },
      { agent: "claude", displayName: "Claude Code", tokens: 340000, partial: true },
    ]);
  });
});
