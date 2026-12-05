export type SkinId = string;

export interface SkinPalette {
  background: string;
  sidebar: string;
  panel: string;
  panelRaised: string;
  input: string;
  hover: string;
  active: string;
  borderSubtle: string;
  borderStrong: string;
  textPrimary: string;
  textSecondary: string;
  textMuted: string;
  accent: string;
  accentStrong: string;
  accentInk: string;
  danger: string;
  warning: string;
}

export interface SkinPackage {
  schemaVersion: 1;
  id: SkinId;
  name: string;
  palettes: { dark: SkinPalette; light: SkinPalette };
}

interface SkinDocument {
  schemaVersion: 1;
  packages: SkinPackage[];
}

const PACKAGES_KEY = "synchord.skin.packages.v1";
const MAX_BYTES = 64 * 1024;
/** How many themes of a person's own, made or imported, the shelf keeps. */
export const MAX_CUSTOM = 8;
const PALETTE_KEYS = [
  "background", "sidebar", "panel", "panelRaised", "input", "hover", "active",
  "borderSubtle", "borderStrong", "textPrimary", "textSecondary", "textMuted",
  "accent", "accentStrong", "accentInk", "danger", "warning",
] as const;

const HEX = /^#[0-9a-fA-F]{6}$/;

function object(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function exact(value: Record<string, unknown>, keys: readonly string[]): boolean {
  return Object.keys(value).length === keys.length && keys.every((key) => key in value);
}

function bytes(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

function channel(hex: string, index: number): number {
  return Number.parseInt(hex.slice(1 + index * 2, 3 + index * 2), 16) / 255;
}

function linear(value: number): number {
  return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

function luminance(hex: string): number {
  return 0.2126 * linear(channel(hex, 0)) + 0.7152 * linear(channel(hex, 1)) + 0.0722 * linear(channel(hex, 2));
}

export function contrastRatio(foreground: string, background: string): number {
  const left = luminance(foreground);
  const right = luminance(background);
  const brighter = Math.max(left, right);
  const darker = Math.min(left, right);
  return (brighter + 0.05) / (darker + 0.05);
}

function validHex(value: unknown): value is string {
  return typeof value === "string" && HEX.test(value);
}

/**
 * The accent has two jobs and WCAG gives them different thresholds.
 *
 * It used to have three. `--accent` was the fill behind a button label, the
 * border of a focus ring, *and* the colour of accent text -- 40 rules used it
 * as `color:` on a plain surface or an `--accent-soft` tint, none on an opaque
 * accent fill. So the validator held it to 4.5:1 against the panel, the rule
 * for small text, which is correct for a token that is small text.
 *
 * That made a mid-tone brand colour impossible: Clara's `#d97757` reaches
 * 3.12:1 on white and Mira's `#4285f4` reaches 3.56:1. Both are perfectly
 * legitimate as a fill or a ring -- WCAG 1.4.11 asks 3:1 of a UI component --
 * and neither can ever be body text on a light surface. The token, not the
 * colour, was the problem.
 *
 * The text job moved to `accentStrong`, which is what the user's brand skins
 * needed and what the name already implied. So:
 *
 * - `accent` fills and outlines. 3:1 against the panel, the non-text rule, and
 *   `accentInk` must read on it because that is the button label.
 * - `accentStrong` is accent-coloured text. 4.5:1 against the panel -- a rule
 *   it never had to meet before, so this validator is stricter than the one it
 *   replaces, not looser.
 * - The two must stay perceptibly apart, as before.
 *
 * `accentInk` is no longer checked against `accentStrong`: nothing is drawn on
 * `accentStrong` any more. The three hover fills that used it are a
 * `color-mix` toward `--text-primary` instead, which stays near `accent` and
 * so keeps the ink that was validated against `accent` readable.
 */
function accentIsUsable(palette: SkinPalette): boolean {
  return contrastRatio(palette.accent, palette.panel) >= 3
    && contrastRatio(palette.accentStrong, palette.panel) >= 4.5
    && contrastRatio(palette.accentInk, palette.accent) >= 4.5
    && contrastRatio(palette.accentStrong, palette.accent) >= 1.1;
}

function validPalette(value: unknown): value is SkinPalette {
  if (!object(value) || !exact(value, PALETTE_KEYS)) return false;
  if (!PALETTE_KEYS.every((key) => validHex(value[key]))) return false;
  const palette = value as unknown as SkinPalette;
  return contrastRatio(palette.textPrimary, palette.background) >= 4.5
    && contrastRatio(palette.textPrimary, palette.panel) >= 4.5
    && accentIsUsable(palette)
    && !JSON.stringify(palette).includes("url(")
    && !JSON.stringify(palette).toLowerCase().includes("javascript");
}

export function validSkinPackage(value: unknown): value is SkinPackage {
  if (!object(value) || !exact(value, ["schemaVersion", "id", "name", "palettes"]) || value.schemaVersion !== 1) return false;
  if (typeof value.id !== "string" || !/^[a-z0-9][a-z0-9_-]{0,47}$/.test(value.id)) return false;
  if (typeof value.name !== "string" || value.name.trim().length === 0 || bytes(value.name) > 80) return false;
  if (!object(value.palettes) || !exact(value.palettes, ["dark", "light"])) return false;
  const serialized = JSON.stringify(value).toLowerCase();
  if (serialized.includes("<") || serialized.includes("javascript") || serialized.includes("url(") || serialized.includes("expression(")) return false;
  return validPalette(value.palettes.dark) && validPalette(value.palettes.light);
}

export function parseSkinPackage(raw: string): SkinPackage | undefined {
  if (bytes(raw) > MAX_BYTES) return undefined;
  try {
    const value: unknown = JSON.parse(raw);
    return validSkinPackage(value) ? value : undefined;
  } catch {
    return undefined;
  }
}

/**
 * The shelf's own six: Cloud and Paper are neutral, the accent being the ink itself,
 * cool and warm; Mist, Teal, Moss and Amber each keep one hue for the few
 * things that need it. A neutral is the default (`DEFAULT_SKIN`): a shell
 * that favours no vendor's colour on a screen that hosts five, where the
 * Agents' own avatars carry the colour. It is shown by its name, never as
 * "Default".
 *
 * They replace Default, Midnight and the old Paper. A saved choice of those
 * becomes the nearest new one (`currentSkinId`): Default -> Cloud, Midnight ->
 * Mist, and Paper keeps its id for the warm neutral that succeeds it.
 *
 * In the two neutrals `accentStrong` -- accent-coloured text: links, selected
 * tabs, running marks -- is the brightest ink there is, pure white or black,
 * so a highlighted word still stands a step above body text instead of
 * matching it; links keep their underline and selected tabs their fill. Every
 * key passes `validPalette`, and the supporting tones clear 7 for secondary
 * text and 5 for muted against the panel, above the 6.9 and 4.5 the rest of
 * the shelf was solved to.
 *
 * The two neutrals were drawn again on 2026-10-13. As first drawn each had a
 * sidebar a visible step off its page, and the user, with Codex's and
 * Claude's desktops beside it, named that step as what kept either look
 * away. Measured off their screenshots, both draw sidebar and page within a
 * step or two of each other and part them with one hairline. So here the
 * background, the sidebar and the panel are one ground (the panel a hair
 * lighter in light), `borderSubtle` is the line between them, and the greys
 * a row takes when pointed at or chosen are what set anything apart. None has
 * a colour: Claude's clay is its mark, not its interface.
 *
 * There are three since the same day's second look. Drawn from the
 * screenshots Paper came out so near white that the user could not tell it
 * from Cloud, and Cloud not cool enough to be a choice: so White is the plain
 * one, neither cool nor warm, and the default; Cloud leans plainly blue and
 * Paper is the cream of Claude's own pages. Moss made room for the third, to
 * keep the colours in two rows; a saved Moss becomes Jade.
 *
 * That cream was then too warm, and Claude's own measured values had read as white. Paper sits
 * between them: its page is #faf9f5 with the sidebar the same ground, and
 * every other value keeps half the warmth it had -- its brightest channel
 * kept, the other two half as far below it -- in light and dark alike.
 */
export const WHITE_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "white",
  name: "White",
  palettes: {
    dark: {
      background: "#1c1c1c", sidebar: "#1c1c1c", panel: "#1c1c1c", panelRaised: "#272727",
      input: "#151515", hover: "#262626", active: "#303030", borderSubtle: "#2f2f2f",
      borderStrong: "#464646", textPrimary: "#eeeeee", textSecondary: "#acacac", textMuted: "#8f8f8f",
      accent: "#eeeeee", accentStrong: "#ffffff", accentInk: "#151515", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#fbfbfb", sidebar: "#fbfbfb", panel: "#ffffff", panelRaised: "#f3f3f3",
      input: "#ffffff", hover: "#f2f2f2", active: "#eaeaea", borderSubtle: "#e5e5e5",
      borderStrong: "#cfcfcf", textPrimary: "#111111", textSecondary: "#565656", textMuted: "#6c6c6c",
      accent: "#111111", accentStrong: "#000000", accentInk: "#ffffff", danger: "#c73850", warning: "#9a6811",
    },
  },
};

export const CLOUD_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "cloud",
  name: "Cloud",
  palettes: {
    dark: {
      background: "#181c21", sidebar: "#181c21", panel: "#181c21", panelRaised: "#22272e",
      input: "#12151a", hover: "#21262d", active: "#2a3039", borderSubtle: "#293038",
      borderStrong: "#404a56", textPrimary: "#e9eef3", textSecondary: "#a6adb5", textMuted: "#888f96",
      accent: "#e9eef3", accentStrong: "#ffffff", accentInk: "#12151a", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f6f9fc", sidebar: "#f6f9fc", panel: "#fbfdff", panelRaised: "#edf2f7",
      input: "#ffffff", hover: "#ecf1f6", active: "#e2e9f0", borderSubtle: "#dce4ec",
      borderStrong: "#c2cdd8", textPrimary: "#0d1117", textSecondary: "#4f555c", textMuted: "#656b73",
      accent: "#0d1117", accentStrong: "#000000", accentInk: "#ffffff", danger: "#c73850", warning: "#9a6811",
    },
  },
};

export const PAPER_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "paper",
  name: "Paper",
  palettes: {
    dark: {
      background: "#272624", sidebar: "#272624", panel: "#272624", panelRaised: "#33312f",
      input: "#1f1e1c", hover: "#32302e", active: "#3d3b38", borderSubtle: "#3c3a37",
      borderStrong: "#57544e", textPrimary: "#f6f4ef", textSecondary: "#bbb9b4", textMuted: "#9c9a95",
      accent: "#f0ede8", accentStrong: "#ffffff", accentInk: "#1f1e1c", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#faf9f5", sidebar: "#faf9f5", panel: "#faf9f5", panelRaised: "#eeece6",
      input: "#fffefc", hover: "#eeece6", active: "#e6e3dd", borderSubtle: "#e2dfd9",
      borderStrong: "#c9c6be", textPrimary: "#1f1e1b", textSecondary: "#55534f", textMuted: "#6b6965",
      accent: "#1f1e1b", accentStrong: "#000000", accentInk: "#faf9f5", danger: "#b73a44", warning: "#8a5d12",
    },
  },
};

