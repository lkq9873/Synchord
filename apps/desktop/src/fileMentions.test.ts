import { describe, expect, it } from "vitest";

import { insertMention, mentionAt } from "./fileMentions";

describe("@ mentions", () => {
  it("are what follows an @ at the start or after a space, up to the caret", () => {
    expect(mentionAt("Look at @ma", 11)).toEqual({ start: 8, query: "ma" });
    expect(mentionAt("@", 1)).toEqual({ start: 0, query: "" });
    expect(mentionAt("@src/ma please", 7)).toEqual({ start: 0, query: "src/ma" });
    // An address is not a mention, nor is a word the caret has left.
    expect(mentionAt("mail me@host", 12)).toBeUndefined();
    expect(mentionAt("Look at @ma now", 15)).toBeUndefined();
  });

  it("put the path in place of what was typed, the caret after it", () => {
    expect(insertMention("Look at @ma", { start: 8, query: "ma" }, { path: "src/main.rs" }))
      .toEqual({ text: "Look at @src/main.rs ", caret: 21 });
    // Text after the caret stays, one space between.
    expect(insertMention("see @ma and this", { start: 4, query: "ma" }, { path: "src/main.rs" }))
      .toEqual({ text: "see @src/main.rs and this", caret: 17 });
    expect(insertMention("@do", { start: 0, query: "do" }, { path: "docs", directory: true }).text).toBe("@docs/ ");
    expect(insertMention("@my", { start: 0, query: "my" }, { path: "My Docs/a b.md" }).text).toBe("@\"My Docs/a b.md\" ");
  });
});
