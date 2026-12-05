import { describe, expect, it } from "vitest";

import {
  BUILTIN_SKINS,
  contrastRatio,
  currentSkinId,
  exportSkinPackage,
  importSkinPackage,
  parseSkinPackage,
  readCustomSkinPackages,
  removeCustomSkinPackage,
  skinById,
  validSkinPackage,
  writeCustomSkinPackages,
  DEFAULT_SKIN,
} from "./skinPackages";

class MemoryStorage {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}

describe("versioned skin packages", () => {
  it("exports a declarative default package that re-parses", () => {
    const raw = exportSkinPackage(DEFAULT_SKIN);
    expect(parseSkinPackage(raw)?.id).toBe(DEFAULT_SKIN.id);
    expect(raw.toLowerCase()).not.toContain("javascript");
    expect(raw).not.toContain("url(");
  });

  it("rejects executable CSS, remote URLs, and low-contrast palettes", () => {
    // Derived from the palette, not typed in: an earlier version hard-coded
    // "#090b0f" and silently stopped substituting anything when Default
    // changed, leaving the injection assertion passing over an untouched
    // package.
    const executable = exportSkinPackage(DEFAULT_SKIN).replace(DEFAULT_SKIN.palettes.dark.background, "url(https://evil.example/x)");
    expect(parseSkinPackage(executable)).toBeUndefined();
    const lowContrast = JSON.parse(exportSkinPackage(DEFAULT_SKIN)) as ReturnType<typeof JSON.parse>;
    lowContrast.id = "custom_low";
    lowContrast.palettes.dark.textPrimary = "#111111";
    lowContrast.palettes.dark.background = "#101010";
    lowContrast.palettes.dark.panel = "#101010";
    expect(parseSkinPackage(JSON.stringify(lowContrast))).toBeUndefined();
    expect(contrastRatio("#f2f4f7", "#090b0f")).toBeGreaterThanOrEqual(4.5);
  });

  it("imports a custom package without replacing built-ins", () => {
    const storage = new MemoryStorage();
    const custom = JSON.parse(exportSkinPackage(DEFAULT_SKIN)) as ReturnType<typeof JSON.parse>;
    custom.id = "forest";
    custom.name = "Forest";
    expect(importSkinPackage(JSON.stringify(custom), storage)?.id).toBe("forest");
    expect(importSkinPackage(exportSkinPackage(DEFAULT_SKIN), storage)).toBeUndefined();
  });
});

const palettes = BUILTIN_SKINS.flatMap((skin) =>
  (["dark", "light"] as const).map((theme) => [`${skin.name} / ${theme}`, skin.palettes[theme]] as const),
);

