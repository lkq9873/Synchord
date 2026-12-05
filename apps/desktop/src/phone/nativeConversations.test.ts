import { describe, expect, it } from "vitest";
import type { PhoneAgent, PhoneCreateSessionParams, PhoneSessionView, PhoneState } from "../phoneContract";
import type { SessionConfigOption } from "../generated/SessionConfigOption";
import { PhoneConversations } from "../../../../packages/phone-client/conversations";
import { effortsFor, modelsFor } from "../../../../packages/phone-client/conversationChoices";
import { RPC_ERRORS, type Gateway } from "../../../../packages/phone-client/gateway";
import type { PhoneActionObservation } from "../../../../packages/phone-client/operations";

const copy = <T,>(value: T): T => JSON.parse(JSON.stringify(value)) as T;
const agents: PhoneAgent[] = [{ id: "antigravity", name: "Antigravity", available: true, models: ["Gemini 3.8 Flash (High)", "Gemini 3.6 Flash (High)"],
  modelDetails: [{ id: "Gemini 3.8 Flash (High)", name: "Gemini 3.8 Flash", aliases: ["Gemini 3.8 Flash (Medium)", "Gemini 3.8 Flash (Low)"] },
    { id: "Gemini 3.6 Flash (High)", name: "Gemini 3.6 Flash", aliases: ["Gemini 3.6 Flash (Low)"], description: "Leaving Soon · Choose a newer model" }],
  reasoningEfforts: ["low", "medium", "high"], modelReasoningEfforts: [{ model: "", efforts: ["low", "medium", "high"] },
    { model: "Gemini 3.8 Flash (High)", efforts: ["low", "medium", "high"] }, { model: "Gemini 3.6 Flash (Low)", efforts: ["low", "high"] }],
  permissionModes: [{ value: "default", name: "Default" }, { value: "autonomous", name: "Act without asking" }], dangerousPermissionModes: ["autonomous"],
  launch: { model: true, reasoningEffort: true, permissionMode: true } }];
const options: SessionConfigOption[] = [{ id: "model", name: "Model", currentValue: "old", choices: [{ value: "old", name: "Old", description: "Leaving Soon" }, { value: "new", name: "New" }], changeBehavior: "live" },
  { id: "reasoning_effort", name: "Effort", currentValue: "high", choices: [{ value: "low", name: "Low" }, { value: "high", name: "High" }], changeBehavior: "live" }];

function setup() {
  const state: PhoneState = { revision: 1, service: { connected: true, connectionId: "service" }, pending: [], tasks: [],
    workflows: { revision: 0, observing: false, runs: [] }, catalog: { projects: [{ workspaceRoot: "project", workspacePath: "/project", lastOpenedAtUnixMs: 0 }],
      sessions: [{ sessionId: "session", workspaceRoot: "project", workspacePath: "/project", title: "Fixture", agent: "antigravity", agentVersion: "fixture",
        transport: "antigravity_server", favorite: false, archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0, runtime: "ready", live: true,
        pending: { approvals: 0, inputs: 0 }, actions: { start: { available: true }, steer: { available: false }, cancel: { available: false } } }] } };
  const observe: PhoneActionObservation = { foreground: true, socketOpen: true, socketGeneration: 1, bootstrapGeneration: 1, stateGeneration: 1,
    bootstrap: { bootId: "boot", features: ["operations"] }, state };
  let generation = 1, id = 0;
  const listed = copy(agents), settings = copy(options);
  const calls: Array<{ method: string; params: Record<string, unknown>; id?: string }> = [];
  const defaultReply = (method: string, params: Record<string, unknown>): unknown => method === "agent.list" ? { agents: listed }
    : method === "session.inspect" ? { session: { sessionId: "session" }, snapshot: { seq: 1, configOptions: settings } }
      : method === "session.create" ? { sessionId: "created" } : { configId: params.configId, value: params.value };
  let reply: (method: string, params: Record<string, unknown>) => unknown = defaultReply;
  const rpc: Gateway["rpc"] = async <T,>(method: string, params: Record<string, unknown>, commandId?: string): Promise<T> => {
    calls.push({ method, params: copy(params), id: commandId }); return await reply(method, params) as T;
  };
  const client = new PhoneConversations({ rpc }, { rpc }, () => observe, () => generation, () => `command-${++id}`);
  return { client, observe, state, listed, settings, calls, defaultReply, reply(value: typeof reply) { reply = value; }, nextGeneration() { generation++; } };
}
const draft: PhoneCreateSessionParams = { workspacePath: "/project", agent: "antigravity" };

