/**
 * Sites' own icons for the new tab's bookmarks and recent pages, as a browser
 * shows them (a bookmark without a picture still shows
 * its site's logo in other browsers). A site's icon is what its page declares
 * -- Chromium's `page-favicon-updated` for a page the panel opened, else the
 * `<link rel="icon">` of its front page -- or its `/favicon.ico`, fetched once
 * through the panel's own web session (the pages' partition: no vendor login,
 * no Agent browser) and kept on this computer (`web-favicons.json`) as a small
 * data URL per site. A site found without one is asked again after a day;
 * clearing browsing data empties the file.
 */
import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { dirname } from "node:path";

import { isWebUrl } from "./surfacePolicy";

/** The largest icon kept: a tile shows it at 28 pixels. */
export const MAX_ICON_BYTES = 96 * 1024;
const MAX_PAGE_BYTES = 512 * 1024;
const FRESH_MS = 7 * 24 * 3600_000;
const MISSING_MS = 24 * 3600_000;
const MAX_SITES = 300;
const TIMEOUT_MS = 6000;
const TYPES: Readonly<Record<string, string>> = { ico: "image/x-icon", png: "image/png", svg: "image/svg+xml", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp" };

export type IconFetch = (url: string, init: { signal: AbortSignal }) => Promise<Response>;
interface Kept { icon: string | null; at: number }

/** The site an address belongs to, as its origin; undefined for anything not on the web. */
export function siteOf(url: unknown): string | undefined {
  if (typeof url !== "string" || !isWebUrl(url)) return undefined;
  try { return new URL(url).origin; } catch { return undefined; }
}

/**
 * The icons a front page declares, best first: a scalable one, then a large
 * PNG (Apple's touch icon, or one sized 32 pixels and up), then any other.
 */
export function declaredIcons(html: string, base: string): string[] {
  const found: { url: string; score: number; order: number }[] = [];
  for (const tag of html.match(/<link\b[^>]*>/gi) ?? []) {
    const attribute = (name: string) => new RegExp(`\\b${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, "i").exec(tag)?.slice(1).find((value) => value !== undefined);
    const rel = attribute("rel")?.toLowerCase().split(/\s+/) ?? [];
    const href = attribute("href");
    if (!href || !rel.some((word) => word === "icon" || word === "apple-touch-icon")) continue;
    let url: string;
    try { url = new URL(href, base).href; } catch { continue; }
    if (!isWebUrl(url)) continue;
    const type = attribute("type")?.toLowerCase() ?? "";
    const size = Math.max(0, ...(attribute("sizes")?.match(/\d+/g) ?? []).map(Number));
    const score = type.includes("svg") || /\.svg(?:$|\?)/i.test(url) ? 3
      : rel.includes("apple-touch-icon") || size >= 32 ? 2 : 1;
    found.push({ url, score, order: found.length });
  }
  return found.sort((left, right) => right.score - left.score || left.order - right.order).map((icon) => icon.url);
}

export class WebFavicons {
  private sites = new Map<string, Kept>();
  private readonly asking = new Map<string, Promise<string | null>>();
  private readonly loaded: Promise<void>;
  private writing: Promise<void> = Promise.resolve();

  constructor(private readonly file: string, private readonly fetch: IconFetch, private readonly now: () => number = Date.now) {
    this.loaded = this.load();
  }

  /** The site's icon as a data URL, or null where it has none. */
  async icon(url: unknown): Promise<string | null> {
    const site = siteOf(url);
    if (!site) return null;
    await this.loaded;
    const kept = this.sites.get(site);
    if (kept && this.now() - kept.at < (kept.icon ? FRESH_MS : MISSING_MS)) return kept.icon;
    return this.ask(site, () => this.find(site));
  }

  /** A page the panel opened named its icons: the site's, unless one is kept and fresh. */
  declared(pageUrl: string, icons: readonly string[]): void {
    const site = siteOf(pageUrl);
    const candidates = icons.filter((icon) => typeof icon === "string" && isWebUrl(icon)).slice(0, 4);
    if (!site || candidates.length === 0) return;
    void this.loaded.then(() => {
      const kept = this.sites.get(site);
      if (kept?.icon && this.now() - kept.at < FRESH_MS) return;
      void this.ask(site, async () => await this.firstImage(candidates) ?? await this.find(site));
    });
  }

  async clear(): Promise<void> {
    await this.loaded;
    this.sites.clear();
    this.save();
    await this.writing;
  }

  /** Waits for what has been written; for tests and for quitting. */
  flushed(): Promise<void> {
    return this.loaded.then(() => this.writing);
  }

  /** One question a site at a time; its answer kept. */
  private ask(site: string, find: () => Promise<string | null>): Promise<string | null> {
    const asked = this.asking.get(site);
    if (asked) return asked;
    const answer = find().catch(() => null).then((icon) => {
      this.asking.delete(site);
      this.sites.delete(site);
      this.sites.set(site, { icon, at: this.now() });
      while (this.sites.size > MAX_SITES) this.sites.delete(this.sites.keys().next().value!);
      this.save();
      return icon;
    });
    this.asking.set(site, answer);
    return answer;
  }

  /** What the site's front page declares, then its `/favicon.ico`. */
  private async find(site: string): Promise<string | null> {
    const page = await this.read(site, MAX_PAGE_BYTES).catch(() => undefined);
    const html = page && /html/i.test(page.type) ? new TextDecoder().decode(page.bytes) : "";
    return this.firstImage([...declaredIcons(html, page?.url ?? site), `${site}/favicon.ico`]);
  }

  /** The first of the addresses that answers with a picture small enough to keep. */
  private async firstImage(urls: readonly string[]): Promise<string | null> {
    for (const url of [...new Set(urls)].slice(0, 5)) {
      const got = await this.read(url, MAX_ICON_BYTES).catch(() => undefined);
      if (!got || got.bytes.length === 0) continue;
      const declared = got.type.split(";")[0].trim().toLowerCase();
      const extension = /\.([a-z]+)(?:$|\?)/i.exec(new URL(got.url).pathname)?.[1]?.toLowerCase() ?? "";
      const type = declared.startsWith("image/") ? declared : TYPES[extension];
      if (!type) continue;
      return `data:${type};base64,${Buffer.from(got.bytes).toString("base64")}`;
    }
    return null;
  }

  /** An address's body, up to `limit` bytes, within the timeout; refused past the limit. */
  private async read(url: string, limit: number): Promise<{ url: string; type: string; bytes: Uint8Array }> {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), TIMEOUT_MS);
    try {
      const response = await this.fetch(url, { signal: controller.signal });
      if (!response.ok || !isWebUrl(response.url || url)) throw new Error(`HTTP ${response.status}`);
      const declared = Number(response.headers.get("content-length"));
      if (Number.isFinite(declared) && declared > limit) throw new Error("too large");
      const reader = response.body?.getReader();
      const chunks: Uint8Array[] = [];
      let size = 0;
      while (reader) {
        const { done, value } = await reader.read();
        if (done) break;
        size += value.length;
        if (size > limit) { await reader.cancel(); throw new Error("too large"); }
        chunks.push(value);
      }
      const bytes = new Uint8Array(size);
      let at = 0;
      for (const chunk of chunks) { bytes.set(chunk, at); at += chunk.length; }
      return { url: response.url || url, type: response.headers.get("content-type") ?? "", bytes };
    } finally {
      clearTimeout(timer);
    }
  }

  private async load(): Promise<void> {
    try {
      const parsed = JSON.parse(await readFile(this.file, "utf8")) as { sites?: Record<string, unknown> };
      for (const [site, value] of Object.entries(parsed.sites ?? {})) {
        const kept = value as Kept;
        if (siteOf(site) !== site || typeof kept?.at !== "number") continue;
        if (kept.icon !== null && (typeof kept.icon !== "string" || !kept.icon.startsWith("data:image/") || kept.icon.length > MAX_ICON_BYTES * 2)) continue;
        this.sites.set(site, { icon: kept.icon, at: kept.at });
      }
    } catch {
      // None kept yet, or a file this version cannot read: each is asked again.
    }
  }

  /** One write after another, each whole: a temporary file renamed over it. */
  private save(): void {
    const snapshot = JSON.stringify({ version: 1, sites: Object.fromEntries(this.sites) });
    this.writing = this.writing.then(async () => {
      const temporary = `${this.file}.tmp`;
      await mkdir(dirname(this.file), { recursive: true });
      await writeFile(temporary, snapshot, "utf8");
      await rename(temporary, this.file);
    }).catch(() => undefined);
  }
}
