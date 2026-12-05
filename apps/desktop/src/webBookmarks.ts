import type { WebAppId } from "./desktopHostContract";
import { directAddress } from "./webAddress";
import { WEB_APPS } from "./webAppCatalog";

/**
 * The new tab's bookmarks ("网页版" became bookmarks
 * one can add, edit and delete, each with an address, a title and an icon).
 *
 * A desktop starts with none (not everyone uses the
 * vendors' five web apps, which every desktop showed until it kept a list of
 * its own; the person adds back what they use). A bookmark
 * whose address is one of the vendors' opens that app's own tab, with the
 * profile its sign-in is kept in (`webApps.ts`); any other address opens as a
 * page, on the profile the panel's pages share. So ChatGPT, added as a
 * bookmark of chatgpt.com, opens signed in.
 *
 * They are this desktop's own, kept in its local storage: nothing of them
 * reaches agentd, an Agent or the phone.
 */
export interface WebBookmark {
  id: string;
  title: string;
  url: string;
  /** A letter or two, or an emoji, drawn on the tile. */
  mark?: string;
  /** A small picture instead, as a data URL. */
  picture?: string;
}

interface BookmarkDocument {
  schemaVersion: 1;
  bookmarks: WebBookmark[];
}

const KEY = "synchord.desktop.bookmarks.v1";
export const MAX_BOOKMARKS = 40;
export const BOOKMARK_TITLE_MAX = 80;
const URL_MAX = 2048;
/** Graphemes a mark may have: two letters, or one emoji however it is composed. */
const MARK_MAX = 2;
/** A picture is drawn at 64 px; this is room for one, not for a photograph. */
export const PICTURE_MAX_BYTES = 48 * 1024;
const PICTURE = /^data:image\/(png|jpeg|webp);base64,[A-Za-z0-9+/]+=*$/;

interface StorageLike { getItem(key: string): string | null; setItem(key: string, value: string): void }

function storageOrUndefined(): StorageLike | undefined {
  try { return globalThis.localStorage; } catch { return undefined; }
}

// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f]/;

const graphemes = (value: string) => Array.from(new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(value), (part) => part.segment);

/** A mark as it is kept: trimmed, at most two graphemes, nothing for nothing. */
export function bookmarkMark(value: string): string | undefined {
  const text = value.trim();
  if (!text || CONTROL.test(text)) return undefined;
  return graphemes(text).slice(0, MARK_MAX).join("").trim();
}

/**
 * An address a bookmark can open, as the address bar reads one -- a bare
 * host is https, this computer and a private network http -- but never a
 * search: a bookmark is somewhere to go.
 */
export function bookmarkUrl(value: string): string | undefined {
  const url = value.length <= URL_MAX ? directAddress(value) : undefined;
  return url && url.length <= URL_MAX ? url : undefined;
}

/**
 * The vendor web app an address is, when it is one's own address: its host,
 * with or without `www.`, and nothing after it. A deeper page of the same
 * site is a page: the app's tab opens only at its start.
 */
export function bookmarkApp(url: string): WebAppId | undefined {
  let parsed: URL;
  try { parsed = new URL(url); } catch { return undefined; }
  if (parsed.protocol !== "https:" || (parsed.pathname !== "/" && parsed.pathname !== "") || parsed.search || parsed.hash) return undefined;
  const host = parsed.hostname.replace(/^www\./, "");
  return WEB_APPS.find((app) => new URL(app.url).hostname.replace(/^www\./, "") === host)?.id;
}

function object(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function validBookmark(value: unknown): value is WebBookmark {
  if (!object(value) || !Object.keys(value).every((key) => ["id", "title", "url", "mark", "picture"].includes(key))) return false;
  return typeof value.id === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(value.id)
    && typeof value.title === "string" && value.title.length <= BOOKMARK_TITLE_MAX && !CONTROL.test(value.title)
    && typeof value.url === "string" && bookmarkUrl(value.url) === value.url
    && (value.mark === undefined || (typeof value.mark === "string" && bookmarkMark(value.mark) === value.mark))
    && (value.picture === undefined || (typeof value.picture === "string" && value.picture.length <= PICTURE_MAX_BYTES && PICTURE.test(value.picture)));
}

/** A kept list as a whole, for desktop data moved from another profile: every entry valid, each id once. */
export function validBookmarkDocument(value: unknown): boolean {
  if (!object(value) || Object.keys(value).length !== 2 || value.schemaVersion !== 1 || !Array.isArray(value.bookmarks) || value.bookmarks.length > MAX_BOOKMARKS) return false;
  const ids = new Set<string>();
  return value.bookmarks.every((entry) => validBookmark(entry) && !ids.has(entry.id) && Boolean(ids.add(entry.id)));
}

/** This desktop's bookmarks; none where it has kept none. */
export function readBookmarks(storage: StorageLike | undefined = storageOrUndefined()): WebBookmark[] {
  if (!storage) return [];
  try {
    const raw = storage.getItem(KEY);
    if (raw === null) return [];
    const value: unknown = JSON.parse(raw);
    if (!object(value) || value.schemaVersion !== 1 || !Array.isArray(value.bookmarks)) return [];
    // One bad entry costs itself, not the list.
    const seen = new Set<string>();
    return value.bookmarks.filter((entry): entry is WebBookmark => validBookmark(entry) && !seen.has(entry.id) && Boolean(seen.add(entry.id))).slice(0, MAX_BOOKMARKS);
  } catch {
    return [];
  }
}

export function writeBookmarks(bookmarks: readonly WebBookmark[], storage: StorageLike | undefined = storageOrUndefined()): boolean {
  if (!storage || bookmarks.length > MAX_BOOKMARKS || !bookmarks.every(validBookmark)) return false;
  const document: BookmarkDocument = { schemaVersion: 1, bookmarks: [...bookmarks] };
  try {
    storage.setItem(KEY, JSON.stringify(document));
    return true;
  } catch {
    return false;
  }
}

/** A fresh id for a bookmark the person adds. */
export function bookmarkId(): string {
  const random = globalThis.crypto?.randomUUID?.().replaceAll("-", "") ?? `${Date.now().toString(36)}${Math.random().toString(36).slice(2)}`;
  return `b${random.slice(0, 24)}`;
}

/** The letter a tile shows when the person chose no mark or picture. */
export function bookmarkInitial(bookmark: Pick<WebBookmark, "title" | "url">): string {
  let host = "";
  try { host = new URL(bookmark.url).hostname.replace(/^www\./, ""); } catch { /* no host */ }
  return (graphemes(bookmark.title.trim() || host)[0] ?? "?").toLocaleUpperCase();
}
