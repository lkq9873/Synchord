import { describe, expect, it } from "vitest";

import { colorFromText, customSkinId, GROUND_TINTS, skinFromColor } from "./skinFromColor";
import { BUILTIN_SKINS, contrastRatio, importSkinPackage, validSkinPackage, type SkinPalette } from "./skinPackages";

/** `#rrggbb` from hue, saturation and lightness: a plain way round every colour. */
function hsl(hue: number, saturation: number, lightness: number): string {
  const chroma = (1 - Math.abs(2 * lightness - 1)) * saturation;
  const second = chroma * (1 - Math.abs(((hue / 60) % 2) - 1));
  const [r, g, b] = [[chroma, second, 0], [second, chroma, 0], [0, chroma, second], [0, second, chroma], [second, 0, chroma], [chroma, 0, second]][Math.floor(hue / 60) % 6];
  return `#${[r, g, b].map((value) => Math.round((value + lightness - chroma / 2) * 255).toString(16).padStart(2, "0")).join("")}`;
}

const COLOURS = [
  "#000000", "#ffffff", "#808080", "#111111", "#f2f2f2",
  ...[0, 15, 30, 45, 60, 75, 90, 120, 150, 165, 180, 195, 210, 225, 240, 255, 270, 285, 300, 315, 330, 345].flatMap((hue) =>
    [[1, 0.5], [1, 0.25], [1, 0.75], [0.6, 0.45], [0.6, 0.85], [0.25, 0.12], [0.25, 0.6], [1, 0.94], [1, 0.05]].map(([saturation, lightness]) => hsl(hue, saturation, lightness))),
];

const GROUNDS = ["background", "sidebar", "panel", "panelRaised", "input", "hover", "active", "borderSubtle", "borderStrong"] as const;

function channels(hex: string): number[] {
  return [1, 3, 5].map((at) => Number.parseInt(hex.slice(at, at + 2), 16));
}

function apart(left: string, right: string): number {
  return Math.max(...channels(left).map((value, index) => Math.abs(value - channels(right)[index])));
}