describe("every skin keeps its accent usable", () => {
  /**
   * The accent carries every primary button, selected tab and link. Nothing
   * checked it before: only `textPrimary` was validated, so a package could
   * ship an invisible button or an unreadable label on one. These are the same
   * pairings `accentIsUsable` enforces at import; asserting them over the
   * built-ins as well means the rule cannot be satisfied only by rejecting
   * everything.
   *
   * An earlier change split the accent's jobs. `accent` fills and outlines, so it is held to
   * WCAG's 3:1 non-text rule; `accentStrong` is the accent-coloured *text* the
   * 40 `color:` rules now read, so it carries the 4.5:1 rule those rules
   * actually need. `accentInk` is no longer checked against `accentStrong`,
   * because nothing is drawn on `accentStrong` any more -- the hover fills that
   * used it are a `color-mix` toward `--text-primary`, which stays near
   * `accent` and keeps the ink validated against `accent` readable.
   */
  it("covers every built-in palette, so an empty list cannot pass this suite", () => {
    // Nineteen skins, two themes. Raise this with the list -- the point is that a
    // new skin cannot join without joining these checks too.
    expect(palettes).toHaveLength(38);
  });

  it.each(palettes)("%s reads as an accent", (_name, palette) => {
    // Fills and outlines: the non-text rule.
    expect(contrastRatio(palette.accent, palette.panel)).toBeGreaterThanOrEqual(3);
    // Accent-coloured text: the rule the CSS actually needs. This is new --
    // `accentStrong` was never checked against the panel before.
    expect(contrastRatio(palette.accentStrong, palette.panel)).toBeGreaterThanOrEqual(4.5);
    // The button label on the fill it sits on.
    expect(contrastRatio(palette.accentInk, palette.accent)).toBeGreaterThanOrEqual(4.5);
    // Still perceptibly two colours rather than one.
    expect(contrastRatio(palette.accentStrong, palette.accent)).toBeGreaterThanOrEqual(1.1);
  });

  /**
   * Supporting text is not part of `accentIsUsable`, and measuring it while
   * deriving the palettes turned up two separate things.
   *
   * The first is about those palettes. They arrived as six anchors each, and
   * deriving the two supporting tones by DEFAULT_SKIN's mix ratio put Clara's
   * light `textMuted` at 3.77 against Default's 4.54 — the same ratio from a
   * lighter foreground than Default's `#0d0d0d` lands somewhere dimmer. They
   * are solved against a contrast target instead, and this holds that.
   *
   * The second was about the skins already here: the first Paper's light
   * `textMuted` was 3.57 and Midnight's 4.00, under WCAG AA for text this size,
   * and left alone because the user had accepted both by eye. Both were
   * retired on 2026-09-27, and the floor below rose to what every remaining
   * palette meets.
   */
  // Named after their Agents since 2026-09-29 (Clara, Gia, Mira, Vera and
  // Greta before); their ids stay.
  const derived = new Set(["Claude Code", "Codex", "Antigravity", "Muse Code", "Grok Build"]);
  const derivedPalettes = palettes.filter(([name]) => derived.has(name.split(" / ")[0]));

  it("finds the derived palettes, so a rename cannot empty this check", () => {
    expect(derivedPalettes).toHaveLength(10);
  });

  it.each(derivedPalettes)("%s hits the supporting-text target it was solved for", (_name, palette) => {
    expect(contrastRatio(palette.textSecondary, palette.panel)).toBeGreaterThanOrEqual(6.9);
    expect(contrastRatio(palette.textMuted, palette.panel)).toBeGreaterThanOrEqual(4.5);
  });

  it.each(palettes)("%s does not drop below the floor the shipped skins sit on", (_name, palette) => {
    // Clara is that floor, at 4.80 muted and 6.97 secondary. This is a
    // ratchet: never lower it to admit a new skin.
    expect(contrastRatio(palette.textSecondary, palette.panel)).toBeGreaterThanOrEqual(6.9);
    expect(contrastRatio(palette.textMuted, palette.panel)).toBeGreaterThanOrEqual(4.5);
  });

  /**
   * The shelf's own six were drawn after that floor existed, and were measured
   * to clear it with room rather than to meet it.
   */
  const drawn = new Set(["White", "Cloud", "Paper", "Mist", "Teal", "Amber", "Crimson", "Wisteria", "Blossom", "Clay", "Jade", "Sky", "Plum"]);
  const drawnPalettes = palettes.filter(([name]) => drawn.has(name.split(" / ")[0]));

  it("finds the drawn palettes, so a rename cannot empty this check", () => {
    expect(drawnPalettes).toHaveLength(26);
  });

  it.each(drawnPalettes)("%s keeps supporting text and signals readable", (_name, palette) => {
    expect(contrastRatio(palette.textSecondary, palette.panel)).toBeGreaterThanOrEqual(7);
    expect(contrastRatio(palette.textMuted, palette.panel)).toBeGreaterThanOrEqual(5);
    expect(contrastRatio(palette.danger, palette.panel)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(palette.warning, palette.panel)).toBeGreaterThanOrEqual(4.5);
  });

  /**
   * The composer is a card on the page: the field's ground in
   * light, the raised one in dark (`--composer-ground`). A card darker than
   * the page it lies on would read as a hole in it.
   */
  it.each(palettes)("%s gives the composer a ground no darker than its page", (name, palette) => {
    const lightness = (color: string) => contrastRatio(color, "#000000");
    if (name.endsWith("/ light")) expect(lightness(palette.input)).toBeGreaterThanOrEqual(lightness(palette.panel));
    else expect(lightness(palette.panelRaised)).toBeGreaterThan(lightness(palette.panel));
  });

  it.each(palettes)("%s changes perceptibly on hover", (_name, palette) => {
    // Direction is the skin's own choice -- High contrast darkens in dark mode
    // while Cloud brightens. What none of them may do is leave hover invisible.
    expect(contrastRatio(palette.accentStrong, palette.accent)).toBeGreaterThanOrEqual(1.1);
  });
});

