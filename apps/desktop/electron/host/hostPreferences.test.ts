import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { HostPreferencesStore } from "./hostPreferences";

const folders: string[] = [];
afterEach(() => { for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true }); });

function folder(): string {
  const created = mkdtempSync(join(tmpdir(), "synchord-host-preferences-"));
  folders.push(created);
  return created;
}

describe("the host's own preferences", () => {
  it("offers the Windows tool until it is switched off, and remembers the switch", () => {
    const path = join(folder(), "host-preferences.json");
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: true, closeToTray: true, agentBrowserWindow: false });
    new HostPreferencesStore(path).set({ windowsTool: false });
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: false, closeToTray: true, agentBrowserWindow: false });
    expect(JSON.parse(readFileSync(path, "utf8"))).toEqual({ windowsTool: false, closeToTray: true, agentBrowserWindow: false });
    new HostPreferencesStore(path).set({ closeToTray: false });
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: false, closeToTray: false, agentBrowserWindow: false });
  });

  it("runs Antigravity's browser headless until its window is asked for", () => {
    const path = join(folder(), "host-preferences.json");
    expect(new HostPreferencesStore(path).get().agentBrowserWindow).toBe(false);
    new HostPreferencesStore(path).set({ agentBrowserWindow: true });
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: true, closeToTray: true, agentBrowserWindow: true });
  });

  it("reads an unreadable or foreign file as the defaults", () => {
    const path = join(folder(), "host-preferences.json");
    writeFileSync(path, "{ not json");
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: true, closeToTray: true, agentBrowserWindow: false });
    writeFileSync(path, JSON.stringify({ windowsTool: "no", closeToTray: 0, other: 1 }));
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: true, closeToTray: true, agentBrowserWindow: false });
  });

  // `minimizeToTray` was this file's switch until 2026-10-07. Closing is
  // another act, so its being off does not switch this one off.
  it("does not read the retired minimize switch as this one", () => {
    const path = join(folder(), "host-preferences.json");
    writeFileSync(path, JSON.stringify({ windowsTool: true, minimizeToTray: false }));
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: true, closeToTray: true, agentBrowserWindow: false });
  });

  it("keeps where the Agents run once settled, and nothing it does not know", () => {
    const path = join(folder(), "host-preferences.json");
    expect(new HostPreferencesStore(path).get().agentEnvironment).toBeUndefined();
    new HostPreferencesStore(path).set({ agentEnvironment: "ask" });
    expect(new HostPreferencesStore(path).get().agentEnvironment).toBe("ask");
    new HostPreferencesStore(path).set({ agentEnvironment: "windows", wslDistro: "Ubuntu" });
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: true, closeToTray: true, agentBrowserWindow: false, agentEnvironment: "windows", wslDistro: "Ubuntu" });
    writeFileSync(path, JSON.stringify({ agentEnvironment: "linux", wslDistro: "a\nb" }));
    expect(new HostPreferencesStore(path).get()).toEqual({ windowsTool: true, closeToTray: true, agentBrowserWindow: false });
  });

  /** What the window's buttons start with next time: two plain colours or nothing. */
  it("keeps the buttons' last colours, and nothing that is not two plain colours", () => {
    const path = join(folder(), "host-preferences.json");
    expect(new HostPreferencesStore(path).get().windowChrome).toBeUndefined();
    new HostPreferencesStore(path).set({ windowChrome: { color: "#eeeaf8", symbolColor: "#111111" } });
    expect(new HostPreferencesStore(path).get().windowChrome).toEqual({ color: "#eeeaf8", symbolColor: "#111111" });
    writeFileSync(path, JSON.stringify({ windowChrome: { color: "url(x)", symbolColor: "#111111" } }));
    expect(new HostPreferencesStore(path).get().windowChrome).toBeUndefined();
  });
});
