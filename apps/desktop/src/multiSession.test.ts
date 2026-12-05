import { describe, expect, it } from "vitest";

import { dismissedApproval, enqueueApproval, removeSessionApprovals, shouldRenderSessionEvent, visibleSavedSessions, type PendingApproval } from "./multiSession";
import type { DurableSession } from "./generated/DurableSession";

const approval = (rpcId: number, sessionId: string): PendingApproval => ({
  rpcId,
  request: { sessionId, turnId: `turn-${sessionId}`, approvalId: `approval-${rpcId}`, title: "Write", options: [] },
});

describe("multi-session ownership", () => {
  it("renders only events owned by the active session", () => {
    const event = { sessionId: "two", seq: 1, event: { type: "agent_message_chunk" as const, text: "hello" } };
    expect(shouldRenderSessionEvent("one", event)).toBe(false);
    expect(shouldRenderSessionEvent("two", event)).toBe(true);
    expect(shouldRenderSessionEvent(undefined, event)).toBe(false);
  });

  // Two services: Windows' approval arriving
  // leaves WSL's waiting one queued; an ended connection's goes.
  it("keeps one service's waiting approval when the other's arrives", () => {
    let queue = enqueueApproval([], { ...approval(1, "one"), requestId: "r1", connectionId: "wsl" }, "windows+wsl");
    queue = enqueueApproval(queue, { ...approval(1, "two"), requestId: "r2", connectionId: "windows" }, "windows+wsl");
    expect(queue.map((item) => item.requestId)).toEqual(["r1", "r2"]);
    queue = enqueueApproval(queue, { ...approval(2, "three"), requestId: "r3", connectionId: "wsl-again" }, "windows+wsl-again");
    expect(queue.map((item) => item.requestId)).toEqual(["r2", "r3"]);
  });

  it("queues distinct approvals and removes only one session's requests", () => {
    let queue = enqueueApproval([], approval(1, "one"));
    queue = enqueueApproval(queue, approval(2, "two"));
    queue = enqueueApproval(queue, approval(2, "two"));
    expect(queue).toHaveLength(2);
    const result = removeSessionApprovals(queue, "one");
    expect(result.removed.map((item) => item.rpcId)).toEqual([1]);
    expect(result.remaining.map((item) => item.rpcId)).toEqual([2]);
  });

  // The host shares requests with a paired phone and keys each one: a reconnected service reuses RPC ids.
  it("keeps a request once by the host's key, and drops an earlier connection's", () => {
    const keyed = (rpcId: number, requestId: string, connectionId: string): PendingApproval => ({ ...approval(rpcId, "one"), requestId, connectionId });
    let queue = enqueueApproval([], keyed(1, "r1", "c1"));
    // Received live, then again from the host's own list after a reload.
    expect(enqueueApproval(queue, keyed(1, "r1", "c1"))).toBe(queue);
    queue = enqueueApproval(queue, keyed(2, "r2", "c1"));
    // The service reconnected and reused id 1 for another request.
    queue = enqueueApproval(queue, keyed(1, "r3", "c2"));
    expect(queue.map((item) => item.requestId)).toEqual(["r3"]);
  });

  it("finds the approval a dismissal means, by its key when both have one", () => {
    const queue: PendingApproval[] = [{ ...approval(1, "one"), requestId: "r1", connectionId: "c1" }, approval(2, "two")];
    expect(dismissedApproval(queue, { approvalId: "approval-1", requestId: "r1" })).toBe(queue[0]);
    // The same approval id from an earlier generation is not this one.
    expect(dismissedApproval(queue, { approvalId: "approval-1", requestId: "r0" })).toBeUndefined();
    // A dismissal without a key, and a request without one, go by the id.
    expect(dismissedApproval(queue, { approvalId: "approval-1" })).toBe(queue[0]);
    expect(dismissedApproval(queue, { approvalId: "approval-2", requestId: "r9" })).toBe(queue[1]);
  });
});

describe("visibleSavedSessions", () => {
  const saved = (partial: Partial<DurableSession> & Pick<DurableSession, "sessionId">): DurableSession => ({
    workspaceRoot: "root",
    workspacePath: "/home/person/projects/Synchord",
    agent: "codex",
    agentVersion: "1.0.0",
    transport: "native",
    title: "",
    favorite: false,
    archived: false,
    createdAtUnixMs: 0,
    updatedAtUnixMs: 0,
    ...partial,
  });

  it("leaves a saved side chat to its conversation's side tab, even when searched for", () => {
    const listed = visibleSavedSessions([saved({ sessionId: "parent", title: "Pool" }), saved({ sessionId: "side", title: "Pool side", attachedToSessionId: "parent" })], "pool", false);
    expect(listed.map((entry) => entry.sessionId)).toEqual(["parent"]);
  });

  it("puts favourites first, then the most recently updated", () => {
    const order = visibleSavedSessions(
      [
        saved({ sessionId: "old", updatedAtUnixMs: 1 }),
        saved({ sessionId: "starred-old", favorite: true, updatedAtUnixMs: 2 }),
        saved({ sessionId: "new", updatedAtUnixMs: 9 }),
        saved({ sessionId: "starred-new", favorite: true, updatedAtUnixMs: 5 }),
      ],
      "",
      false,
    ).map((session) => session.sessionId);
    expect(order).toEqual(["starred-new", "starred-old", "new", "old"]);
  });

  /**
   * The rule worth naming. Archiving is "get this out of my way", not "forget
   * this", so a query the user typed outranks it -- and `showArchived` only has
   * to force the default view, not the searched one.
   */
  it("hides an archived session by default, but a search still finds it", () => {
    const sessions = [
      saved({ sessionId: "live", title: "refactor the parser" }),
      saved({ sessionId: "filed", title: "refactor the transport", archived: true }),
    ];
    expect(visibleSavedSessions(sessions, "", false).map((s) => s.sessionId)).toEqual(["live"]);
    expect(visibleSavedSessions(sessions, "", true).map((s) => s.sessionId)).toEqual(["live", "filed"]);
    expect(visibleSavedSessions(sessions, "transport", false).map((s) => s.sessionId)).toEqual(["filed"]);
  });

  it("matches the title, workspace, Agent and version, and nothing else", () => {
    const sessions = [
      saved({ sessionId: "by-title", title: "parser work" }),
      saved({ sessionId: "by-workspace", workspacePath: "/home/person/projects/Other" }),
      saved({ sessionId: "by-agent", agent: "claude" }),
      saved({ sessionId: "by-version", agentVersion: "2.1.241" }),
    ];
    const find = (query: string) => visibleSavedSessions(sessions, query, false).map((s) => s.sessionId);
    expect(find("parser")).toEqual(["by-title"]);
    expect(find("Other")).toEqual(["by-workspace"]);
    expect(find("claude")).toEqual(["by-agent"]);
    expect(find("2.1.241")).toEqual(["by-version"]);
    // The session id is deliberately not searchable: it is an opaque handle, so
    // a query that looked like one would match arbitrarily.
    expect(find("by-title")).toEqual([]);
  });

  it("ignores case and surrounding space in the query", () => {
    const sessions = [saved({ sessionId: "one", title: "Parser Work" })];
    expect(visibleSavedSessions(sessions, "  pArSeR  ", false)).toHaveLength(1);
    // Whitespace alone is not a search, so the default view is unchanged.
    expect(visibleSavedSessions([saved({ sessionId: "filed", archived: true })], "   ", false)).toEqual([]);
  });
});
