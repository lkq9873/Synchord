import { describe, expect, it } from "vitest";

import { chromeColors, firstChromeColors, TITLE_BAR_HEIGHT, windowChromeOptions } from "./windowChrome";
import { DEFAULT_SKIN } from "../../src/skinPackages";

describe("the window without a strip of its own", () => {
  it("hides the title bar on Windows and lets Windows draw its buttons over the page", () => {
    expect(windowChromeOptions("win32", { color: "#1c1c1c", symbolColor: "#eeeeee" })).toEqual({
      titleBarStyle: "hidden",
      titleBarOverlay: { color: "#1c1c1c", symbolColor: "#eeeeee", height: TITLE_BAR_HEIGHT },
    });
  });

  /**
   * A window starts with the colours its page last gave the buttons, so it
   * does not open with a corner the page then repaints (it flashed black on a
   * light theme); the first ever start takes the default skin's
   * strip for the system's light or dark.
   */
  it("starts the buttons with the colours kept, or the default skin's for the system", () => {
    const kept = { color: "#eeeaf8", symbolColor: "#111111" };
    expect(firstChromeColors(kept, true)).toEqual(kept);
    expect(firstChromeColors(undefined, false)).toEqual({ color: "#fbfbfb", symbolColor: "#111111" });
    expect(firstChromeColors(undefined, true)).toEqual({ color: "#1c1c1c", symbolColor: "#eeeeee" });
    // The same colours the page then reports for the default skin.
    for (const [dark, palette] of [[false, DEFAULT_SKIN.palettes.light], [true, DEFAULT_SKIN.palettes.dark]] as const) {
      expect(firstChromeColors(undefined, dark)).toEqual({ color: palette.sidebar, symbolColor: palette.textPrimary });
    }
  });

  it("leaves the frame alone where the system would not draw them", () => {
    for (const platform of ["linux", "darwin"]) expect(windowChromeOptions(platform, { color: "#1c1c1c", symbolColor: "#eeeeee" })).toEqual({});
  });

  it("takes two plain colours from a page and nothing else", () => {
    expect(chromeColors({ color: "#ffffff", symbolColor: "#111111", height: 400 })).toEqual({ color: "#ffffff", symbolColor: "#111111" });
    for (const payload of [undefined, null, "#ffffff", {}, { color: "#fff", symbolColor: "#111111" }, { color: "red", symbolColor: "#111111" },
      { color: "#ffffff" }, { color: "#ffffff", symbolColor: "url(x)" }, { color: 1, symbolColor: 2 }]) {
      expect(chromeColors(payload), JSON.stringify(payload)).toBeUndefined();
    }
  });
});