export const MIST_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "mist",
  name: "Mist",
  palettes: {
    dark: {
      background: "#16171a", sidebar: "#111215", panel: "#1c1d21", panelRaised: "#232428",
      input: "#131417", hover: "#26282c", active: "#2f3136", borderSubtle: "#26282c",
      borderStrong: "#3a3d43", textPrimary: "#ececee", textSecondary: "#a8abb2", textMuted: "#8a8e96",
      accent: "#6d8dff", accentStrong: "#93abff", accentInk: "#0b1230", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f6f7f8", sidebar: "#eef0f2", panel: "#ffffff", panelRaised: "#f4f5f6",
      input: "#ffffff", hover: "#eceef0", active: "#e2e4e7", borderSubtle: "#e2e4e7",
      borderStrong: "#c9ccd1", textPrimary: "#17181b", textSecondary: "#4f535a", textMuted: "#63676e",
      accent: "#3558d6", accentStrong: "#2a47ad", accentInk: "#ffffff", danger: "#c73850", warning: "#9a6811",
    },
  },
};

export const TEAL_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "teal",
  name: "Teal",
  palettes: {
    dark: {
      background: "#141718", sidebar: "#101314", panel: "#1a1e1f", panelRaised: "#212627",
      input: "#111415", hover: "#242a2b", active: "#2d3435", borderSubtle: "#252b2c",
      borderStrong: "#394244", textPrimary: "#e9eeee", textSecondary: "#a3adae", textMuted: "#85908f",
      accent: "#3cc4b0", accentStrong: "#72d8c8", accentInk: "#04201c", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f5f8f8", sidebar: "#ecf1f1", panel: "#ffffff", panelRaised: "#f2f6f6",
      input: "#ffffff", hover: "#e8eeee", active: "#dfe7e7", borderSubtle: "#dde5e5",
      borderStrong: "#c3cfcf", textPrimary: "#141a1a", textSecondary: "#4a5656", textMuted: "#5f6b6b",
      accent: "#0e7c6d", accentStrong: "#0a5f53", accentInk: "#ffffff", danger: "#c73850", warning: "#9a6811",
    },
  },
};

