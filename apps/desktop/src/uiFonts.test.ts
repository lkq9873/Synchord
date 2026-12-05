import { afterEach, describe, expect, it, vi } from "vitest";

import { UI_FONT_FAMILIES, UI_FONTS_BY_LOCALE, cleanFontName, effectiveUiFont, fontInstalled, localFontFamilies, offeredUiFonts, uiFontStack } from "./uiFonts";

afterEach(() => { vi.unstubAllGlobals(); });

describe("the interface's fonts", () => {
  it("ends every choice in a font any computer has", () => {
    for (const family of UI_FONT_FAMILIES) {
      for (const locale of ["en", "zh-Hans", "ja"] as const) {
        expect(uiFontStack(family, "LXGW WenKai", locale)).toMatch(/(?:sans-serif|serif)$/);
      }
    }
    expect(uiFontStack("system", "", "zh-Hans")).toBe('Inter, "Segoe UI", system-ui, sans-serif');
  });

  it("sets Han text in the forms of the interface's language", () => {
    expect(uiFontStack("noto_sans", "", "zh-Hans")).toMatch(/^"Noto Sans SC", "Noto Sans JP", /);
    expect(uiFontStack("noto_sans", "", "ja")).toMatch(/^"Noto Sans JP", "Noto Sans SC", /);
    expect(uiFontStack("serif", "", "ja")).toMatch(/^"Noto Serif JP", "Noto Serif SC", /);
    // An English interface keeps Georgia for its own letters.
    expect(uiFontStack("serif", "", "en")).toMatch(/^Georgia, "Times New Roman", "Noto Serif SC", /);
  });

  it("puts a named font before the system's, and nothing when there is no name", () => {
    expect(uiFontStack("custom", "LXGW WenKai", "zh-Hans")).toBe('"LXGW WenKai", Inter, "Segoe UI", system-ui, sans-serif');
    expect(uiFontStack("custom", "  ", "zh-Hans")).toBe(uiFontStack("system", "", "zh-Hans"));
    // Whatever is handed over, the name cannot end its quotes.
    expect(uiFontStack("custom", 'A", serif; --x: "', "en")).toBe('"A, serif; --x:", Inter, "Segoe UI", system-ui, sans-serif');
  });

  it("cleans a name of what cannot stand between quotes", () => {
    expect(cleanFontName('  Noto   Sans\tSC  ')).toBe("Noto Sans SC");
    expect(cleanFontName('"Segoe UI"')).toBe("Segoe UI");
    expect(cleanFontName("back\\slash\nline")).toBe("backslash line");
    expect(cleanFontName("霞鹜文楷 屏幕阅读版")).toBe("霞鹜文楷 屏幕阅读版");
    expect(cleanFontName("x".repeat(200))).toHaveLength(80);
    // Cleaning what is clean changes nothing, whatever the cut falls on: a saved name is checked that way.
    for (const name of [`${"x".repeat(79)} tail`, '  a  "b"  c  ', "Segoe UI"]) expect(cleanFontName(cleanFontName(name))).toBe(cleanFontName(name));
  });

  it("offers what needs no font, what this computer has, and what is in use", () => {
    const has = (names: string[]) => (name: string) => names.includes(name);
    expect(offeredUiFonts("system", "zh-Hans", has([]))).toEqual(["system", "serif", "custom"]);
    expect(offeredUiFonts("system", "zh-Hans", has(["Noto Sans JP", "KaiTi"]))).toEqual(["system", "noto_sans", "serif", "kaiti", "custom"]);
    // A choice brought from another computer is still listed as itself.
    expect(offeredUiFonts("misans", "zh-Hans", has([]))).toEqual(["system", "misans", "serif", "custom"]);
    // Where nothing can be measured, nothing this language offers is hidden.
    expect(offeredUiFonts("system", "zh-Hans", () => undefined)).toEqual([...UI_FONTS_BY_LOCALE["zh-Hans"]]);
  });

  it("offers each language faces for its own script, and the system font for one it does not offer", () => {
    const has = (names: string[]) => (name: string) => names.includes(name);
    expect(offeredUiFonts("system", "ja", has(["Yu Gothic UI", "Meiryo", "DengXian"]))).toEqual(["system", "yu_gothic", "meiryo", "serif", "custom"]);
    expect(offeredUiFonts("system", "en", has(["Segoe UI", "KaiTi"]))).toEqual(["system", "segoe_ui", "serif", "custom"]);
    expect(effectiveUiFont("dengxian", "ja")).toBe("system");
    expect(effectiveUiFont("dengxian", "zh-Hans")).toBe("dengxian");
    expect(effectiveUiFont("noto_sans", "ja")).toBe("noto_sans");
    expect(effectiveUiFont("yu_gothic", "en")).toBe("system");
    expect(uiFontStack("yu_gothic", "", "ja")).toMatch(/^"Yu Gothic UI", "Yu Gothic", Inter, /);
    expect(uiFontStack("serif", "", "ja")).toMatch(/^"Noto Serif JP", "Noto Serif SC", "Yu Mincho", /);
    // Every family belongs to some language's list.
    expect(new Set(Object.values(UI_FONTS_BY_LOCALE).flat())).toEqual(new Set(UI_FONT_FAMILIES));
  });

  it("cannot tell an installed font where nothing is drawn", () => {
    expect(fontInstalled("Segoe UI")).toBeUndefined();
    expect(fontInstalled("  ")).toBe(false);
  });

  it("lists the computer's families once each, in order, and nothing where the host refuses", async () => {
    expect(await localFontFamilies()).toBeUndefined();
    vi.stubGlobal("queryLocalFonts", async () => [{ family: "Segoe UI" }, { family: "Arial" }, { family: "Segoe UI" }, { family: ' "Odd" ' }, { family: "" }]);
    expect(await localFontFamilies()).toEqual(["Arial", "Odd", "Segoe UI"]);
    vi.stubGlobal("queryLocalFonts", async () => { throw new DOMException("denied", "NotAllowedError"); });
    expect(await localFontFamilies()).toBeUndefined();
  });
});
