import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { MAX_AGENT_SITES, WebBrowserSettingsStore, agentSite } from "./webBrowserSettings";

const folders: string[] = [];
afterEach(() => { for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true }); });

function file(): string {
  const folder = mkdtempSync(join(tmpdir(), "synchord-web-browser-"));
  folders.push(folder);
  return join(folder, "web-browser.json");
}

describe("the built-in browser's settings", () => {
  // Links in a conversation open in the built-in browser by default.
  it("opens links here and keeps cookies until told otherwise, with no site allowed", () => {
    const path = file();
    expect(new WebBrowserSettingsStore(path).get()).toEqual({ linksInPanel: true, cookiesUntilQuit: false, agentSites: [] });
    new WebBrowserSettingsStore(path).set({ linksInPanel: false, cookiesUntilQuit: true });
    expect(new WebBrowserSettingsStore(path).get()).toEqual({ linksInPanel: false, cookiesUntilQuit: true, agentSites: [] });
    expect(JSON.parse(readFileSync(path, "utf8"))).toEqual({ linksInPanel: false, cookiesUntilQuit: true, agentSites: [] });
  });

  it("keeps a site allowed from an approval, newest first, once", () => {
    const path = file();
    const store = new WebBrowserSettingsStore(path);
    store.allow("https://github.com");
    store.allow("http://localhost:5173");
    store.allow("https://github.com");
    expect(store.allows("https://github.com")).toBe(true);
    expect(store.allows("https://gist.github.com")).toBe(false);
    expect(new WebBrowserSettingsStore(path).get().agentSites).toEqual(["http://localhost:5173", "https://github.com"]);
    // Removed in Settings: the list the person kept.
    store.set({ agentSites: ["https://github.com"] });
    expect(new WebBrowserSettingsStore(path).get().agentSites).toEqual(["https://github.com"]);
    for (let index = 0; index <= MAX_AGENT_SITES; index += 1) store.allow(`https://site${index}.example`);
    expect(store.get().agentSites).toHaveLength(MAX_AGENT_SITES);
    expect(store.get().agentSites[0]).toBe(`https://site${MAX_AGENT_SITES}.example`);
  });

  it("refuses a change that is not one, whole, and keeps only origins on the web", () => {
    const store = new WebBrowserSettingsStore(file());
    expect(() => store.set({ linksInPanel: "no" })).toThrow();
    expect(() => store.set({ cookiesUntilQuit: true, agentSites: ["https://example.com/path"] })).toThrow();
    expect(store.get()).toEqual({ linksInPanel: true, cookiesUntilQuit: false, agentSites: [] });
    store.allow("file:///etc");
    store.allow("https://me:secret@example.com");
    expect(store.get().agentSites).toEqual([]);
    expect(agentSite("https://example.com")).toBe("https://example.com");
    expect(agentSite("https://example.com/")).toBeUndefined();
    expect(agentSite("javascript:alert(1)")).toBeUndefined();
  });

  it("reads an unreadable file as the defaults, and a bad site as none", () => {
    const path = file();
    writeFileSync(path, "{ not json");
    expect(new WebBrowserSettingsStore(path).get()).toEqual({ linksInPanel: true, cookiesUntilQuit: false, agentSites: [] });
    writeFileSync(path, JSON.stringify({ linksInPanel: 1, cookiesUntilQuit: true, agentSites: ["https://ok.example", "ftp://no.example", 3] }));
    expect(new WebBrowserSettingsStore(path).get()).toEqual({ linksInPanel: true, cookiesUntilQuit: true, agentSites: ["https://ok.example"] });
  });
});
