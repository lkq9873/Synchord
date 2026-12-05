import { describe, expect, it } from "vitest";

import { clearRecentFiles, readRecentFiles, recentPaths, recordRecentFile, removeRecentFile } from "./recentFiles";

class MemoryStorage {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
}

describe("recent file state", () => {
  it("deduplicates and bounds per-session paths", () => {
    const storage = new MemoryStorage();
    let state = readRecentFiles(storage);
    for (let index = 0; index < 15; index += 1) state = recordRecentFile(state, "session", `src/${index}.ts`, index, storage);
    state = recordRecentFile(state, "session", "src/7.ts", 20, storage);
    expect(recentPaths(state, "session")).toHaveLength(12);
    expect(recentPaths(state, "session")[0]).toBe("src/7.ts");
    expect(readRecentFiles(storage)).toEqual(state);
  });

  it("falls back on corruption, credentials, invalid paths, and oversize", () => {
    for (const raw of [
      "{bad",
      JSON.stringify({ schemaVersion: 1, sessions: [{ sessionId: "s", paths: ["../secret"], updatedAt: 1 }] }),
      JSON.stringify({ schemaVersion: 1, sessions: [], token: "never" }),
      "x".repeat(64 * 1024 + 1),
    ]) {
      const storage = new MemoryStorage();
      storage.setItem("synchord.desktop.recent-files.v1", raw);
      expect(readRecentFiles(storage).sessions).toEqual([]);
    }
  });

  it("removes one path or clears only the selected session", () => {
    const storage = new MemoryStorage();
    let state = readRecentFiles(storage);
    state = recordRecentFile(state, "one", "README.md", 1, storage);
    state = recordRecentFile(state, "one", "docs/STATUS.md", 2, storage);
    state = recordRecentFile(state, "two", "Cargo.toml", 3, storage);
    state = removeRecentFile(state, "one", "README.md", storage);
    expect(recentPaths(state, "one")).toEqual(["docs/STATUS.md"]);
    state = clearRecentFiles(state, "one", storage);
    expect(recentPaths(state, "one")).toEqual([]);
    expect(recentPaths(state, "two")).toEqual(["Cargo.toml"]);
    expect(readRecentFiles(storage)).toEqual(state);
  });
});
