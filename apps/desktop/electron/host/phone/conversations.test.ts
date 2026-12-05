import { afterEach, describe, expect, it } from "vitest";

import type { AgentDescriptor } from "../../../src/generated/AgentDescriptor";
import { PHONE_IMAGE_LIMITS } from "../../../src/phoneContract";
import { createSessionParams, phoneAgent } from "./conversations";
import { gatewayFixture, rpc } from "./testOperations";

const closers: Array<() => Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0)) await close(); });

const PROJECT = "/home/you/projects/shop";
const agents: AgentDescriptor[] = [
  { id: "claude", name: "Claude Code", available: true, capabilities: ["model_selection", "reasoning_effort", "launch_permission_mode"],
    models: ["opus", "haiku"], reasoningEfforts: ["low", "high"], modelReasoningEfforts: [{ model: "haiku", efforts: [] }],
    permissionModes: [{ value: "default", name: "Default" }, { value: "bypassPermissions", name: "Bypass permissions" }] },
  { id: "muse", name: "Muse Code", available: true, capabilities: ["model_selection"], models: ["muse-1"], reasoningEfforts: [],
    transports: [
      { id: "native", name: "MSP", available: true, preferred: false, capabilities: ["model_selection"], models: ["muse-1"], reasoningEfforts: [], description: "" },
      { id: "acp", name: "ACP", available: true, preferred: true, capabilities: ["model_selection", "reasoning_effort"], models: ["muse-2"], reasoningEfforts: ["low"], description: "" },
    ] },
  { id: "grok", name: "Grok Build", available: false, capabilities: [], models: [], reasoningEfforts: [] },
] as AgentDescriptor[];

/** The fixture service, with the Agents, a project and a conversation's settings to read. */
async function fixture(snapshot: Record<string, unknown> = {}) {
  const f = await gatewayFixture();
  closers.push(f.close);
  const created: unknown[] = [];
  f.service.override((method, params) => {
    if (method === "agent.list") return { agents, cachedAtUnixMs: 1 };
    if (method === "session.list") return { projects: [{ workspaceRoot: "shop", workspacePath: PROJECT, lastOpenedAtUnixMs: 1 }], sessions: f.service.sessions };
    if (method === "session.create") { created.push(params); return { snapshot: { ...f.service.snapshot(), sessionId: "new-session" } }; }
    if (method === "session.inspect" && params.sessionId === "session") return { session: f.service.sessions[0], snapshot: { ...f.service.snapshot(), ...snapshot } };
    if (method === "session.setConfigOption") return { configOptions: [] };
    return undefined;
  });
  return { ...f, created };
}

describe("the Agents as the phone may start them", () => {
  // No side is the default: a new conversation in a project
  // lists the Agents of the side it runs on, which the host asks.
  it("are the side's a project runs on, where the desktop runs two services", async () => {
    const f = await fixture();
    const asked: string[] = [];
    (f.service.bridge as unknown as { callForPath?: (path: string, method: string, params: unknown) => Promise<unknown> }).callForPath = async (path, method, params) => {
      asked.push(`${method} ${path} ${JSON.stringify(params)}`);
      return { agents: [{ ...agents[0], available: false }], cachedAtUnixMs: 1 };
    };
    const listed = (await rpc(f, "agent.list", { workspacePath: "C:\\work\\site" })).json.result.agents;
    expect(asked).toEqual(['agent.list C:\\work\\site {"cached":true}']);
    expect(listed.map((agent: { id: string; available: boolean }) => [agent.id, agent.available])).toEqual([["claude", false]]);
    // Without a folder, the side in front's, as before; a folder that is no text is refused.
    expect((await rpc(f, "agent.list", {})).json.result.agents).toHaveLength(3);
    expect((await rpc(f, "agent.list", { workspacePath: 3 })).json.error.code).toBe(-32602);
  });

  it("are each on the desktop's transport, with what it offers and the modes that need confirming", async () => {
    const f = await fixture();
    const listed = (await rpc(f, "agent.list", {})).json.result.agents;
    expect(listed.map((agent: { id: string }) => agent.id)).toEqual(["claude", "muse", "grok"]);
    expect(listed[0]).toMatchObject({ launch: { model: true, reasoningEffort: true, permissionMode: true }, dangerousPermissionModes: ["bypassPermissions"] });
    expect(listed[0]).not.toHaveProperty("transport");
    expect(listed[1]).toMatchObject({ transport: "acp", models: ["muse-2"], reasoningEfforts: ["low"], launch: { model: true, reasoningEffort: true, permissionMode: false } });
    expect(listed[2].available).toBe(false);
    // The saved discovery: no Agent is probed for the phone.
    expect(f.service.sent.find((frame) => frame.method === "agent.list").params).toEqual({ cached: true });
  });

  it("are read as the desktop reads a transport it would not start", () => {
    const unavailable = phoneAgent({ ...agents[1], transports: agents[1].transports!.map((transport) => ({ ...transport, available: transport.id !== "acp" })) });
    expect(unavailable).toMatchObject({ transport: "native", available: true, models: ["muse-1"] });
  });
});

