/**
 * Where the user went in the panel's own web pages, kept on this
 * computer in the app's data folder: newest first, one entry per visit to an
 * address, at most `MAX_HISTORY`. Only the user's pages are recorded -- not
 * the vendors' web apps and not the Agent's browser.
 *
 * Nothing in it is sent anywhere: it answers the new tab's recent pages and
 * the history view, and clearing it removes the file's entries at once.
 */
import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { dirname } from "node:path";

import type { WebHistoryEntry } from "../../src/desktopHostContract";
import { isWebUrl } from "./surfacePolicy";

export const MAX_HISTORY = 1000;
const MAX_TITLE = 300;

function valid(value: unknown): value is WebHistoryEntry {
  const entry = value as WebHistoryEntry;
  return Boolean(entry) && typeof entry.url === "string" && entry.url.length <= 8192 && isWebUrl(entry.url)
    && typeof entry.title === "string" && typeof entry.visitedAtMs === "number" && Number.isFinite(entry.visitedAtMs);
}

export class WebHistory {
  private entries: WebHistoryEntry[] = [];
  private readonly loaded: Promise<void>;
  private writing: Promise<void> = Promise.resolve();
  private writeQueued = false;

  constructor(private readonly file: string, private readonly now: () => number = Date.now) {
    this.loaded = this.load();
  }

  /** The newest entries whose address or title holds `query`. */
  async list(query: unknown = "", limit: unknown = 50): Promise<WebHistoryEntry[]> {
    await this.loaded;
    const text = typeof query === "string" ? query.trim().toLocaleLowerCase() : "";
    const count = typeof limit === "number" && Number.isInteger(limit) ? Math.min(Math.max(limit, 1), MAX_HISTORY) : 50;
    const matches = text
      ? this.entries.filter((entry) => entry.url.toLocaleLowerCase().includes(text) || entry.title.toLocaleLowerCase().includes(text))
      : this.entries;
    return matches.slice(0, count).map((entry) => ({ ...entry }));
  }

  /** A page arrived at `url`: a visit, unless it is the one just recorded. */
  visited(url: string, title: string): void {
    if (!isWebUrl(url)) return;
    // When it happened, not when the history had loaded.
    const at = this.now();
    void this.loaded.then(() => {
      const newest = this.entries[0];
      if (newest?.url === url) {
        newest.visitedAtMs = at;
        if (title) newest.title = title.slice(0, MAX_TITLE);
      } else {
        this.entries.unshift({ url, title: title.slice(0, MAX_TITLE), visitedAtMs: at });
        this.entries.length = Math.min(this.entries.length, MAX_HISTORY);
      }
      this.save();
    });
  }

  /** A page's title arrived after its address. */
  retitled(url: string, title: string): void {
    void this.loaded.then(() => {
      const entry = this.entries.find((candidate) => candidate.url === url);
      if (!entry || !title || entry.title === title) return;
      entry.title = title.slice(0, MAX_TITLE);
      this.save();
    });
  }

  /**
   * One visit (`visitedAtMs`) or every visit of an address leaves the
   * history: the history view's row, the new tab's recent page (recent pages could not be removed).
   */
  async remove(url: unknown, visitedAtMs?: unknown): Promise<void> {
    await this.loaded;
    if (typeof url !== "string") return;
    const at = typeof visitedAtMs === "number" && Number.isFinite(visitedAtMs) ? visitedAtMs : undefined;
    const before = this.entries.length;
    this.entries = this.entries.filter((entry) => entry.url !== url || (at !== undefined && entry.visitedAtMs !== at));
    if (this.entries.length === before) return;
    this.save();
    await this.writing;
  }

  async clear(): Promise<void> {
    await this.loaded;
    this.entries = [];
    this.save();
    await this.writing;
  }

  /** Waits for what has been written; for tests and for quitting. */
  flushed(): Promise<void> {
    return this.loaded.then(() => this.writing);
  }

  private async load(): Promise<void> {
    try {
      const parsed: unknown = JSON.parse(await readFile(this.file, "utf8"));
      const entries = (parsed as { entries?: unknown })?.entries;
      if (Array.isArray(entries)) this.entries = entries.filter(valid).slice(0, MAX_HISTORY);
    } catch {
      // No history yet, or a file this version cannot read: start empty
      // rather than refuse to browse. It is overwritten on the next visit.
    }
  }

  /**
   * One write after another, each whole: a temporary file renamed over it.
   * Changes made while one waits its turn go out together, in the next write.
   */
  private save(): void {
    if (this.writeQueued) return;
    this.writeQueued = true;
    this.writing = this.writing.then(async () => {
      this.writeQueued = false;
      const snapshot = JSON.stringify({ version: 1, entries: this.entries });
      const temporary = `${this.file}.tmp`;
      await mkdir(dirname(this.file), { recursive: true });
      await writeFile(temporary, snapshot, "utf8");
      await rename(temporary, this.file);
    }).catch(() => undefined);
  }
}
