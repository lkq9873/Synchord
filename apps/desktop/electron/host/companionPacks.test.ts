import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

import type { CompanionPackStatus } from "../../src/desktopHostContract";
import type { CompanionPack } from "../../src/companionPacks";
import { CompanionPackStore, sentFromItsHost, type PackFetch } from "./companionPacks";

const folders: string[] = [];
afterEach(() => { for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true }); });

const bytes = (text: string) => new TextEncoder().encode(text);
const sha = (data: Uint8Array) => createHash("sha256").update(data).digest("hex");
const BASE = "https://companions.example/gpt/r1/";

function setup(served: Record<string, Uint8Array>, revision = "r1", root?: string) {
  const files = [["gpt-idle-hold.webm", "idle frames"], ["gpt-wave.webm", "a wave, a little longer"]] as const;
  const pack: CompanionPack = { revision, base: BASE.replace("r1", revision), files: files.map(([name, text]) => ({ name, bytes: bytes(text).length, sha256: sha(bytes(text)) })) };
  const fetch = vi.fn<PackFetch>(async (url) => {
    const name = url.slice(url.lastIndexOf("/") + 1);
    const body = served[name] ?? bytes(files.find(([file]) => file === name)?.[1] ?? "");
    return new Response(body.slice());
  });
  const reports: CompanionPackStatus[] = [];
  const folder = root ?? mkdtempSync(join(tmpdir(), "synchord-packs-"));
  if (!root) folders.push(folder);
  const store = new CompanionPackStore(folder, fetch, (status) => reports.push(status), { gpt: pack }, 0);
  return { store, fetch, reports, folder, pack };
}

const settled = (reports: CompanionPackStatus[]) => vi.waitFor(() => expect(reports.at(-1)?.state).not.toBe("downloading"));