describe("an unusable accent is refused at import", () => {
  /**
   * The half of the rule that has teeth. Asserting the built-ins pass says
   * nothing about what happens to a package someone downloads, and these are
   * the two shapes that produce a control nobody can operate.
   */
  function withPalette(mutate: (dark: Record<string, string>) => void) {
    const pkg = JSON.parse(exportSkinPackage(DEFAULT_SKIN)) as { id: string; palettes: { dark: Record<string, string> } };
    pkg.id = "custom_broken";
    mutate(pkg.palettes.dark);
    return JSON.stringify(pkg);
  }

  it("rejects an accent that vanishes into its own panel", () => {
    expect(parseSkinPackage(withPalette((dark) => { dark.accent = dark.panel; }))).toBeUndefined();
  });

  it("rejects a button whose label matches its fill", () => {
    expect(parseSkinPackage(withPalette((dark) => { dark.accentInk = dark.accent; }))).toBeUndefined();
  });

  it("rejects a hover state identical to the resting one", () => {
    expect(parseSkinPackage(withPalette((dark) => { dark.accentStrong = dark.accent; }))).toBeUndefined();
  });

  it("still accepts a package that only changes the hue", () => {
    // The rule is about usability, not taste -- a colourful custom skin is
    // fine, and this is what stops the checks above passing by rejecting all.
    const orange = withPalette((dark) => {
      dark.accent = "#f0a860";
      dark.accentStrong = "#ffc98d";
      dark.accentInk = "#1a1005";
    });
    expect(parseSkinPackage(orange)?.id).toBe("custom_broken");
  });
});

/** How far a colour is from grey, as its widest channel gap out of 255. */
function chroma(hex: string): number {
  const channels = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  return Math.max(...channels) - Math.min(...channels);
}

