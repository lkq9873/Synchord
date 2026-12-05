// @vitest-environment jsdom
import { beforeEach, expect, it } from "vitest";

import { rememberSideCounts, sideCounts } from "./environmentCounts";

beforeEach(() => localStorage.clear());

it("keeps what each side last held, and nothing it cannot read", () => {
  expect(sideCounts("wsl")).toBeUndefined();
  rememberSideCounts("wsl", { projects: 1, conversations: 3 });
  rememberSideCounts("windows", { projects: 0, conversations: 0 });
  expect(sideCounts("wsl")).toEqual({ projects: 1, conversations: 3 });
  expect(sideCounts("windows")).toEqual({ projects: 0, conversations: 0 });
  localStorage.setItem("synchord.environmentCounts", JSON.stringify({ wsl: { projects: -1, conversations: 2 }, windows: "x" }));
  expect(sideCounts("wsl")).toBeUndefined();
  expect(sideCounts("windows")).toBeUndefined();
  localStorage.setItem("synchord.environmentCounts", "{ not json");
  expect(sideCounts("wsl")).toBeUndefined();
});
