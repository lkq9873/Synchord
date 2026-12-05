import { EventEmitter } from "node:events";
import { join } from "node:path";

import { describe, expect, it, vi } from "vitest";

import { WebDownloads, freePath } from "./webDownloads";

const FOLDER = join("/home", "user", "Downloads");

class Item extends EventEmitter {
  savePath = "";
  received = 0;
  constructor(public filename: string, public total = 100) { super(); }
  getFilename = () => this.filename;
  getURL = () => `https://example.com/files/${this.filename}`;
  getTotalBytes = () => this.total;
  getReceivedBytes = () => this.received;
  setSavePath = vi.fn((path: string) => { this.savePath = path; });
  cancel = vi.fn(() => this.emit("done", {}, "cancelled"));
}

function setup(existing: string[] = []) {
  const host = { folder: () => FOLDER, send: vi.fn(), showItemInFolder: vi.fn(), exists: (path: string) => existing.includes(path) };
  const downloads = new WebDownloads(host);
  const profile = new EventEmitter();
  downloads.attach(profile as any);
  const download = (item: Item) => { profile.emit("will-download", {}, item, {}); return item; };
  return { downloads, host, profile, download };
}

/** What the panel's own pages download: into Downloads, no dialog. */
describe("the pages' downloads", () => {
  it("saves into the Downloads folder under a name that replaces nothing", () => {
    const taken = [join(FOLDER, "report.pdf"), join(FOLDER, "report (1).pdf")];
    expect(freePath(FOLDER, "report.pdf", (path) => taken.includes(path))).toBe(join(FOLDER, "report (2).pdf"));
    expect(freePath(FOLDER, "../../evil.exe", () => false)).toBe(join(FOLDER, "evil.exe"));
    expect(freePath(FOLDER, 'a<b>:c?.txt', () => false)).toBe(join(FOLDER, "a_b__c_.txt"));
    expect(freePath(FOLDER, "", () => false)).toBe(join(FOLDER, "download"));
  });

  it("follows a download to its end and shows it in its folder", () => {
    const { downloads, host, download } = setup([join(FOLDER, "data.csv")]);
    const item = download(new Item("data.csv", 200));
    expect(item.setSavePath).toHaveBeenCalledWith(join(FOLDER, "data (1).csv"));
    expect(host.send).toHaveBeenLastCalledWith("web-download", expect.objectContaining({ id: "download-1", filename: "data (1).csv", state: "progressing", totalBytes: 200 }));
    item.received = 50;
    item.emit("updated", {}, "progressing");
    expect(host.send).toHaveBeenLastCalledWith("web-download", expect.objectContaining({ receivedBytes: 50 }));
    // Not finished: nothing to show yet.
    downloads.show("download-1");
    expect(host.showItemInFolder).not.toHaveBeenCalled();
    item.received = 200;
    item.emit("done", {}, "completed");
    expect(downloads.list()[0]).toMatchObject({ state: "completed", receivedBytes: 200 });
    downloads.show("download-1");
    expect(host.showItemInFolder).toHaveBeenCalledWith(join(FOLDER, "data (1).csv"));
  });

  it("cancels one still coming, and forgets the finished ones on request", () => {
    const { downloads, download } = setup();
    const first = download(new Item("a.zip"));
    const second = download(new Item("a.zip"));
    // Two at once with one name: the second does not take the first's file.
    expect(second.savePath).toBe(join(FOLDER, "a (1).zip"));
    downloads.cancel("download-1");
    expect(first.cancel).toHaveBeenCalled();
    expect(downloads.list().find((entry) => entry.id === "download-1")?.state).toBe("cancelled");
    downloads.clear();
    expect(downloads.list().map((entry) => entry.id)).toEqual(["download-2"]);
    expect(() => downloads.cancel("download-9")).toThrow(/not in the list/);
  });

  it("listens to a profile once", () => {
    const { downloads, profile, download } = setup();
    downloads.attach(profile as any);
    download(new Item("once.txt"));
    expect(downloads.list()).toHaveLength(1);
  });
});