describe("the default is a neutral, and has no colour of its own", () => {
  /**
   * The user asked for a default like Claude's desktop app, one colour-free
   * surface, and picked Cloud from six drawn candidates. It
   * answers the redesign's diagnosis more fully than the blue
   * accent before it: the workbench hosts five vendors' identities, and a
   * default that is all grey leaves colour to their avatars and to meaning --
   * danger, warning, the diff. On 2026-10-13 the neutrals were drawn again
   * after Codex's and Claude's desktops and became three: White, the plain
   * one and the default, with Cloud cool and Paper warm on either side.
   *
   * The measure is the RGB channel gap, not HSL saturation, which runs high
   * on a near-white that nobody sees as coloured. The least colourful accent
   * among the coloured themes, Amber's, is 154.
   */
  it("is White, and is not called Default", () => {
    expect(DEFAULT_SKIN.id).toBe("white");
    expect(BUILTIN_SKINS.map((skin) => skin.name.toLowerCase())).not.toContain("default");
  });

  /**
   * How far each neutral may lean: White not at all, Paper warm by half a
   * cream's worth (the full cream was too warm), Cloud cool enough
   * to be told from White at a glance -- and none as far as the least
   * colourful accent on the shelf.
   */
  it.each([["white", 0], ["paper", 12], ["cloud", 26]] as const)("%s is a neutral: its colours stay within %i of grey, apart from danger and warning", (id, lean) => {
    const skin = BUILTIN_SKINS.find((entry) => entry.id === id)!;
    for (const theme of ["dark", "light"] as const) {
      for (const [key, hex] of Object.entries(skin.palettes[theme])) {
        if (key === "danger" || key === "warning") continue;
        expect(chroma(hex), `${id} ${theme} ${key} (${hex}) carries colour`).toBeLessThanOrEqual(lean);
      }
    }
  });

  it("tells the three neutrals apart by their page alone", () => {
    const page = (id: string) => BUILTIN_SKINS.find((entry) => entry.id === id)!.palettes.light.panel;
    const lean = (hex: string) => parseInt(hex.slice(5, 7), 16) - parseInt(hex.slice(1, 3), 16);
    // Blue over red: positive is cool, negative warm, nothing is White.
    expect(lean(page("white"))).toBe(0);
    expect(lean(page("cloud"))).toBeGreaterThanOrEqual(4);
    // Warm, but by half what it was: Claude's measured page read as white.
    expect(lean(page("paper"))).toBeLessThanOrEqual(-4);
    expect(lean(page("paper"))).toBeGreaterThan(-8);
  });

  it.each(["dark", "light"] as const)("%s is grey apart from danger and warning", (theme) => {
    for (const [key, hex] of Object.entries(DEFAULT_SKIN.palettes[theme])) {
      if (key === "danger" || key === "warning") continue;
      expect(chroma(hex), `${theme} ${key} (${hex}) carries colour`).toBeLessThanOrEqual(16);
    }
  });

  it("puts accent-coloured text a step above body text", () => {
    // With the accent grey, a link or a selected tab can no longer differ from
    // prose by hue. `accentStrong` is the brightest ink there is, and links
    // keep their underline and selected tabs their fill.
    for (const theme of ["dark", "light"] as const) {
      const palette = DEFAULT_SKIN.palettes[theme];
      expect(contrastRatio(palette.accentStrong, palette.panel)).toBeGreaterThan(contrastRatio(palette.textPrimary, palette.panel));
    }
  });

  /**
   * What kept the first Cloud and Paper from the look they were after was a
   * sidebar a visible step off the page. Codex's and
   * Claude's desktops draw the two within a step or two and part them with a
   * hairline; so do the two neutrals now, and the line and the rows' greys
   * still have to be seen.
   */
  it.each(["white", "cloud", "paper"])("%s draws its sidebar and its page as one ground, parted by a line", (id) => {
    const skin = BUILTIN_SKINS.find((entry) => entry.id === id)!;
    for (const theme of ["dark", "light"] as const) {
      const palette = skin.palettes[theme];
      expect(contrastRatio(palette.sidebar, palette.panel), `${theme} sidebar and page`).toBeLessThan(1.04);
      expect(palette.background, `${theme} the gap between them`).toBe(palette.sidebar);
      expect(contrastRatio(palette.borderSubtle, palette.panel), `${theme} the line`).toBeGreaterThanOrEqual(1.2);
      expect(contrastRatio(palette.active, palette.sidebar), `${theme} a chosen row`).toBeGreaterThanOrEqual(1.12);
      expect(palette.hover).not.toBe(palette.sidebar);
    }
  });

  it("inks the accent for the theme it is in, rather than picking one and hoping", () => {
    // The accent is near-white in dark and near-black in light, so the label
    // on a primary button must invert with it.
    for (const theme of ["dark", "light"] as const) {
      const palette = DEFAULT_SKIN.palettes[theme];
      expect(contrastRatio(palette.accentInk, palette.accent)).toBeGreaterThanOrEqual(4.5);
    }
  });
});

describe("one of a person's own themes can be removed by itself", () => {
  it("leaves the others on the shelf and says whether anything was there", () => {
    const storage = new MemoryStorage();
    const pkg = (id: string) => ({ ...JSON.parse(exportSkinPackage(DEFAULT_SKIN)), id, name: id });
    expect(importSkinPackage(JSON.stringify(pkg("forest")), storage)?.id).toBe("forest");
    expect(importSkinPackage(JSON.stringify(pkg("dusk")), storage)?.id).toBe("dusk");
    expect(removeCustomSkinPackage("forest", storage)).toBe(true);
    expect(readCustomSkinPackages(storage).map((skin) => skin.id)).toEqual(["dusk"]);
    expect(removeCustomSkinPackage("forest", storage)).toBe(false);
    expect(removeCustomSkinPackage("cloud", storage)).toBe(false);
    expect(readCustomSkinPackages(storage).map((skin) => skin.id)).toEqual(["dusk"]);
  });
});

