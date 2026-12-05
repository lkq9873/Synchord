import { describe, expect, it } from "vitest";

import { claudeDesktopListFolder, claudeDesktopListLocations, claudeDesktopLocations, holdsClaudeHistory } from "./claudeDesktopStore";

const home = "C:\\Users\\Ada Lovelace";
const store = `${home}\\.claude`;

/**
 * Claude's desktop app on Windows shares the Windows Claude Code CLI's store,
 * which History lists as Claude Code's desktop store once the host names it.
 */
describe("the Claude desktop app's store", () => {
  it("is the Windows user's .claude, named in the Agents' namespace", () => {
    expect(claudeDesktopLocations("win32", home, "Ubuntu", (directory) => directory === store)).toEqual([
      { agent: "claude", sourceId: "desktop", directory: "/mnt/c/Users/Ada Lovelace/.claude" },
    ]);
  });

  it("is not offered when it holds no sessions, nor off Windows", () => {
    expect(claudeDesktopLocations("win32", home, undefined, () => false)).toEqual([]);
    expect(claudeDesktopLocations("linux", "/home/person", undefined, () => true)).toEqual([]);
  });

  it("holds sessions when it has its projects folder, and reads nothing else of it", () => {
    const asked: string[] = [];
    expect(holdsClaudeHistory(store, (path) => { asked.push(path); return path === `${store}\\projects`; })).toBe(true);
    expect(asked).toEqual([`${store}\\projects`]);
    expect(holdsClaudeHistory(store, () => false)).toBe(false);
  });
});

/** Where the desktop app lists its conversations: deleted there, a transcript is left behind. */
describe("the Claude desktop app's list of its conversations", () => {
  const local = `${home}\\AppData\\Local`;
  const store = `${local}\\Claude-Data\\Claude_pzs8sxrjxfjjc\\claude-code-sessions`;
  it("is found under the Store edition's data folder, else the other edition's", () => {
    const names = (directory: string) => directory === `${local}\\Claude-Data` ? ["Claude_pzs8sxrjxfjjc"] : [];
    expect(claudeDesktopListFolder({ LOCALAPPDATA: local }, home, (path) => path === store, names)).toBe(store);
    const roaming = `${home}\\AppData\\Roaming\\Claude\\claude-code-sessions`;
    expect(claudeDesktopListFolder({}, home, (path) => path === roaming, () => [])).toBe(roaming);
    expect(claudeDesktopListFolder({}, home, () => false, () => [])).toBeUndefined();
  });
  it("is named to WSL's service by its /mnt path and to Windows' as it is", () => {
    expect(claudeDesktopListLocations("win32", store, { distro: "Ubuntu" })).toEqual([
      { agent: "claude", sourceId: "desktop-list", directory: "/mnt/c/Users/Ada Lovelace/AppData/Local/Claude-Data/Claude_pzs8sxrjxfjjc/claude-code-sessions" },
    ]);
    expect(claudeDesktopListLocations("win32", store, { windows: true })).toEqual([{ agent: "claude", sourceId: "desktop-list", directory: store }]);
    expect(claudeDesktopListLocations("linux", store, { distro: undefined })).toEqual([]);
    expect(claudeDesktopListLocations("win32", undefined, { windows: true })).toEqual([]);
  });
});
