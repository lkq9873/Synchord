import { describe, expect, it } from "vitest";

import { parseTurnDiff, turnFileReference, turnFiles } from "./turnDiff";

describe("recorded turn diffs", () => {
  it("keeps file identity and counts content resembling headers inside hunks", () => {
    const patch = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,2 +1,2 @@\n--- old marker\n+++ new marker\n same\ndiff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+new\n";
    expect(parseTurnDiff(patch).map(({ path, added, removed, change }) => ({ path, added, removed, change }))).toEqual([
      { path: "src/a.ts", added: 1, removed: 1, change: "modified" },
      { path: "new.txt", added: 1, removed: 0, change: "added" },
    ]);
  });

  it("handles deletion, rename-only, binary and extensionless mode changes", () => {
    const files = parseTurnDiff("diff --git a/gone b/gone\ndeleted file mode 100644\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\ndiff --git a/old name b/new name\nsimilarity index 100%\nrename from old name\nrename to new name\ndiff --git a/image.png b/image.png\nBinary files a/image.png and b/image.png differ\ndiff --git a/LICENSE b/LICENSE\nold mode 100644\nnew mode 100755\n");
    expect(files[0]).toMatchObject({ path: "gone", change: "deleted", removed: 1 });
    expect(files[1]).toMatchObject({ path: "new name", previousPath: "old name", change: "moved", hasHunks: false });
    expect(files[2]).toMatchObject({ path: "image.png", binary: true, hasHunks: false });
    expect(files[3]).toMatchObject({ path: "LICENSE", hasHunks: false });
  });

  it("decodes Git C-quoted UTF-8 paths and preserves a raw unsupported patch", () => {
    const files = parseTurnDiff(String.raw`diff --git "a/\346\227\245.txt" "b/\346\227\245.txt"` + "\nold mode 100644\nnew mode 100755\n");
    expect(files[0].path).toBe("日.txt");
    expect(parseTurnDiff("unrecognized patch")[0].path).toBeUndefined();
    expect(parseTurnDiff("unrecognized patch")[0].patch).toBe("unrecognized patch");
    expect(parseTurnDiff("")).toEqual([]);
  });

  it("counts a file edited more than once as one, with its patches in turn", () => {
    const edit = (path: string, line: string) => `--- a//w/${path}\n+++ b//w/${path}\n@@ -1 +1,2 @@\n same\n+${line}\n`;
    const made = "--- /dev/null\n+++ b//w/new.py\n@@ -0,0 +1 @@\n+first\n";
    const gone = "--- a//w/notes.py\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n";
    const files = turnFiles(edit("notes.py", "one") + edit("test_notes.py", "two") + edit("notes.py", "three") + made + edit("new.py", "four"));
    expect(files.map(({ path, change, added, removed }) => ({ path, change, added, removed }))).toEqual([
      { path: "/w/notes.py", change: "modified", added: 2, removed: 0 },
      { path: "/w/test_notes.py", change: "modified", added: 1, removed: 0 },
      { path: "/w/new.py", change: "added", added: 2, removed: 0 },
    ]);
    expect(files[0].patch).toMatch(/\+one\n--- a\/\/w\/notes\.py\n[\s\S]*\+three/);
    expect(turnFiles(edit("notes.py", "one") + gone)).toMatchObject([{ path: "/w/notes.py", change: "deleted", added: 1, removed: 1 }]);
    expect(turnFiles(gone + edit("notes.py", "back"))).toMatchObject([{ path: "/w/notes.py", change: "modified" }]);
    // What cannot be named is not taken for the same file.
    expect(turnFiles("unrecognized patch")).toHaveLength(1);
  });

  it("separates plain unified patches and never turns recorded paths into escaping file actions", () => {
    expect(parseTurnDiff("--- a/one\n+++ b/one\n@@ -1 +1 @@\n-a\n+b\n--- a/two\n+++ b/two\n@@ -1 +1 @@\n-c\n+d")).toHaveLength(2);
    expect(turnFileReference("/w/docs/My Notes", "/w")).toBe("docs/My Notes");
    expect(turnFileReference("C:\\Work\\src\\a.ts", "c:\\work")).toBe("src/a.ts");
    for (const path of ["/w-other/private", "../private", "src/../../private", "C:\\private", "https://host/file", "a\nb"]) expect(turnFileReference(path, "/w"), path).toBeUndefined();
  });
});
