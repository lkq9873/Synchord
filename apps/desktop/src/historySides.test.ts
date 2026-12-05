import { describe, expect, it } from "vitest";

import type { NativeHistoryOffer } from "./generated/NativeHistoryOffer";
import { bothSidesHistory, FRONT_STORE, sideGroups, storeRoutes, type HistoryStore } from "./historySides";

/**
 * Both sides' own histories in one History: the other side's
 * stores beside the side in front's, Windows' Codex store listed once.
 */
const offer = (agent: NativeHistoryOffer["agent"], sources?: string[]): NativeHistoryOffer => ({
  agent, search: false, preview: true, resume: true, copyToContinue: false, importReadOnly: false,
  ...(sources ? { sources: sources.map((id) => ({ id, name: id === "desktop" ? "Codex desktop" : id, resume: true, copyToContinue: id === "desktop", importReadOnly: false })) } : {}),
});
// As the services offer them: WSL's reads the Windows user's Codex, Claude Code and Antigravity desktop stores.
const front = { agents: ["claude", "codex", "antigravity", "muse"] as NativeHistoryOffer["agent"][],
  offers: [offer("claude", ["cli", "desktop"]), offer("codex", ["local", "desktop"]), offer("antigravity", ["cli", "server", "desktop"]), offer("muse")], name: "WSL · Ubuntu" };
const windows = { agents: ["claude", "codex", "antigravity", "muse", "grok"] as NativeHistoryOffer["agent"][],
  offers: [offer("claude"), offer("codex"), offer("antigravity", ["server"]), offer("muse"), offer("grok")], name: "Windows", side: "windows" as const, serviceId: "service-windows" };
const stores = (offers: NativeHistoryOffer[], agent: string) => (offers.find((item) => item.agent === agent)?.sources ?? []) as HistoryStore[];

describe("both sides' own histories", () => {
  it("are the side in front's alone while the other offers none", () => {
    expect(bothSidesHistory(front, undefined)).toEqual({ agents: front.agents, offers: front.offers });
    expect(bothSidesHistory(front, { ...windows, agents: [] })).toEqual({ agents: front.agents, offers: front.offers });
  });

  it("give an Agent the other side's store beside its own, which is read as its catalog", () => {
    const { agents, offers } = bothSidesHistory(front, windows);
    expect(agents).toEqual(["claude", "codex", "antigravity", "muse", "grok"]);
    expect(stores(offers, "muse").map((store) => [store.id, store.name, store.serviceId ?? null])).toEqual([
      [FRONT_STORE, "WSL · Ubuntu", null], ["@other", "Windows", "service-windows"]]);
    // An Agent only the other side offers is that side's store alone.
    expect(stores(offers, "grok").map((store) => [store.id, store.serviceId])).toEqual([["@other", "service-windows"]]);
    // Named stores keep their names, the other side's said with its side.
    // Windows' own server store is another store than the desktop app's, which WSL's reads.
    expect(stores(offers, "antigravity").map((store) => [store.id, store.storeId ?? null, store.sideName ?? null])).toEqual([
      ["cli", null, null], ["server", null, null], ["desktop", null, null], ["@other/server", "server", "Windows"]]);
    expect(storeRoutes(offers)).toEqual({ "@other": { serviceId: "service-windows" }, "@other/server": { serviceId: "service-windows", sourceId: "server" } });
  });

  it("are shown as WSL's list and Windows': a desktop store is Windows', another side's store its side's", () => {
    const { offers } = bothSidesHistory(front, windows);
    const sides = (agent: string) => sideGroups(stores(offers, agent), "wsl").map((group) => [group.side, group.stores.map((store) => store.id)]);
    expect(sides("antigravity")).toEqual([["wsl", ["cli", "server"]], ["windows", ["desktop", "@other/server"]]]);
    expect(sides("muse")).toEqual([["wsl", [FRONT_STORE]], ["windows", ["@other"]]]);
    // The Windows user's own Claude Code store, as Windows' service reads it.
    expect(sides("claude")).toEqual([["wsl", ["cli"]], ["windows", ["@other"]]]);
    expect(sides("grok")).toEqual([["windows", ["@other"]]]);
  });

  // Windows' copy stays whichever side is in front: only its service knows which of those
  // conversations its own Synchord keeps.
  it("list the Windows user's own Codex and Claude Code stores once, as Windows' own service reads them", () => {
    const fromWsl = bothSidesHistory(front, windows);
    expect(stores(fromWsl.offers, "codex").map((store) => [store.id, store.serviceId ?? null])).toEqual([["local", null], ["@other", "service-windows"]]);
    expect(stores(fromWsl.offers, "claude").map((store) => [store.id, store.serviceId ?? null])).toEqual([["cli", null], ["@other", "service-windows"]]);
    // With no Windows service, WSL's reading of the store serves.
    expect(stores(bothSidesHistory(front, undefined).offers, "claude").map((store) => store.id)).toEqual(["cli", "desktop"]);
    const fromWindows = bothSidesHistory({ agents: ["codex"], offers: [offer("codex")], name: "Windows" },
      { agents: ["codex"], offers: [offer("codex", ["local", "desktop"])], name: "WSL · Ubuntu", side: "wsl", serviceId: "service-wsl" });
    expect(stores(fromWindows.offers, "codex").map((store) => [store.id, store.serviceId ?? null])).toEqual([[FRONT_STORE, null], ["@other/local", "service-wsl"]]);
  });
});