describe("a theme made from one colour", () => {
  const made = COLOURS.flatMap((color) => GROUND_TINTS.map((tint) => [`${color} ${tint}`, skinFromColor(color, tint, "Mine")!] as const));

  it("covers the colours it claims to, so an empty list cannot pass this suite", () => {
    expect(made).toHaveLength((5 + 22 * 9) * 3);
  });

  it.each(made)("%s is a theme the importer accepts", (_name, skin) => {
    expect(validSkinPackage(skin)).toBe(true);
  });

  it.each(made)("%s reads the way the shelf's own themes do", (_name, skin) => {
    for (const palette of [skin.palettes.light, skin.palettes.dark]) {
      expect(contrastRatio(palette.textSecondary, palette.panel)).toBeGreaterThanOrEqual(7);
      expect(contrastRatio(palette.textMuted, palette.panel)).toBeGreaterThanOrEqual(5);
      // Small text is also set on the sidebar and on raised grounds, where the
      // shelf's own themes keep it at 4.5 and 6.5 or better.
      for (const ground of [palette.sidebar, palette.panelRaised]) {
        expect(contrastRatio(palette.textMuted, ground)).toBeGreaterThanOrEqual(4.5);
        expect(contrastRatio(palette.textSecondary, ground)).toBeGreaterThanOrEqual(6.5);
      }
      expect(contrastRatio(palette.danger, palette.panel)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(palette.warning, palette.panel)).toBeGreaterThanOrEqual(4.5);
      // A row pointed at, and the row chosen, are not the ground they lie on.
      expect(palette.hover).not.toBe(palette.sidebar);
      expect(palette.active).not.toBe(palette.hover);
    }
  });

  it("keeps the colour as picked wherever a theme can use it", () => {
    // A mid-tone stands 3:1 off white, so the light version uses it as it is.
    expect(skinFromColor("#d97757", "quiet", "Clay")!.palettes.light.accent).toBe("#d97757");
    expect(skinFromColor("#3558d6", "quiet", "Blue")!.palettes.light.accent).toBe("#3558d6");
    // A light one already stands off a dark panel.
    expect(skinFromColor("#8ab4f8", "quiet", "Blue")!.palettes.dark.accent).toBe("#8ab4f8");
  });

  it("deepens a pale colour for the light version and raises a deep one for the dark, hue held", () => {
    const yellow = skinFromColor("#ffd400", "quiet", "Sun")!;
    const [r, g, b] = channels(yellow.palettes.light.accent);
    expect(contrastRatio(yellow.palettes.light.accent, "#ffffff")).toBeGreaterThanOrEqual(3);
    expect(r).toBeGreaterThan(b + 80);
    expect(g).toBeGreaterThan(b + 60);
    expect(yellow.palettes.dark.accent).toBe("#ffd400");
    const navy = skinFromColor("#1e3a8a", "quiet", "Navy")!;
    expect(navy.palettes.light.accent).toBe("#1e3a8a");
    const [nr, ng, nb] = channels(navy.palettes.dark.accent);
    expect(contrastRatio(navy.palettes.dark.accent, navy.palettes.dark.panel)).toBeGreaterThanOrEqual(3);
    expect(nb).toBeGreaterThan(nr + 40);
    expect(nb).toBeGreaterThan(ng);
  });

  it("gives a grey a grey theme whatever tint is asked, and turns its ink over for the dark version", () => {
    for (const tint of GROUND_TINTS) {
      const skin = skinFromColor("#1c1c1c", tint, "Ink")!;
      for (const palette of [skin.palettes.light, skin.palettes.dark]) {
        for (const key of GROUNDS) {
          const [r, g, b] = channels(palette[key]);
          expect(Math.max(r, g, b) - Math.min(r, g, b), `${tint} ${key}`).toBeLessThanOrEqual(1);
        }
      }
    }
    // Black ink on a light page is white ink on a dark one, where a deep
    // colour is only raised to where the shelf's accents sit.
    expect(skinFromColor("#000000", "quiet", "Ink")!.palettes.dark.accent).toBe("#ffffff");
    const grey = skinFromColor("#1c1c1c", "quiet", "Ink")!.palettes.dark;
    const navy = skinFromColor("#0f1c3d", "quiet", "Navy")!.palettes.dark;
    expect(contrastRatio(grey.accent, grey.panel)).toBeGreaterThan(contrastRatio(navy.accent, navy.panel));
  });

  it("takes more of the colour into the grounds with each tint", () => {
    const spread = (palette: SkinPalette) => Math.max(...channels(palette.sidebar)) - Math.min(...channels(palette.sidebar));
    const [neutral, quiet, tinted] = GROUND_TINTS.map((tint) => skinFromColor("#6b46d9", tint, "Violet")!);
    for (const mode of ["light", "dark"] as const) {
      expect(spread(neutral.palettes[mode])).toBeLessThanOrEqual(1);
      expect(spread(quiet.palettes[mode])).toBeGreaterThan(spread(neutral.palettes[mode]));
      expect(spread(tinted.palettes[mode])).toBeGreaterThan(spread(quiet.palettes[mode]));
    }
  });

  /**
   * The ladder was measured off the shelf, and this is that claim held: made
   * from Teal's own colour the grounds land where Teal's lie, and from
   * Wisteria's with the stronger tint where Wisteria's do.
   */
  it.each([["teal", "quiet"], ["mist", "quiet"], ["wisteria", "tinted"], ["blossom", "tinted"]] as const)("stands on the ladder %s was drawn on", (id, tint) => {
    const shelf = BUILTIN_SKINS.find((skin) => skin.id === id)!;
    const skin = skinFromColor(shelf.palettes.light.accent, tint, "Again")!;
    for (const mode of ["light", "dark"] as const) {
      for (const key of GROUNDS) {
        expect(apart(skin.palettes[mode][key], shelf.palettes[mode][key]), `${mode} ${key}`).toBeLessThanOrEqual(10);
      }
    }
  });

  it("moves the error and the warning aside where the theme's colour would be taken for one", () => {
    const usual = skinFromColor("#3558d6", "quiet", "Blue")!.palettes;
    const red = skinFromColor("#c4233b", "quiet", "Red")!.palettes;
    const orange = skinFromColor("#c2571f", "quiet", "Orange")!.palettes;
    const yellow = skinFromColor("#b08a00", "quiet", "Yellow")!.palettes;
    for (const mode of ["light", "dark"] as const) {
      expect(red[mode].danger).not.toBe(usual[mode].danger);
      expect(orange[mode].danger).not.toBe(usual[mode].danger);
      expect(orange[mode].danger).not.toBe(red[mode].danger);
      expect(yellow[mode].warning).not.toBe(usual[mode].warning);
      expect(yellow[mode].danger).toBe(usual[mode].danger);
    }
  });

  it("is one theme per colour and tint, so making it again replaces it", () => {
    expect(customSkinId("#3B82F6", "quiet")).toBe("custom-3b82f6-quiet");
    expect(skinFromColor("#3B82F6", "quiet", "One")!.id).toBe(skinFromColor("#3b82f6", "quiet", "Two")!.id);
    expect(skinFromColor("#3b82f6", "tinted", "One")!.id).not.toBe(skinFromColor("#3b82f6", "quiet", "One")!.id);
    const values = new Map<string, string>();
    const storage = { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); }, removeItem: (key: string) => { values.delete(key); } };
    expect(importSkinPackage(JSON.stringify(skinFromColor("#3b82f6", "quiet", "One")), storage)?.name).toBe("One");
    expect(importSkinPackage(JSON.stringify(skinFromColor("#3b82f6", "quiet", "Two")), storage)?.name).toBe("Two");
    expect(JSON.parse(values.get("synchord.skin.packages.v1")!).packages).toHaveLength(1);
  });

  it("is named by its colour when no name is given, and refuses what is not a colour", () => {
    expect(skinFromColor("#3B82F6", "quiet", "  ")!.name).toBe("#3b82f6");
    expect(skinFromColor("blue", "quiet", "Blue")).toBeUndefined();
    expect(skinFromColor("#12345", "quiet", "Short")).toBeUndefined();
  });

  it("reads a colour the ways a person types one", () => {
    expect(colorFromText("#3B82F6")).toBe("#3b82f6");
    expect(colorFromText(" 3b82f6 ")).toBe("#3b82f6");
    expect(colorFromText("#abc")).toBe("#aabbcc");
    expect(colorFromText("#abcd")).toBeUndefined();
    expect(colorFromText("blue")).toBeUndefined();
  });
});
