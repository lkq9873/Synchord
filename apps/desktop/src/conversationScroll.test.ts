import { describe, expect, it } from "vitest";

import { followsAfterScroll, isNearConversationBottom } from "./conversationScroll";

describe("isNearConversationBottom", () => {
  it("keeps following while the viewport is close to the latest content", () => {
    expect(isNearConversationBottom({ clientHeight: 600, scrollHeight: 1_600, scrollTop: 940 })).toBe(true);
  });

  it("stops following after the user scrolls into conversation history", () => {
    expect(isNearConversationBottom({ clientHeight: 600, scrollHeight: 1_600, scrollTop: 700 })).toBe(false);
  });
});

describe("followsAfterScroll", () => {
  const position = (scrollTop: number, scrollHeight = 1_600) => ({ clientHeight: 600, scrollHeight, scrollTop });
  it("stops at the reader's first move up, even near the bottom", () => {
    expect(followsAfterScroll(1_000, position(990))).toBe(false);
  });

  it("follows again once the reader is back near the bottom going down", () => {
    expect(followsAfterScroll(900, position(950))).toBe(true);
    expect(followsAfterScroll(700, position(800))).toBe(false);
  });

  it("keeps following when content shrinks under a view at the bottom", () => {
    // Folding a long output away: the top drops with the height.
    expect(followsAfterScroll(1_000, position(400, 1_000))).toBe(true);
  });
});
