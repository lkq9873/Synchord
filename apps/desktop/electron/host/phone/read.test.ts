import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer, request as httpRequest } from "node:http";
import { createConnection, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentdRpcError, type AgentdObservation } from "../agentdBridge";
import type { PhonePairResponse } from "../../../src/phoneContract";
import type { SessionOverview } from "../../../src/generated/SessionOverview";
import { PhoneGateway } from "./gateway";
import { masked } from "./testFrames";

const ORIGIN = "https://phone-test.example.ts.net";
const folders: string[] = [], gateways: PhoneGateway[] = [], sockets: Socket[] = [];
afterEach(async () => {
  for (const socket of sockets.splice(0)) socket.destroy();
  for (const gateway of gateways.splice(0)) await gateway.stop();
  for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true });
});
const snapshot = (value: SessionOverview) => ({ sessionId: value.sessionId, workspaceRoot: value.workspaceRoot,
  workspacePath: value.workspacePath, transport: value.transport, seq: value.seq, runtime: value.runtime,
  configOptions: [], commands: [], acceptsTurnSteering: value.acceptsTurnSteering,
  tasks: value.tasks, turns: value.activeTurnId ? [{ turnId: value.activeTurnId, status: "running" }] : [] });
function source() {
  let connectionId: string | null = randomUUID();
  const listeners = new Set<(event: AgentdObservation) => void>();
  const calls: { method: string; params: any }[] = [];
  const sessions: SessionOverview[] = ["codex", "claude", "antigravity", "grok", "muse"].map((agent, index) => ({
    sessionId: randomUUID(), workspaceRoot: "project", workspacePath: "/agent/workspace", agent: agent as SessionOverview["agent"],
    agentVersion: "fixture", transport: agent === "grok" ? "acp" : agent === "muse" ? "msp" : agent === "antigravity" ? "antigravity_server" : "native",
    title: `Conversation ${index}`, favorite: false, archived: index === 1, createdAtUnixMs: 1, updatedAtUnixMs: 10 - index,
    runtime: index === 0 ? "running" : "ready", live: index === 0, seq: 3, tasks: null,
    ...(index === 0 ? { activeTurnId: "active" } : {}), acceptsTurnSteering: index === 0,
  }));
  let override: ((method: string, params: any) => Promise<unknown> | undefined) | undefined;
  const bridge = {
    get connectionId() { return connectionId; },
    observe(listener: (event: AgentdObservation) => void) {
      listeners.add(listener); listener({ kind: "connection", connectionId }); return () => listeners.delete(listener);
    },
    async call(method: string, params: any): Promise<unknown> {
      calls.push({ method, params });
      const result = override?.(method, params); if (result) return result;
      if (method === "session.list") return { projects: [{ workspaceRoot: "project", workspacePath: "/agent/workspace", lastOpenedAtUnixMs: 1 }], sessions };
      if (method === "session.inspect") {
        const row = sessions.find((session) => session.sessionId === params.sessionId);
        if (!row) throw new AgentdRpcError(-32004, "private vendor stderr");
        return { session: row, snapshot: snapshot(row) };
      }
      if (method === "session.events") return { events: [{ sessionId: params.sessionId, seq: params.afterSeq + 1, event: { type: "agent_message_chunk", text: "history" } }], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
      if (method === "session.readToolImage") return { imageId: params.imageId, mimeType: "image/png", dataBase64: "Zml4dHVyZQ==", byteLen: 7 };
      if (method === "session.readToolOutput") return { text: "recorded tool", nextOffset: 12, end: true };
      if (method === "task.read") return { output: { text: "background output" } };
      if (method === "session.subagents.list") return { subagents: [], subagentsOmitted: false };
      if (method === "session.subagents.read") return { subagent: { id: params.subagentId, parentId: params.sessionId, status: "idle" }, items: [], itemsOmitted: false };
      if (method === "session.quota") return { quota: { revision: 1, status: "ready", windows: [{ label: "Five hour", remainingPercent: 82 }], readAtMs: 5 } };
      if (method === "session.launchOptions") return { toolRestrictions: { disableSubagents: true }, appendSystemPrompt: "Answer briefly." };
      throw new Error(`Unexpected bridge call ${method}`);
    },
  };
  const emit = (event: Exclude<AgentdObservation, { kind: "connection" }>) => { for (const listener of listeners) listener(event); };
  return { bridge, calls, sessions, override(value: typeof override) { override = value; },
    notify(method: string, params: unknown) { emit({ kind: "notification", connectionId: connectionId!, method, params }); },
    request(id: number, method: string, params: unknown) { emit({ kind: "request", connectionId: connectionId!, id, method, params }); },
    settle(id: number) { emit({ kind: "settled", connectionId: connectionId!, id, reason: "answered" }); },
    reconnect() { connectionId = randomUUID(); for (const listener of listeners) listener({ kind: "connection", connectionId }); },
    disconnect() { connectionId = null; for (const listener of listeners) listener({ kind: "connection", connectionId }); },
  };
}
async function availablePort(): Promise<number> {
  const server = createServer(); await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as { port: number }).port; await new Promise<void>((resolve) => server.close(() => resolve())); return port;
}
async function fixture() {
  const root = mkdtempSync(join(tmpdir(), "synchord-phone-read-")); folders.push(root);
  const service = source(), port = await availablePort(); let now = Date.now();
  const gateway = new PhoneGateway({ directory: join(root, "phone"), staticRoot: join(root, "dist", "phone"), bridge: service.bridge,
    now: () => now, service: () => ({ connected: service.bridge.connectionId !== null, connectionId: service.bridge.connectionId }) });
  gateways.push(gateway); await gateway.configure({ enabled: true, publicOrigin: ORIGIN, port });
  const f = { gateway, service, port, advance(ms: number) { now += ms; } };
  const { code } = await gateway.createPairingCode();
  const paired = (await http(f, "pair", { code, name: "Fixture iPhone" })).json as PhonePairResponse;
  return { ...f, ...paired };
}
function http(f: { port: number; token?: string }, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; json: any }> {
  return new Promise((resolve, reject) => {
    const req = httpRequest({ host: "127.0.0.1", port: f.port, path: `/phone/api/v1/${path}`, method: body === undefined ? "GET" : "POST", agent: false,
      headers: { Host: `127.0.0.1:${f.port}`, Origin: ORIGIN, "Content-Type": "application/json", ...(f.token ? { Authorization: `Bearer ${f.token}` } : {}), ...headers } }, (res) => {
        const chunks: Buffer[] = []; res.on("data", (chunk) => chunks.push(chunk)); res.on("error", reject);
        res.on("end", () => resolve({ status: res.statusCode!, json: JSON.parse(Buffer.concat(chunks).toString()) }));
      });
    req.on("error", reject); req.end(body === undefined ? undefined : JSON.stringify(body));
  });
}
const rpc = (f: Awaited<ReturnType<typeof fixture>>, method: string, params: unknown = {}) => http(f, "rpc", { jsonrpc: "2.0", id: randomUUID(), method, params });

