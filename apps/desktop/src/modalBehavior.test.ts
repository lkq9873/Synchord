import { describe, expect, it } from "vitest";

import { nextTabIndex } from "./modalBehavior";

describe("nextTabIndex", () => {
  it("wraps forward and backward at the modal boundary", () => {
    expect(nextTabIndex(3, 2, false)).toBe(0);
    expect(nextTabIndex(3, 0, true)).toBe(2);
  });

  it("lets the browser advance focus inside the modal", () => {
    expect(nextTabIndex(3, 0, false)).toBeUndefined();
    expect(nextTabIndex(3, 1, false)).toBeUndefined();
    expect(nextTabIndex(3, 2, true)).toBeUndefined();
  });

  it("recovers focus that already escaped the modal", () => {
    // A backdrop click leaves focus on <body>. Without recovery the next Tab would
    // walk into the page behind an aria-modal surface, which hides that page from
    // assistive technology while it still receives keyboard focus.
    expect(nextTabIndex(3, -1, false)).toBe(0);
    expect(nextTabIndex(3, -1, true)).toBe(2);
  });

  it("does nothing when the modal has no focusable control", () => {
    expect(nextTabIndex(0, -1, false)).toBeUndefined();
    expect(nextTabIndex(0, 0, true)).toBeUndefined();
  });
});
