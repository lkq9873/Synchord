import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { MAX_HISTORY, WebHistory } from "./webHistory";

let folder: string;
let clock: number;
const file = () => join(folder, "web-history.json");
const history = () => new WebHistory(file(), () => clock);

beforeEach(async () => { folder = await mkdtemp(join(tmpdir(), "synchord-history-")); clock = 1_000; });
afterEach(async () => { await rm(folder, { recursive: true, force: true }); });

/** The user's own pages' history: on this computer, newest first, bounded. */
describe("the web pages' history", () => {
  it("keeps visits newest first, one per arrival, with the titles they learn", async () => {
    const kept = history();
    kept.visited("https://example.com/", "");
    clock += 1; kept.visited("https://example.com/", "Example");
    clock += 1; kept.visited("https://example.org/docs", "Docs");
    kept.retitled("https://example.com/", "Example Domain");
    // Only the web is kept.
    kept.visited("file:///etc/passwd", "secret");
    await kept.flushed();
    expect(await kept.list()).toEqual([
      { url: "https://example.org/docs", title: "Docs", visitedAtMs: 1_002 },
      { url: "https://example.com/", title: "Example Domain", visitedAtMs: 1_001 },
    ]);
    expect(await kept.list("DOMAIN")).toHaveLength(1);
    expect(await kept.list("", 1)).toHaveLength(1);
  });

  // A recent page could not be removed.
  it("removes one visit, or every visit of an address, and keeps that across a restart", async () => {
    const kept = history();
    kept.visited("https://example.com/", "Example");
    clock += 1; kept.visited("https://example.org/", "Org");
    clock += 1; kept.visited("https://example.com/", "Example");
    clock += 1; kept.visited("https://example.net/", "Net");
    await kept.flushed();
    await kept.remove("https://example.com/", 1_000);
    expect((await kept.list()).map((entry) => [entry.url, entry.visitedAtMs])).toEqual([
      ["https://example.net/", 1_003], ["https://example.com/", 1_002], ["https://example.org/", 1_001],
    ]);
    await kept.remove("https://example.com/");
    await kept.remove("https://nowhere.example/");
    expect((await history().list()).map((entry) => entry.url)).toEqual(["https://example.net/", "https://example.org/"]);
  });

  it("comes back after a restart, and is gone once cleared", async () => {
    const first = history();
    first.visited("https://example.com/", "Example");
    await first.flushed();
    expect(JSON.parse(await readFile(file(), "utf8")).entries).toHaveLength(1);
    const second = history();
    expect(await second.list()).toEqual([{ url: "https://example.com/", title: "Example", visitedAtMs: 1_000 }]);
    await second.clear();
    expect(await second.list()).toEqual([]);
    expect(JSON.parse(await readFile(file(), "utf8")).entries).toEqual([]);
  });

  it("keeps at most so many visits, and starts empty over a file it cannot read", async () => {
    const kept = history();
    for (let index = 0; index <= MAX_HISTORY; index += 1) kept.visited(`https://example.com/${index}`, "");
    await kept.flushed();
    const entries = await kept.list("", MAX_HISTORY + 10);
    expect(entries).toHaveLength(MAX_HISTORY);
    expect(entries[0].url).toBe(`https://example.com/${MAX_HISTORY}`);
    // A burst of visits reaches the file whole, however few writes carried it.
    const written = JSON.parse(await readFile(file(), "utf8")) as { entries: { url: string }[] };
    expect(written.entries).toHaveLength(MAX_HISTORY);
    expect(written.entries[0].url).toBe(`https://example.com/${MAX_HISTORY}`);
    await writeFile(file(), "{ not json", "utf8");
    expect(await history().list()).toEqual([]);
    await writeFile(file(), JSON.stringify({ entries: [{ url: "javascript:alert(1)", title: "", visitedAtMs: 1 }, { url: "https://ok.example/", title: "OK", visitedAtMs: 2 }] }), "utf8");
    expect((await history().list()).map((entry) => entry.url)).toEqual(["https://ok.example/"]);
  });
});
