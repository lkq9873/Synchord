// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DurableSession } from "./generated/DurableSession";
import type { ResidentSession } from "./generated/ResidentSession";
import { LocaleProvider } from "./locale";
import { ResidentRoster, rosterEntries } from "./ResidentRoster";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", async (original) => ({ ...await original<typeof import("./rpc")>(), callAgentd: api.call }));

afterEach(() => { cleanup(); vi.clearAllMocks(); });

// As a competition member lists them: itself live, Grok's own sessions dormant.
const own: ResidentSession = { id: "g-own", cwd: "/state/run-worktrees/r1/m3", model: "grok-4.5", reasoningEffort: "low", activity: "idle", resident: true, origin: "local" };
const other: ResidentSession = { id: "g-other", title: "Grok adapter token usage reporting", cwd: "/w/grok", model: "grok-4.7", reasoningEffort: "xhigh", activity: "busy", resident: true };
const dormant = (id: string): ResidentSession => ({ id, title: "Grok Build 1.0.62 adapter audit", cwd: "/w/grok", model: "grok-4.7", reasoningEffort: "xhigh", activity: "dormant", origin: "local" });

describe("Grok Build's roster in the Background view", () => {
  it("lists nothing while this conversation is the only one live on its process", () => {
    expect(rosterEntries([own, dormant("d1"), dormant("d2")], "s-own", new Map([["g-own", "s-own"]]))).toBeUndefined();
    expect(rosterEntries(undefined, "s-own", new Map())).toBeUndefined();
  });

  it("puts this conversation first, ties each row to its conversation and counts the dormant", () => {
    const roster = rosterEntries([other, own, dormant("d1")], "s-own", new Map([["g-own", "s-own"], ["g-other", "s-other"]]));
    expect(roster?.live.map((entry) => [entry.row.id, entry.sessionId, entry.own])).toEqual([["g-own", "s-own", true], ["g-other", "s-other", false]]);
    expect(roster?.dormant).toBe(1);
    // Without Grok's history to say which is which, the rows still show, none of them marked.
    expect(rosterEntries([other, own], "s-own", new Map())?.live.every((entry) => !entry.own && entry.sessionId === undefined)).toBe(true);
  });

  it("learns which conversation each live session is from Grok's history, opens another, and leads to History", async () => {
    api.call.mockResolvedValue({ sessions: [
      { identity: { agent: "grok", transport: "acp", nativeSessionId: "g-own" }, title: "", busy: false, importedSessionId: "s-own" },
      { identity: { agent: "grok", transport: "acp", nativeSessionId: "g-other" }, title: "", busy: true, importedSessionId: "s-other" },
    ] });
    const onOpen = vi.fn();
    const onOpenHistory = vi.fn();
    const sessions = [
      { sessionId: "s-own", agent: "grok", workspacePath: "/home/u/collab-playground", title: "Login rate-limit after 5 failures with tests" },
      { sessionId: "s-other", agent: "grok", workspacePath: "/w/grok", title: "Grok adapter token usage reporting" },
    ] as DurableSession[];
    render(<LocaleProvider locale="zh-Hans"><ResidentRoster connected onOpen={onOpen} onOpenHistory={onOpenHistory} placeName={(path) => path.split("/").at(-1)!}
      rows={[other, own, dormant("d1"), dormant("d2")]} sessionId="s-own" sessions={sessions} /></LocaleProvider>);
    expect(await screen.findByText("这段 · 空闲")).toBeTruthy();
    expect(api.call).toHaveBeenCalledWith("nativeHistory.list", { agent: "grok" });
    expect(screen.getByRole("region", { name: "同一个 Grok 进程里开着的对话" })).toBeTruthy();
    // Its own title and project, not Grok's untitled row in a run's worktree.
    expect(screen.getByText("Login rate-limit after 5 failures with tests")).toBeTruthy();
    expect(screen.getByText("collab-playground · grok-4.5 · 低")).toBeTruthy();
    expect(screen.getByText("工作中")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Grok adapter token usage reporting/ }));
    expect(onOpen).toHaveBeenCalledWith("s-other");
    expect(screen.getByText(/另有 2 段 Grok 对话没在运行/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "「历史」" }));
    expect(onOpenHistory).toHaveBeenCalled();
  });
});
