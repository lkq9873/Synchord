import { describe, expect, it } from "vitest";

import { previewGroup, readPreviewGroups, recordPreviewGroup } from "./previewGroups";

function storage(initial?: string) {
  let value = initial ?? null;
  return {
    getItem: () => value,
    setItem: (_key: string, next: string) => { value = next; },
    value: () => value,
  };
}

describe("preview groups", () => {
  it("restores bounded navigation intent without file content", () => {
    const target = storage();
    const next = recordPreviewGroup(
      readPreviewGroups(target),
      "session-1",
      [{ kind: "file", path: "src/main.rs", line: 12 }, { kind: "diff", path: "README.md" }],
      "file:src/main.rs",
      true,
      42,
      target,
    );
    expect(previewGroup(next, "session-1")).toEqual({
      tabs: [{ kind: "file", path: "src/main.rs", line: 12 }, { kind: "diff", path: "README.md" }],
      activeId: "file:src/main.rs",
      visible: true,
    });
    expect(target.value()).not.toContain("content");
  });

  it("keeps a diff's repository in a project of several, apart from the same path in another (G05)", () => {
    const target = storage();
    const tabs = [{ kind: "diff" as const, path: "src/App.tsx", repository: "/work/web" }, { kind: "diff" as const, path: "src/App.tsx" }];
    const next = recordPreviewGroup(readPreviewGroups(target), "s", tabs, "diff:/work/web::src/App.tsx", true, 1, target);
    expect(previewGroup(readPreviewGroups(storage(target.value() ?? undefined)), "s")).toEqual({ tabs, activeId: "diff:/work/web::src/App.tsx", visible: true });
    expect(previewGroup(next, "s").tabs).toHaveLength(2);
    // Only a diff names a repository, and only by an absolute path.
    for (const tab of [{ kind: "file", path: "a.ts", repository: "/work/web" }, { kind: "diff", path: "a.ts", repository: "web" }]) {
      expect(readPreviewGroups(storage(JSON.stringify({ schemaVersion: 1, sessions: [{ sessionId: "s", tabs: [tab], visible: true, updatedAt: 1 }] })))).toEqual({ schemaVersion: 1, sessions: [] });
    }
  });

  it("falls back on corruption, escapes, unknown and credential fields", () => {
    for (const value of [
      "not json",
      JSON.stringify({ schemaVersion: 2, sessions: [] }),
      JSON.stringify({ schemaVersion: 1, sessions: [{ sessionId: "s", tabs: [{ kind: "file", path: "../secret" }], visible: true, updatedAt: 1 }] }),
      JSON.stringify({ schemaVersion: 1, sessions: [], accessToken: "secret" }),
    ]) expect(readPreviewGroups(storage(value))).toEqual({ schemaVersion: 1, sessions: [] });
  });

  it("removes an empty group and rejects an orphan active tab", () => {
    const target = storage();
    const initial = recordPreviewGroup(readPreviewGroups(target), "s", [{ kind: "image", path: "a.png" }], "image:a.png", false, 1, target);
    expect(recordPreviewGroup(initial, "s", [{ kind: "image", path: "a.png" }], "file:missing", false, 2, target)).toBe(initial);
    expect(recordPreviewGroup(initial, "s", [], undefined, false, 3, target).sessions).toEqual([]);
  });

  it("bounds tabs, retained sessions, paths and serialized input", () => {
    const target = storage();
    const tabs = Array.from({ length: 13 }, (_, index) => ({ kind: "file" as const, path: `src/${index}.rs` }));
    let state = recordPreviewGroup(readPreviewGroups(target), "first", tabs, "file:src/0.rs", false, 1, target);
    expect(previewGroup(state, "first").tabs).toHaveLength(12);
    for (let index = 0; index < 65; index += 1) {
      state = recordPreviewGroup(state, `session-${index}`, [{ kind: "file", path: "README.md" }], "file:README.md", false, index + 2, target);
    }
    expect(state.sessions).toHaveLength(64);
    expect(readPreviewGroups(storage(JSON.stringify({ schemaVersion: 1, sessions: "x".repeat(70 * 1024) })))).toEqual({ schemaVersion: 1, sessions: [] });
    expect(recordPreviewGroup(state, "bad", [{ kind: "file", path: `${"x".repeat(4097)}.rs` }], undefined, false, 100, target)).toBe(state);
  });
});