export const AMBER_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "amber",
  name: "Amber",
  palettes: {
    dark: {
      background: "#161618", sidebar: "#111113", panel: "#1c1c1f", panelRaised: "#232326",
      input: "#131315", hover: "#28282c", active: "#313136", borderSubtle: "#28282c",
      borderStrong: "#3d3d43", textPrimary: "#eeeeef", textSecondary: "#ababb1", textMuted: "#8c8c93",
      accent: "#f0a63a", accentStrong: "#f6c075", accentInk: "#2a1800", danger: "#ff6b7d", warning: "#f5d76e",
    },
    light: {
      background: "#f7f7f8", sidebar: "#efeff1", panel: "#ffffff", panelRaised: "#f4f4f6",
      input: "#ffffff", hover: "#ececef", active: "#e3e3e8", borderSubtle: "#e3e3e7",
      borderStrong: "#cacad0", textPrimary: "#18181b", textSecondary: "#515158", textMuted: "#67676e",
      accent: "#9a5a00", accentStrong: "#7a4700", accentInk: "#ffffff", danger: "#c73850", warning: "#7c6300",
    },
  },
};

/**
 * Three more hues for the shelf (pink, red and the
 * like), drawn like the first six -- the hue tints the grounds a little more
 * than theirs do, so each reads as its colour at a glance -- and solved to
 * the same targets: secondary text 7:1 and muted 5:1 on the panel, signals
 * 4.5:1. In the red one, danger leans orange so that an error is never
 * mistaken for the accent.
 */
