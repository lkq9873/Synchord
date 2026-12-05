import { describe, expect, it } from "vitest";

import type { DurableProject } from "./generated/DurableProject";
import {
  broadWorkspaceRoot,
  recentWorkspacePaths,
  validAgentWorkspacePath,
  workspaceDisplayName,
} from "./workspacePaths";

const projects: DurableProject[] = [
  { workspaceRoot: "old", workspacePath: "/home/person/old", lastOpenedAtUnixMs: 1 },
  { workspaceRoot: "new", workspacePath: "/home/person/new", lastOpenedAtUnixMs: 3 },
  { workspaceRoot: "duplicate", workspacePath: "/home/person/new", lastOpenedAtUnixMs: 2 },
];

describe("workspace path rules", () => {
  // The test that rendered `WorkspacePicker` went with the component.
  // These four cover the rules, which every workspace surface still uses.
  it("orders and deduplicates recent Agent paths", () => {
    expect(recentWorkspacePaths(projects)).toEqual(["/home/person/new", "/home/person/old"]);
  });

  it("validates bounded absolute Agent paths", () => {
    expect(validAgentWorkspacePath("/home/person/project")).toBe(true);
    expect(validAgentWorkspacePath("relative/project")).toBe(false);
    expect(validAgentWorkspacePath("/home/person/\0secret")).toBe(false);
    expect(validAgentWorkspacePath(`/${"x".repeat(4096)}`)).toBe(false);
  });

  it("flags broad roots without treating project directories as broad", () => {
    expect(broadWorkspaceRoot("/")).toBe(true);
    expect(broadWorkspaceRoot("/mnt/c/")).toBe(true);
    expect(broadWorkspaceRoot("/home/user/project")).toBe(false);
    expect(broadWorkspaceRoot("/mnt/c/source/Synchord")).toBe(false);
  });


  it("derives a stable display name", () => {
    expect(workspaceDisplayName("/home/person/Synchord/")).toBe("Synchord");
    expect(workspaceDisplayName("/")).toBe("Workspace");
  });

  // The Windows service works in Windows' own folders.
  it("takes a Windows folder as the Windows service writes it", () => {
    expect(validAgentWorkspacePath("C:\\Users\\person\\project")).toBe(true);
    expect(validAgentWorkspacePath("\\\\server\\share\\project")).toBe(true);
    expect(validAgentWorkspacePath("C:project")).toBe(false);
    expect(validAgentWorkspacePath("\\\\server")).toBe(false);
    expect(workspaceDisplayName("C:\\Users\\person\\Synchord\\")).toBe("Synchord");
    expect(workspaceDisplayName("\\\\server\\share\\site")).toBe("site");
    expect(broadWorkspaceRoot("C:\\")).toBe(true);
    expect(broadWorkspaceRoot("D:")).toBe(true);
    expect(broadWorkspaceRoot("C:\\Users")).toBe(true);
    expect(broadWorkspaceRoot("C:\\Users\\person\\project")).toBe(false);
  });
});
