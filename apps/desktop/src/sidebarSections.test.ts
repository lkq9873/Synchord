import { describe, expect, it } from "vitest";

import type { DurableSession } from "./generated/DurableSession";
import { groupSessions } from "./sessionGrouping";
import { listingPath, NO_PROJECT, organizes, placeBefore, sectionMembers, sectionNameProblem, splitBySection } from "./sidebarSections";

function saved(id: string, extra: Partial<DurableSession> = {}): DurableSession {
  return { sessionId: id, workspaceRoot: "a", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native", title: id, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 1, ...extra };
}
const projects = [{ workspaceRoot: "a", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 1 }, { workspaceRoot: "b", workspacePath: "/projects/beta", lastOpenedAtUnixMs: 1 }];

describe("the sidebar's sections", () => {
  it("are offered only by a service that names listing projects or sends sections", () => {
    expect(organizes(undefined)).toBe(false);
    expect(organizes({ sessions: [saved("x")] })).toBe(false);
    expect(organizes({ sessions: [saved("x", { projectId: "a" })] })).toBe(true);
    expect(organizes({ sessions: [], sections: [] })).toBe(true);
  });

  it("list a conversation under the project it was filed in, else where it runs", () => {
    expect(listingPath(saved("x", { projectId: "b" }), projects)).toBe("/projects/beta");
    expect(listingPath(saved("x", { projectId: "a" }), projects)).toBe("/projects/alpha");
    // A project gone from the list leaves it where it runs, never nowhere.
    expect(listingPath(saved("x", { projectId: "gone" }), projects)).toBe("/projects/alpha");
    // One that chose no project is under none until filed, never under its own folder.
    expect(listingPath(saved("p", { projectless: true, workspacePath: "/state/projectless/p" }), projects)).toBe(NO_PROJECT);
    expect(listingPath(saved("p", { projectless: true, workspacePath: "/state/projectless/p", projectId: "b" }), projects)).toBe("/projects/beta");
    const groups = groupSessions([saved("x", { projectId: "b" }), saved("y")], "workspace", "recency", new Set(), new Map(), (session) => listingPath(session, projects));
    expect(groups.map((group) => [group.key, group.sessions.map((session) => session.sessionId)])).toEqual(expect.arrayContaining([["/projects/beta", ["x"]], ["/projects/alpha", ["y"]]]));
  });

  it("hold their conversations in the person's order, the rest apart", () => {
    const sections = [{ id: "s2", name: "Later", position: 1 }, { id: "s1", name: "Now", position: 0 }];
    const { sections: drawn, rest } = splitBySection([
      saved("c", { sectionId: "s1", sectionPosition: 1 }), saved("a", { sectionId: "s1", sectionPosition: 0 }),
      saved("free"), saved("lost", { sectionId: "deleted", sectionPosition: 0 }),
      saved("new", { sectionId: "s2", updatedAtUnixMs: 9 }), saved("placed", { sectionId: "s2", sectionPosition: 0 }),
    ], sections);
    expect(drawn.map((group) => [group.section.name, group.sessions.map((session) => session.sessionId)])).toEqual([["Now", ["a", "c"]], ["Later", ["placed", "new"]]]);
    // One naming a section the service no longer lists is in none.
    expect(rest.map((session) => session.sessionId)).toEqual(["free", "lost"]);
  });

  it("are reordered whole, and a drop on a dragged row moves nothing", () => {
    expect(placeBefore(["a", "b", "c", "d"], ["d"], "b")).toEqual(["a", "d", "b", "c"]);
    expect(placeBefore(["a", "b", "c", "d"], ["a", "c"], "d")).toEqual(["b", "a", "c", "d"]);
    expect(placeBefore(["a", "b", "c"], ["a"])).toEqual(["b", "c", "a"]);
    expect(placeBefore(["a", "b", "c"], ["a", "b"], "b")).toEqual(["a", "b", "c"]);
    // A reorder names every member, archived ones included.
    expect(sectionMembers([saved("x", { sectionId: "s", sectionPosition: 1, archived: true }), saved("y", { sectionId: "s", sectionPosition: 0 }), saved("z")], "s")).toEqual(["y", "x"]);
  });

  it("say what is wrong with a name before the service is asked", () => {
    const taken = [{ id: "s1", name: "Lanes", position: 0 }];
    expect(sectionNameProblem("  ", taken)).toBe("empty");
    expect(sectionNameProblem("名".repeat(43), taken)).toBe("long");
    expect(sectionNameProblem(" Lanes ", taken)).toBe("taken");
    expect(sectionNameProblem("Lanes", taken, "s1")).toBeUndefined();
    expect(sectionNameProblem("名".repeat(42), taken)).toBeUndefined();
  });
});