export const CRIMSON_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "crimson",
  name: "Crimson",
  palettes: {
    dark: {
      background: "#1b1415", sidebar: "#150f10", panel: "#211819", panelRaised: "#2a1f21",
      input: "#181112", hover: "#302326", active: "#3b2b2e", borderSubtle: "#32262a",
      borderStrong: "#4d3a3e", textPrimary: "#f4ebec", textSecondary: "#c2aeb1", textMuted: "#a08b8e",
      accent: "#ff5c73", accentStrong: "#ff91a0", accentInk: "#2d0a10", danger: "#ff9955", warning: "#f2c66d",
    },
    light: {
      background: "#fbf5f5", sidebar: "#f5eaeb", panel: "#ffffff", panelRaised: "#faf3f3",
      input: "#ffffff", hover: "#f2e6e7", active: "#eadadc", borderSubtle: "#ecdfe0",
      borderStrong: "#d6c3c5", textPrimary: "#1f1416", textSecondary: "#5a4346", textMuted: "#6f5b5e",
      accent: "#c4233b", accentStrong: "#9b1a2e", accentInk: "#ffffff", danger: "#b54708", warning: "#8f5f0f",
    },
  },
};

export const WISTERIA_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "wisteria",
  name: "Wisteria",
  palettes: {
    dark: {
      background: "#17151d", sidebar: "#121017", panel: "#1d1a24", panelRaised: "#25212e",
      input: "#141219", hover: "#2b2636", active: "#352f42", borderSubtle: "#2c2738",
      borderStrong: "#433c55", textPrimary: "#eeebf5", textSecondary: "#b3adc6", textMuted: "#948ea8",
      accent: "#a78bfa", accentStrong: "#c4b1fd", accentInk: "#1b0f3d", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f8f6fc", sidebar: "#efebf8", panel: "#ffffff", panelRaised: "#f6f3fb",
      input: "#ffffff", hover: "#ebe6f6", active: "#e1dbf0", borderSubtle: "#e3def0",
      borderStrong: "#cbc4de", textPrimary: "#1a1724", textSecondary: "#4f4a61", textMuted: "#645e77",
      accent: "#6b46d9", accentStrong: "#5433b8", accentInk: "#ffffff", danger: "#c73850", warning: "#8f5f0f",
    },
  },
};

export const BLOSSOM_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "blossom",
  name: "Blossom",
  palettes: {
    dark: {
      background: "#1c1419", sidebar: "#160f13", panel: "#22181e", panelRaised: "#2b1f27",
      input: "#190f15", hover: "#32232c", active: "#3d2b36", borderSubtle: "#35262f",
      borderStrong: "#503a47", textPrimary: "#f6ecf2", textSecondary: "#c7afbd", textMuted: "#a58c9b",
      accent: "#ff7ab8", accentStrong: "#ffa6cf", accentInk: "#33081d", danger: "#ff6b6b", warning: "#f2c66d",
    },
    light: {
      background: "#fdf5f9", sidebar: "#f9e9f1", panel: "#ffffff", panelRaised: "#fcf2f7",
      input: "#ffffff", hover: "#f7e4ee", active: "#f0d7e4", borderSubtle: "#f1dde8",
      borderStrong: "#dcc3d0", textPrimary: "#221520", textSecondary: "#5d4555", textMuted: "#735a6a",
      accent: "#c42a78", accentStrong: "#9c1f5f", accentInk: "#ffffff", danger: "#c2372e", warning: "#8f5f0f",
    },
  },
};

/**
 * Four more, so the colours fill two rows of the picker: an orange, a green, a sky blue and a plum, each between two
 * that were already on the wheel.
 *
 * Clay is drawn by hand. Its page is the warm ivory itself, not white with a
 * tinted sidebar, and the composer and code lie on it as white cards; the
 * terracotta is deepened just enough to carry a white label, and the error
 * leans pink so it is not taken for it.
 *
 * Jade, Sky and Plum are what `skinFromColor` made of `#008240`, `#0077ac`
 * and `#913797` with the stronger tint, written out so the shelf stays as it
 * was drawn if that derivation is retuned.
 */
