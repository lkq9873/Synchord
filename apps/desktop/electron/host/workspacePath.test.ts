import { describe, expect, it } from "vitest";

import { pickerDistro, windowsServiceWorkspacePath, workspaceToAgentPath } from "./workspacePath";

/**
 * Two namespaces on Windows, one on Linux.
 *
 * The Rust host learned the second half from a reported defect: every folder
 * chosen on Linux was refused with a message telling the user to pick one
 * inside WSL, because the picker's result was handed to the Windows translator.
 * There are not two namespaces there to translate between.
 */
describe("the folder a picker returned", () => {
  it("becomes a WSL mount when it is a Windows drive path", () => {
    expect(workspaceToAgentPath("win32", "C:\\Users\\person\\source\\Synchord", "Ubuntu")).toEqual({
      ok: true,
      path: "/mnt/c/Users/person/source/Synchord",
    });
    expect(workspaceToAgentPath("win32", "D:\\", undefined)).toEqual({ ok: true, path: "/mnt/d" });
  });

  it("keeps the Agent namespace when it is already inside the connected distro", () => {
    expect(workspaceToAgentPath("win32", "\\\\wsl.localhost\\Ubuntu\\home\\person\\project", "ubuntu")).toEqual({
      ok: true,
      path: "/home/person/project",
    });
  });

  it("refuses a folder in a distribution Synchord is not connected to", () => {
    const answer = workspaceToAgentPath("win32", "\\\\wsl$\\Debian\\home\\person\\project", "Ubuntu");
    expect(answer.ok).toBe(false);
    expect(answer.ok === false && answer.message).toContain("Ubuntu");
  });

  // A-006: with the distro left blank the service runs in WSL's default; a
  // folder in another distro is not taken for this one's path of that name.
  it("checks a folder against the distro the service runs in when the setting names none", () => {
    const debian = "\\\\wsl.localhost\\Debian\\home\\user\\project";
    expect(workspaceToAgentPath("win32", debian, pickerDistro(undefined, "Ubuntu", undefined)).ok).toBe(false);
    expect(workspaceToAgentPath("win32", debian, pickerDistro("  ", undefined, "Ubuntu")).ok).toBe(false);
    expect(workspaceToAgentPath("win32", debian, pickerDistro(undefined, "Debian", "Ubuntu"))).toEqual({ ok: true, path: "/home/user/project" });
    // The one it was started in, even when WSL's default has changed since.
    expect(pickerDistro(undefined, "Ubuntu", "Debian")).toBe("Ubuntu");
    expect(pickerDistro("Arch", "Ubuntu", "Debian")).toBe("Arch");
  });

  it("strips the extended-length prefixes a picker may return", () => {
    expect(workspaceToAgentPath("win32", "\\\\?\\C:\\work", undefined)).toEqual({ ok: true, path: "/mnt/c/work" });
    expect(workspaceToAgentPath("win32", "\\\\?\\UNC\\wsl.localhost\\Ubuntu\\srv", "Ubuntu")).toEqual({
      ok: true,
      path: "/srv",
    });
  });

  it("refuses a network share that is neither a drive nor a WSL path", () => {
    expect(workspaceToAgentPath("win32", "\\\\fileserver\\share", undefined).ok).toBe(false);
  });

  it("returns a native host's path unchanged, distro or not", () => {
    for (const path of ["/home/person/project", "/mnt/data/work", "/"]) {
      expect(workspaceToAgentPath("linux", path, undefined)).toEqual({ ok: true, path });
      expect(workspaceToAgentPath("linux", path, "Ubuntu")).toEqual({ ok: true, path });
    }
  });
});

/** The Windows service works in Windows' own namespace: nothing to translate, WSL's folders refused. */
describe("a folder picked for the Windows service", () => {
  it("stays as Windows names it", () => {
    expect(windowsServiceWorkspacePath("C:\\Users\\person\\source\\Synchord")).toEqual({ ok: true, path: "C:\\Users\\person\\source\\Synchord" });
    expect(windowsServiceWorkspacePath("D:\\")).toEqual({ ok: true, path: "D:\\" });
    expect(windowsServiceWorkspacePath("\\\\?\\C:\\work\\")).toEqual({ ok: true, path: "C:\\work" });
    expect(windowsServiceWorkspacePath("\\\\?\\UNC\\server\\share\\project")).toEqual({ ok: true, path: "\\\\server\\share\\project" });
    expect(windowsServiceWorkspacePath("C:/Users/person/site")).toEqual({ ok: true, path: "C:\\Users\\person\\site" });
  });

  it("refuses a folder inside WSL and anything that is not a Windows folder", () => {
    for (const path of ["\\\\wsl.localhost\\Ubuntu\\home\\person", "\\\\WSL$\\Ubuntu\\home", "/home/person", "relative\\folder", "\\\\server"]) {
      expect(windowsServiceWorkspacePath(path).ok, path).toBe(false);
    }
    expect(windowsServiceWorkspacePath("\\\\wsl.localhost\\Ubuntu\\home")).toMatchObject({ message: expect.stringContaining("WSL") });
  });

  // The New project card's This computer keeps a WSL folder on Windows.
  it("keeps a folder inside WSL as Windows reaches it when asked to", () => {
    expect(windowsServiceWorkspacePath("\\\\wsl.localhost\\Ubuntu\\home\\person\\site\\", { allowWsl: true }))
      .toEqual({ ok: true, path: "\\\\wsl.localhost\\Ubuntu\\home\\person\\site" });
    expect(windowsServiceWorkspacePath("\\\\?\\UNC\\wsl$\\Ubuntu\\home", { allowWsl: true })).toEqual({ ok: true, path: "\\\\wsl$\\Ubuntu\\home" });
    // What is no Windows folder at all stays refused.
    expect(windowsServiceWorkspacePath("/home/person", { allowWsl: true }).ok).toBe(false);
  });
});

