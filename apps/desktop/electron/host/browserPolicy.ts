/**
 * The rules an embedded page is held to, separated from the Electron objects
 * that enforce them.
 *
 * The browser is the first surface where a *remote* document and an Agent meet
 * inside Synchord, so the bounds are the feature, not decoration around it.
 * Everything here is a pure decision about a string or a number, which is what
 * lets the interesting cases -- a `file:` target, a reference from before the
 * page navigated, a click aimed at something the user never approved -- be
 * tested without a window.
 */
export const BROWSER_LIMITS = {
  /** Elements one inspection may describe. A page with more is truncated, and says so. */
  elements: 120,
  /** Characters of accessible name or value kept per element. */
  elementText: 160,
  /** Characters of the page's own visible text carried back per inspection. */
  pageText: 4000,
  /** Characters a single type action may insert. */
  typeText: 4096,
  /** A screenshot larger than this is refused rather than silently downscaled. */
  screenshotBytes: 5 * 1024 * 1024,
  /** How long any one page operation may take. */
  operationMs: 10_000,
  /** How long a navigation may take before it is reported as unfinished. */
  navigationMs: 30_000,
  /** Concurrent panes. One per conversation is the intended shape. */
  panes: 4,
} as const;

export type BrowserFailureReason =
  | "unknownBrowser"
  | "blockedTarget"
  | "staleReference"
  | "controlHeldByUser"
  | "elementNotFound"
  | "obstructed"
  | "notInteractive"
  | "tooLarge"
  | "timedOut"
  | "paneLimit"
  | "pageClosed";

const FAILURE_MESSAGES: Record<BrowserFailureReason, string> = {
  unknownBrowser: "That browser page is not open.",
  blockedTarget: "Synchord's browser only opens http and https pages, without embedded credentials.",
  staleReference: "The page changed after this element was found. Inspect it again.",
  controlHeldByUser: "You have taken control of this page. Return control to let the Agent continue.",
  elementNotFound: "The element is no longer on the page.",
  obstructed: "Something else covers that element, so the click would land somewhere the approval did not describe.",
  notInteractive: "That element cannot receive the requested action.",
  tooLarge: "The page produced more data than Synchord will carry.",
  timedOut: "The page did not answer in time.",
  paneLimit: "Too many browser pages are open.",
  pageClosed: "The browser page closed while this was running.",
};

export class BrowserFailure extends Error {
  readonly reason: BrowserFailureReason;

  constructor(reason: BrowserFailureReason, detail?: string) {
    super(detail ? `${FAILURE_MESSAGES[reason]} ${detail}` : FAILURE_MESSAGES[reason]);
    this.name = "BrowserFailure";
    this.reason = reason;
  }
}

/**
 * What the embedded browser may point at.
 *
 * `http` is allowed on purpose -- a local preview of the workspace is the first
 * thing this is useful for. Everything else is refused by *not* being one of
 * two protocols, rather than by a blocklist that a new scheme could slip past:
 * `file:` would read the disk, `synchord:` is the application's own origin and
 * would put the workbench inside a pane an Agent can drive, and `javascript:`
 * is script execution wearing a URL.
 */
export function isBrowsableUrl(raw: string): boolean {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return false;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return false;
  return !url.username && !url.password;
}

/**
 * What the user typed, as a URL, or nothing.
 *
 * A bare host becomes `https://`, because that is what an address bar is for
 * and the alternative is refusing `example.com`. A scheme that is present and
 * not browsable is *not* rewritten: silently turning `file:///etc/passwd` into
 * an `https` search would be a surprising thing for an address bar to do.
 */
export function browsableTarget(raw: string): string | undefined {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > 4096 || /[\s\0]/.test(trimmed)) return undefined;
  // `localhost:3000` parses as the scheme `localhost` with path `3000`, which
  // would refuse the single most likely thing anyone types into this bar. A
  // colon followed only by a port number is a host and a port, never a scheme:
  // no scheme is followed by a bare number and then a path boundary.
  const hostAndPort = /^[a-z][a-z0-9+.-]*:\d{1,5}(?:[/?#]|$)/i.test(trimmed);
  if (!hostAndPort && /^[a-z][a-z0-9+.-]*:/i.test(trimmed)) {
    return isBrowsableUrl(trimmed) ? trimmed : undefined;
  }
  const guessed = `https://${trimmed}`;
  return isBrowsableUrl(guessed) ? guessed : undefined;
}

/**
 * An element reference, tied to the page state it was found in.
 *
 * The generation is the whole point: it increases whenever the page navigates,
 * the user takes control or a stop is issued, so an action carrying an older
 * one is refused instead of landing on whatever now occupies that position.
 */
export function encodeRef(generation: number, index: number): string {
  return `${generation}:${index}`;
}

export function parseRef(raw: unknown): { generation: number; index: number } | undefined {
  if (typeof raw !== "string") return undefined;
  const match = /^(\d{1,9}):(\d{1,4})$/.exec(raw);
  if (!match) return undefined;
  return { generation: Number(match[1]), index: Number(match[2]) };
}

export interface PaneBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * Keep a pane inside the window it belongs to.
 *
 * The renderer measures its own layout and sends the rectangle, so these are
 * numbers from a page. A negative width or an off-screen origin is a rendering
 * mistake at best; clamping means the worst case is a pane in the wrong place
 * rather than one covering a window it was never given.
 */
export function clampBounds(bounds: unknown, window: { width: number; height: number }): PaneBounds | undefined {
  if (typeof bounds !== "object" || bounds === null) return undefined;
  const value = bounds as Record<string, unknown>;
  const numbers = ["x", "y", "width", "height"].map((key) => value[key]);
  if (!numbers.every((entry) => typeof entry === "number" && Number.isFinite(entry))) return undefined;
  const [x, y, width, height] = numbers as number[];
  const left = Math.max(0, Math.min(Math.round(x), window.width));
  const top = Math.max(0, Math.min(Math.round(y), window.height));
  return {
    x: left,
    y: top,
    width: Math.max(0, Math.min(Math.round(width), window.width - left)),
    height: Math.max(0, Math.min(Math.round(height), window.height - top)),
  };
}

/** Text a type action may insert, or nothing when it is not insertable. */
export function insertableText(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > BROWSER_LIMITS.typeText) return undefined;
  // A NUL cannot be typed and is a common way to truncate a string somewhere
  // downstream; a lone carriage return is not what any field means by Enter.
  return value.includes("\0") ? undefined : value.replaceAll("\r\n", "\n").replaceAll("\r", "\n");
}
