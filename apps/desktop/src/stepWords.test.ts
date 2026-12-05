import { expect, it } from "vitest";

import { displayPath } from "./stepWords";

// Grok Build titles a read or a listing "Read `/…`": the step said "已读取 Read `/…`" (the UI audit of 2026-11-21).
it("shows a path wrapped in an Agent's verb and backticks as the path alone, inside the folder as its own", () => {
  expect(displayPath("Read `/home/person/site/BRIEF.md`", "/home/person/site")).toBe("BRIEF.md");
  expect(displayPath("List `/home/person/site/src`", "/home/person/site")).toBe("src");
  expect(displayPath("Read `/elsewhere/notes.md`", "/home/person/site")).toBe("/elsewhere/notes.md");
  // Anything else as it was: a bare path, and words that only look alike.
  expect(displayPath("/home/person/site/a.ts", "/home/person/site")).toBe("a.ts");
  expect(displayPath("Read the `docs` first", "/home/person/site")).toBe("Read the `docs` first");
});