class Client {
  records: any[] = [];
  private input: Buffer = Buffer.alloc(0);
  private waiters = new Set<() => void>();
  constructor(readonly socket: Socket, initial: Buffer) { socket.on("data", (chunk) => this.feed(chunk)); this.feed(initial); }
  feed(chunk: Buffer): void {
    this.input = Buffer.concat([this.input, chunk]);
    while (this.input.length >= 2) {
      const opcode = this.input[0] & 15; let size = this.input[1] & 127, offset = 2;
      if (size === 126) { if (this.input.length < 4) return; size = this.input.readUInt16BE(2); offset = 4; }
      if (size === 127) { if (this.input.length < 10) return; size = Number(this.input.readBigUInt64BE(2)); offset = 10; }
      if (this.input.length < size + offset) return;
      const bytes = this.input.subarray(offset, offset + size); this.input = this.input.subarray(offset + size);
      if (opcode === 1) this.records.push(JSON.parse(bytes.toString()));
      if (opcode === 8) this.records.push({ close: bytes.length >= 2 ? bytes.readUInt16BE(0) : 1005 });
      if (opcode === 9) this.socket.write(masked(bytes, 10));
      for (const waiter of this.waiters) waiter();
    }
  }
  async take(predicate: (value: any) => boolean): Promise<any> {
    return new Promise((resolve, reject) => {
      const check = () => { const index = this.records.findIndex(predicate); if (index >= 0) { const [result] = this.records.splice(index, 1); clearTimeout(timer); this.waiters.delete(check); resolve(result); } };
      const timer = setTimeout(() => { this.waiters.delete(check); reject(new Error("Phone socket response timeout")); }, 4000);
      this.waiters.add(check); check();
    });
  }
  method(method: string): Promise<any> { return this.take((record) => record.method === method); }
  call(method: string, params: unknown): Promise<any> {
    const id = randomUUID(); this.socket.write(masked(JSON.stringify({ jsonrpc: "2.0", id, method, params })));
    return this.take((record) => record.id === id);
  }
}
async function upgrade(f: { port: number }, ticket: string, extra: Record<string, string | undefined> = {}): Promise<{ status: number; headers: string; client?: Client }> {
  const headers: Record<string, string | undefined> = { Host: `127.0.0.1:${f.port}`, Origin: ORIGIN, Connection: "Upgrade", Upgrade: "websocket",
    "Sec-WebSocket-Version": "13", "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==", "Sec-WebSocket-Protocol": `synchord.phone.v1, auth.${ticket}`, ...extra };
  return new Promise((resolve, reject) => {
    const socket = createConnection({ host: "127.0.0.1", port: f.port }); sockets.push(socket);
    let data: Buffer = Buffer.alloc(0);
    const receive = (chunk: Buffer) => {
      data = Buffer.concat([data, chunk]); const offset = data.indexOf("\r\n\r\n"); if (offset < 0) return;
      socket.off("data", receive); const text = data.subarray(0, offset).toString(); const status = Number(text.split(" ")[1]);
      const client = status === 101 ? new Client(socket, data.subarray(offset + 4)) : undefined;
      resolve({ status, headers: text, client });
    };
    socket.on("data", receive); socket.on("error", reject);
    socket.on("connect", () => socket.write(`GET /phone/api/v1/ws HTTP/1.1\r\n${Object.entries(headers).filter(([, value]) => value !== undefined).map(([key, value]) => `${key}: ${value}\r\n`).join("")}\r\n`));
  });
}
const ticket = async (f: Awaited<ReturnType<typeof fixture>>) => (await http(f, "ws-ticket", {})).json.ticket as string;
async function open(f: Awaited<ReturnType<typeof fixture>>) { const result = await upgrade(f, await ticket(f)); expect(result.status).toBe(101); return result.client!; }
const event = (id: string, seq: number) => ({ event: { sessionId: id, seq, turnId: "active", event: { type: "agent_message_chunk", text: `chunk-${seq}` } } });

