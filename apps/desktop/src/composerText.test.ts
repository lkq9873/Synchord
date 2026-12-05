import { describe, expect, it } from "vitest";

import { insertLineBreak } from "./composerText";

describe("breaking a line in the composer", () => {
  it("puts the break where the caret is and leaves the caret after it", () => {
    // Not at the end: inserting into the React state instead of at the DOM
    // caret would move a break the user placed mid-message to the bottom.
    expect(insertLineBreak("abcd", { start: 2, end: 2 })).toEqual({ value: "ab\ncd", caret: 3 });
  });

  it("replaces a selection rather than keeping both", () => {
    expect(insertLineBreak("hello world", { start: 5, end: 11 })).toEqual({ value: "hello\n", caret: 6 });
  });

  it("survives a caret the field never reported honestly", () => {
    expect(insertLineBreak("abc", { start: -4, end: 99 })).toEqual({ value: "\n", caret: 1 });
    expect(insertLineBreak("abc", { start: 9, end: 2 })).toEqual({ value: "abc\n", caret: 4 });
    expect(insertLineBreak("", { start: 0, end: 0 })).toEqual({ value: "\n", caret: 1 });
  });
});
