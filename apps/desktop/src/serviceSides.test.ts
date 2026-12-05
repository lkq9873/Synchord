import { describe, expect, it } from "vitest";

import type { AgentdServices } from "./desktopHostContract";
import type { DurableProject } from "./generated/DurableProject";
import { openableSides, otherSideService, pathSide, projectSides, sessionOtherSideService, sideName } from "./serviceSides";

const project = (path: string, kind: "windows" | "wsl", serviceId: string): DurableProject => ({
  workspaceRoot: `root-${path}`, workspacePath: path, lastOpenedAtUnixMs: 0,
  environment: { serviceId, kind, ...(kind === "wsl" ? { distribution: "Ubuntu" } : {}) },
});

const both: AgentdServices = { dual: true, services: [
  { side: "wsl", primary: true, state: "connected", serviceId: "wsl-1", environment: { kind: "wsl", distribution: "Ubuntu" } },
  { side: "windows", primary: false, state: "connected", serviceId: "win-1", environment: { kind: "windows" } },
] };

describe("both services as the workbench says them", () => {
  it("names a side as the person knows it", () => {
    expect(sideName({ kind: "windows" })).toBe("Windows");
    expect(sideName({ kind: "wsl", distribution: "Ubuntu" })).toBe("WSL · Ubuntu");
    expect(sideName({ kind: "wsl" }, "WSL · Debian")).toBe("WSL · Debian");
    expect(sideName({ kind: "linux" })).toBeUndefined();
  });

  it("marks projects only where the list holds both sides", () => {
    const wslOnly = [project("/home/me/app", "wsl", "wsl-1")];
    expect(projectSides(wslOnly, true).size).toBe(0);
    const mixed = [...wslOnly, project("C:\\work\\site", "windows", "win-1")];
    expect(Object.fromEntries(projectSides(mixed, true))).toEqual({ "/home/me/app": "WSL", "C:\\work\\site": "Windows" });
    // One service: nothing to tell apart.
    expect(projectSides(mixed, false).size).toBe(0);
  });

  it("tells a folder's side by how it is written", () => {
    expect(pathSide("C:\\work")).toBe("windows");
    expect(pathSide("\\\\server\\share")).toBe("windows");
    expect(pathSide("/mnt/c/work")).toBe("wsl");
    expect(pathSide("relative")).toBeUndefined();
    expect(pathSide(undefined)).toBeUndefined();
  });

  it("offers each connected side to open a folder on, the default first", () => {
    expect(openableSides(both, "WSL")).toEqual([{ environment: "wsl", name: "WSL · Ubuntu" }, { environment: "windows", name: "Windows" }]);
    const down = { ...both, services: [both.services[0], { ...both.services[1], state: "failed" as const }] };
    expect(openableSides(down, "WSL")).toEqual([{ environment: "wsl", name: "WSL · Ubuntu" }]);
    expect(openableSides({ dual: false, services: both.services }, "WSL")).toEqual([]);
  });

  it("finds the service of a project not on the side in front", () => {
    expect(otherSideService(project("C:\\work\\site", "windows", "win-1"), both)).toBe("win-1");
    expect(otherSideService(project("/home/me/app", "wsl", "wsl-1"), both)).toBeUndefined();
    // A project saved before services named themselves runs where it always ran.
    expect(otherSideService({ environment: undefined }, both)).toBeUndefined();
    expect(otherSideService(project("C:\\work\\site", "windows", "win-1"), { ...both, dual: false })).toBeUndefined();
  });

  it("finds the service of a conversation not on the side in front, by its project or else its folder", () => {
    const projects = [project("C:\\work\\site", "windows", "win-1"), project("/home/me/app", "wsl", "wsl-1")];
    expect(sessionOtherSideService("C:\\work\\site", projects, both)).toBe("win-1");
    expect(sessionOtherSideService("/home/me/app", projects, both)).toBeUndefined();
    // One without a project: the side its folder is written for.
    expect(sessionOtherSideService("C:\\Users\\me\\Synchord\\chat-1", projects, both)).toBe("win-1");
    expect(sessionOtherSideService("/home/me/.synchord/chat-2", projects, both)).toBeUndefined();
    expect(sessionOtherSideService("C:\\work\\site", projects, { ...both, dual: false })).toBeUndefined();
  });
});
