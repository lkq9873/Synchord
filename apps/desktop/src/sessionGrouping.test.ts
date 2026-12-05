import { describe, expect, it } from "vitest";

import { groupSessions } from "./sessionGrouping";
import type { DurableSession } from "./generated/DurableSession";

const session = (over: Partial<DurableSession>): DurableSession => ({
  sessionId: "s", workspaceRoot: "r", workspacePath: "/home/person/projects/Synchord",
  agent: "codex", agentVersion: "1", nativeSessionId: "n", title: "",
  favorite: false, archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0,
  ...over,
} as DurableSession);

describe("grouping the session list", () => {
  /**
   * Reported from use: three Codex sessions in one workspace were three rows
   * that read the same. Naming them fixes telling them apart; grouping is for
   * the other half -- several projects, or "what is Codex doing".
   */
  const sessions = [
    session({ sessionId: "a", title: "重构事件日志", agent: "codex", updatedAtUnixMs: 300 }),
    session({ sessionId: "b", title: "前端重设计", agent: "claude", updatedAtUnixMs: 200 }),
    session({ sessionId: "c", title: "别的项目", agent: "codex", workspacePath: "/home/person/other", updatedAtUnixMs: 400 }),
    session({ sessionId: "d", title: "已归档的", agent: "codex", archived: true, updatedAtUnixMs: 100 }),
  ];

  it("is one flat group when grouping is off", () => {
    const groups = groupSessions(sessions, "none", "recency");
    expect(groups).toHaveLength(1);
    expect(groups[0].sessions.map((entry) => entry.sessionId)).toEqual(["c", "a", "b", "d"]);
  });

  it("groups by workspace, naming the folder rather than the path", () => {
    const groups = groupSessions(sessions, "workspace", "recency");
    expect(groups.map((group) => group.label)).toEqual(["other", "Synchord"]);
    expect(groups[1].sessions.map((entry) => entry.sessionId)).toEqual(["a", "b", "d"]);
  });

  // A project has a name of its own.
  it("heads a named project by its name, and orders it by that name", () => {
    const names = new Map([["/home/person/other", "Zebra notes"]]);
    expect(groupSessions(sessions, "workspace", "recency", new Set(), names).map((group) => group.label)).toEqual(["Zebra notes", "Synchord"]);
    // By folder "other" came first; by its name it follows "Synchord".
    expect(groupSessions(sessions, "workspace", "name").map((group) => group.label)).toEqual(["other", "Synchord"]);
    expect(groupSessions(sessions, "workspace", "name", new Set(), names).map((group) => group.label)).toEqual(["Synchord", "Zebra notes"]);
    // The group is still the folder's: its key is what opens a conversation there.
    expect(groupSessions(sessions, "workspace", "name", new Set(), names).map((group) => group.key)).toEqual(["/home/person/projects/Synchord", "/home/person/other"]);
  });

  it("groups by Agent", () => {
    const groups = groupSessions(sessions, "agent", "recency");
    expect(groups.map((group) => group.label)).toEqual(["codex", "claude"]);
    expect(groups[0].sessions).toHaveLength(3);
  });

  /**
   * Three buckets, not one per runtime value. The question this answers is
   * "what still needs me", and a live session that is thinking is not in a
   * different bucket from one that is idle.
   */
  it("groups by state into live, idle and archived", () => {
    const groups = groupSessions(sessions, "state", "recency", new Set(["a"]));
    expect(groups.map((group) => group.label).sort()).toEqual(["archived", "idle", "live"]);
    expect(groups.find((group) => group.label === "live")?.sessions.map((entry) => entry.sessionId)).toEqual(["a"]);
  });

  it("puts the group you were last in at the top, not the alphabet", () => {
    // `other` holds the newest session, so it leads under recency even though
    // `Synchord` sorts first.
    expect(groupSessions(sessions, "workspace", "recency").map((group) => group.label)).toEqual(["other", "Synchord"]);
    expect(groupSessions(sessions, "workspace", "name").map((group) => group.label)).toEqual(["other", "Synchord"]);
  });

  it("keeps a favourite above everything in its group, in either order", () => {
    const pinned = [
      session({ sessionId: "old", title: "AAA", updatedAtUnixMs: 1, favorite: true }),
      session({ sessionId: "new", title: "ZZZ", updatedAtUnixMs: 999 }),
    ];
    for (const order of ["recency", "name"] as const) {
      expect(groupSessions(pinned, "none", order)[0].sessions[0].sessionId).toBe("old");
    }
  });

  it("sorts by name when asked, falling back to the path for an unnamed session", () => {
    const mixed = [
      session({ sessionId: "z", title: "", workspacePath: "/zzz", updatedAtUnixMs: 999 }),
      session({ sessionId: "a", title: "AAA", updatedAtUnixMs: 1 }),
    ];
    expect(groupSessions(mixed, "none", "name")[0].sessions.map((entry) => entry.sessionId)).toEqual(["a", "z"]);
  });
});