export const CLAY_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "clay",
  name: "Clay",
  palettes: {
    dark: {
      background: "#1f1e1d", sidebar: "#1f1e1d", panel: "#262624", panelRaised: "#30302e",
      input: "#1c1b1a", hover: "#32312e", active: "#3b3a36", borderSubtle: "#373632",
      borderStrong: "#4c4a45", textPrimary: "#f5f4ef", textSecondary: "#bfbcb3", textMuted: "#a19e95",
      accent: "#d97757", accentStrong: "#e59a7f", accentInk: "#1f1108", danger: "#ff6b8a", warning: "#f2c66d",
    },
    light: {
      background: "#f3f1ea", sidebar: "#f3f1ea", panel: "#faf9f5", panelRaised: "#f0eee6",
      input: "#ffffff", hover: "#ebe8df", active: "#e3dfd4", borderSubtle: "#e8e5db",
      borderStrong: "#d1cdc1", textPrimary: "#1f1e1c", textSecondary: "#55524b", textMuted: "#6c6961",
      accent: "#b95734", accentStrong: "#a34a2b", accentInk: "#ffffff", danger: "#b3243f", warning: "#8a5d12",
    },
  },
};


export const JADE_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "jade",
  name: "Jade",
  palettes: {
    dark: {
      background: "#111913", sidebar: "#0d140f", panel: "#151f18", panelRaised: "#1c281e",
      input: "#0e1510", hover: "#1e2d22", active: "#253729", borderSubtle: "#202f23",
      borderStrong: "#304736", textPrimary: "#e7f0e9", textSecondary: "#9ab09f", textMuted: "#7c9381",
      accent: "#4fb771", accentStrong: "#86cc99", accentInk: "#001f0a", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f3f9f4", sidebar: "#e6f3e9", panel: "#ffffff", panelRaised: "#f0f8f1",
      input: "#ffffff", hover: "#e1f0e4", active: "#d3e7d8", borderSubtle: "#d7e8db",
      borderStrong: "#bbd2bf", textPrimary: "#0f1c13", textSecondary: "#435948", textMuted: "#5a7260",
      accent: "#008240", accentStrong: "#006932", accentInk: "#ffffff", danger: "#c73850", warning: "#9a6811",
    },
  },
};

export const SKY_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "sky",
  name: "Sky",
  palettes: {
    dark: {
      background: "#10181d", sidebar: "#0c1318", panel: "#141e25", panelRaised: "#19262f",
      input: "#0d141a", hover: "#1b2b35", active: "#223441", borderSubtle: "#1d2d37",
      borderStrong: "#2c4453", textPrimary: "#e6eff5", textSecondary: "#96adbd", textMuted: "#7790a1",
      accent: "#4ba8e0", accentStrong: "#83c1ea", accentInk: "#001b2b", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f2f8fd", sidebar: "#e4f1fa", panel: "#ffffff", panelRaised: "#eef6fc",
      input: "#ffffff", hover: "#deeef9", active: "#d0e5f3", borderSubtle: "#d4e5f2",
      borderStrong: "#b6cedf", textPrimary: "#0d1a23", textSecondary: "#405766", textMuted: "#566f80",
      accent: "#0077ac", accentStrong: "#00608c", accentInk: "#ffffff", danger: "#c73850", warning: "#9a6811",
    },
  },
};

export const PLUM_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "plum",
  name: "Plum",
  palettes: {
    dark: {
      background: "#1a141b", sidebar: "#151015", panel: "#211922", panelRaised: "#2a202b",
      input: "#171117", hover: "#302431", active: "#3b2c3b", borderSubtle: "#322532",
      borderStrong: "#4c394c", textPrimary: "#f2ebf2", textSecondary: "#b5a2b6", textMuted: "#9a869a",
      accent: "#d275d7", accentStrong: "#e19de4", accentInk: "#270a29", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#faf5fa", sidebar: "#f6ebf6", panel: "#ffffff", panelRaised: "#f9f2fa",
      input: "#ffffff", hover: "#f4e6f4", active: "#ecdbec", borderSubtle: "#ecddec",
      borderStrong: "#d7c3d7", textPrimary: "#1f151f", textSecondary: "#604e60", textMuted: "#796579",
      accent: "#913797", accentStrong: "#742a79", accentInk: "#ffffff", danger: "#c73850", warning: "#9a6811",
    },
  },
};

