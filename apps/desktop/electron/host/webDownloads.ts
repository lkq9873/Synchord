/**
 * What the panel's own web pages download: saved straight into the
 * user's Downloads folder, as a browser does, without a dialog, under a name
 * that does not replace a file already there. The workbench lists them, can
 * cancel one still coming, and shows a finished one in its folder; it never
 * opens a downloaded file itself.
 *
 * Only the pages' profile downloads here: the Agent's browser refuses every
 * download, and the vendors' web apps keep Electron's own save dialog.
 */
import { existsSync } from "node:fs";
import { extname, basename, join } from "node:path";

import type { DownloadItem, Session } from "electron";

import type { WebDownload } from "../../src/desktopHostContract";

/** Finished downloads the list keeps; a cleared list forgets them sooner. */
const KEPT = 50;

export interface WebDownloadHost {
  /** The user's Downloads folder. */
  folder(): string;
  send(event: "web-download", payload: WebDownload): void;
  showItemInFolder(path: string): void;
  /** Whether a file is there already; for tests, the file system otherwise. */
  exists?(path: string): boolean;
}

interface Entry {
  record: WebDownload;
  item: DownloadItem;
  path: string;
}

/** `name.ext`, else `name (1).ext`, `name (2).ext`... whichever is free. */
export function freePath(folder: string, filename: string, exists: (path: string) => boolean): string {
  const safe = basename(filename).replace(/[<>:"/\\|?*\u0000-\u001f]/g, "_").trim() || "download";
  const extension = extname(safe);
  const stem = safe.slice(0, safe.length - extension.length) || "download";
  for (let index = 0; index < 1000; index += 1) {
    const candidate = join(folder, index === 0 ? `${stem}${extension}` : `${stem} (${index})${extension}`);
    if (!exists(candidate)) return candidate;
  }
  return join(folder, `${stem} (${Date.now()})${extension}`);
}

export class WebDownloads {
  private readonly entries = new Map<string, Entry>();
  private readonly attached = new WeakSet<Session>();
  private next = 1;

  constructor(private readonly host: WebDownloadHost) {}

  /** Downloads of this profile go through here; once per profile. */
  attach(profile: Session): void {
    if (this.attached.has(profile)) return;
    this.attached.add(profile);
    profile.on("will-download", (_event, item) => this.take(item));
  }

  list(): WebDownload[] {
    return [...this.entries.values()].map((entry) => ({ ...entry.record })).reverse();
  }

  cancel(id: unknown): void {
    const entry = this.require(id);
    if (entry.record.state === "progressing") entry.item.cancel();
  }

  /** A finished download, selected in its folder. */
  show(id: unknown): void {
    const entry = this.require(id);
    if (entry.record.state === "completed") this.host.showItemInFolder(entry.path);
  }

  /** Forgets the finished ones; the files stay where they are. */
  clear(): void {
    for (const [id, entry] of this.entries) if (entry.record.state !== "progressing") this.entries.delete(id);
  }

  private require(id: unknown): Entry {
    const entry = typeof id === "string" ? this.entries.get(id) : undefined;
    if (!entry) throw new Error("This download is not in the list.");
    return entry;
  }

  private take(item: DownloadItem): void {
    const exists = this.host.exists ?? existsSync;
    const taken = new Set([...this.entries.values()].filter((entry) => entry.record.state === "progressing").map((entry) => entry.path));
    const path = freePath(this.host.folder(), item.getFilename(), (candidate) => taken.has(candidate) || exists(candidate));
    item.setSavePath(path);
    const record: WebDownload = {
      id: `download-${this.next++}`,
      filename: basename(path),
      url: item.getURL(),
      state: "progressing",
      receivedBytes: 0,
      totalBytes: item.getTotalBytes(),
      startedAtMs: Date.now(),
    };
    const entry: Entry = { record, item, path };
    this.entries.set(record.id, entry);
    this.trim();
    const report = () => this.host.send("web-download", { ...record });
    item.on("updated", (_event, state) => {
      record.receivedBytes = item.getReceivedBytes();
      record.totalBytes = item.getTotalBytes();
      if (state === "interrupted") record.state = "interrupted";
      report();
    });
    item.once("done", (_event, state) => {
      record.receivedBytes = item.getReceivedBytes();
      record.state = state === "completed" ? "completed" : state === "cancelled" ? "cancelled" : "interrupted";
      report();
    });
    report();
  }

  private trim(): void {
    const finished = [...this.entries.entries()].filter(([, entry]) => entry.record.state !== "progressing");
    for (const [id] of finished.slice(0, Math.max(0, finished.length - KEPT))) this.entries.delete(id);
  }
}