// A character's clips are fetched when she is chosen, not carried in the installer.
describe("a companion's downloaded set", () => {
  it("is fetched once, each file checked, and then served from this computer", async () => {
    const { store, fetch, reports, folder } = setup({});
    expect(store.status("gpt")).toMatchObject({ state: "absent", received: 0 });
    expect(store.file("gpt", "r1", "gpt-wave.webm")).toBeUndefined();
    expect(store.download("gpt").state).toBe("downloading");
    // Asked again while on its way: the same download.
    expect(store.download("gpt").state).toBe("downloading");
    await settled(reports);
    expect(store.status("gpt")).toMatchObject({ state: "ready", received: store.status("gpt").bytes });
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(readFileSync(store.file("gpt", "r1", "gpt-wave.webm")!, "utf8")).toBe("a wave, a little longer");
    // Only the catalogue's names, from its revision.
    expect(store.file("gpt", "r1", "../secrets.webm")).toBeUndefined();
    expect(store.file("gpt", "r0", "gpt-wave.webm")).toBeUndefined();
    expect(store.file("claude", "r1", "gpt-wave.webm")).toBeUndefined();
    expect(readdirSync(join(folder, "gpt"))).toEqual(["r1"]);
    // Already here: nothing fetched again, by this store or the next one.
    expect(store.download("gpt").state).toBe("ready");
    expect(setup({}, "r1", folder).store.status("gpt").state).toBe("ready");
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("keeps nothing that does not match the catalogue, says why, and can try again", async () => {
    const tampered = setup({ "gpt-wave.webm": bytes("a wave, a little LONGER") });
    tampered.store.download("gpt");
    await settled(tampered.reports);
    expect(tampered.store.status("gpt")).toMatchObject({ state: "failed", error: "gpt-wave.webm: does not match the catalogue." });
    // Fetched again before giving up; nothing of it left.
    expect(tampered.fetch.mock.calls.filter(([url]) => url.endsWith("gpt-wave.webm"))).toHaveLength(3);
    expect(readdirSync(join(tampered.folder, "gpt"))).toEqual([]);
    expect(tampered.store.file("gpt", "r1", "gpt-idle-hold.webm")).toBeUndefined();

    const larger = setup({ "gpt-idle-hold.webm": bytes("idle frames and then some more") });
    larger.store.download("gpt");
    await settled(larger.reports);
    expect(larger.store.status("gpt").error).toBe("gpt-idle-hold.webm: larger than the catalogue says.");

    // Fixed at the far end: the next try is whole.
    const fixed = setup({}, "r1", tampered.folder);
    fixed.store.download("gpt");
    await settled(fixed.reports);
    expect(fixed.store.status("gpt").state).toBe("ready");
  });

  it("refuses a file sent from somewhere else", async () => {
    const { store, fetch, reports } = setup({});
    fetch.mockImplementation(async () => {
      const response = new Response(bytes("idle frames"));
      Object.defineProperty(response, "url", { value: "https://elsewhere.example/gpt-idle-hold.webm" });
      return response;
    });
    store.download("gpt");
    await settled(reports);
    expect(store.status("gpt")).toMatchObject({ state: "failed", error: "gpt-idle-hold.webm: sent somewhere else." });
  });

  it("takes a GitHub release's file from GitHub's asset host, and from nowhere else", () => {
    const release = "https://github.com/someone/synchord/releases/download/companions-gpt-r1/";
    expect(sentFromItsHost(release, `${release}gpt-wave.webm`)).toBe(true);
    expect(sentFromItsHost(release, "https://release-assets.githubusercontent.com/github-production-release-asset/1/2")).toBe(true);
    expect(sentFromItsHost(release, "https://elsewhere.example/gpt-wave.webm")).toBe(false);
    expect(sentFromItsHost(release, "https://githubusercontent.com.elsewhere.example/gpt-wave.webm")).toBe(false);
    expect(sentFromItsHost(release, "http://release-assets.githubusercontent.com/gpt-wave.webm")).toBe(false);
    expect(sentFromItsHost(BASE, "https://release-assets.githubusercontent.com/gpt-wave.webm")).toBe(false);
  });

  it("stops when cancelled, leaving nothing and no failure", async () => {
    const { store, fetch, reports, folder } = setup({});
    let release!: () => void;
    fetch.mockImplementationOnce(async (_url, init) => new Promise<Response>((resolve, reject) => {
      release = () => resolve(new Response(bytes("idle frames")));
      init.signal.addEventListener("abort", () => reject(new Error("aborted")));
    }));
    store.download("gpt");
    await vi.waitFor(() => expect(fetch).toHaveBeenCalled());
    expect(store.cancel("gpt").state).toBe("absent");
    release();
    await vi.waitFor(() => expect(existsSync(join(folder, "gpt", "r1.part"))).toBe(false));
    expect(store.status("gpt").state).toBe("absent");
    expect(reports.some((status) => status.state === "failed")).toBe(false);
  });

  it("is deleted from this computer when asked", async () => {
    const { store, reports, folder } = setup({});
    store.download("gpt");
    await settled(reports);
    expect((await store.remove("gpt")).state).toBe("absent");
    expect(existsSync(join(folder, "gpt"))).toBe(false);
    expect(reports.at(-1)?.state).toBe("absent");
  });

  it("takes a newer revision's place for the older, once the newer is whole", async () => {
    const first = setup({});
    first.store.download("gpt");
    await settled(first.reports);
    const next = setup({}, "r2", first.folder);
    expect(next.store.status("gpt").state).toBe("absent");
    next.store.download("gpt");
    await settled(next.reports);
    expect(next.store.status("gpt").state).toBe("ready");
    expect(readdirSync(join(first.folder, "gpt"))).toEqual(["r2"]);
  });

  // An updated app keeps a downloaded companion playing, fetching only what changed.
  it("brings a set kept here up to a newer revision when the app starts, fetching only what changed", async () => {
    const first = setup({});
    first.store.download("gpt");
    await settled(first.reports);
    const files = [["gpt-idle-hold.webm", "idle frames"], ["gpt-wave.webm", "a new wave"]] as const;
    const pack: CompanionPack = { revision: "r2", base: BASE.replace("r1", "r2"), files: files.map(([name, text]) => ({ name, bytes: bytes(text).length, sha256: sha(bytes(text)) })) };
    const fetch = vi.fn<PackFetch>(async (url) => new Response(bytes(files.find(([name]) => url.endsWith(name))![1]).slice()));
    const reports: CompanionPackStatus[] = [];
    const store = new CompanionPackStore(first.folder, fetch, (status) => reports.push(status), { gpt: pack }, 0);
    expect(store.status("gpt").state).toBe("absent");
    store.update();
    expect(store.status("gpt").state).toBe("downloading");
    await settled(reports);
    expect(store.status("gpt")).toMatchObject({ state: "ready", received: store.status("gpt").bytes });
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([`${pack.base}gpt-wave.webm`]);
    expect(readFileSync(store.file("gpt", "r2", "gpt-idle-hold.webm")!, "utf8")).toBe("idle frames");
    expect(readFileSync(store.file("gpt", "r2", "gpt-wave.webm")!, "utf8")).toBe("a new wave");
    expect(readdirSync(join(first.folder, "gpt"))).toEqual(["r2"]);
  });

  it("downloads nothing at start for a character never downloaded", () => {
    const { store, fetch } = setup({});
    store.update();
    expect(store.status("gpt").state).toBe("absent");
    expect(fetch).not.toHaveBeenCalled();
  });

  it("knows no character the catalogue does not", () => {
    const { store } = setup({});
    expect(() => store.status("synchord")).toThrow("no set to download");
    expect(() => store.download("../gpt")).toThrow("no set to download");
  });
});