export const HIGH_CONTRAST_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "high_contrast",
  name: "High contrast",
  palettes: {
    dark: {
      background: "#000000", sidebar: "#000000", panel: "#000000", panelRaised: "#0d0d0d",
      input: "#000000", hover: "#262626", active: "#3d3d3d", borderSubtle: "#8a8a8a",
      borderStrong: "#ffffff", textPrimary: "#ffffff", textSecondary: "#e6e6e6", textMuted: "#c7c7c7",
      accent: "#ffffff", accentStrong: "#c7c7c7", accentInk: "#000000", danger: "#ff8a8a", warning: "#ffd24d",
    },
    light: {
      background: "#ffffff", sidebar: "#ffffff", panel: "#ffffff", panelRaised: "#f0f0f0",
      input: "#ffffff", hover: "#dcdcdc", active: "#c2c2c2", borderSubtle: "#6b6b6b",
      borderStrong: "#000000", textPrimary: "#000000", textSecondary: "#1a1a1a", textMuted: "#3d3d3d",
      accent: "#000000", accentStrong: "#3d3d3d", accentInk: "#ffffff", danger: "#8f0000", warning: "#5c3d00",
    },
  },
};


/**
 * Five palettes the user supplied as six anchors each -- accent, background
 * and foreground, per theme -- with the remaining eleven keys derived here.
 *
 * The tonal steps are the retired Default skin's own ratios, read off its hex values
 * rather than invented, so a new skin sits at the same distances from its
 * background as the one every other surface was tuned against. The two
 * supporting text tones are the exception: they are solved against a contrast
 * target instead, because these foregrounds are lighter than Default's
 * `#0d0d0d` and the same ratio would have left small text below the Default it
 * is meant to match -- Clara's light `textMuted` reached 3.77 that way, against
 * Default's 4.54. Every supporting tone now clears 4.6, and every secondary 7.0.
 *
 * Four light accents were darkened, and this is the one place the supplied
 * values are not used verbatim. `--accent` is plain text in 25 rules with no
 * fill behind it, at 11-12px, so `accentIsUsable` requires 4.5:1 against the
 * panel. As supplied, Clara reached 3.53, Mira 3.59, Greta 4.26
 * and Vera 4.40. Each was darkened in linear-light space -- which holds hue and
 * relative chroma, where scaling sRGB bytes greys a colour as it darkens -- by
 * the smallest amount that clears the floor:
 *
 *     Clara  #c96b4b -> #af5c40    Mira   #287fff -> #226fe0
 *     Greta  #d83b46 -> #d03943    Vera   #8657e8 -> #8455e4
 *
 * Gia's light accent and all five dark accents are exactly as supplied. The
 * alternative to darkening is a separate token for accent-as-text, which would
 * be a schema change and a sweep of those 25 rules; it is worth doing if these
 * four hues matter more than the 4.5 floor.
 */
export const CLARA_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "clara",
  name: "Claude Code",
  palettes: {
    dark: {
      background: "#1c1210", sidebar: "#261d1b", panel: "#251b1a", panelRaised: "#2f2624",
      input: "#140d0b", hover: "#352c2a", active: "#433a39", borderSubtle: "#352c2a",
      borderStrong: "#524b49", textPrimary: "#fff4ef", textSecondary: "#b0a5a1", textMuted: "#918784",
      accent: "#e78a6b", accentStrong: "#eda58d", accentInk: "#000000", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#fff7f3", sidebar: "#f8efeb", panel: "#ffffff", panelRaised: "#f9f0ec",
      input: "#ffffff", hover: "#f0e7e3", active: "#e4dad5", borderSubtle: "#e8deda",
      borderStrong: "#c8bdb8", textPrimary: "#2d1710", textSecondary: "#665651", textMuted: "#7d6f6b",
      accent: "#d97757", accentStrong: "#ae6046", accentInk: "#000000", danger: "#c73850", warning: "#845708",
    },
  },
};

export const GIA_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "gia",
  name: "Codex",
  palettes: {
    dark: {
      background: "#111210", sidebar: "#1c1d1b", panel: "#1b1b1a", panelRaised: "#252624",
      input: "#0c0d0b", hover: "#2b2c2a", active: "#393a39", borderSubtle: "#2b2c2a",
      borderStrong: "#4a4b49", textPrimary: "#f4f4f0", textSecondary: "#a5a5a2", textMuted: "#888885",
      accent: "#ffffff", accentStrong: "#e3e3e3", accentInk: "#000000", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f7f7f5", sidebar: "#eff0ee", panel: "#ffffff", panelRaised: "#f1f1ef",
      input: "#ffffff", hover: "#e8e8e6", active: "#dbdbda", borderSubtle: "#dfdfde",
      borderStrong: "#bfbfbe", textPrimary: "#202123", textSecondary: "#58595a", textMuted: "#717273",
      accent: "#111111", accentStrong: "#292929", accentInk: "#ffffff", danger: "#c73850", warning: "#845708",
    },
  },
};

