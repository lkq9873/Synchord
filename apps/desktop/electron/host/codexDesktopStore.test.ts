import { describe, expect, it } from "vitest";

import { agentPathForForeignWorkspace, codexDesktopLocations, holdsCodexHistory } from "./codexDesktopStore";

const home = "C:\\Users\\Ada Lovelace";
const holding = (...present: string[]) => (directory: string) => present.includes(directory);

/**
 * Codex's desktop app on Windows keeps a store of its own, which History lists
 * beside the CLI's once the host names it.
 */
describe("the Codex desktop app's store", () => {
  it("is the Windows user's .codex, named in the Agents' namespace", () => {
    expect(codexDesktopLocations("win32", {}, home, "Ubuntu", holding(`${home}\\.codex`))).toEqual([
      { agent: "codex", sourceId: "desktop", directory: "/mnt/c/Users/Ada Lovelace/.codex" },
    ]);
  });

  it("follows CODEX_HOME when it names a Windows folder", () => {
    expect(codexDesktopLocations("win32", { CODEX_HOME: " D:\\codex-home " }, home, undefined, holding("D:\\codex-home"))).toEqual([
      { agent: "codex", sourceId: "desktop", directory: "/mnt/d/codex-home" },
    ]);
    // A relative one is not a place; the default is.
    expect(codexDesktopLocations("win32", { CODEX_HOME: "codex" }, home, undefined, holding(`${home}\\.codex`))[0]?.directory).toBe("/mnt/c/Users/Ada Lovelace/.codex");
  });

  // Inside WSL it would be the Agents' own store, already Codex's CLI history.
  it("is not a folder inside WSL", () => {
    expect(codexDesktopLocations("win32", { CODEX_HOME: "\\\\wsl.localhost\\Ubuntu\\home\\person\\.codex" }, home, "Ubuntu", () => true)).toEqual([]);
  });

  it("is not offered when it holds no conversations, nor off Windows", () => {
    expect(codexDesktopLocations("win32", {}, home, undefined, () => false)).toEqual([]);
    expect(codexDesktopLocations("linux", {}, "/home/person", undefined, () => true)).toEqual([]);
  });

  it("holds conversations when it has sessions, archived sessions or its index", () => {
    const store = "C:\\Users\\a\\.codex";
    expect(holdsCodexHistory(store, (path) => path === `${store}\\sessions`)).toBe(true);
    expect(holdsCodexHistory(store, (path) => path === `${store}\\archived_sessions`)).toBe(true);
    expect(holdsCodexHistory(store, (path) => path === `${store}\\state_5.sqlite`)).toBe(true);
    expect(holdsCodexHistory(store, (path) => path === `${store}\\config.toml`)).toBe(false);
  });
});

describe("where a desktop conversation continues", () => {
  it("is its recorded folder, converted as the folder picker converts", () => {
    expect(agentPathForForeignWorkspace("win32", "C:\\Users\\Ada Lovelace\\projects\\site", "Ubuntu")).toEqual({ ok: true, path: "/mnt/c/Users/Ada Lovelace/projects/site" });
    expect(agentPathForForeignWorkspace("win32", "\\\\?\\C:\\work", undefined)).toEqual({ ok: true, path: "/mnt/c/work" });
    expect(agentPathForForeignWorkspace("win32", "\\\\wsl.localhost\\Ubuntu\\home\\person\\projects\\Synchord", "Ubuntu")).toEqual({ ok: true, path: "/home/person/projects/Synchord" });
  });

  // The desktop app running Codex in WSL records the folder as WSL names it.
  it("is a folder the desktop app recorded inside WSL, as recorded", () => {
    expect(agentPathForForeignWorkspace("win32", "/home/person/projects/Synchord", "Ubuntu")).toEqual({ ok: true, path: "/home/person/projects/Synchord" });
    expect(agentPathForForeignWorkspace("win32", "/home/person/site/", undefined)).toEqual({ ok: true, path: "/home/person/site" });
    expect(agentPathForForeignWorkspace("win32", "/", "Ubuntu")).toEqual({ ok: true, path: "/" });
    expect(agentPathForForeignWorkspace("win32", "/home/\0x", "Ubuntu").ok).toBe(false);
  });

  it("is asked of the person when the folder cannot be converted", () => {
    expect(agentPathForForeignWorkspace("win32", "\\\\wsl.localhost\\Debian\\home\\x", "Ubuntu").ok).toBe(false);
    expect(agentPathForForeignWorkspace("win32", "relative\\folder", "Ubuntu").ok).toBe(false);
    expect(agentPathForForeignWorkspace("linux", "C:\\work", undefined).ok).toBe(false);
  });
});

describe("where a desktop conversation continues on the Windows service", () => {
  it("is the folder Windows recorded, and never one WSL names", () => {
    expect(agentPathForForeignWorkspace("win32", "C:\\Users\\Ada Lovelace\\projects\\site", undefined, "windows")).toEqual({ ok: true, path: "C:\\Users\\Ada Lovelace\\projects\\site" });
    expect(agentPathForForeignWorkspace("win32", "\\\\?\\C:\\work\\", undefined, "windows")).toEqual({ ok: true, path: "C:\\work" });
    expect(agentPathForForeignWorkspace("win32", "/home/person/projects/Synchord", "Ubuntu", "windows")).toMatchObject({ ok: false, message: expect.stringContaining("WSL") });
    expect(agentPathForForeignWorkspace("win32", "\\\\wsl.localhost\\Ubuntu\\home\\x", undefined, "windows").ok).toBe(false);
  });
});

