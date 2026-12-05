import { randomUUID } from "node:crypto";
import { afterEach, describe, expect, it } from "vitest";
import { PhoneAccounts } from "../../../../../packages/phone-client/accounts";
import { PhoneConnection } from "../../../../../packages/phone-client/connection";
import { Gateway } from "../../../../../packages/phone-client/gateway";
import { pinnedFetch } from "../../../../../packages/phone-client/nativeAuthority";
import { phoneAccount } from "./signIn";
import { gatewayFixture, http, ORIGIN, rpc } from "./testOperations";
import { loopbackTransport } from "./testNativeClient";

/**
 * An Agent's account, and its sign-in run on the desktop, from the phone: the phone client through
 * the gateway and its ledger to the service's own `agent.health`,
 * `agent.auth.start` and terminal, as a fixture service answers them.
 */
const closers: Array<() => void | Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0).reverse()) await close(); });
const bytes = (text: string) => [...Buffer.from(text)];

async function client() {
  const changed: Array<{ sessionId: string; deleted: boolean }> = [];
  const f = await gatewayFixture({ sessionsChanged: (event) => changed.push(event) }); closers.push(f.close);
  let refuse: number | undefined;
  f.service.override((method, params) => {
    if (method === "agent.health") {
      return { agents: params.agents.includes("codex") ? [{ id: "codex", available: true, auth: "signed_in", account: { email: "before@example.invalid", id: "account-id" },
        subscription: "ChatGPT Plus", quotas: [], detail: "Signed in with ChatGPT", actions: [
          { id: "sign_in", label: "Sign in / switch account", description: "", destructive: false },
          { id: "sign_out", label: "Sign out", description: "", destructive: true }] }] : [] };
    }
    if (method === "session.close") {
      const session = f.service.sessions.find((entry) => entry.sessionId === params.sessionId);
      if (session) session.live = false;
      return { closed: !!session };
    }
    if (method === "agent.auth.start") {
      const frame = [...f.service.sent].reverse().find((entry) => entry.method === "agent.auth.start");
      if (refuse !== undefined) {
        f.service.emit({ jsonrpc: "2.0", id: frame.id, error: { code: refuse, message: "close this Agent's live sessions before changing its authentication" } });
        return new Promise(() => undefined);
      }
      // Its checks passed, the service closes the Agent's running conversations itself.
      if (params.closeLive === true) for (const session of f.service.sessions) if (session.agent === params.agent) session.live = false;
      // Its first words come before the reply that names its terminal.
      f.service.emit({ jsonrpc: "2.0", method: "terminal.output", params: { terminalId: "terminal-1", data: bytes("Follow these steps to sign in with ChatGPT:\r\n") } });
      return { terminalId: "terminal-1", title: "Codex sign in" };
    }
    return undefined;
  });
  const transport = loopbackTransport(f.port);
  const gateway = new Gateway(f.token, pinnedFetch(ORIGIN, transport), randomUUID);
  const connection = new PhoneConnection(gateway, { origin: ORIGIN, serverId: f.serverId, deviceId: f.device.id, requestId: randomUUID,
    makeSocket: (url, protocols) => new WebSocket(`ws://127.0.0.1:${f.port}${new URL(url).pathname}`, { protocols, headers: { Origin: ORIGIN } } as unknown as string[]) });
  closers.push(() => connection.dispose()); connection.setForeground(true);
  await expect.poll(() => connection.open).toBe(true);
  return { ...f, connection, changed, refuse(code: number | undefined) { refuse = code; } };
}

