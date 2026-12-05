import { describe, expect, it } from "vitest";

import { SNAPSHOT_SCRIPT, clickScript, locateScript, typeScript } from "./browserPage";
import {
  BROWSER_LIMITS,
  BrowserFailure,
  browsableTarget,
  clampBounds,
  encodeRef,
  insertableText,
  isBrowsableUrl,
  parseRef,
} from "./browserPolicy";

/**
 * The embedded browser is the first place a remote document and an Agent meet
 * inside Synchord, so the bounds are the feature. These are the cases that
 * decide whether a page can reach something it was never given.
 */
describe("what the browser may point at", () => {
  it("allows http and https, including a local preview", () => {
    expect(isBrowsableUrl("https://example.com/path?q=1")).toBe(true);
    // Local HTTP is deliberate: previewing the workspace is the first useful thing.
    expect(isBrowsableUrl("http://127.0.0.1:5173/index.html")).toBe(true);
    expect(isBrowsableUrl("http://localhost:8080/")).toBe(true);
  });

  /**
   * Not a blocklist: anything that is not one of two protocols is refused, so a
   * scheme nobody thought of cannot slip through. `synchord:` matters most --
   * it is the application's own origin, and a pane pointed at it would put the
   * workbench inside something an Agent can click.
   */
  it("refuses every other scheme, and credentials in the URL", () => {
    for (const target of [
      "file:///etc/passwd",
      "synchord://workbench/index.html",
      "about:blank",
      "chrome://settings",
      "devtools://devtools/bundled/inspector.html",
      "javascript:alert(1)",
      "data:text/html,<h1>hi",
      "ws://example.com",
      "https://user:secret@example.com/",
      "not a url",
      "",
    ]) {
      expect(isBrowsableUrl(target), target).toBe(false);
    }
  });

  it("completes a bare host but never rewrites a scheme it refused", () => {
    expect(browsableTarget("example.com")).toBe("https://example.com");
    // `localhost:3000` parses as the scheme `localhost` -- refusing it would
    // refuse the single most likely thing anyone types into this bar.
    expect(browsableTarget("  localhost:3000  ")).toBe("https://localhost:3000");
    expect(browsableTarget("127.0.0.1:5173/preview")).toBe("https://127.0.0.1:5173/preview");
    // A colon with something other than a port after it is still a scheme.
    expect(browsableTarget("mailto:someone@example.com")).toBeUndefined();
    // Turning a refused `file:` into an https search would be a surprising
    // thing for an address bar to do with a path the user typed.
    expect(browsableTarget("file:///etc/passwd")).toBeUndefined();
    expect(browsableTarget("javascript:alert(1)")).toBeUndefined();
    expect(browsableTarget("has space.com")).toBeUndefined();
    expect(browsableTarget("x".repeat(5000))).toBeUndefined();
  });
});

describe("element references expire", () => {
  it("round trips, and refuses anything that is not one", () => {
    expect(parseRef(encodeRef(7, 12))).toEqual({ generation: 7, index: 12 });
    for (const ref of ["", "7", "7:", ":3", "a:b", "7:3:1", "-1:2", "7:99999", 7, null, undefined]) {
      expect(parseRef(ref as unknown), String(ref)).toBeUndefined();
    }
  });

  it("names the generation, which is what makes a stale one detectable", () => {
    expect(encodeRef(1, 0)).toBe("1:0");
    expect(parseRef("2:0")?.generation).not.toBe(parseRef("1:0")?.generation);
  });
});

describe("the rectangle the workbench asks for", () => {
  const window = { width: 1280, height: 760 };

  it("is used as given when it fits", () => {
    expect(clampBounds({ x: 300, y: 52, width: 900, height: 600 }, window)).toEqual({ x: 300, y: 52, width: 900, height: 600 });
  });

  /**
   * These numbers come from a page measuring its own layout. A negative width
   * is a rendering mistake; an oversized one would cover a window the pane was
   * never given. Clamping makes the worst case a pane in the wrong place.
   */
  it("never escapes the window it belongs to", () => {
    expect(clampBounds({ x: -50, y: -20, width: 4000, height: 4000 }, window)).toEqual({ x: 0, y: 0, width: 1280, height: 760 });
    expect(clampBounds({ x: 1200, y: 700, width: 900, height: 900 }, window)).toEqual({ x: 1200, y: 700, width: 80, height: 60 });
    expect(clampBounds({ x: 10, y: 10, width: -5, height: -5 }, window)).toEqual({ x: 10, y: 10, width: 0, height: 0 });
  });

  it("refuses a rectangle that is not one", () => {
    for (const bounds of [null, undefined, "big", { x: 0, y: 0, width: 10 }, { x: Number.NaN, y: 0, width: 1, height: 1 }, { x: Infinity, y: 0, width: 1, height: 1 }]) {
      expect(clampBounds(bounds, window), JSON.stringify(bounds)).toBeUndefined();
    }
  });
});