describe("retired built-ins", () => {
  /**
   * Default, Midnight and the first Paper were retired on 2026-09-27. A saved
   * choice of one must not fall through to whatever is first on the shelf.
   */
  it("resolve to their successors", () => {
    expect(currentSkinId("default", [])).toBe("cloud");
    expect(currentSkinId("midnight", [])).toBe("mist");
    // Moss made room for the third neutral; the green beside it takes its place.
    expect(currentSkinId("moss", [])).toBe("jade");
    expect(skinById("moss", []).id).toBe("jade");
    expect(currentSkinId("paper", [])).toBe("paper");
    expect(currentSkinId("gia", [])).toBe("gia");
    expect(skinById("default", []).id).toBe("cloud");
    expect(skinById("midnight", []).id).toBe("mist");
    // An id nothing answers to is the default's.
    expect(skinById("gone_for_good", []).id).toBe(DEFAULT_SKIN.id);
  });

  it("give their id to an imported package that carries it", () => {
    // An old export of Midnight imported again is that package, not Mist.
    const storage = new MemoryStorage();
    const midnight = JSON.parse(exportSkinPackage(BUILTIN_SKINS.find((skin) => skin.id === "mist")!)) as { id: string; name: string };
    midnight.id = "midnight";
    midnight.name = "Midnight";
    expect(importSkinPackage(JSON.stringify(midnight), storage)?.id).toBe("midnight");
    const custom = readCustomSkinPackages(storage);
    expect(currentSkinId("midnight", custom)).toBe("midnight");
    expect(skinById("midnight", custom).name).toBe("Midnight");
  });

  it("do not cost the imported shelf a skin whose id a new built-in took", () => {
    // Stored before Teal existed. Refusing the document would hide Forest as
    // well, and the next import would write over both.
    const storage = new MemoryStorage();
    const pkg = (id: string) => ({ ...(JSON.parse(exportSkinPackage(DEFAULT_SKIN)) as object), id, name: id });
    storage.setItem("synchord.skin.packages.v1", JSON.stringify({ schemaVersion: 1, packages: [pkg("teal"), pkg("forest")] }));
    expect(readCustomSkinPackages(storage).map((skin) => skin.id)).toEqual(["forest"]);
    expect(importSkinPackage(JSON.stringify(pkg("teal")), storage)).toBeUndefined();
    expect(writeCustomSkinPackages([pkg("teal") as never], storage)).toBe(false);
  });
});

