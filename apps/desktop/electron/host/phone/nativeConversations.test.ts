import { randomUUID } from "node:crypto";
import { afterEach, describe, expect, it } from "vitest";
import type { AgentDescriptor } from "../../../src/generated/AgentDescriptor";
import type { SessionConfigOption } from "../../../src/generated/SessionConfigOption";
import { PhoneConnection } from "../../../../../packages/phone-client/connection";
import { Gateway, RPC_ERRORS } from "../../../../../packages/phone-client/gateway";
import { pinnedFetch } from "../../../../../packages/phone-client/nativeAuthority";
import { gatewayFixture, ORIGIN } from "./testOperations";
import { loopbackTransport } from "./testNativeClient";

const closers: Array<() => void | Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0).reverse()) await close(); });
const PROJECT = "/owned/project";
const descriptor: AgentDescriptor = { id: "claude", name: "Claude Code", available: true,
  capabilities: ["model_selection", "reasoning_effort", "launch_permission_mode"], models: ["opus", "haiku"],
  modelDetails: [{ id: "opus", name: "Opus", aliases: ["legacy-opus"] }, { id: "haiku", name: "Haiku" }],
  reasoningEfforts: ["low", "high"], modelReasoningEfforts: [{ model: "haiku", efforts: [] }],
  permissionModes: [{ value: "default", name: "Default" }, { value: "bypassPermissions", name: "Act without asking" }] };

async function client() {
  const f = await gatewayFixture(); closers.push(f.close);
  const options: SessionConfigOption[] = [{ id: "model", name: "Model", currentValue: "opus", choices: [{ value: "opus", name: "Opus" }, { value: "haiku", name: "Haiku" }], changeBehavior: "live" },
    { id: "reasoning_effort", name: "Effort", currentValue: "high", choices: [{ value: "low", name: "Low" }, { value: "high", name: "High" }], changeBehavior: "live" }];
  let seq = 1, created = 0;
  const notify = () => f.service.emit({ jsonrpc: "2.0", method: "session.event", params: { event: {
    sessionId: "session", seq: ++seq, event: { type: "config_options_changed", config_options: options },
  } } });
  f.service.override((method, params) => {
    if (method === "agent.list") { expect(params).toEqual({ cached: true }); return { agents: [descriptor], cachedAtUnixMs: 1 }; }
    if (method === "session.list") return { projects: [{ workspaceRoot: "owned", workspacePath: PROJECT, lastOpenedAtUnixMs: 0 }], sessions: f.service.sessions };
    if (method === "session.create") {
      const sessionId = `native-created-${++created}`;
      f.service.sessions.push({ ...f.service.sessions[0], sessionId, agent: params.agent, workspacePath: PROJECT });
      return { snapshot: { ...f.service.snapshot(), sessionId } };
    }
    if (method === "session.inspect") {
      const session = f.service.sessions.find((entry) => entry.sessionId === params.sessionId);
      if (session) return { session, snapshot: { ...f.service.snapshot(), ...session, seq, configOptions: options } };
    }
    if (method === "session.setConfigOption") {
      const option = options.find((entry) => entry.id === params.configId)!;
      option.currentValue = params.value; notify(); return { configOptions: options };
    }
    return undefined;
  });
  notify();
  const transport = loopbackTransport(f.port);
  const requests: Array<{ method: string; id: string; params: Record<string, unknown> }> = [];
  let lose: string | undefined;
  // A desktop from before the folders' sides, which refuses `agent.list` a folder.
  let refuseFolders = false;
  const gateway = new Gateway(f.token, pinnedFetch(ORIGIN, async (url, init) => {
    const frame = String(url).endsWith("/rpc") ? JSON.parse(String(init?.body)) : undefined;
    if (frame) requests.push(frame);
    if (refuseFolders && frame?.method === "agent.list" && frame.params?.workspacePath) {
      return new Response(JSON.stringify({ jsonrpc: "2.0", id: frame.id, error: { code: -32602, message: "Invalid parameters for this phone method." } }), { status: 200, headers: { "Content-Type": "application/json" } });
    }
    const response = await transport(url, init);
    if (lose && frame?.method === lose) { lose = undefined; throw new TypeError("Reply lost after acceptance"); }
    return response;
  }), randomUUID);
  const connection = new PhoneConnection(gateway, { origin: ORIGIN, serverId: f.serverId, deviceId: f.device.id, requestId: randomUUID,
    makeSocket: (url, protocols) => new WebSocket(`ws://127.0.0.1:${f.port}${new URL(url).pathname}`, { protocols, headers: { Origin: ORIGIN } } as unknown as string[]) });
  closers.push(() => connection.dispose()); connection.setForeground(true);
  await expect.poll(() => connection.open).toBe(true);
  await expect.poll(() => connection.snapshot().state?.catalog?.projects[0]?.workspacePath).toBe(PROJECT);
  await connection.conversations.loadAgents();
  return { ...f, connection, requests, options, notify, lose(method: string) { lose = method; }, refuseFolders() { refuseFolders = true; } };
}