describe("phone read APIs and live events", () => {
  it("projects all five Agents/projects/archived sessions and allows only the eleven read methods", async () => {
    const f = await fixture(); expect((await http(f, "bootstrap")).json.features).toEqual(["pairing", "sessions", "runs", "quota"]);
    const list = await rpc(f, "session.list"); expect(list.status).toBe(200); expect(list.json.result.sessions.map((item: any) => item.agent)).toEqual(["codex", "claude", "antigravity", "grok", "muse"]);
    expect(list.json.result.sessions[1].archived).toBe(true);
    expect(list.json.result.sessions[0]).toMatchObject({ live: true, activeTurnId: "active", actions: { start: { available: false }, steer: { available: false } } });
    expect(list.json.result.sessions[0].tasks).toBeUndefined();
    const sessionId = f.service.sessions[0].sessionId;
    for (const [method, params] of [["session.inspect", { sessionId }], ["session.events", { sessionId, afterSeq: 0 }], ["session.readToolImage", { sessionId, imageId: "image" }], ["session.readToolOutput", { sessionId, toolCallId: "tool" }], ["task.list", {}], ["task.read", { sessionId, taskId: "task" }], ["session.subagents.list", { sessionId }], ["session.subagents.read", { sessionId, subagentId: "child" }], ["session.quota", { sessionId }], ["session.quota", { sessionId, refresh: true }], ["session.launchOptions", { sessionId }]] as const) {
      const reply = await rpc(f, method, params); expect(reply.status).toBe(200); expect(reply.json.result).toBeDefined();
    }
    // The allowance as the desktop's context control reads it; a refresh is the Agent asked again, never a model turn.
    expect(f.service.calls.filter((call) => call.method === "session.quota").map((call) => call.params)).toEqual([{ sessionId, refresh: false }, { sessionId, refresh: true }]);
    const tasks = (await rpc(f, "task.list")).json.result;
    expect(tasks.sessions[0].tasks).toBeNull(); expect(tasks.workflows).toMatchObject({ observing: false, unavailableReason: expect.any(String) });
    // The list and the runs are read in the background; neither is a phone's call.
    const background = (call: { method: string }) => call.method !== "session.list" && call.method !== "run.list";
    const before = f.service.calls.filter(background).length;
    for (const method of ["turn.start", "turn.cancel", "turn.steer", "approval.respond", "input.respond", "task.stop", "workflow.stop", "session.open", "state.snapshot", "settings.update", "workspace.readFile", "agent.login", "git.commit"]) expect((await rpc(f, method)).json.error.code).toBe(-32601);
    expect(f.service.calls.filter(background)).toHaveLength(before);
  });
  // The phone's allowance sheet failed on an
  // Antigravity conversation a sign-in had closed. agentd keeps a reading for
  // running conversations only; the desktop's context control then shows the
  // Agent's account reading, and so does the phone.
  it("reads the Agent's account allowance for a conversation not running, as the desktop does", async () => {
    const f = await fixture(), sessionId = f.service.sessions[2].sessionId;
    f.service.override((method, params) => {
      if (method === "session.quota") return Promise.reject(new AgentdRpcError(-32001, "session not found"));
      if (method === "agent.health") return Promise.resolve({ agents: [{ id: params.agents[0], available: true, auth: "signed_in",
        quotas: [{ label: "Gemini Pro", remainingPercent: 40, resetsAt: "2026-11-15T00:00:00Z" }], detail: "", actions: [] }] });
      return undefined;
    });
    const health = () => f.service.calls.filter((call) => call.method === "agent.health").map((call) => call.params);
    const reply = await rpc(f, "session.quota", { sessionId });
    expect(reply.json.result.quota).toMatchObject({ status: "ready", windows: [{ label: "Gemini Pro", remainingPercent: 40 }], readAtMs: expect.any(Number) });
    expect(health()).toEqual([{ agents: ["antigravity"] }]);
    // Opened again, the account's reading stands; asked again, the Agent is asked.
    expect((await rpc(f, "session.quota", { sessionId })).json.result.quota.windows).toHaveLength(1);
    expect(health()).toHaveLength(1);
    await rpc(f, "session.quota", { sessionId, refresh: true });
    expect(health()).toHaveLength(2);
    // A conversation the desktop does not have stays the error it was.
    expect((await rpc(f, "session.quota", { sessionId: randomUUID() })).json.error.code).toBe(-32001);
    expect(health()).toHaveLength(2);
  });
  // With WSL's and Windows' services, a stopped
  // conversation's allowance is its own side's account, not the side in front's.
  it("asks the side a conversation not running belongs to for its Agent's allowance", async () => {
    const f = await fixture(), session = f.service.sessions[2];
    const asked: string[] = [];
    (f.service.bridge as unknown as { callForPath?: (path: string, method: string, params: unknown) => Promise<unknown> }).callForPath = async (path, method, params) => {
      asked.push(`${method} ${path}`);
      return await f.service.bridge.call(method, params);
    };
    f.service.override((method, params) => {
      if (method === "session.quota") return Promise.reject(new AgentdRpcError(-32001, "session not found"));
      if (method === "agent.health") return Promise.resolve({ agents: [{ id: params.agents[0], available: true, auth: "signed_in",
        quotas: [{ label: "Gemini Pro", remainingPercent: 40, resetsAt: "2026-11-15T00:00:00Z" }], detail: "", actions: [] }] });
      return undefined;
    });
    expect((await rpc(f, "session.quota", { sessionId: session.sessionId })).json.result.quota.windows).toHaveLength(1);
    expect(asked).toEqual([`agent.health ${session.workspacePath}`]);
  });
  // A project has a name of its own. The phone is told
  // it with each of the project's conversations, and shows it for the folder's.
  it("names a conversation's project where the computer has named it", async () => {
    const f = await fixture();
    expect((await rpc(f, "session.list")).json.result.sessions[0].projectName).toBeUndefined();
    f.service.override((method) => method === "session.list" ? Promise.resolve({ sessions: f.service.sessions,
      projects: [{ workspaceRoot: "project", workspacePath: "/agent/workspace", lastOpenedAtUnixMs: 1, name: " Synchord desktop ", folders: ["/agent/workspace", "/agent/docs"] }] }) : undefined);
    // A new service generation reads the catalog again.
    f.service.reconnect();
    await vi.waitFor(async () => expect((await rpc(f, "session.list")).json.result.sessions.map((item: any) => item.projectName)).toEqual(Array(5).fill("Synchord desktop")));
    expect((await rpc(f, "session.list")).json.result.projects[0]).toMatchObject({ name: " Synchord desktop ", folders: ["/agent/workspace", "/agent/docs"] });
  });
  it("validates params before dispatch, retains safe structured codes, and rejects oversized replies", async () => {
    const f = await fixture(), sessionId = f.service.sessions[0].sessionId;
    const invalid = [["session.list", { sessionId }], ["session.inspect", { sessionId, deferStart: true }], ["session.events", { sessionId, afterSeq: -1 }], ["session.events", { sessionId, afterSeq: 2 ** 54 }], ["session.readToolImage", { sessionId, imageId: "" }], ["session.readToolOutput", { sessionId, toolCallId: "tool", path: "private" }], ["task.list", { sessionId: null }], ["task.read", { sessionId, taskId: "" }], ["session.subagents.list", { sessionId, subagentId: "child" }], ["session.subagents.read", { sessionId, subagentId: "" }], ["session.subagents.read", { sessionId, subagentId: "a\u0000b" }], ["session.subagents.read", { sessionId }],
      ["session.quota", {}], ["session.quota", { sessionId, refresh: "yes" }], ["session.quota", { sessionId, windows: [] }]];
    // The list and the runs are read in the background, on their own clock: neither is a phone's call.
    const asked = () => f.service.calls.filter((call) => call.method !== "session.list" && call.method !== "run.list").length;
    const before = asked();
    for (const [method, params] of invalid) expect((await rpc(f, method as string, params)).json.error.code).toBe(-32602);
    expect(asked()).toBe(before);
    const missing = await rpc(f, "session.inspect", { sessionId: "missing" }); expect(missing.json.error.code).toBe(-32004); expect(JSON.stringify(missing.json)).not.toContain("vendor stderr");
    f.service.override((method) => method === "session.events" ? Promise.resolve({ text: "x".repeat(16 * 1024 * 1024) }) : undefined);
    expect((await rpc(f, "session.events", { sessionId, afterSeq: 0 })).json.error.code).toBe(-32045);
    f.service.disconnect();
    expect((await rpc(f, "session.list")).status).toBe(503); expect((await http(f, "bootstrap")).status).toBe(200);
  });
  it("caps eight in-flight RPCs per device and rechecks revocation before returning data", async () => {
    const f = await fixture(), sessionId = f.service.sessions[0].sessionId;
    const release: ((value: unknown) => void)[] = [];
    f.service.override((method) => method === "session.events" ? new Promise((resolve) => release.push(resolve)) : undefined);
    const reads = Array.from({ length: 8 }, () => rpc(f, "session.events", { sessionId, afterSeq: 0 }));
    await expect.poll(() => release.length).toBe(8);
    expect((await rpc(f, "session.events", { sessionId, afterSeq: 0 })).status).toBe(429);
    await f.gateway.revokeDevice(f.device.id); for (const resolve of release) resolve({ events: [] });
    expect((await Promise.all(reads)).map((reply) => reply.status)).toEqual(Array(8).fill(401));
  });
  it("issues one-use origin-bound expiring tickets and selects only the public subprotocol", async () => {
    const f = await fixture(), value = await ticket(f);
    expect((await upgrade(f, value, { Origin: "https://attacker.example" })).status).toBe(403);
    expect((await upgrade(f, value, { "Sec-WebSocket-Version": "12" })).status).toBe(400);
    const accepted = await upgrade(f, value, { "Sec-WebSocket-Extensions": "permessage-deflate; client_max_window_bits" });
    expect(accepted.status).toBe(101); expect(accepted.headers).toContain("Sec-WebSocket-Protocol: synchord.phone.v1"); expect(accepted.headers).not.toContain(value); expect(accepted.headers).not.toContain("Extensions");
    expect((await accepted.client!.method("phone.hello")).params).toMatchObject({ protocolVersion: 1, serverId: f.serverId });
    const initial = await accepted.client!.method("phone.state"); expect(initial.params.pending).toEqual([]); expect(initial.params.workflows.observing).toBe(false);
    expect((await upgrade(f, value)).status).toBe(401);
    const expired = await ticket(f); f.advance(30000); expect((await upgrade(f, expired)).status).toBe(401);
    expect((await http(f, "ws-ticket", { unexpected: true })).status).toBe(400);
  });
  it("limits sockets/tickets and revokes tickets plus all device sockets", async () => {
    const f = await fixture(); const clients = await Promise.all(Array.from({ length: 4 }, () => open(f)));
    const pending = await ticket(f); expect((await upgrade(f, pending)).status).toBe(429);
    await f.gateway.revokeDevice(f.device.id);
    for (const client of clients) expect((await client.take((record) => record.close)).close).toBe(4403);
    expect((await upgrade(f, pending)).status).toBe(401);
    const g = await fixture(); for (let i = 0; i < 8; i++) await ticket(g);
    expect((await http(g, "ws-ticket", {})).status).toBe(429);
    g.advance(30000); expect((await http(g, "ws-ticket", {})).status).toBe(201);
  });
  it("buffers newly watched events before captured heads and acknowledges before flushing them", async () => {
    const f = await fixture(), client = await open(f), id = f.service.sessions[0].sessionId;
    let resolveHead: ((value: unknown) => void) | undefined;
    f.service.override((method) => method === "session.inspect" ? new Promise((resolve) => { resolveHead = resolve; }) : undefined);
    const watching = client.call("phone.watch", { sessionIds: [id] });
    await expect.poll(() => Boolean(resolveHead)).toBe(true);
    f.service.notify("session.event", event(id, 4)); f.service.notify("session.event", event(id, 5));
    expect(client.records.some((record) => record.method === "session.event")).toBe(false);
    resolveHead!({ session: f.service.sessions[0], snapshot: snapshot(f.service.sessions[0]) });
    expect((await watching).result).toEqual({ sessionIds: [id], heads: { [id]: 3 } });
    expect((await client.method("session.event")).params.event.seq).toBe(4); expect((await client.method("session.event")).params.event.seq).toBe(5);
    f.service.notify("session.event", event(f.service.sessions[1].sessionId, 4));
    expect((await client.call("phone.unwatch", { sessionIds: [id] })).result.sessionIds).toEqual([]);
    f.service.notify("session.event", event(id, 6));
    expect((await client.call("phone.ping", { nonce: "checkpoint" })).result.pong).toBe("checkpoint");
    expect(client.records.some((record) => record.method === "session.event")).toBe(false);
    expect((await client.call("turn.start", { sessionId: id, prompt: "no" })).error.code).toBe(-32601);
  });
  it("validates every watch before changing the set and clears watches on a new service generation", async () => {
    const f = await fixture(), client = await open(f), id = f.service.sessions[0].sessionId;
    expect((await client.call("phone.watch", { sessionIds: [id, "missing"] })).error.code).toBe(-32004);
    expect((await client.call("phone.unwatch", { sessionIds: [] })).result.sessionIds).toEqual([]);
    expect((await client.call("phone.watch", { sessionIds: [id, id] })).error.code).toBe(-32602);
    expect((await client.call("phone.watch", { sessionIds: Array(9).fill(id) })).error.code).toBe(-32602);
    await client.call("phone.watch", { sessionIds: [id] }); f.service.reconnect();
    f.service.notify("session.event", event(id, 9)); await client.call("phone.ping", { nonce: "after-reconnect" });
    expect(client.records.some((record) => record.method === "session.event")).toBe(false);
    const state = await client.take((record) => record.method === "phone.state" && record.params.service.connectionId === f.service.bridge.connectionId);
    expect(state.params.pending).toEqual([]);
  });
  it("publishes only live requests, dismisses desktop answers/withdrawals, and preserves opaque generation identity", async () => {
    const f = await fixture(), client = await open(f), sessionId = f.service.sessions[0].sessionId;
    const approval = { sessionId, turnId: "active", approvalId: "permission", title: "Allow", options: [] };
    f.service.request(1, "approval.request", approval);
    const pending = (await client.method("approval.request")).params; expect(pending.requestId).toMatch(/^[0-9a-f-]{36}$/); expect(pending.id).toBeUndefined();
    const state = await client.take((record) => record.method === "phone.state" && record.params.pending.length === 1);
    expect(state.params.catalog?.sessions[0].pending.approvals ?? 1).toBe(1);
    f.service.settle(1); expect((await client.method("approval.dismiss")).params).toEqual({ requestId: pending.requestId, approvalId: "permission", reason: "answered" });
    const question = { sessionId, inputId: "trust", title: "Trust folder", fields: [] };
    f.service.request(2, "input.request", question); await client.method("input.request");
    f.service.notify("input.dismiss", { inputId: "trust" }); expect((await client.method("input.dismiss")).params.reason).toBe("withdrawn");
    f.service.request(1, "approval.request", approval); const old = (await client.method("approval.request")).params.requestId;
    f.service.disconnect(); expect((await client.method("approval.dismiss")).params.reason).toBe("service_disconnected");
    const disconnected = await client.take((record) => record.method === "phone.state" && !record.params.service.connected);
    if (disconnected.params.catalog) expect(disconnected.params.catalog.sessions[0]).toMatchObject({ live: null, runtime: null });
    f.service.reconnect(); f.service.request(1, "approval.request", approval);
    expect((await client.method("approval.request")).params.requestId).not.toBe(old);
  });
  it("sends initial pending state without historical request replay and dismisses both connected devices", async () => {
    const f = await fixture(), sessionId = f.service.sessions[0].sessionId;
    f.service.request(7, "approval.request", { sessionId, turnId: "active", approvalId: "live", title: "Allow", options: [] });
    const a = await open(f), b = await open(f);
    const initial = await a.method("phone.state"); const second = await b.method("phone.state");
    expect(initial.params.pending).toHaveLength(1); expect(second.params.pending).toEqual(initial.params.pending);
    await a.call("phone.ping", { nonce: "barrier" });
    expect(a.records.some((record) => record.method === "approval.request")).toBe(false);
    f.service.settle(7);
    for (const client of [a, b]) expect((await client.method("approval.dismiss")).params.reason).toBe("answered");
    f.service.request(8, "input.request", { sessionId, inputId: "folder-trust", title: "Trust", fields: [] });
    await a.method("input.request");
    f.service.notify("session.event", { event: { sessionId, turnId: "active", seq: 4, event: { type: "turn_completed", status: "completed", stop_reason: "done" } } });
    await a.call("phone.ping", { nonce: "turn-ended" });
    expect(a.records.some((record) => record.method === "input.dismiss")).toBe(false);
    f.service.notify("session.released", { sessionId }); expect((await a.method("input.dismiss")).params.reason).toBe("withdrawn");
  });
  it("cancels a watch crossing a service generation and drops its buffered events", async () => {
    const f = await fixture(), client = await open(f), id = f.service.sessions[0].sessionId;
    let resolveHead: ((value: unknown) => void) | undefined;
    f.service.override((method) => method === "session.inspect" ? new Promise((resolve) => { resolveHead = resolve; }) : undefined);
    const watching = client.call("phone.watch", { sessionIds: [id] }); await expect.poll(() => Boolean(resolveHead)).toBe(true);
    f.service.notify("session.event", event(id, 4)); f.service.reconnect();
    resolveHead!({ session: f.service.sessions[0], snapshot: snapshot(f.service.sessions[0]) });
    expect((await watching).error.code).toBe(-32041);
    expect((await client.call("phone.unwatch", { sessionIds: [] })).result.sessionIds).toEqual([]);
    expect(client.records.some((record) => record.method === "session.event")).toBe(false);
  });
  it("discards tickets and sockets when disabled and uses a new boot on re-enable", async () => {
    const f = await fixture(), client = await open(f), pending = await ticket(f);
    const before = (await client.method("phone.hello")).params.bootId;
    await f.gateway.configure({ enabled: false });
    expect((await client.take((record) => record.close)).close).toBe(1001);
    await f.gateway.configure({ enabled: true }); expect((await upgrade(f, pending)).status).toBe(401);
    expect((await http(f, "bootstrap")).json.bootId).not.toBe(before);
  });
  it("clears old decisions atomically before publishing a replacement connection state", async () => {
    const f = await fixture(), client = await open(f), sessionId = f.service.sessions[0].sessionId;
    f.service.request(1, "approval.request", { sessionId, turnId: "active", approvalId: "old", title: "Allow", options: [] });
    f.service.request(2, "input.request", { sessionId, inputId: "old", title: "Trust", fields: [] });
    await client.method("approval.request"); await client.method("input.request");
    f.service.reconnect(); const generation = f.service.bridge.connectionId;
    await client.call("phone.ping", { nonce: "replacement-state-barrier" });
    const states = client.records.filter((record) => record.method === "phone.state" && record.params.service.connectionId === generation);
    expect(states.length).toBeGreaterThan(0);
    expect(states.every((record) => record.params.pending.length === 0)).toBe(true);
  });
  it("invalidates tickets and sockets on origin changes and refuses malformed application messages", async () => {
    const f = await fixture(), client = await open(f), pending = await ticket(f);
    await f.gateway.configure({ publicOrigin: "https://changed.example.ts.net" });
    expect((await client.take((record) => record.close)).close).toBe(4403);
    expect((await upgrade(f, pending, { Origin: "https://changed.example.ts.net" })).status).toBe(401);
    const g = await fixture(), malformed = await open(g); malformed.socket.write(masked("[]"));
    expect((await malformed.take((record) => record.close)).close).toBe(1008);
  });
});