describe("a new conversation from the phone", () => {
  it("accepts a retained variant and the default model's real efforts after rows are grouped", () => {
    const agent: AgentDescriptor = { ...agents[0], id: "antigravity", name: "Antigravity",
      models: ["Gemini 3.8 Flash (High)", "Gemini 3.1 Pro (High)"],
      modelDetails: [{ id: "Gemini 3.8 Flash (High)", name: "Gemini 3.8 Flash", aliases: ["Gemini 3.8 Flash (Low)"] }],
      modelReasoningEfforts: [
        { model: "", efforts: ["low", "medium", "high"] },
        { model: "Gemini 3.8 Flash (Low)", efforts: ["low", "medium", "high"] },
        { model: "Gemini 3.1 Pro (High)", efforts: ["low", "high"] },
      ],
    };
    const catalog = { projects: [{ workspaceRoot: PROJECT, workspacePath: PROJECT, lastOpenedAtUnixMs: 1 }], sessions: [] };
    expect(createSessionParams({ workspacePath: PROJECT, agent: agent.id, reasoningEffort: "low" }, catalog, [agent]))
      .toEqual({ workspacePath: PROJECT, agent: agent.id, reasoningEffort: "low" });
    expect(createSessionParams({ workspacePath: PROJECT, agent: agent.id, model: "Gemini 3.8 Flash (Low)", reasoningEffort: "high" }, catalog, [agent]))
      .toMatchObject({ model: "Gemini 3.8 Flash (Low)", reasoningEffort: "high" });
    expect(() => createSessionParams({ workspacePath: PROJECT, agent: agent.id, model: "Gemini 3.1 Pro (High)", reasoningEffort: "medium" }, catalog, [agent])).toThrow("does not take that reasoning effort");
    expect(() => createSessionParams({ workspacePath: PROJECT, agent: agent.id, model: "invented variant" }, catalog, [agent])).toThrow("does not offer");
  });

  it("starts in a project the desktop has, with the Agent's own defaults or the choices it offers", async () => {
    const f = await fixture();
    expect((await rpc(f, "session.create", { workspacePath: PROJECT, agent: "claude" })).json.result).toEqual({ sessionId: "new-session" });
    expect((await rpc(f, "session.create", { workspacePath: PROJECT, agent: "claude", model: "opus", reasoningEffort: "high", permissionMode: "default" })).json.result).toEqual({ sessionId: "new-session" });
    expect((await rpc(f, "session.create", { workspacePath: PROJECT, agent: "muse", model: "muse-2" })).json.result).toEqual({ sessionId: "new-session" });
    expect(f.created).toEqual([
      { workspacePath: PROJECT, agent: "claude" },
      { workspacePath: PROJECT, agent: "claude", model: "opus", reasoningEffort: "high", permissionMode: "default" },
      { workspacePath: PROJECT, agent: "muse", model: "muse-2", transport: "acp" },
    ]);
  });

  it("refuses what the desktop would not offer, and a mode without approvals unless confirmed", async () => {
    const f = await fixture();
    for (const params of [
      { workspacePath: "/elsewhere", agent: "claude" },
      { workspacePath: PROJECT, agent: "grok" },
      { workspacePath: PROJECT, agent: "copilot" },
      { workspacePath: PROJECT, agent: "claude", model: "sonnet" },
      { workspacePath: PROJECT, agent: "claude", model: "haiku", reasoningEffort: "high" },
      { workspacePath: PROJECT, agent: "claude", permissionMode: "plan" },
      { workspacePath: PROJECT, agent: "claude", permissionMode: "bypassPermissions" },
      { workspacePath: PROJECT, agent: "claude", model: "opus\n" },
    ]) expect((await rpc(f, "session.create", params)).json.error.code).toBe(-32602);
    expect(f.created).toEqual([]);
    expect((await rpc(f, "session.create", { workspacePath: PROJECT, agent: "claude", permissionMode: "bypassPermissions", acknowledged: true })).json.result).toEqual({ sessionId: "new-session" });
    expect(f.created).toEqual([{ workspacePath: PROJECT, agent: "claude", permissionMode: "bypassPermissions" }]);
  });
});