describe("text in and out of a page", () => {
  it("refuses text that cannot be typed, and normalises line endings", () => {
    expect(insertableText("hello")).toBe("hello");
    expect(insertableText("line\r\nbreak")).toBe("line\nbreak");
    expect(insertableText("a\0b")).toBeUndefined();
    expect(insertableText("x".repeat(BROWSER_LIMITS.typeText + 1))).toBeUndefined();
    expect(insertableText(5)).toBeUndefined();
    // An empty string is a legitimate thing to type into a field.
    expect(insertableText("")).toBe("");
  });
});

describe("the script that reads a page", () => {
  it("describes what a person could act on, not the whole document", () => {
    expect(SNAPSHOT_SCRIPT).toContain("a[href]");
    expect(SNAPSHOT_SCRIPT).toContain("[contenteditable=true]");
    expect(SNAPSHOT_SCRIPT).toContain(String(BROWSER_LIMITS.elements));
    // Invisible elements are not actionable and would pad the list an Agent reads.
    expect(SNAPSHOT_SCRIPT).toContain("getComputedStyle");
  });

  /**
   * An approval names a button, not a coordinate. Before a click lands, the
   * element has to still be the one that was approved and nothing may be
   * covering it -- a page that floats a dialog over the button would otherwise
   * receive a click the user agreed to for something else.
   */
  it("checks identity and obstruction before a click is aimed", () => {
    const script = locateScript("html > body > button", "Save changes");
    expect(script).toContain("elementFromPoint");
    expect(script).toContain("covered");
    expect(script).toContain("Save changes");
    expect(script).toContain("scrollIntoView");
  });

  it("tolerates an element that was never named", () => {
    expect(locateScript("html > body > button", undefined)).toContain("null");
  });
});

describe("a refused operation says which rule it hit", () => {
  it("carries a reason the workbench can branch on", () => {
    expect(new BrowserFailure("controlHeldByUser").reason).toBe("controlHeldByUser");
    expect(new BrowserFailure("blockedTarget").message).toContain("http and https");
    expect(new BrowserFailure("staleReference").message).toContain("Inspect it again");
    expect(new BrowserFailure("obstructed", "A dialog is open.").message).toContain("A dialog is open.");
  });
});

/**
 * How an action reaches the page, and why it reaches it this way.
 *
 * `webContents.sendInputEvent` was tried first and measured against a packaged
 * build: it delivered nothing at all to a `WebContentsView` -- window visible
 * and focused, view visible, contents focused, and a capture-phase `mousedown`
 * listener on the document never fired. An action that reports success while
 * the page never saw it is the worst failure available here.
 */
describe("delivering an action to the page", () => {
  it("dispatches the sequence a real click produces, not just `click()`", () => {
    const script = clickScript("html > body > button");
    for (const event of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) {
      expect(script, event).toContain(event);
    }
    expect(script).toContain("bubbles: true");
    expect(script).toContain("composed: true");
  });

  /**
   * Frameworks that track a field's value -- React among them -- compare
   * against their own record and ignore a change they did not see set, so
   * assigning `element.value` produces a field that looks right and a form that
   * never noticed.
   */
  it("sets a field through its own value setter before reporting the change", () => {
    const script = typeScript("html > body > input", "hello");
    expect(script).toContain("getOwnPropertyDescriptor");
    expect(script).toContain("setter.set.call(element, value)");
    expect(script).toContain('new InputEvent("input"');
    expect(script).toContain('new Event("change"');
    expect(script).toContain("isContentEditable");
    expect(script).toContain(JSON.stringify("hello"));
  });

  it("escapes what it is given rather than splicing it into source", () => {
    const script = typeScript('html > body > input[name="x"]', '"; alert(1); //');
    expect(script).toContain(JSON.stringify('html > body > input[name="x"]'));
    expect(script).toContain(JSON.stringify('"; alert(1); //'));
  });
});