describe("native conversation creation and choices", () => {
  it("omits empty selections, keeps defaults with the Agent, and never starts a prompt by creating", async () => {
    const f = setup(); await f.client.loadAgents();
    const editable = { ...draft, model: "", reasoningEffort: "", permissionMode: "" };
    const command = f.client.prepareCreate(editable);
    editable.model = "edited";
    await expect(command.run()).resolves.toEqual({ sessionId: "created" });
    expect(f.calls.filter((call) => call.id)).toEqual([{ method: "session.create", params: draft, id: "command-1" }]);
    expect(f.calls.some((call) => call.method === "turn.start")).toBe(false);
  });

  it("uses the shared menu order/notices and preserves a saved legacy variant in launch parameters", async () => {
    const f = setup(); const listed = await f.client.loadAgents();
    const choices = modelsFor(listed[0], "Gemini 3.6 Flash (Low)");
    expect(choices.map((choice) => choice.name)).toEqual(["Gemini 3.8 Flash", "Gemini 3.6 Flash"]);
    expect(choices[1]).toMatchObject({ value: "Gemini 3.6 Flash (Low)", description: "Leaving Soon · Choose a newer model" });
    expect(effortsFor(listed[0], choices[1].value)).toEqual(["low", "high"]);
    await expect(f.client.prepareCreate({ ...draft, model: choices[1].value, reasoningEffort: "low" }).run()).resolves.toEqual({ sessionId: "created" });
    expect(f.calls.at(-1)!.params.model).toBe("Gemini 3.6 Flash (Low)");
  });

  it.each(["project", "model", "effort", "permission", "unavailable", "unsupported"])("refuses a creation with an invalid %s before dispatch", async (kind) => {
    const f = setup();
    if (kind === "unavailable") f.listed[0].available = false;
    if (kind === "unsupported") f.listed[0].launch.model = false;
    await f.client.loadAgents();
    const input = kind === "project" ? { ...draft, workspacePath: "/unknown" } : kind === "model" ? { ...draft, model: "invented" }
      : kind === "effort" ? { ...draft, reasoningEffort: "invented" } : kind === "permission" ? { ...draft, permissionMode: "invented" }
        : kind === "unsupported" ? { ...draft, model: f.listed[0].models[0] } : draft;
    expect(() => f.client.prepareCreate(input)).toThrow(); expect(f.calls.some((call) => call.id)).toBe(false);
  });

  it("requires an explicit confirmation of a mode that bypasses approvals", async () => {
    const f = setup(); await f.client.loadAgents();
    expect(() => f.client.prepareCreate({ ...draft, permissionMode: "autonomous" })).toThrow(/Confirm it first/);
    await f.client.prepareCreate({ ...draft, permissionMode: "autonomous", acknowledged: true }).run();
    expect(f.calls.at(-1)!.params).toEqual({ ...draft, permissionMode: "autonomous", acknowledged: true });
  });

  it("coalesces Agent reads and does not let a displayed catalog mutate admission", async () => {
    const f = setup(); let resolve!: (value: unknown) => void;
    f.reply(() => new Promise((done) => { resolve = done; }));
    const a = f.client.loadAgents(), b = f.client.loadAgents(); expect(a).toBe(b);
    resolve({ agents: f.listed }); const displayed = await a;
    displayed[0].models.push("invented"); f.client.agentCatalog()![0].models.push("another");
    expect(() => f.client.prepareCreate({ ...draft, model: "invented" })).toThrow(/model/);
    expect(f.calls).toHaveLength(1);
  });

  it("rechecks removed projects and Agent choices immediately before a prepared creation", async () => {
    const f = setup(); await f.client.loadAgents();
    const command = f.client.prepareCreate(draft);
    f.state.catalog!.projects = [];
    await expect(command.run()).rejects.toThrow(/project/);
    expect(command.status).toBe("ready"); expect(f.calls.some((call) => call.id)).toBe(false);
  });

  it("retries a lost creation reply under its original id even after projects or metadata disappear", async () => {
    const f = setup(); await f.client.loadAgents(); const command = f.client.prepareCreate(draft);
    f.reply(() => { throw new TypeError("Lost"); });
    await expect(command.run()).rejects.toThrow("Lost");
    f.state.catalog = null; f.client.invalidate(); f.reply(f.defaultReply);
    await expect(command.run()).resolves.toEqual({ sessionId: "created" });
    expect(f.calls.filter((call) => call.id).map((call) => call.id)).toEqual(["command-1", "command-1"]);
  });

  it("rejects late metadata from a previous generation without replacing the current catalog", async () => {
    const f = setup(); let resolve!: (value: unknown) => void;
    f.reply(() => new Promise((done) => { resolve = done; }));
    const old = f.client.loadAgents(); const failed = expect(old).rejects.toThrow(/connection changed/);
    f.nextGeneration(); f.reply(f.defaultReply); await f.client.loadAgents();
    resolve({ agents: [{ ...f.listed[0], available: false }] }); await failed;
    expect(f.client.agentCatalog()![0].available).toBe(true);
  });

  it.each([{}, { sessionId: "" }, { sessionId: ["created"] }])("keeps a malformed creation acknowledgement terminally unknown: %j", async (reply) => {
    const f = setup(); await f.client.loadAgents(); f.reply(() => reply);
    const command = f.client.prepareCreate(draft);
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(command.status).toBe("unknown"); expect(f.calls.filter((call) => call.id)).toHaveLength(1);
  });
});

