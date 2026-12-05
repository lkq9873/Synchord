import type { Locale } from "./i18n";

/**
 * The interface's font, as Settings > Appearance offers it. There were three (`system`, `humanist`, `serif`), two of them the same face
 * on a computer without Inter; more were asked for. Nothing is shipped
 * with Synchord: each choice names fonts the computer may have, and one that
 * needs a font is offered only where that font is installed. `custom` is any
 * installed font by its name.
 */
export const UI_FONT_FAMILIES = ["system", "noto_sans", "dengxian", "misans", "yu_gothic", "meiryo", "biz_ud", "segoe_ui", "serif", "kaiti", "custom"] as const;
export type UiFontFamily = (typeof UI_FONT_FAMILIES)[number];

/**
 * The choices each interface language offers (the
 * fonts to choose from should follow the language). Chinese faces would set a
 * Japanese interface's kanji in Chinese forms, so Japanese offers Japanese
 * faces, and English the Latin ones. A choice made in another language that
 * this one does not offer is shown, and set, as the system font here, and
 * comes back with that language.
 */
export const UI_FONTS_BY_LOCALE: Readonly<Record<Locale, readonly UiFontFamily[]>> = {
  "zh-Hans": ["system", "noto_sans", "dengxian", "misans", "serif", "kaiti", "custom"],
  ja: ["system", "noto_sans", "yu_gothic", "meiryo", "biz_ud", "serif", "custom"],
  en: ["system", "segoe_ui", "serif", "custom"],
};

/** The choice in effect in this language: the saved one where it is offered, else the system font. */
export function effectiveUiFont(family: UiFontFamily, locale: Locale): UiFontFamily {
  return UI_FONTS_BY_LOCALE[locale].includes(family) ? family : "system";
}

const SYSTEM = 'Inter, "Segoe UI", system-ui, sans-serif';
const MAX_FONT_NAME = 80;

/**
 * The fonts a choice is made of, any one of which makes it worth offering.
 * `system`, `serif` and `custom` need none: the first two end in a generic
 * family, and the third is whatever the person names.
 */
export const UI_FONT_NEEDS: Partial<Record<UiFontFamily, readonly string[]>> = {
  noto_sans: ["Noto Sans SC", "Noto Sans JP", "Noto Sans CJK SC", "Source Han Sans SC"],
  dengxian: ["DengXian"],
  misans: ["MiSans"],
  kaiti: ["KaiTi", "STKaiti", "Kaiti SC"],
  yu_gothic: ["Yu Gothic UI", "Yu Gothic"],
  meiryo: ["Meiryo UI", "Meiryo"],
  biz_ud: ["BIZ UDPGothic", "BIZ UDGothic"],
  segoe_ui: ["Segoe UI"],
};

/** A font's name as it may stand between quotes in a font list. */
export function cleanFontName(name: string): string {
  return name.replace(/\s+/g, " ").replace(/["\\\u0000-\u001f\u007f]/g, "").replace(/ {2,}/g, " ").trim().slice(0, MAX_FONT_NAME).trimEnd();
}

const quoted = (names: readonly string[]) => names.map((name) => `"${name}"`).join(", ");

/**
 * Han text in the reader's own forms: a Noto family's variant for the
 * interface's language comes first, the other after it for what it lacks.
 */
function noto(base: "Noto Sans" | "Noto Serif", locale: Locale): string[] {
  return (locale === "ja" ? ["JP", "SC"] : ["SC", "JP"]).map((region) => `${base} ${region}`);
}

/** The font list for `--font-ui`. */
export function uiFontStack(family: UiFontFamily, custom: string, locale: Locale): string {
  switch (family) {
    case "noto_sans":
      return `${quoted([...noto("Noto Sans", locale), "Noto Sans CJK SC", "Source Han Sans SC"])}, ${SYSTEM}`;
    case "dengxian":
      return `"DengXian", ${SYSTEM}`;
    case "misans":
      return `"MiSans", ${SYSTEM}`;
    case "serif": {
      // Latin text keeps Georgia in an English interface; in a Chinese or
      // Japanese one the serif that has both scripts sets both.
      const han = quoted([...noto("Noto Serif", locale), ...(locale === "ja" ? ["Yu Mincho"] : []), "Noto Serif CJK SC", "Source Han Serif SC"]);
      return locale === "en" ? `Georgia, "Times New Roman", ${han}, serif` : `${han}, Georgia, "Times New Roman", serif`;
    }
    case "kaiti":
      return `${quoted(UI_FONT_NEEDS.kaiti!)}, Georgia, serif`;
    case "yu_gothic":
    case "meiryo":
    case "biz_ud":
    case "segoe_ui":
      return `${quoted(UI_FONT_NEEDS[family]!)}, ${SYSTEM}`;
    case "custom": {
      const name = cleanFontName(custom);
      return name ? `"${name}", ${SYSTEM}` : SYSTEM;
    }
    default:
      return SYSTEM;
  }
}

/**
 * Whether a font of this name is installed, by drawing: text set in it with a
 * generic family behind is as wide as the generic alone only when the name
 * matched nothing. `undefined` where nothing can be measured (a test's
 * document has no canvas).
 */
export function fontInstalled(name: string): boolean | undefined {
  const clean = cleanFontName(name);
  if (!clean) return false;
  if (typeof document === "undefined" || /jsdom/i.test(globalThis.navigator?.userAgent ?? "")) return undefined;
  const context = document.createElement("canvas").getContext("2d");
  if (!context) return undefined;
  const sample = "mmmmmmmmmmlli 永和九年 あいう";
  return ["monospace", "serif", "sans-serif"].some((generic) => {
    context.font = `72px ${generic}`;
    const alone = context.measureText(sample).width;
    context.font = `72px "${clean}", ${generic}`;
    return context.measureText(sample).width !== alone;
  });
}

/**
 * The choices to list: those that need no font, those whose font is here (or
 * cannot be told), and the one in use, so that a setting brought from another
 * computer is never shown as something else.
 */
export function offeredUiFonts(current: UiFontFamily, locale: Locale, installed: (name: string) => boolean | undefined = fontInstalled): UiFontFamily[] {
  return UI_FONTS_BY_LOCALE[locale].filter((family) => {
    const needs = UI_FONT_NEEDS[family];
    return !needs || family === current || needs.some((name) => installed(name) !== false);
  });
}

/**
 * The families installed on this computer, for the list under "another font".
 * Chromium asks its host for leave (`local-fonts`), which the desktop gives
 * its own window alone; anywhere else, and wherever it is refused, there is
 * no list and a name can still be typed.
 */
export async function localFontFamilies(): Promise<string[] | undefined> {
  const query = (globalThis as { queryLocalFonts?: () => Promise<{ family: string }[]> }).queryLocalFonts;
  if (typeof query !== "function") return undefined;
  try {
    const families = new Set((await query.call(globalThis)).map((font) => cleanFontName(font.family)).filter(Boolean));
    return [...families].sort((left, right) => left.localeCompare(right));
  } catch {
    return undefined;
  }
}
