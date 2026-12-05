/**
 * The workbench window without a strip of its own (Claude's desktop is one piece, and ours had a bar of another colour on top
 * with an icon and a name nobody needed).
 *
 * On Windows the title bar is hidden and Windows draws its three buttons over
 * the page's top right corner; the page reaches the top, carries the window
 * when its header is dragged, and keeps clear of the buttons (`windowChrome`
 * in the stylesheet). The buttons' ground and their marks are the theme's,
 * which the page reports whenever it changes. Elsewhere the window keeps the
 * frame its system gives it.
 */
export const TITLE_BAR_HEIGHT = 32;

export interface ChromeColors { color: string; symbolColor: string }

const HEX = /^#[0-9a-fA-F]{6}$/;

/** What a page may ask of the buttons: two plain colours, nothing else. */
export function chromeColors(payload: unknown): ChromeColors | undefined {
  if (!payload || typeof payload !== "object") return undefined;
  const { color, symbolColor } = payload as Record<string, unknown>;
  return typeof color === "string" && HEX.test(color) && typeof symbolColor === "string" && HEX.test(symbolColor)
    ? { color, symbolColor }
    : undefined;
}

/**
 * The buttons' colours before the page has read its theme: the default
 * skin's strip and ink for the system's light or dark. A window used before
 * starts with the colours its page last reported (`HostPreferences`), so it
 * does not open with a corner of another colour that the page then changes
 * (it flashed black, from a dark default, on a light
 * theme).
 */
export function firstChromeColors(saved: ChromeColors | undefined, systemDark: boolean): ChromeColors {
  return saved ?? (systemDark ? { color: "#1c1c1c", symbolColor: "#eeeeee" } : { color: "#fbfbfb", symbolColor: "#111111" });
}

/** The window options that take the strip away, where the system can draw its buttons over the page. */
export function windowChromeOptions(platform: string, colors: ChromeColors): { titleBarStyle?: "hidden"; titleBarOverlay?: ChromeColors & { height: number } } {
  return platform === "win32" ? { titleBarStyle: "hidden", titleBarOverlay: { ...colors, height: TITLE_BAR_HEIGHT } } : {};
}
