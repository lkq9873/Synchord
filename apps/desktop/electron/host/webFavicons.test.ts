import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { MAX_ICON_BYTES, WebFavicons, declaredIcons, siteOf, type IconFetch } from "./webFavicons";

let folder: string;
let clock: number;
const file = () => join(folder, "web-favicons.json");
const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 1, 2, 3]);

/** A web of a few addresses: each a body and a type, anything else a 404. */
function web(pages: Record<string, { body: string | Uint8Array<ArrayBuffer>; type: string }>): IconFetch & ReturnType<typeof vi.fn> {
  return vi.fn(async (url: string) => {
    const page = pages[url];
    if (!page) return new Response("missing", { status: 404 });
    return new Response(page.body, { status: 200, headers: { "content-type": page.type } });
  }) as unknown as IconFetch & ReturnType<typeof vi.fn>;
}

beforeEach(async () => { folder = await mkdtemp(join(tmpdir(), "synchord-favicons-")); clock = 1_000; });
afterEach(async () => { await rm(folder, { recursive: true, force: true }); });

/** A bookmark without a picture shows its site's own icon. */
describe("sites' own icons", () => {
  it("reads what a front page declares, best first, and nothing off the web", () => {
    const html = `<head><link rel="stylesheet" href="/a.css"><link rel="icon" href="/favicon-16.png" sizes="16x16">
      <link rel='apple-touch-icon' href='touch.png'><link href="/logo.svg" rel="icon" type="image/svg+xml"><link rel="icon" href="javascript:alert(1)"></head>`;
    expect(declaredIcons(html, "https://example.com/docs/")).toEqual([
      "https://example.com/logo.svg", "https://example.com/docs/touch.png", "https://example.com/favicon-16.png",
    ]);
    expect(siteOf("https://www.example.com/a?b")).toBe("https://www.example.com");
    expect(siteOf("file:///etc/passwd")).toBeUndefined();
  });

  it("fetches the declared icon once and keeps it across a restart, else the site's favicon.ico", async () => {
    const fetch = web({
      "https://example.com": { body: '<link rel="icon" href="/icon.png">', type: "text/html; charset=utf-8" },
      "https://example.com/icon.png": { body: PNG, type: "image/png" },
      "https://plain.example": { body: "<p>no icon here</p>", type: "text/html" },
      "https://plain.example/favicon.ico": { body: PNG, type: "application/octet-stream" },
    });
    const icons = new WebFavicons(file(), fetch, () => clock);
    const expected = `data:image/png;base64,${Buffer.from(PNG).toString("base64")}`;
    expect(await icons.icon("https://example.com/some/page")).toBe(expected);
    expect(await icons.icon("https://example.com/other")).toBe(expected);
    expect(fetch).toHaveBeenCalledTimes(2);
    // A favicon.ico served as bytes is still an icon, by its name.
    expect(await icons.icon("https://plain.example/")).toBe(`data:image/x-icon;base64,${Buffer.from(PNG).toString("base64")}`);
    await icons.flushed();
    const again = new WebFavicons(file(), web({}), () => clock);
    expect(await again.icon("https://example.com/")).toBe(expected);
  });

  it("asks a site without one again after a day, refuses a picture too large, and forgets all when cleared", async () => {
    const fetch = web({
      "https://big.example/favicon.ico": { body: new Uint8Array(MAX_ICON_BYTES + 1), type: "image/x-icon" },
    });
    const icons = new WebFavicons(file(), fetch, () => clock);
    expect(await icons.icon("https://none.example/")).toBeNull();
    expect(await icons.icon("https://big.example/")).toBeNull();
    const asked = fetch.mock.calls.length;
    expect(await icons.icon("https://none.example/")).toBeNull();
    expect(fetch.mock.calls.length).toBe(asked);
    clock += 25 * 3600_000;
    await icons.icon("https://none.example/");
    expect(fetch.mock.calls.length).toBeGreaterThan(asked);
    await icons.clear();
    expect(JSON.parse(await readFile(file(), "utf8")).sites).toEqual({});
  });

  it("takes the icons a page the panel opened names", async () => {
    const fetch = web({ "https://app.example/static/mark.png": { body: PNG, type: "image/png" } });
    const icons = new WebFavicons(file(), fetch, () => clock);
    icons.declared("https://app.example/inbox", ["https://app.example/static/mark.png", "data:image/png;base64,AAAA"]);
    await vi.waitFor(async () => expect(await icons.icon("https://app.example/")).toMatch(/^data:image\/png;base64,/));
    expect(fetch).toHaveBeenCalledTimes(1);
    await icons.flushed();
  });
});
