import { describe, expect, it } from "vitest";

import { reorderById } from "./previewTabOrder";

describe("preview tab ordering", () => {
  const tabs = [{ id: "a" }, { id: "b" }, { id: "c" }];

  it("moves a tab to the selected drop position", () => {
    expect(reorderById(tabs, "c", "a").map((tab) => tab.id)).toEqual(["c", "a", "b"]);
    expect(reorderById(tabs, "a", "c").map((tab) => tab.id)).toEqual(["b", "c", "a"]);
  });

  it("preserves identity for invalid and no-op moves", () => {
    expect(reorderById(tabs, "a", "a")).toBe(tabs);
    expect(reorderById(tabs, "missing", "a")).toBe(tabs);
  });
});
