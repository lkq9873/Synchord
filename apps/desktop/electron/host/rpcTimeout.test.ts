import { describe, expect, it } from "vitest";

import { callAgentdTimeoutMessage, callAgentdTimeoutMs, callAgentdTimeoutSeconds } from "./rpcTimeout";

/**
 * The ceilings the previous host used, kept as behaviour rather than as a
 * copied table. A host that waits too briefly turns a slow Git status into a
 * recoverable-looking error; one that waits forever is the workbench freeze
 * these numbers exist to prevent.
 */
describe("per-method ceilings", () => {
  it("gives every Desktop request a finite, bounded deadline", () => {
    for (const method of [
      "session.open",
      "session.create",
      "turn.start",
      "turn.enqueue",
      "turn.startNextQueued",
      "git.status",
      "workspace.searchFiles",
      "terminal.open",
      "agent.health",
      "workspace.readFile",
      "state.snapshot",
    ]) {
      expect(callAgentdTimeoutSeconds(method)).toBeGreaterThanOrEqual(10);
      expect(callAgentdTimeoutSeconds(method)).toBeLessThanOrEqual(50);
    }
  });

  it("waits for Codex's answer to a reset, which agentd gives 45 seconds", () => {
    expect(callAgentdTimeoutSeconds("agent.useAllowanceReset")).toBeGreaterThan(45);
  });

  it("waits out a deletion from an Agent's own history: its process started, then the deletion", () => {
    expect(callAgentdTimeoutSeconds("nativeHistory.delete")).toBeGreaterThan(15 + 15 + 3);
  });

  it("waits for today's tokens while the service builds its cache from every record", () => {
    expect(callAgentdTimeoutSeconds("usage.today")).toBeGreaterThan(20);
  });

  it("waits out several deletions from an Agent's own history, done one after another", () => {
    expect(callAgentdTimeoutSeconds("nativeHistory.deleteMany")).toBeGreaterThan(10 * callAgentdTimeoutSeconds("nativeHistory.delete"));
  });

  it("waits out Muse Code going back in a branch, and opening it or the session it was in", () => {
    expect(callAgentdTimeoutSeconds("session.rewindConversation")).toBeGreaterThan(60 + 60 + 2 * 45);
  });

  it("waits out carrying out a plan, which Codex may take minutes to begin", () => {
    expect(callAgentdTimeoutSeconds("session.plan.decide")).toBeGreaterThanOrEqual(180);
  });

  it("waits out opening, reopening and deleting a saved side chat, a native fork or deletion each", () => {
    for (const method of ["session.side.open", "session.side.reopen", "session.side.delete", "session.delete"]) {
      expect(callAgentdTimeoutSeconds(method), method).toBeGreaterThanOrEqual(180);
    }
    // Closing only puts a side away; reading the list is a status read.
    expect(callAgentdTimeoutSeconds("session.side.close")).toBeLessThanOrEqual(50);
    expect(callAgentdTimeoutSeconds("session.side.list")).toBeLessThanOrEqual(50);
  });

  // The purge fell to the default 20 seconds against agentd's 45 and 120.
  it("waits out Claude Code's purge: its plan, then the plan again and the deletion", () => {
    expect(callAgentdTimeoutSeconds("agent.claudePurge.preview")).toBeGreaterThan(45);
    expect(callAgentdTimeoutSeconds("agent.claudePurge.run")).toBeGreaterThan(45 + 120);
  });

  it("waits out the processes an Agent page starts for itself, with no conversation open", () => {
    // Codex's shared app-server started for the call (12 s at most), then the call (10 s).
    for (const method of ["agent.experimentalFeatures.read", "agent.experimentalFeatures.set", "agent.memories.read", "agent.memories.enable", "agent.memories.update", "agent.memories.reset"]) {
      expect(callAgentdTimeoutSeconds(method), method).toBeGreaterThan(12 + 10);
    }
    for (const method of ["agent.museSettings.read", "agent.museSettings.set", "agent.museSettings.setKey"]) {
      expect(callAgentdTimeoutSeconds(method), method).toBeGreaterThan(20);
    }
    // A short-lived Claude Code before and after the write.
    expect(callAgentdTimeoutSeconds("agent.claudeSettings.set")).toBeGreaterThanOrEqual(2 * callAgentdTimeoutSeconds("agent.claudeSettings.read"));
    expect(callAgentdTimeoutSeconds("agent.memoryFiles.setAutoMemory")).toBeGreaterThanOrEqual(40);
    expect(callAgentdTimeoutSeconds("agent.museMaintenance.read")).toBeGreaterThanOrEqual(40);
    // Grok Build started for the page, then agentd's 20 seconds for the change.
    expect(callAgentdTimeoutSeconds("agent.privacy.set")).toBeGreaterThan(20 + 20);
    // An Agent page's commands: Grok Build answering its initialize (agentd waits 20 seconds).
    expect(callAgentdTimeoutSeconds("agent.commands")).toBeGreaterThan(20);
    // Codex's import waits as long without a conversation as with one.
    expect(callAgentdTimeoutSeconds("agent.import.detect")).toBe(callAgentdTimeoutSeconds("session.import.detect"));
    expect(callAgentdTimeoutSeconds("agent.import.run")).toBe(callAgentdTimeoutSeconds("session.import.run"));
    expect(callAgentdTimeoutSeconds("agent.claudeImport.preview")).toBeGreaterThanOrEqual(50);
    expect(callAgentdTimeoutSeconds("agent.claudeImport.run")).toBeGreaterThanOrEqual(120);
  });

  it("lets a session launch wait longer than a status read", () => {
    expect(callAgentdTimeoutSeconds("session.open")).toBeGreaterThan(callAgentdTimeoutSeconds("state.snapshot"));
  });

  it("waits past agentd's own 45s budget for Git and search", () => {
    for (const method of [
      "git.status",
      "git.readDiff",
      "git.history",
      "git.worktree.list",
      "git.worktree.planIntegration",
      "git.mutateHunk",
      "git.worktree.remove",
      "workspace.searchFiles",
      "workspace.suggestFiles",
      "team.merge",
    ]) {
      expect(callAgentdTimeoutSeconds(method), method).toBe(50);
    }
    expect(callAgentdTimeoutSeconds("workspace.readFile")).toBe(20);
  });

  it("waits past a repository hook's five minutes where the person's switch runs them", () => {
    // agentd: the call's 45 seconds and the hooks' 300 (`rpc_budget::with_hooks`).
    for (const method of ["git.mutate", "git.push", "git.switchBranch", "git.worktree.create", "git.worktree.integrate"]) {
      expect(callAgentdTimeoutSeconds(method), method).toBeGreaterThan(45 + 300);
      expect(callAgentdTimeoutSeconds(method), method).toBeLessThanOrEqual(400);
    }
  });

  it("bounds draining a queue like starting a turn, because it starts one", () => {
    expect(callAgentdTimeoutSeconds("turn.startNextQueued")).toBe(callAgentdTimeoutSeconds("turn.start"));
  });

  it("says in the message what timed out and after how long", () => {
    expect(callAgentdTimeoutMessage("session.open")).toContain("session.open");
    expect(callAgentdTimeoutMessage("session.open")).toContain("50s");
    expect(callAgentdTimeoutMs("agentd.initialize")).toBe(10_000);
  });
});