describe("native in-place conversation settings", () => {
  it("requires fresh settings and keeps dormant sessions on their existing identity", async () => {
    const f = setup(); f.state.catalog!.sessions[0].live = false;
    expect(() => f.client.prepareConfigure("session", "model", "new")).toThrow(/Read.*settings/);
    await f.client.loadSettings("session");
    await expect(f.client.prepareConfigure("session", "model", "new").run()).resolves.toEqual({ configId: "model", value: "new" });
    expect(f.calls.at(-1)!.params.sessionId).toBe("session");
    f.nextGeneration(); expect(() => f.client.prepareConfigure("session", "model", "old")).toThrow(/Read.*settings/);
  });

  it("coalesces settings reads and rejects background reads without a network call", async () => {
    const f = setup(); let resolve!: (value: unknown) => void;
    f.reply(() => new Promise((done) => { resolve = done; }));
    const a = f.client.loadSettings("session"), b = f.client.loadSettings("session"); expect(a).toBe(b);
    resolve(f.defaultReply("session.inspect", {})); await a;
    f.observe.foreground = false;
    await expect(f.client.loadAgents()).rejects.toThrow(/Return to the app/);
    await expect(f.client.loadSettings("session")).rejects.toThrow(/Return to the app/);
    expect(f.calls).toHaveLength(1);
  });

  it.each(["running", "new conversation", "choice", "setting", "recovery"])("refuses a setting with %s unavailable", async (kind) => {
    const f = setup();
    if (kind === "new conversation") f.settings[0].changeBehavior = "new_session";
    if (kind === "recovery") f.reply((method, params) => method === "session.inspect" ? { ...(f.defaultReply(method, params) as PhoneSessionView), unavailableReason: "Recover on the desktop" } : f.defaultReply(method, params));
    await f.client.loadSettings("session");
    if (kind === "running") Object.assign(f.state.catalog!.sessions[0], { runtime: "running", activeTurnId: "turn" });
    expect(() => f.client.prepareConfigure("session", kind === "setting" ? "permission_mode" as "model" : "model", kind === "choice" ? "invented" : "new")).toThrow();
    expect(f.calls.some((call) => call.id)).toBe(false);
  });

  it("merges a config event arriving during inspection and ignores older replay afterward", async () => {
    const f = setup(); let resolve!: (value: unknown) => void;
    f.reply(() => new Promise((done) => { resolve = done; }));
    const reading = f.client.loadSettings("session");
    const changed = [{ ...f.settings[0], currentValue: "new", choices: [{ value: "new", name: "New" }] }];
    f.client.observeEvent({ sessionId: "session", seq: 2, event: { type: "config_options_changed", config_options: changed } });
    resolve(f.defaultReply("session.inspect", {}));
    expect(await reading).toEqual(changed);
    f.client.observeEvent({ sessionId: "session", seq: 1, event: { type: "config_options_changed", config_options: f.settings } });
    expect(f.client.settings("session")).toEqual(changed);
    expect(() => f.client.prepareConfigure("session", "model", "old")).toThrow(/choice/);
  });

  // The ring at the conversation's head: the desktop's
  // cached reading, or the Agent asked again; an older reply never wins.
  it("reads the conversation's allowance, refreshes it on request and keeps the newer of two readings", async () => {
    const f = setup();
    const reading = (revision: number, remaining: number) => ({ quota: { revision, status: "ready", windows: [{ label: "Five hour", remainingPercent: remaining }], readAtMs: revision } });
    f.reply((method, params) => method === "session.quota" ? reading(params.refresh ? 3 : 2, params.refresh ? 40 : 80) : f.defaultReply(method, params));
    expect(f.client.quota("session")).toBeUndefined();
    expect((await f.client.loadQuota("session"))?.windows[0].remainingPercent).toBe(80);
    expect((await f.client.loadQuota("session", true))?.windows[0].remainingPercent).toBe(40);
    expect(f.calls.filter((call) => call.method === "session.quota").map((call) => call.params)).toEqual([{ sessionId: "session" }, { sessionId: "session", refresh: true }]);
    f.reply((method, params) => method === "session.quota" ? reading(1, 99) : f.defaultReply(method, params));
    expect((await f.client.loadQuota("session"))?.revision).toBe(3);
    // No reading at all is said as none, not as an empty allowance.
    f.nextGeneration();
    f.reply((method, params) => method === "session.quota" ? { quota: null } : f.defaultReply(method, params));
    expect(await f.client.loadQuota("session")).toBeNull();
    expect(f.client.quota("session")).toBeNull();
    // Nothing is read for a conversation the phone does not know, nor in the background.
    await expect(f.client.loadQuota("elsewhere")).rejects.toThrow();
    f.observe.foreground = false;
    await expect(f.client.loadQuota("session")).rejects.toThrow(/Return to the app/);
  });

  it("rechecks a config event between pressing submit and dispatch", async () => {
    const f = setup(); await f.client.loadSettings("session");
    const command = f.client.prepareConfigure("session", "model", "new"), sending = command.run();
    f.client.observeEvent({ sessionId: "session", seq: 2, event: { type: "config_options_changed", config_options: [{ ...f.settings[0], choices: [{ value: "old", name: "Old" }] }] } });
    await expect(sending).rejects.toThrow(/choice/);
    expect(f.calls.some((call) => call.id)).toBe(false);
  });

  it.each([{ configId: "model", value: "other" }, { configId: "other", value: "new" }, { configId: "model" }])("does not accept a different or incomplete setting acknowledgement: %j", async (reply) => {
    const f = setup(); await f.client.loadSettings("session"); f.reply(() => reply);
    const command = f.client.prepareConfigure("session", "model", "new");
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(command.status).toBe("unknown");
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(f.calls.filter((call) => call.id)).toHaveLength(1);
  });
});