export const MIRA_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "mira",
  name: "Antigravity",
  palettes: {
    dark: {
      background: "#0c1220", sidebar: "#171d2a", panel: "#161b29", panelRaised: "#212633",
      input: "#080d16", hover: "#272c39", active: "#353a46", borderSubtle: "#272c39",
      borderStrong: "#464b56", textPrimary: "#f2f6ff", textSecondary: "#a1a5b0", textMuted: "#838893",
      accent: "#8ab4f8", accentStrong: "#abc9fa", accentInk: "#000000", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f5f8ff", sidebar: "#edf0f8", panel: "#ffffff", panelRaised: "#eef2f9",
      input: "#ffffff", hover: "#e5e9f1", active: "#d8dce6", borderSubtle: "#dce0ea",
      borderStrong: "#bbc0cd", textPrimary: "#16213e", textSecondary: "#51596f", textMuted: "#6b7284",
      accent: "#4285f4", accentStrong: "#3972d2", accentInk: "#000000", danger: "#c73850", warning: "#845708",
    },
  },
};

export const VERA_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "vera",
  name: "Muse Code",
  palettes: {
    dark: {
      background: "#100d22", sidebar: "#1b182c", panel: "#1a172b", panelRaised: "#242235",
      input: "#0b0918", hover: "#2a283a", active: "#393648", borderSubtle: "#2a283a",
      borderStrong: "#494757", textPrimary: "#f5f2ff", textSecondary: "#a5a2b2", textMuted: "#888595",
      accent: "#9b8cff", accentStrong: "#afa3ff", accentInk: "#000000", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f7f5ff", sidebar: "#efedf8", panel: "#ffffff", panelRaised: "#f0eef9",
      input: "#ffffff", hover: "#e8e5f1", active: "#dad7e5", borderSubtle: "#dfdce9",
      borderStrong: "#bebacc", textPrimary: "#1b123a", textSecondary: "#5c5572", textMuted: "#746f87",
      accent: "#5b4bff", accentStrong: "#4e41db", accentInk: "#ffffff", danger: "#c73850", warning: "#845708",
    },
  },
};

export const GRETA_SKIN: SkinPackage = {
  schemaVersion: 1,
  id: "greta",
  name: "Grok Build",
  palettes: {
    dark: {
      background: "#09090b", sidebar: "#141416", panel: "#131315", panelRaised: "#1e1e20",
      input: "#060608", hover: "#242426", active: "#333334", borderSubtle: "#242426",
      borderStrong: "#444446", textPrimary: "#f4f4f5", textSecondary: "#9f9fa0", textMuted: "#828283",
      accent: "#ffffff", accentStrong: "#e3e3e3", accentInk: "#000000", danger: "#ff6b7d", warning: "#f2c66d",
    },
    light: {
      background: "#f4f4f5", sidebar: "#ececed", panel: "#ffffff", panelRaised: "#ededee",
      input: "#ffffff", hover: "#e5e5e6", active: "#d7d7d9", borderSubtle: "#dcdcdd",
      borderStrong: "#bbbbbc", textPrimary: "#18181b", textSecondary: "#59595b", textMuted: "#727273",
      accent: "#000000", accentStrong: "#1f1f1f", accentInk: "#ffffff", danger: "#c73850", warning: "#845708",
    },
  },
};

/**
 * The shelf in the order it is read: the colours --
 * the three neutrals, then once round the colour wheel from red to pink,
 * then High contrast -- and after them the Agents' own, in the Agents' order.
 */
export const BUILTIN_SKINS: SkinPackage[] = [
  WHITE_SKIN,
  CLOUD_SKIN,
  PAPER_SKIN,
  CRIMSON_SKIN,
  CLAY_SKIN,
  AMBER_SKIN,
  JADE_SKIN,
  TEAL_SKIN,
  SKY_SKIN,
  MIST_SKIN,
  WISTERIA_SKIN,
  PLUM_SKIN,
  BLOSSOM_SKIN,
  HIGH_CONTRAST_SKIN,
  GIA_SKIN,
  CLARA_SKIN,
  MIRA_SKIN,
  GRETA_SKIN,
  VERA_SKIN,
];

/**
 * The skin a new profile starts with, and the fallback for an unknown id:
 * White, the plain one of the three neutrals. Cloud
 * had been it from 2026-09-27 and Paper for one build. A saved choice is
 * never moved, a retired one still becomes its successor.
 */
export const DEFAULT_SKIN = WHITE_SKIN;

/** Built-ins that were retired, and the one that took each one's place. */
const RETIRED_SKINS: Readonly<Record<string, string>> = { default: "cloud", midnight: "mist", moss: "jade" };

/**
 * A saved skin id as it is today: a retired built-in becomes its successor.
 * An imported package may carry a retired id -- an old export of Midnight, say
 * -- and then the id is that package's and stays.
 */
export function currentSkinId(id: string, custom = readCustomSkinPackages()): string {
  return custom.some((skin) => skin.id === id) ? id : RETIRED_SKINS[id] ?? id;
}

interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

