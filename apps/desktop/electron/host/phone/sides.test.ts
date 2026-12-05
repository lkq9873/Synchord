import { afterEach, describe, expect, it } from "vitest";

import { gatewayFixture, http, rpc } from "./testOperations";

/**
 * The phone's accounts on the side it asks for, where the desktop runs WSL's
 * and Windows' services at once (phase 4): the account, its running
 * conversations and the sign-in all that side's, as the desktop's Usage and
 * accounts page shows one side at a time. Before, they went to the side in
 * front, and the running count was both sides'.
 */
const closers: Array<() => Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0)) await close(); });

const WINDOWS_CONNECTION = "windows-connection";

async function twoSides() {
  let bridge: { connectionId: string | null } | undefined;
  const f = await gatewayFixture({
    service: () => ({ connected: true, connectionId: bridge?.connectionId ?? null, sides: [{ side: "wsl", connected: true }, { side: "windows", connected: true }] }),
  });
  closers.push(f.close);
  bridge = f.service.bridge;
  const asked: Array<[string, string, unknown]> = [];
  Object.assign(f.service.bridge, {
    connectionOfSide: (side: string) => side === "windows" ? WINDOWS_CONNECTION : f.service.bridge.connectionId,
    isLive: (id: string) => id === WINDOWS_CONNECTION || id === f.service.bridge.connectionId,
    callForSide: async (side: string, method: string, params: unknown) => {
      asked.push([side, method, params]);
      if (side !== "windows") throw new Error(`unexpected side ${side}`);
      if (method === "agent.health") return { agents: [{ id: "codex", available: true, auth: "signed_in", account: { email: "windows@example.invalid" },
        subscription: "ChatGPT Pro", quotas: [], detail: "", actions: [{ id: "sign_in", label: "Sign in / switch account", description: "", destructive: false }] }] };
      if (method === "session.list") return { projects: [], sessions: [] };
      if (method === "agent.list") return { agents: [{ id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] }], cachedAtUnixMs: 1 };
      if (method === "agent.auth.start") return { terminalId: "windows-terminal", title: "Codex sign in" };
      return {};
    },
  });
  return { ...f, asked };
}

describe("the phone's accounts on the side it asks for", () => {
  it("reads that side's Agents and account, and runs its sign-in there", async () => {
    const f = await twoSides();
    expect((await http(f, "bootstrap")).json.features).toContain("sides");
    const agents = (await rpc(f, "agent.list", { side: "windows" })).json.result.agents;
    expect(agents.map((agent: { id: string }) => agent.id)).toEqual(["codex"]);
    // Its account, and its own running conversations (none), not the side in front's one.
    expect((await rpc(f, "agent.account", { agent: "codex", side: "windows" })).json.result.account)
      .toMatchObject({ agent: "codex", account: { email: "windows@example.invalid" }, subscription: "ChatGPT Pro", live: 0 });
    const flowId = (await rpc(f, "agent.signIn.start", { agent: "codex", side: "windows" })).json.result.flowId;
    expect(typeof flowId).toBe("string");
    await rpc(f, "agent.signIn.type", { flowId, text: "CODE-1" });
    await rpc(f, "agent.signIn.cancel", { flowId });
    expect(f.asked.map(([side, method]) => `${side} ${method}`)).toEqual(["windows agent.list", "windows agent.health", "windows session.list",
      "windows agent.auth.start", "windows terminal.write", "windows terminal.close"]);
    expect(f.asked[3][2]).toMatchObject({ agent: "codex", action: "sign_in", pasteCode: true });
    expect(f.asked[4][2]).toEqual({ terminalId: "windows-terminal", data: "CODE-1\r" });
    // Nothing of it went to the side in front.
    expect(f.service.sent.some((frame) => ["agent.health", "agent.auth.start", "terminal.write"].includes(frame.method))).toBe(false);
  });

  it("refuses a side this desktop does not run, and keeps the side in front without one", async () => {
    const f = await twoSides();
    for (const [method, params] of [["agent.account", { agent: "codex", side: "mac" }], ["agent.list", { side: "mac" }],
      ["agent.list", { side: "windows", workspacePath: "C:\\work" }], ["agent.signIn.start", { agent: "codex", side: 3 }]] as const) {
      expect((await rpc(f, method, params)).json.error.code).toBe(-32602);
    }
    expect(f.asked).toEqual([]);
    f.service.override((method) => method === "agent.health" ? { agents: [{ id: "codex", available: true, auth: "signed_in", account: { email: "wsl@example.invalid" },
      quotas: [], detail: "", actions: [] }] } : undefined);
    expect((await rpc(f, "agent.account", { agent: "codex" })).json.result.account).toMatchObject({ account: { email: "wsl@example.invalid" } });
    expect(f.asked).toEqual([]);
  });
});
