import { contrastRatio, type SkinPackage, type SkinPalette } from "./skinPackages";

/**
 * A whole theme from one colour.
 *
 * The seventeen keys are not chosen one by one. The shelf's own themes stand
 * on one ladder of lightness -- measured off Teal, Mist, Wisteria, Blossom and
 * Crimson in OKLCH, where a step is the same step in every hue -- and differ
 * in the hue and in how much of it the grounds take. So the colour gives the
 * hue, `tint` says how much of it the grounds take, and the ladder gives the
 * rest. The supporting text is solved against the contrast the shelf was
 * drawn to (7:1 and 5:1 on the panel) instead of being read off the ladder,
 * because the same lightness is a different contrast in every hue.
 *
 * The colour itself is kept wherever the rules of a theme allow: a fill has
 * to stand 3:1 off the panel and carry a label at 4.5:1 (`accentIsUsable`),
 * so a pale yellow is deepened for the light version and a deep navy is
 * raised for the dark one, hue held, and nothing else is touched.
 */
export type GroundTint = "neutral" | "quiet" | "tinted";

export const GROUND_TINTS: readonly GroundTint[] = ["neutral", "quiet", "tinted"];

interface Lch { l: number; c: number; h: number }

function linear(value: number): number {
  return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

function gamma(value: number): number {
  return value <= 0.0031308 ? 12.92 * value : 1.055 * value ** (1 / 2.4) - 0.055;
}

function lchOf(hex: string): Lch {
  const [r, g, b] = [1, 3, 5].map((at) => linear(Number.parseInt(hex.slice(at, at + 2), 16) / 255));
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
  const bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
  return {
    l: 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
    c: Math.hypot(a, bb),
    h: (Math.atan2(bb, a) * 180 / Math.PI + 360) % 360,
  };
}

function rgbOf({ l, c, h }: Lch): [number, number, number] {
  const a = c * Math.cos(h * Math.PI / 180);
  const b = c * Math.sin(h * Math.PI / 180);
  const ll = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const mm = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const ss = (l - 0.0894841775 * a - 1.2914855480 * b) ** 3;
  return [
    4.0767416621 * ll - 3.3077115913 * mm + 0.2309699292 * ss,
    -1.2684380046 * ll + 2.6097574011 * mm - 0.3413193965 * ss,
    -0.0041960863 * ll - 0.7034186147 * mm + 1.7076147010 * ss,
  ];
}

function displayable(color: Lch): boolean {
  return rgbOf(color).every((value) => value >= -0.0001 && value <= 1.0001);
}

/** The colour as sRGB can show it: chroma gives way, lightness and hue hold. */
function hexOf(color: Lch): string {
  let chroma = color.c;
  if (!displayable(color)) {
    let low = 0;
    let high = color.c;
    for (let step = 0; step < 24; step += 1) {
      const middle = (low + high) / 2;
      if (displayable({ ...color, c: middle })) low = middle; else high = middle;
    }
    chroma = low;
  }
  return `#${rgbOf({ ...color, c: chroma }).map((value) => Math.round(255 * Math.min(1, Math.max(0, gamma(Math.min(1, Math.max(0, value)))))).toString(16).padStart(2, "0")).join("")}`;
}

/** A step of the ladder: its lightness, and its chroma under each tint. */
type Step = readonly [lightness: number, quiet: number, tinted: number];

const LIGHT_GROUNDS: Record<"background" | "sidebar" | "panelRaised" | "hover" | "active" | "borderSubtle" | "borderStrong" | "textPrimary", Step> = {
  background: [0.976, 0.003, 0.009], sidebar: [0.951, 0.005, 0.019], panelRaised: [0.970, 0.004, 0.012],
  hover: [0.940, 0.006, 0.023], active: [0.910, 0.009, 0.030], borderSubtle: [0.914, 0.009, 0.025],
  borderStrong: [0.840, 0.013, 0.035], textPrimary: [0.212, 0.009, 0.026],
};

const DARK_GROUNDS: Record<"background" | "sidebar" | "panel" | "panelRaised" | "input" | "hover" | "active" | "borderSubtle" | "borderStrong" | "textPrimary", Step> = {
  background: [0.202, 0.005, 0.016], sidebar: [0.181, 0.005, 0.015], panel: [0.228, 0.007, 0.020],
  panelRaised: [0.261, 0.008, 0.024], input: [0.188, 0.005, 0.016], hover: [0.279, 0.009, 0.029],
  active: [0.316, 0.010, 0.033], borderSubtle: [0.286, 0.009, 0.029], borderStrong: [0.373, 0.012, 0.040],
  textPrimary: [0.947, 0.005, 0.013],
};

/** The chroma of the two supporting text tones, light then dark. */
const SUPPORTING: Record<"textSecondary" | "textMuted", readonly [Step, Step]> = {
  textSecondary: [[0, 0.015, 0.038], [0, 0.011, 0.035]],
  textMuted: [[0, 0.015, 0.040], [0, 0.013, 0.038]],
};

/** Supporting text on the panel, as the shelf was drawn, and the least it has on the sidebar and on a raised ground. */
const SECONDARY_CONTRAST = 7;
const MUTED_CONTRAST = 5;
const SECONDARY_ELSEWHERE = 6.5;
const MUTED_ELSEWHERE = 4.5;
/** What the validator asks of a fill, of a label on it and of accent text. */
const FILL_CONTRAST = 3;
const TEXT_CONTRAST = 4.5;
const APART = 1.1;
/** Asked for a little over the rule, so rounding to a hex value cannot fall under it. */
const MARGIN = 0.06;

/**
 * Errors and warnings keep the shelf's own colours, moved aside where the
 * theme's colour would be taken for one: next to a red the error leans orange
 * (Crimson's answer), next to an orange it leans pink, and next to a yellow
 * the warning goes deeper and greener (Amber's).
 */
function signals(hue: number, chroma: number, dark: boolean): Pick<SkinPalette, "danger" | "warning"> {
  const coloured = chroma >= 0.04;
  const red = coloured && (hue >= 353 || hue < 37);
  const orange = coloured && hue >= 37 && hue < 62;
  const yellow = coloured && hue >= 62 && hue < 112;
  return dark
    ? { danger: red ? "#ff9955" : orange ? "#ff6b8a" : "#ff6b7d", warning: yellow ? "#f5d76e" : "#f2c66d" }
    : { danger: red ? "#b54708" : orange ? "#b3243f" : "#c73850", warning: yellow ? "#7c6300" : "#9a6811" };
}

/**
 * The lightness nearest `from`, walking `toward`, at which the colour reaches
 * every contrast asked of it. Walked in small steps and judged on the hex
 * value that will be stored, so what is returned is what was measured.
 */
function walk(from: number, toward: number, chroma: number, hue: number, passes: (hex: string) => boolean): string | undefined {
  const direction = toward >= from ? 1 : -1;
  for (let l = from; direction > 0 ? l <= toward + 0.0001 : l >= toward - 0.0001; l += direction * 0.004) {
    const hex = hexOf({ l: Math.min(1, Math.max(0, l)), c: chroma, h: hue });
    if (passes(hex)) return hex;
  }
  return undefined;
}

function ink(fill: string, tinted: string): string {
  if (contrastRatio(tinted, fill) >= TEXT_CONTRAST + MARGIN) return tinted;
  return contrastRatio("#ffffff", fill) >= contrastRatio("#000000", fill) ? "#ffffff" : "#000000";
}

function palette(color: string, tint: GroundTint, dark: boolean): SkinPalette {
  const picked = lchOf(color);
  // A grey has no hue to give: its grounds stay grey whatever was asked.
  const strength = Math.min(1, picked.c / 0.05);
  const chromaOf = (step: Step) => (tint === "neutral" ? 0 : (tint === "quiet" ? step[1] : step[2]) * strength);
  const ground = (step: Step) => hexOf({ l: step[0], c: chromaOf(step), h: picked.h });
  const grounds = dark
    ? Object.fromEntries(Object.entries(DARK_GROUNDS).map(([key, step]) => [key, ground(step)])) as Record<keyof typeof DARK_GROUNDS, string>
    : { ...Object.fromEntries(Object.entries(LIGHT_GROUNDS).map(([key, step]) => [key, ground(step)])) as Record<keyof typeof LIGHT_GROUNDS, string>, panel: "#ffffff", input: "#ffffff" };
  const panel = grounds.panel;
  // Supporting text: from the panel's side toward the far end, the first
  // lightness that reads on the panel as the shelf's does and, a step under
  // that, on the two other grounds small text is set on.
  const supporting = (key: "textSecondary" | "textMuted", target: number, elsewhere: number) =>
    walk(dark ? 0.5 : 0.62, dark ? 1 : 0, chromaOf(SUPPORTING[key][dark ? 1 : 0]), picked.h, (hex) => contrastRatio(hex, panel) >= target + MARGIN
      && contrastRatio(hex, grounds.sidebar) >= elsewhere + MARGIN && contrastRatio(hex, grounds.panelRaised) >= elsewhere + MARGIN)
    ?? grounds.textPrimary;

  // The fill: the colour as picked where it stands off the panel, and
  // otherwise the nearest lightness of the same hue that does. In the dark
  // version a deep colour is first raised to where the shelf's accents sit;
  // a deep grey goes as far up as it was down, the way Cloud's ink turns
  // from black to white.
  const raised = 0.7 + (Math.max(0.7, 1 - picked.l) - 0.7) * (1 - strength);
  const start = dark ? Math.max(picked.l, raised) : picked.l;
  const usable = (hex: string) => contrastRatio(hex, panel) >= FILL_CONTRAST + MARGIN;
  const accent = start === picked.l && usable(color)
    ? color
    : walk(start, dark ? 1 : 0, picked.c, picked.h, usable) ?? (dark ? "#ffffff" : "#000000");
  const fill = lchOf(accent);
  const accentInk = ink(accent, dark ? hexOf({ l: 0.21, c: Math.min(0.07, picked.c * 0.4), h: picked.h }) : "#ffffff");
  // Accent-coloured text: a step further from the panel than the fill, and
  // far enough from the fill to be a second colour. A fill already at the end
  // of the scale has nowhere further to go, so its text steps back instead.
  const text = (hex: string) => contrastRatio(hex, panel) >= TEXT_CONTRAST + MARGIN && contrastRatio(hex, accent) >= APART + 0.03;
  const away = dark ? 1 : 0;
  const accentStrong = walk(fill.l + (dark ? 0.085 : -0.075), away, fill.c * (dark ? 0.72 : 0.86), picked.h, text)
    ?? walk(fill.l, away, fill.c, picked.h, text)
    ?? walk(fill.l, 1 - away, fill.c, picked.h, text)
    ?? grounds.textPrimary;

  return {
    background: grounds.background, sidebar: grounds.sidebar, panel, panelRaised: grounds.panelRaised,
    input: grounds.input, hover: grounds.hover, active: grounds.active, borderSubtle: grounds.borderSubtle,
    borderStrong: grounds.borderStrong, textPrimary: grounds.textPrimary,
    textSecondary: supporting("textSecondary", SECONDARY_CONTRAST, SECONDARY_ELSEWHERE), textMuted: supporting("textMuted", MUTED_CONTRAST, MUTED_ELSEWHERE),
    accent, accentStrong, accentInk, ...signals(picked.h, picked.c, dark),
  };
}

const HEX = /^#[0-9a-fA-F]{6}$/;

/** `#rrggbb` from what a person may type: with or without the sign, three digits or six. */
export function colorFromText(text: string): string | undefined {
  const value = text.trim().replace(/^#/, "");
  if (/^[0-9a-fA-F]{3}$/.test(value)) return `#${[...value].map((digit) => digit + digit).join("")}`.toLowerCase();
  return /^[0-9a-fA-F]{6}$/.test(value) ? `#${value}`.toLowerCase() : undefined;
}

/**
 * The id of the theme a colour and a tint make. The same two make the same
 * theme, so making it again replaces the earlier one instead of filling the
 * shelf with copies.
 */
export function customSkinId(color: string, tint: GroundTint): string {
  return `custom-${color.slice(1).toLowerCase()}-${tint}`;
}

/** The theme a colour makes, or nothing when the text is not a colour. */
export function skinFromColor(color: string, tint: GroundTint, name: string): SkinPackage | undefined {
  if (!HEX.test(color)) return undefined;
  const value = color.toLowerCase();
  return {
    schemaVersion: 1,
    id: customSkinId(value, tint),
    name: name.trim() || value,
    palettes: { dark: palette(value, tint, true), light: palette(value, tint, false) },
  };
}