describe("the built-in skin shelf", () => {
  /**
   * The five brand palettes arrived as three anchors each per theme -- accent,
   * background and foreground -- and everything else was derived. The anchors
   * are the part a derivation must never quietly "improve": Clara's `#d97757`
   * cannot reach 4.5:1 on a light panel, and the answer was to give the text
   * job to `accentStrong` rather than to nudge the orange.
   */
  const ANCHORS: Record<string, { light: [string, string, string]; dark: [string, string, string] }> = {
    "Codex":       { light: ["#111111", "#f7f7f5", "#202123"], dark: ["#ffffff", "#111210", "#f4f4f0"] },
    "Claude Code": { light: ["#d97757", "#fff7f3", "#2d1710"], dark: ["#e78a6b", "#1c1210", "#fff4ef"] },
    "Antigravity": { light: ["#4285f4", "#f5f8ff", "#16213e"], dark: ["#8ab4f8", "#0c1220", "#f2f6ff"] },
    "Grok Build":  { light: ["#000000", "#f4f4f5", "#18181b"], dark: ["#ffffff", "#09090b", "#f4f4f5"] },
    "Muse Code":   { light: ["#5b4bff", "#f7f5ff", "#1b123a"], dark: ["#9b8cff", "#100d22", "#f5f2ff"] },
  };

  it("is exactly the nineteen skins, in the order the shelf is read in", () => {
    expect(BUILTIN_SKINS).toHaveLength(19);
    // The colours round the wheel from red to pink, then the Agents' own.
    expect(BUILTIN_SKINS.map((skin) => skin.name)).toEqual([
      "White", "Cloud", "Paper", "Crimson", "Clay", "Amber", "Jade", "Teal", "Sky", "Mist", "Wisteria", "Plum", "Blossom", "High contrast",
      "Codex", "Claude Code", "Antigravity", "Grok Build", "Muse Code",
    ]);
    // Ids are what a stored `activeSkinId` points at, so they are pinned too.
    expect(BUILTIN_SKINS.map((skin) => skin.id)).toEqual([
      "white", "cloud", "paper", "crimson", "clay", "amber", "jade", "teal", "sky", "mist", "wisteria", "plum", "blossom", "high_contrast",
      "gia", "clara", "mira", "greta", "vera",
    ]);
  });

  /**
   * Small text is also set on the sidebar and on raised grounds. The four
   * added on 2026-10-13 were measured there as well, at what the nine before
   * them already had.
   */
  it.each(["clay", "jade", "sky", "plum"])("%s keeps small text readable off the panel too", (id) => {
    const skin = BUILTIN_SKINS.find((entry) => entry.id === id)!;
    for (const palette of [skin.palettes.light, skin.palettes.dark]) {
      for (const ground of [palette.sidebar, palette.panelRaised]) {
        expect(contrastRatio(palette.textMuted, ground)).toBeGreaterThanOrEqual(4.5);
        expect(contrastRatio(palette.textSecondary, ground)).toBeGreaterThanOrEqual(6.5);
      }
    }
  });

  it("keeps Clay's page the warm ground itself, with white for what lies on it", () => {
    const clay = BUILTIN_SKINS.find((skin) => skin.id === "clay")!.palettes.light;
    expect(clay.panel).not.toBe("#ffffff");
    expect(clay.input).toBe("#ffffff");
    // A white label on the terracotta, which is why it is a shade deeper than Claude Code's.
    expect(clay.accentInk).toBe("#ffffff");
    expect(contrastRatio(clay.accentInk, clay.accent)).toBeGreaterThanOrEqual(4.5);
  });

  it("passes its own importer, so no built-in could fail a check it enforces", () => {
    for (const skin of BUILTIN_SKINS) {
      expect(validSkinPackage(skin), `${skin.name} would be rejected on import`).toBe(true);
    }
  });

  it.each(Object.entries(ANCHORS))("%s keeps the three anchors it was given", (name, anchors) => {
    const skin = BUILTIN_SKINS.find((entry) => entry.name === name);
    expect(skin, `${name} is missing`).toBeTruthy();
    for (const theme of ["light", "dark"] as const) {
      const [accent, background, textPrimary] = anchors[theme];
      const palette = skin!.palettes[theme];
      expect(palette.accent.toLowerCase(), `${name} ${theme} accent`).toBe(accent);
      expect(palette.background.toLowerCase(), `${name} ${theme} background`).toBe(background);
      expect(palette.textPrimary.toLowerCase(), `${name} ${theme} foreground`).toBe(textPrimary);
    }
  });

  /**
   * The two that could not have been derived without the token split. If a
   * later change puts the text job back on `accent`, these are the palettes it
   * breaks, and it should break here rather than in someone's eyes.
   */
  it("keeps the two mid-tone brand accents that forced the split", () => {
    const clara = BUILTIN_SKINS.find((skin) => skin.id === "clara")!.palettes.light;
    const mira = BUILTIN_SKINS.find((skin) => skin.id === "mira")!.palettes.light;
    for (const palette of [clara, mira]) {
      expect(contrastRatio(palette.accent, palette.panel)).toBeLessThan(4.5);
      expect(contrastRatio(palette.accent, palette.panel)).toBeGreaterThanOrEqual(3);
      expect(contrastRatio(palette.accentStrong, palette.panel)).toBeGreaterThanOrEqual(4.5);
    }
  });

  describe("High contrast is black and white", () => {
    const skin = BUILTIN_SKINS.find((entry) => entry.id === "high_contrast")!;

    it("uses the neutral extremes for its anchors", () => {
      expect(skin.palettes.light.accent).toBe("#000000");
      expect(skin.palettes.light.background).toBe("#ffffff");
      expect(skin.palettes.light.textPrimary).toBe("#000000");
      expect(skin.palettes.light.accentInk).toBe("#ffffff");
      expect(skin.palettes.dark.accent).toBe("#ffffff");
      expect(skin.palettes.dark.background).toBe("#000000");
      expect(skin.palettes.dark.textPrimary).toBe("#ffffff");
      expect(skin.palettes.dark.accentInk).toBe("#000000");
    });

    it("is achromatic apart from danger and warning", () => {
      // A "high contrast" skin that smuggles in a hue is not one. Danger and
      // warning are excluded on purpose: they carry meaning by colour.
      for (const theme of ["light", "dark"] as const) {
        const palette = skin.palettes[theme];
        for (const [key, value] of Object.entries(palette)) {
          if (key === "danger" || key === "warning") continue;
          const [r, g, b] = [1, 3, 5].map((at) => value.slice(at, at + 2));
          expect(r === g && g === b, `${theme} ${key} is ${value}, which is not grey`).toBe(true);
        }
      }
    });

    it("reaches the maximum where it matters and stays legible everywhere else", () => {
      for (const theme of ["light", "dark"] as const) {
        const palette = skin.palettes[theme];
        expect(contrastRatio(palette.textPrimary, palette.background)).toBe(21);
        expect(contrastRatio(palette.accentInk, palette.accent)).toBe(21);
        expect(contrastRatio(palette.textSecondary, palette.panel)).toBeGreaterThanOrEqual(14);
        expect(contrastRatio(palette.textMuted, palette.panel)).toBeGreaterThanOrEqual(7);
        expect(contrastRatio(palette.borderSubtle, palette.panel)).toBeGreaterThanOrEqual(3);
        expect(contrastRatio(palette.borderStrong, palette.panel)).toBeGreaterThanOrEqual(15);
        expect(contrastRatio(palette.danger, palette.panel)).toBeGreaterThanOrEqual(4.5);
        expect(contrastRatio(palette.warning, palette.panel)).toBeGreaterThanOrEqual(4.5);
        // accentStrong must be visibly a second tone, not the accent again.
        expect(contrastRatio(palette.accentStrong, palette.accent)).toBeGreaterThanOrEqual(1.5);
      }
    });
  });
});

