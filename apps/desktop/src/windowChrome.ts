import { invokeHost } from "./desktopHost";
import type { SkinPalette } from "./skinPackages";

/**
 * What veils the whole window while a dialog is open: the dialogs' backdrop
 * and Git's confirmation. Windows draws its three buttons over the page, so
 * a veil the page lays over itself leaves them as they were -- a bright
 * corner on a dimmed window. The buttons
 * are given the veiled colours instead while one is open.
 */
export const VEILS = ".dialog-backdrop, .git-confirm";

/** The backdrop's own colour (styles.css), for a veil whose colour cannot be read. */
const BACKDROP = { r: 3, g: 5, b: 8, a: 0.72 };

interface Rgba { r: number; g: number; b: number; a: number }

function parseColor(value: string): Rgba | undefined {
  const hex = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(value.trim());
  if (hex) return { r: parseInt(hex[1], 16), g: parseInt(hex[2], 16), b: parseInt(hex[3], 16), a: 1 };
  const rgb = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+)(%?))?\s*\)$/i.exec(value.trim());
  if (!rgb) return undefined;
  const alpha = rgb[4] === undefined ? 1 : Number(rgb[4]) / (rgb[5] ? 100 : 1);
  return { r: Number(rgb[1]), g: Number(rgb[2]), b: Number(rgb[3]), a: Math.min(1, Math.max(0, alpha)) };
}

const hexOf = ({ r, g, b }: Rgba) => `#${[r, g, b].map((channel) => Math.round(Math.min(255, Math.max(0, channel))).toString(16).padStart(2, "0")).join("")}`;

/**
 * A colour as it shows under the veils given, the first lowest: each lays its
 * own colour over what is beneath at its own opacity, as the page draws them.
 */
export function underVeils(color: string, veils: readonly string[]): string {
  let shown = parseColor(color);
  if (!shown) return color;
  for (const veil of veils) {
    const over = parseColor(veil) ?? BACKDROP;
    shown = {
      r: over.r * over.a + shown.r * (1 - over.a),
      g: over.g * over.a + shown.g * (1 - over.a),
      b: over.b * over.a + shown.b * (1 - over.a),
      a: 1,
    };
  }
  return hexOf(shown);
}

/** The veils open in the document, in the order they lie, each by its painted colour. */
export function openVeils(doc: Document = document): string[] {
  return Array.from(doc.querySelectorAll<HTMLElement>(VEILS)).map((veil) => doc.defaultView?.getComputedStyle(veil).backgroundColor || "");
}

let reported: { palette: SkinPalette; root: HTMLElement } | undefined;
let sent = "";

/**
 * Tells the host the theme's colours for the three buttons Windows draws over
 * the strip across the page's top, and notes on the root whether this window has
 * them: `data-window-chrome="overlay"` is what makes the header carry the
 * window and keep clear of the buttons (styles.css). A window with a frame of
 * its own, a page in a browser and a host too old to know the command are all
 * `frame`, and nothing about them changes. While a dialog veils the page the
 * colours are the veiled ones (`followDialogs`).
 */
export function reportWindowChrome(palette: SkinPalette, root: HTMLElement = document.documentElement): void {
  reported = { palette, root };
  sent = "";
  send(typeof document === "undefined" ? [] : openVeils());
}

function send(veils: readonly string[]): void {
  if (!reported) return;
  const { palette, root } = reported;
  // The buttons sit on the strip across the top, which is the sidebar's
  // colour (styles.css, `.workbench-shell::before`), not the page's: the
  // page's white made a corner of another colour on the person's lavender
  // theme. Only the colours with no veil over them are kept for
  // the window's next start (`remember`): kept dimmed, a window started after
  // closing with a dialog open would come up dimmed.
  const colors = { color: underVeils(palette.sidebar, veils), symbolColor: underVeils(palette.textPrimary, veils), remember: veils.length === 0 };
  const key = `${colors.color} ${colors.symbolColor}`;
  if (key === sent) return;
  sent = key;
  const settle = (overlay: boolean) => { root.dataset.windowChrome = overlay ? "overlay" : "frame"; };
  try {
    void Promise.resolve(invokeHost("setWindowChrome", colors))
      .then((answer) => settle(answer?.overlay === true), () => settle(false));
  } catch {
    settle(false);
  }
}

/**
 * Keeps the buttons under whatever veils the page while it is open, and gives
 * them their own colours back when it closes. Returns the way to stop.
 *
 * Only a change that adds or takes away a veil is looked at: a conversation
 * streaming in changes the page many times a second, and none of that is a
 * dialog.
 */
export function followDialogs(doc: Document = document): () => void {
  const Observer = doc.defaultView?.MutationObserver;
  if (!Observer) return () => undefined;
  const veiling = (nodes: NodeList) => Array.from(nodes).some((node) => node.nodeType === 1
    && ((node as Element).matches(VEILS) || (node as Element).querySelector(VEILS) !== null));
  const observer = new Observer((records) => {
    if (records.some((record) => veiling(record.addedNodes) || veiling(record.removedNodes))) send(openVeils(doc));
  });
  observer.observe(doc.body, { childList: true, subtree: true });
  return () => observer.disconnect();
}