function storageOrUndefined(): StorageLike | undefined {
  try { return globalThis.localStorage; } catch { return undefined; }
}

function builtInId(id: string): boolean {
  return BUILTIN_SKINS.some((skin) => skin.id === id);
}

/**
 * The stored shape. A package whose id a built-in has taken since it was
 * imported still passes: `currentDocument` drops that one on reading, where
 * refusing the document would hide every imported skin, and the next import
 * would then write over them.
 */
export function validDocument(value: unknown): value is SkinDocument {
  if (!object(value) || !exact(value, ["schemaVersion", "packages"]) || value.schemaVersion !== 1 || !Array.isArray(value.packages) || value.packages.length > MAX_CUSTOM) return false;
  const seen = new Set<string>();
  for (const item of value.packages) {
    if (!validSkinPackage(item) || seen.has(item.id)) return false;
    seen.add(item.id);
  }
  return true;
}

/** A valid document as it is read: without packages a built-in now shadows. */
export function currentDocument(value: SkinDocument): SkinDocument {
  return { ...value, packages: value.packages.filter((item) => !builtInId(item.id)) };
}

export function readCustomSkinPackages(storage: StorageLike | undefined = storageOrUndefined()): SkinPackage[] {
  if (!storage) return [];
  try {
    const raw = storage.getItem(PACKAGES_KEY);
    if (!raw || bytes(raw) > MAX_BYTES) return [];
    const value: unknown = JSON.parse(raw);
    return validDocument(value) ? currentDocument(value).packages : [];
  } catch {
    return [];
  }
}

export function writeCustomSkinPackages(packages: SkinPackage[], storage: StorageLike | undefined = storageOrUndefined()): boolean {
  if (!storage) return false;
  const document: SkinDocument = { schemaVersion: 1, packages };
  if (!validDocument(document) || packages.some((item) => builtInId(item.id))) return false;
  const serialized = JSON.stringify(document);
  if (bytes(serialized) > MAX_BYTES) return false;
  storage.setItem(PACKAGES_KEY, serialized);
  return true;
}

export function availableSkins(custom = readCustomSkinPackages()): SkinPackage[] {
  return [...BUILTIN_SKINS, ...custom];
}

export function skinById(id: string, custom = readCustomSkinPackages()): SkinPackage {
  const current = currentSkinId(id, custom);
  return availableSkins(custom).find((skin) => skin.id === current) ?? DEFAULT_SKIN;
}

export function importSkinPackage(raw: string, storage: StorageLike | undefined = storageOrUndefined()): SkinPackage | undefined {
  const imported = parseSkinPackage(raw);
  if (!imported || builtInId(imported.id)) return undefined;
  const current = readCustomSkinPackages(storage).filter((item) => item.id !== imported.id);
  if (current.length >= MAX_CUSTOM) return undefined;
  if (!writeCustomSkinPackages([imported, ...current], storage)) return undefined;
  return imported;
}

export function exportSkinPackage(skin: SkinPackage): string {
  return `${JSON.stringify({
    schemaVersion: 1,
    id: skin.id,
    name: skin.name,
    palettes: skin.palettes,
  }, null, 2)}\n`;
}

export function removeCustomSkinPackages(storage: StorageLike | undefined = storageOrUndefined()): void {
  storage?.removeItem(PACKAGES_KEY);
}

/** Takes one of a person's own themes off the shelf; the others stay. */
export function removeCustomSkinPackage(id: string, storage: StorageLike | undefined = storageOrUndefined()): boolean {
  const current = readCustomSkinPackages(storage);
  const kept = current.filter((item) => item.id !== id);
  return kept.length < current.length && writeCustomSkinPackages(kept, storage);
}

export function skinCssVariables(palette: SkinPalette): Record<string, string> {
  return {
    "--bg-app": palette.background,
    "--bg-sidebar": palette.sidebar,
    "--bg-panel": palette.panel,
    "--bg-panel-raised": palette.panelRaised,
    "--bg-input": palette.input,
    "--bg-hover": palette.hover,
    "--bg-active": palette.active,
    "--border-subtle": palette.borderSubtle,
    "--border-strong": palette.borderStrong,
    "--text-primary": palette.textPrimary,
    "--text-secondary": palette.textSecondary,
    "--text-muted": palette.textMuted,
    "--accent": palette.accent,
    "--accent-strong": palette.accentStrong,
    "--accent-ink": palette.accentInk,
    "--accent-soft": `${palette.accent}1a`,
    "--danger": palette.danger,
    "--danger-soft": `${palette.danger}1f`,
    "--warning": palette.warning,
  };
}

export function applySkinPalette(palette: SkinPalette, root: HTMLElement = document.documentElement): void {
  const variables = skinCssVariables(palette);
  for (const [name, value] of Object.entries(variables)) root.style.setProperty(name, value);
}
