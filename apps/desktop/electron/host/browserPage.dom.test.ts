// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from "vitest";
import { SNAPSHOT_SCRIPT, clickScript, locateScript, typeScript } from "./browserPage";

function run(script: string): any { return window.eval(script); }

beforeEach(() => {
  document.body.innerHTML = '<button aria-label="Save">Save</button><input aria-label="Password" type="password" value="private-value">';
  Object.defineProperty(document.body, "innerText", { configurable: true, value: "Page text ".repeat(50) });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ x: 0, y: 0, top: 0, left: 0, right: 100, bottom: 20, width: 100, height: 20, toJSON() {} });
  Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
  Object.defineProperty(document, "elementFromPoint", { configurable: true, value: vi.fn(() => document.querySelector("button")) });
});

it("reads page text with the page limit rather than the short element-name limit", () => {
  const result = run(SNAPSHOT_SCRIPT);
  expect(result.text).toBe(("Page text ".repeat(50)).trim());
});

it("does not disclose password values in inspections or type results", () => {
  const result = run(SNAPSHOT_SCRIPT);
  expect(result.elements.find((item: { tag: string }) => item.tag === "input").value).toBeUndefined();
  document.querySelector("input")!.removeAttribute("aria-label");
  expect(JSON.stringify(run(SNAPSHOT_SCRIPT))).not.toContain("private-value");
  vi.mocked(document.elementFromPoint).mockReturnValue(document.querySelector("input"));
  expect(run(typeScript("input", "new-private-value")).value).toBeUndefined();
  expect(document.querySelector("input")!.value).toBe("new-private-value");
});

it("rejects a renamed target instead of accepting any name with the old prefix", () => {
  document.querySelector("button")!.setAttribute("aria-label", "Save and publish");
  expect(run(locateScript("button", "Save")).matches).toBe(false);
});

it("rechecks obstruction in the same page operation that dispatches the click", () => {
  const clicked = vi.fn();
  document.querySelector("button")!.addEventListener("click", clicked);
  vi.mocked(document.elementFromPoint).mockReturnValue(document.body);
  expect(run(clickScript("button", "Save"))).toMatchObject({ failure: "obstructed" });
  expect(clicked).not.toHaveBeenCalled();
});