describe("a conversation's model and effort from the phone", () => {
  const options = [
    { id: "model", name: "Model", currentValue: "opus", choices: [{ value: "opus", name: "Opus" }, { value: "haiku", name: "Haiku" }], changeBehavior: "live" },
    { id: "reasoning_effort", name: "Effort", currentValue: "high", choices: [{ value: "low", name: "Low" }, { value: "high", name: "High" }], changeBehavior: "live" },
    { id: "mode", name: "Mode", currentValue: "default", choices: [{ value: "default", name: "Default" }], changeBehavior: "live" },
  ];

  it("changes a choice the conversation offers, once it is idle, and answers with that choice only", async () => {
    const f = await fixture({ configOptions: options });
    expect((await rpc(f, "session.configure", { sessionId: "session", configId: "model", value: "haiku" })).json.result).toEqual({ configId: "model", value: "haiku" });
    expect(f.service.sent.find((frame) => frame.method === "session.setConfigOption").params).toEqual({ sessionId: "session", configId: "model", value: "haiku" });
    for (const params of [
      { sessionId: "session", configId: "model", value: "sonnet" },
      { sessionId: "session", configId: "mode", value: "default" },
      { sessionId: "session", configId: "permission_mode", value: "bypassPermissions" },
    ]) expect((await rpc(f, "session.configure", params)).json.error.code).toBe(-32602);
    Object.assign(f.service.sessions[0], { runtime: "running", activeTurnId: "turn" });
    expect((await rpc(f, "session.configure", { sessionId: "session", configId: "reasoning_effort", value: "low" })).json.error.code).toBe(-32041);
  });

  it("starts a conversation opened from its record first, and refuses a setting that takes a new one", async () => {
    const f = await fixture({ configOptions: [{ ...options[0], changeBehavior: "new_session" }, options[1]] });
    f.service.sessions[0].live = false;
    expect((await rpc(f, "session.configure", { sessionId: "session", configId: "reasoning_effort", value: "low" })).json.result).toEqual({ configId: "reasoning_effort", value: "low" });
    expect(f.service.sent.find((frame) => frame.method === "session.open").params).toEqual({ sessionId: "session", allowReplacement: false });
    expect((await rpc(f, "session.configure", { sessionId: "session", configId: "model", value: "haiku" })).json.error.code).toBe(-32602);
  });
});

describe("images from the phone", () => {
  const image = (bytes: number, name = "photo.jpg") => ({ type: "image", name, media_type: "image/jpeg", data_base64: Buffer.alloc(bytes, 7).toString("base64") });

  it("go with a turn, words or not, where the Agent takes images", async () => {
    const f = await fixture({ acceptsImagePrompts: true });
    expect((await rpc(f, "turn.start", { sessionId: "session", prompt: "", attachments: [image(1024)] })).json.result).toEqual({ turnId: "turn" });
    expect(f.service.sent.find((frame) => frame.method === "turn.start").params).toEqual({ sessionId: "session", prompt: "", attachments: [image(1024)] });
  });

  it("are refused where the Agent takes none, past the desktop's limits, or when they are not images", async () => {
    const plain = await fixture({ acceptsImagePrompts: false });
    expect((await rpc(plain, "turn.start", { sessionId: "session", prompt: "Look", attachments: [image(16)] })).json.error.code).toBe(-32602);
    const f = await fixture({ acceptsImagePrompts: true });
    for (const attachments of [
      [image(PHONE_IMAGE_LIMITS.imageBytes + 1)],
      // Each within its limit, together past the total (and the request still within its own).
      [image(2.8 * 1024 * 1024, "a.jpg"), image(2.8 * 1024 * 1024, "b.jpg"), image(2.8 * 1024 * 1024, "c.jpg")],
      Array.from({ length: PHONE_IMAGE_LIMITS.count + 1 }, (_, index) => image(16, `${index}.jpg`)),
      [{ ...image(16), media_type: "image/svg+xml" }],
      [{ ...image(16), name: "../photo.jpg" }],
      [{ ...image(16), type: "text", text: "x" }],
      [{ ...image(16), data_base64: "not base64!" }],
    ]) expect((await rpc(f, "turn.start", { sessionId: "session", prompt: "Look", attachments })).json.error.code).toBe(-32602);
    // No words and no images is no turn.
    expect((await rpc(f, "turn.start", { sessionId: "session", prompt: " ", attachments: [] })).json.error.code).toBe(-32602);
    expect(plain.service.sent.concat(f.service.sent).some((frame) => frame.method === "turn.start")).toBe(false);
  });

  it("travel in a request only a paired phone may make that large", async () => {
    const f = await fixture({ acceptsImagePrompts: true });
    const big = [image(3 * 1024 * 1024, "a.jpg"), image(3 * 1024 * 1024, "b.jpg")];
    expect((await rpc(f, "turn.start", { sessionId: "session", prompt: "Two photos", attachments: big })).json.result).toEqual({ turnId: "turn" });
  });
});