describe("an Agent's account and sign-in from the phone", () => {
  it("reads the account, closes the Agent's running conversations when asked, and runs the desktop's sign-in for the phone", async () => {
    const f = await client();
    expect(f.connection.snapshot().features).toContain("accounts");
    // Its public identity only, and how many of its conversations run now.
    await expect(f.connection.accounts.account("codex")).resolves.toEqual({ agent: "codex", name: "Codex", available: true, auth: "signed_in",
      account: { email: "before@example.invalid" }, subscription: "ChatGPT Plus", detail: "Signed in with ChatGPT", signIn: true, live: 1, quotas: [] });

    const flowId = await f.connection.accounts.start("codex", true);
    // The service closes them with the start, in one call; the desktop reads its list again.
    expect(f.service.sent.some((frame) => frame.method === "session.close")).toBe(false);
    expect(f.service.sessions[0].live).toBe(false);
    expect(f.changed).toEqual([{ sessionId: "session", deleted: false }]);
    // Wide, so no link is wrapped; Antigravity's page with a code asked for.
    expect(f.service.sent.filter((frame) => frame.method === "agent.auth.start").map((frame) => frame.params))
      .toEqual([{ agent: "codex", action: "sign_in", cols: 1000, rows: 40, pasteCode: true, closeLive: true }]);
    // Starting again finds the same sign-in, not a second one.
    await expect(f.connection.accounts.start("codex")).resolves.toBe(flowId);
    expect(f.service.sent.filter((frame) => frame.method === "agent.auth.start")).toHaveLength(1);

    f.service.emit({ jsonrpc: "2.0", method: "terminal.output", params: { terminalId: "terminal-1",
      data: bytes("1. Open this link\r\n   \x1b[94mhttps://auth.openai.com/codex/device\x1b[0m\r\n2. Enter this one-time code \x1b[1mABCD-EFGH\x1b[0m\r\n") } });
    await expect.poll(async () => (await f.connection.accounts.read(flowId)).links).toEqual(["https://auth.openai.com/codex/device"]);
    const view = await f.connection.accounts.read(flowId);
    expect(view.text).toContain("Follow these steps");
    expect(view.text).toContain("Enter this one-time code ABCD-EFGH");
    expect(view.text).not.toContain("\x1b");
    expect(view.state).toBe("running");

    await f.connection.accounts.type(flowId, "  4/code  ");
    // Nothing is a bare Enter: Muse Code's sign-in waits for one before it polls.
    await f.connection.accounts.type(flowId, "");
    expect(f.service.sent.filter((frame) => frame.method === "terminal.write").map((frame) => frame.params)).toEqual([
      { terminalId: "terminal-1", data: "4/code\r" }, { terminalId: "terminal-1", data: "\r" }]);

    f.service.emit({ jsonrpc: "2.0", method: "terminal.exit", params: { terminalId: "terminal-1", exitCode: 0 } });
    await expect.poll(async () => (await f.connection.accounts.read(flowId)).state).toBe("succeeded");
    // The ended terminal is let go, so the Agent may sign in again.
    await expect.poll(() => f.service.sent.some((frame) => frame.method === "terminal.close" && frame.params.terminalId === "terminal-1")).toBe(true);
    await expect(f.connection.accounts.type(flowId, "late")).rejects.toThrow(/over/);
  });

  // A link a phone read must not outlive that
  // phone's pairing, or phone access itself.
  it("is the starting phone's alone, and ends when that phone is revoked or phone access goes off", async () => {
    const f = await client();
    const flowId = await f.connection.accounts.start("codex");
    const { code } = await f.gateway.createPairingCode();
    const second = { port: f.port, token: (await http({ port: f.port }, "pair", { code, name: "Second phone" })).json.token as string };
    for (const [method, params] of [["agent.signIn.read", { flowId }], ["agent.signIn.type", { flowId, text: "x" }], ["agent.signIn.cancel", { flowId }]] as const) {
      expect((await rpc(second, method, params)).json.error?.code, method).toBe(-32004);
    }
    expect((await rpc(second, "agent.signIn.start", { agent: "codex" })).json.error?.code).toBe(-32016);
    const closes = () => f.service.sent.filter((frame) => frame.method === "terminal.close").length;
    expect(f.service.sent.some((frame) => frame.method === "terminal.write")).toBe(false);
    expect(closes()).toBe(0);

    await f.gateway.revokeDevice(f.device.id);
    await expect.poll(closes).toBe(1);
    // The other phone may start one now; switching phone access off ends it.
    expect((await rpc(second, "agent.signIn.start", { agent: "codex" })).json.result?.flowId).toEqual(expect.any(String));
    await f.gateway.configure({ enabled: false });
    await expect.poll(closes).toBe(2);
  });

  it("passes on the service's refusal, and refuses what is not a sign-in request", async () => {
    const f = await client();
    f.refuse(-32015);
    await expect(f.connection.accounts.start("codex")).rejects.toMatchObject({ code: -32015 });
    // Asked to close the running conversations, a refused sign-in leaves them running.
    await expect(f.connection.accounts.start("codex", true)).rejects.toMatchObject({ code: -32015 });
    expect(f.service.sent.some((frame) => frame.method === "session.close")).toBe(false);
    expect(f.service.sessions[0].live).toBe(true);
    expect(f.changed).toEqual([]);
    for (const [method, params, code] of [
      ["agent.signIn.start", { agent: "nope" }, -32602], ["agent.signIn.start", { agent: "codex", closeLive: "yes" }, -32602],
      ["agent.account", { agent: "codex", extra: true }, -32602], ["agent.signIn.read", { flowId: "missing" }, -32004],
      ["agent.signIn.type", { flowId: "missing", text: "x" }, -32004], ["agent.signIn.cancel", { flowId: "missing" }, -32004],
    ] as const) {
      const answer = await rpc(f, method, params);
      expect(answer.json.error?.code, `${method} ${JSON.stringify(params)}`).toBe(code);
    }
    f.refuse(undefined);
    const flowId = await f.connection.accounts.start("codex");
    for (const text of ["two\nlines", "\u0007bell", 3, null]) {
      const answer = await rpc(f, "agent.signIn.type", { flowId, text });
      expect(answer.json.error?.code, JSON.stringify(text)).toBe(-32602);
    }
    await f.connection.accounts.cancel(flowId);
    expect(f.service.sent.filter((frame) => frame.method === "terminal.close").map((frame) => frame.params)).toEqual([{ terminalId: "terminal-1" }]);
    expect((await f.connection.accounts.read(flowId)).state).toBe("cancelled");
    expect(f.service.sent.some((frame) => frame.method === "terminal.write")).toBe(false);
  });

  // The list on the phone shows each Agent's fullest window, its sheet all of them.
  it("sends the account's allowance windows as the desktop's Usage card has them, a share not measured left out rather than made 0", async () => {
    const health = { id: "claude", available: true, auth: "signed_in", authMethod: "Claude account", subscription: "Claude Max", detail: "", actions: [],
      quotas: [
        { label: "Five hour", usedPercent: 38, resetsAt: "2026-11-24T12:00:00Z", models: ["opus"] },
        { label: "Seven day", remainingPercent: 9 },
        { label: "Extra usage" },
        { label: "Broken", usedPercent: 140, remainingPercent: -3 },
        { label: "   ", usedPercent: 10 },
      ], quotasObservedAtMs: 1_700_000_000_000 } as const;
    expect(phoneAccount(health as never, 0)).toEqual({ agent: "claude", name: "Claude Code", available: true, auth: "signed_in", subscription: "Claude Max",
      signIn: false, live: 0, authMethod: "Claude account", quotasObservedAtMs: 1_700_000_000_000, quotas: [
        { label: "Five hour", usedPercent: 38, resetsAt: "2026-11-24T12:00:00Z" }, { label: "Seven day", remainingPercent: 9 },
        { label: "Extra usage" }, { label: "Broken" }] });
    // None reported says so, with why where the service could tell; a desktop before this sent no `quotas` at all.
    expect(phoneAccount({ id: "grok", available: true, auth: "signed_out", quotas: [], quotasUnavailableReason: "unavailable_for_auth", detail: "", actions: [] }, 0))
      .toMatchObject({ quotas: [], quotasUnavailableReason: "unavailable_for_auth" });
    const many = { id: "antigravity", available: true, auth: "signed_in", detail: "", actions: [],
      quotas: Array.from({ length: 30 }, (_, index) => ({ label: `Model ${index} ${"x".repeat(100)}`, remainingPercent: 50 })) } as const;
    const sent = phoneAccount(many as never, 0).quotas!;
    expect(sent).toHaveLength(24);
    expect(sent[0].label).toHaveLength(80);
  });

  it("keeps on the phone the windows that are well formed, and an account from an older desktop as it was", async () => {
    const base = { agent: "codex", name: "Codex", available: true, auth: "signed_in", signIn: true, live: 0 };
    const reading = (account: unknown) => new PhoneAccounts(async <T,>() => ({ account }) as T, () => "id").account("codex");
    await expect(reading(base)).resolves.toEqual(base);
    await expect(reading({ ...base, quotas: [{ label: "Five hour", usedPercent: 120, remainingPercent: 30, resetsAt: 5 }, { label: "" }, null, { usedPercent: 3 }],
      quotasUnavailableReason: "made_up", quotasObservedAtMs: "soon" })).resolves.toEqual({ ...base, quotas: [{ label: "Five hour", remainingPercent: 30 }] });
    await expect(reading({ ...base, quotas: "none" })).resolves.toEqual(base);
  });
});
