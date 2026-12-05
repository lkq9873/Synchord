import { describe, expect, it } from "vitest";

import { antigravityDesktopLocations, holdsAntigravityHistory } from "./antigravityDesktopStore";

const home = "C:\\Users\\Ada Lovelace";
const store = `${home}\\.gemini\\antigravity`;

/**
 * Antigravity's desktop app on Windows keeps its own store, which History
 * lists as Antigravity's desktop store once the host names it.
 */
describe("the Antigravity desktop app's store", () => {
  it("is the Windows user's .gemini\\antigravity, named in the Agents' namespace", () => {
    expect(antigravityDesktopLocations("win32", home, "Ubuntu", (directory) => directory === store)).toEqual([
      { agent: "antigravity", sourceId: "desktop", directory: "/mnt/c/Users/Ada Lovelace/.gemini/antigravity" },
    ]);
  });

  it("is not offered when it holds no conversations, nor off Windows", () => {
    expect(antigravityDesktopLocations("win32", home, undefined, () => false)).toEqual([]);
    expect(antigravityDesktopLocations("linux", "/home/person", undefined, () => true)).toEqual([]);
  });

  it("holds conversations when it has its catalog or its conversations' folder", () => {
    expect(holdsAntigravityHistory(store, (path) => path === `${store}\\conversation_summaries.db`)).toBe(true);
    expect(holdsAntigravityHistory(store, (path) => path === `${store}\\conversations`)).toBe(true);
    expect(holdsAntigravityHistory(store, (path) => path === `${store}\\installation_id`)).toBe(false);
  });
});
