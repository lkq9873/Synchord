import { describe, expect, it } from "vitest";

import { companionAnswer, companionDrop, companionReply } from "./companionRequests";
import type { MachineStatus } from "../../src/machineStatus";

const STATUS: MachineStatus = {
  connection: "connected",
  liveCount: 2,
  pendingApprovals: 2,
  sessions: [
    { sessionId: "s1", agent: "codex", displayName: "Codex", title: "Fix the build", state: "approval" },
    { sessionId: "s2", agent: "claude", displayName: "Claude Code", title: "Plan", state: "approval" },
  ],
  approvals: [
    { sessionId: "s1", approvalId: "a1", title: "Run a command", detail: "npm test", options: [{ optionId: "allow", label: "Allow" }, { optionId: "deny", label: "Deny" }], simple: true },
    { sessionId: "s2", approvalId: "a2", title: "Approve the plan", options: [{ optionId: "yes", label: "Yes" }], simple: false },
  ],
};

describe("what the companion may ask of the workbench", () => {
  it("passes words only for a conversation it shows, trimmed and bounded", () => {
    expect(companionReply({ sessionId: "s1", text: "  also run the linter \n" }, STATUS)).toEqual({ sessionId: "s1", text: "also run the linter" });
    expect(() => companionReply({ sessionId: "elsewhere", text: "hi" }, STATUS)).toThrow();
    expect(() => companionReply({ sessionId: "s1", text: "   " }, STATUS)).toThrow();
    expect(() => companionReply({ sessionId: "s1", text: "x".repeat(4001) }, STATUS)).toThrow();
  });

  it("answers only a simple approval it shows, with one of that approval's options", () => {
    expect(companionAnswer({ sessionId: "s1", approvalId: "a1", optionId: "deny" }, STATUS)).toEqual({ sessionId: "s1", approvalId: "a1", optionId: "deny" });
    // A plan asks for more than a call: it is answered in the workbench.
    expect(() => companionAnswer({ sessionId: "s2", approvalId: "a2", optionId: "yes" }, STATUS)).toThrow();
    expect(() => companionAnswer({ sessionId: "s1", approvalId: "a1", optionId: "always" }, STATUS)).toThrow();
    expect(() => companionAnswer({ sessionId: "s2", approvalId: "a1", optionId: "allow" }, STATUS)).toThrow();
  });

  it("hands over at most eight named files of at most 8 MiB, for a conversation it shows or none", () => {
    const file = (name: string, size = 3) => ({ name, type: "text/plain", lastModified: 1, bytes: new Uint8Array(size) });
    expect(companionDrop({ files: [file("notes.txt")] }, STATUS).files[0]).toMatchObject({ name: "notes.txt", bytes: new Uint8Array(3) });
    expect(companionDrop({ sessionId: "s1", files: [{ ...file("a.txt"), bytes: new ArrayBuffer(2) }] }, STATUS).files[0].bytes).toBeInstanceOf(Uint8Array);
    expect(() => companionDrop({ sessionId: "elsewhere", files: [file("a.txt")] }, STATUS)).toThrow();
    expect(() => companionDrop({ files: [] }, STATUS)).toThrow();
    expect(() => companionDrop({ files: Array.from({ length: 9 }, (_, index) => file(`${index}.txt`)) }, STATUS)).toThrow();
    expect(() => companionDrop({ files: [file("../secret")] }, STATUS)).toThrow();
    expect(() => companionDrop({ files: [file("big.bin", 8 * 1024 * 1024 + 1)] }, STATUS)).toThrow();
  });
});