describe("the Agents of the side a new conversation's project runs on", () => {
  it("are read with the project's folder and kept for it", async () => {
    const f = await client();
    await f.connection.conversations.loadAgents(PROJECT);
    expect(f.requests.filter((frame) => frame.method === "agent.list").at(-1)?.params).toEqual({ workspacePath: PROJECT });
    expect(f.connection.conversations.agentCatalog(PROJECT)?.map((agent) => agent.id)).toEqual(["claude"]);
  });

  it("are the one list of a desktop that takes no folder, asked once without it", async () => {
    const f = await client();
    f.refuseFolders();
    f.connection.conversations.invalidate();
    expect((await f.connection.conversations.loadAgents(PROJECT)).map((agent) => agent.id)).toEqual(["claude"]);
    expect(f.requests.filter((frame) => frame.method === "agent.list").slice(-2).map((frame) => frame.params)).toEqual([{ workspacePath: PROJECT }, {}]);
    // Kept as the one list, which the project's choices read.
    expect(f.connection.conversations.agentCatalog(PROJECT)?.map((agent) => agent.id)).toEqual(["claude"]);
  });
});

describe("native conversation intents through the gateway", () => {
  it("creates with defaults once after a lost acknowledgement and foreground resume", async () => {
    const f = await client();
    const command = f.connection.conversations.prepareCreate({ workspacePath: PROJECT, agent: "claude", model: "", reasoningEffort: "", permissionMode: "" });
    f.lose("session.create"); await expect(command.run()).rejects.toThrow(/Reply lost/);
    await expect.poll(() => f.connection.snapshot().state?.catalog?.sessions.length).toBe(2);
    f.connection.setForeground(false); f.connection.setForeground(true);
    await expect.poll(() => f.connection.open).toBe(true);
    expect(f.connection.conversations.agentCatalog()).toBeUndefined();
    await expect(command.run()).resolves.toEqual({ sessionId: "native-created-1" });
    const frames = f.requests.filter((frame) => frame.method === "session.create");
    expect(frames).toHaveLength(2); expect(frames[1].id).toBe(frames[0].id);
    expect(frames[0].params).toEqual({ workspacePath: PROJECT, agent: "claude" });
    expect(f.service.sent.filter((frame) => frame.method === "session.create")).toHaveLength(1);
    expect(f.service.sent.some((frame) => frame.method === "turn.start")).toBe(false);
  });

  it("restores serialized creation/configuration after lost replies and only retrieves their original effects", async () => {
    const f = await client();
    const creation = f.connection.conversations.prepareCreate({ workspacePath: PROJECT, agent: "claude" }); f.lose("session.create"); await expect(creation.run()).rejects.toThrow(/Reply lost/);
    const createRecord = JSON.parse(JSON.stringify(creation.checkpoint()));
    f.connection.setForeground(false); f.connection.setForeground(true); await expect.poll(() => f.connection.open).toBe(true);
    await expect(f.connection.actions.restoreCommand(createRecord).run()).resolves.toEqual({ sessionId: "native-created-1" });
    await f.connection.conversations.loadSettings("session");
    const configure = f.connection.conversations.prepareConfigure("session", "model", "haiku"); f.lose("session.configure"); await expect(configure.run()).rejects.toThrow(/Reply lost/);
    const configRecord = JSON.parse(JSON.stringify(configure.checkpoint()));
    f.connection.setForeground(false); f.connection.setForeground(true); await expect.poll(() => f.connection.open).toBe(true);
    expect(f.connection.conversations.settings("session")).toBeUndefined();
    await expect(f.connection.actions.restoreCommand(configRecord).run()).resolves.toEqual({ configId: "model", value: "haiku" });
    expect(f.service.sent.filter((frame) => frame.method === "session.create")).toHaveLength(1);
    expect(f.service.sent.filter((frame) => frame.method === "session.setConfigOption")).toHaveLength(1);
    for (const record of [createRecord, configRecord]) expect(f.requests.filter((frame) => frame.method === record.method).map((frame) => frame.id)).toEqual([record.id, record.id]);
    expect(f.service.sent.some((frame) => frame.method === "turn.start")).toBe(false);
  });

  it("keeps a legacy model alias and requires confirmation before disabling approvals", async () => {
    const f = await client();
    expect(() => f.connection.conversations.prepareCreate({ workspacePath: PROJECT, agent: "claude", permissionMode: "bypassPermissions" })).toThrow(/Confirm it first/);
    await expect(f.connection.conversations.prepareCreate({ workspacePath: PROJECT, agent: "claude", model: "legacy-opus", reasoningEffort: "low",
      permissionMode: "bypassPermissions", acknowledged: true }).run()).resolves.toEqual({ sessionId: "native-created-1" });
    expect(f.service.sent.find((frame) => frame.method === "session.create").params).toEqual({ workspacePath: PROJECT, agent: "claude", model: "legacy-opus",
      reasoningEffort: "low", permissionMode: "bypassPermissions" });
  });

  it("applies a setting once, updates observed config, and retrieves a lost acknowledgement after the choice disappears", async () => {
    const f = await client(); await f.connection.watch(["session"]);
    await f.connection.conversations.loadSettings("session");
    const command = f.connection.conversations.prepareConfigure("session", "model", "haiku");
    f.lose("session.configure"); await expect(command.run()).rejects.toThrow(/Reply lost/);
    await expect.poll(() => f.connection.conversations.settings("session")?.[0].currentValue).toBe("haiku");
    f.options[0].choices = [{ value: "opus", name: "Opus" }]; f.notify();
    await expect.poll(() => f.connection.conversations.settings("session")?.[0].choices.length).toBe(1);
    expect(() => f.connection.conversations.prepareConfigure("session", "model", "haiku")).toThrow(/choice/);
    await expect(command.run()).resolves.toEqual({ configId: "model", value: "haiku" });
    const frames = f.requests.filter((frame) => frame.method === "session.configure");
    expect(frames).toHaveLength(2); expect(frames[1].id).toBe(frames[0].id);
    expect(f.service.sent.filter((frame) => frame.method === "session.setConfigOption")).toHaveLength(1);
    expect(f.service.sent.find((frame) => frame.method === "session.setConfigOption").params).toEqual({ sessionId: "session", configId: "model", value: "haiku" });
  });

  it("requires fresh metadata after resume and never moves an uncertain creation across service ownership", async () => {
    const f = await client(); const prepared = f.connection.conversations.prepareCreate({ workspacePath: PROJECT, agent: "claude" });
    f.connection.setForeground(false); f.connection.setForeground(true); await expect.poll(() => f.connection.open).toBe(true);
    await expect(prepared.run()).rejects.toThrow(/Read.*Agent choices/);
    expect(f.requests.some((frame) => frame.method === "session.create")).toBe(false);
    await f.connection.conversations.loadAgents(); f.lose("session.create");
    await expect(prepared.run()).rejects.toThrow(/Reply lost/);
    await f.service.bridge.disconnect(); await f.service.bridge.connect(undefined, "fixture-only");
    await expect.poll(() => f.connection.snapshot().state?.service.connectionId).toBe(f.service.bridge.connectionId);
    await expect(prepared.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    await expect(prepared.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(prepared.status).toBe("unknown");
    expect(f.service.sent.filter((frame) => frame.method === "session.create")).toHaveLength(1);
  });
});