describe("the importer enforces the accent split, not just the built-ins", () => {
  /**
   * Sabotaging `accentIsUsable` did not fail a single test: every assertion
   * above measures the shipped palettes, so the validator could be relaxed to
   * nothing and the built-ins would still pass their own checks. What was
   * missing is the other direction -- that a package *failing* each rule is
   * actually turned away at import.
   */
  const base = DEFAULT_SKIN.palettes.light;
  const pkg = (light: Record<string, string>) => ({
    schemaVersion: 1 as const,
    id: "probe",
    name: "Probe",
    palettes: { dark: DEFAULT_SKIN.palettes.dark, light: { ...base, ...light } },
  });

  it("accepts the unmodified shape, so these rejections mean something", () => {
    expect(validSkinPackage(pkg({}))).toBe(true);
  });

  it("rejects accent-coloured text that cannot be read", () => {
    // accentStrong at 3.1:1 on white: fine as a fill, not as the 40 `color:`
    // rules that now read it.
    expect(validSkinPackage(pkg({ accentStrong: "#d97757" }))).toBe(false);
  });

  it("rejects an accent too faint to outline anything", () => {
    // Isolated on purpose: a pale accent with white ink fails the ink rule as
    // well, so the first version of this probe passed even with the accent
    // floor deleted. Black ink reads on this one, `accentStrong` is untouched,
    // and the only rule left for it to break is 3:1 against the panel.
    expect(validSkinPackage(pkg({ accent: "#9ac0f0", accentInk: "#000000" }))).toBe(false);
    // ...and it is admitted once it is dark enough to outline something.
    expect(validSkinPackage(pkg({ accent: "#5a8fc4", accentInk: "#000000" }))).toBe(true);
  });

  it("rejects a button label that cannot be read on its own fill", () => {
    // A grey a step off the default's near-black accent: 1.6:1, and no other
    // rule touched.
    expect(validSkinPackage(pkg({ accentInk: "#3a3d44" }))).toBe(false);
  });

  it("rejects an accentStrong indistinguishable from the accent", () => {
    expect(validSkinPackage(pkg({ accentStrong: base.accent }))).toBe(false);
  });

  it("still rejects unreadable body text", () => {
    expect(validSkinPackage(pkg({ textPrimary: "#e9e9e9" }))).toBe(false);
  });
});
