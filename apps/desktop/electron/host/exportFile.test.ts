import { expect, it } from "vitest";

import { exportFileName } from "./exportFile";

it("names an export after its conversation, as Windows takes a file name", () => {
  expect(exportFileName("Parser work")).toBe("Parser work.md");
  expect(exportFileName("Fix: a/b \\ c? <d> \"e\" | f*")).toBe("Fix a b c d e f.md");
  expect(exportFileName("notes.md")).toBe("notes.md");
  expect(exportFileName("ends with dots... ")).toBe("ends with dots.md");
  expect(exportFileName("")).toBe("conversation.md");
  expect(exportFileName("CON")).toBe("conversation.md");
  expect(exportFileName("x".repeat(300))).toBe(`${"x".repeat(120)}.md`);
});
