// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionEvent } from "../generated/SessionEvent";
import { LocaleProvider } from "../locale";
import type { PhoneAgent, PhoneCatalog, PhoneSessionSummary, PhoneSessionView, PhoneState } from "../phoneContract";
import { ConversationSettings, SettingsChip, currentConfigOptions } from "./ConversationSettings";
import { PhoneRpcError, type Gateway } from "./gateway";
import { fitted, imageName, roomFor, type PickedImage } from "./images";
import { NewConversation, effortsFor, firstAgent } from "./NewConversation";

const images = vi.hoisted(() => ({ next: [] as Array<PickedImage | Error> }));
vi.mock("./images", async (original) => ({
  ...(await original<typeof import("./images")>()),
  imageForTurn: vi.fn(async () => { const item = images.next.shift(); if (!item || item instanceof Error) throw item ?? new Error("none"); return item; }),
}));
import { SessionScreen } from "./SessionScreen";
import type { PhoneSocket } from "./socket";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); images.next = []; });

const SHOP = "/home/you/projects/shop", SITE = "/home/you/projects/site";
const summary = (overrides: Partial<PhoneSessionSummary> = {}): PhoneSessionSummary => ({
  sessionId: "s1", workspaceRoot: SITE, workspacePath: SITE, agent: "codex", agentVersion: "1", transport: "native", title: "Fix login",
  favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 10, runtime: "ready", live: true, pending: { approvals: 0, inputs: 0 },
  actions: { start: { available: true }, cancel: { available: false }, steer: { available: false } }, ...overrides,
} as PhoneSessionSummary);
const catalog: PhoneCatalog = {
  projects: [{ workspaceRoot: SITE, workspacePath: SITE, lastOpenedAtUnixMs: 1 }, { workspaceRoot: SHOP, workspacePath: SHOP, lastOpenedAtUnixMs: 5 }],
  sessions: [summary(), summary({ sessionId: "s2", agent: "claude", updatedAtUnixMs: 20 })],
} as unknown as PhoneCatalog;
const agent = (overrides: Partial<PhoneAgent>): PhoneAgent => ({
  id: "claude", name: "Claude Code", available: true, models: ["opus", "haiku"], reasoningEfforts: ["low", "high"],
  modelReasoningEfforts: [{ model: "haiku", efforts: [] }], permissionModes: [{ value: "default", name: "Default" }, { value: "bypassPermissions", name: "Bypass permissions" }],
  dangerousPermissionModes: ["bypassPermissions"], launch: { model: true, reasoningEffort: true, permissionMode: true }, ...overrides,
});
const agents = [agent({}), agent({ id: "codex", name: "Codex", permissionModes: [], dangerousPermissionModes: [], launch: { model: true, reasoningEffort: true, permissionMode: false } }),
  agent({ id: "grok", name: "Grok Build", available: false })];

function phoneGateway(answer: (method: string, params: Record<string, unknown>) => unknown) {
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const gateway = { rpc: vi.fn(async (method: string, params: Record<string, unknown>) => {
    calls.push({ method, params });
    const value = answer(method, params);
    if (value instanceof Error) throw value;
    return value;
  }) } as unknown as Gateway;
  return { gateway, calls };
}

describe("a new conversation from the phone", () => {
  it("uses the catalog order and makes a leaving model's notice readable", async () => {
    const listed = agent({
      id: "antigravity", name: "Antigravity",
      models: ["Gemini 3.8 Flash (High)", "Gemini 3.6 Flash (Low)"],
      modelDetails: [
        { id: "Gemini 3.8 Flash (High)", name: "Gemini 3.8 Flash (High)" },
        { id: "Gemini 3.6 Flash (Low)", name: "Gemini 3.6 Flash (Low)", description: "Leaving Soon · Start using Gemini 3.8 Flash." },
      ],
    });
    const { gateway } = phoneGateway(() => ({ agents: [listed] }));
    render(<LocaleProvider locale="en"><NewConversation catalog={catalog} gateway={gateway} onClose={vi.fn()} onCreated={vi.fn()} /></LocaleProvider>);
    const select = await screen.findByLabelText<HTMLSelectElement>("Model");
    expect([...select.options].map(option => option.value)).toEqual(["", "Gemini 3.8 Flash (High)", "Gemini 3.6 Flash (Low)"]);
    expect(select.options[2].text).toContain("Leaving Soon");
    fireEvent.change(select, { target: { value: "Gemini 3.6 Flash (Low)" } });
    expect(screen.getByText("Leaving Soon · Start using Gemini 3.8 Flash.")).toBeTruthy();
  });

  it("starts in the latest project with the latest conversation's Agent, the Agent's defaults unless chosen", async () => {
    const { gateway, calls } = phoneGateway((method) => method === "agent.list" ? { agents } : method === "session.create" ? { sessionId: "new" } : { turnId: "t1" });
    const onCreated = vi.fn();
    render(<LocaleProvider locale="en"><NewConversation catalog={catalog} gateway={gateway} onClose={vi.fn()} onCreated={onCreated} /></LocaleProvider>);
    const project = await screen.findByLabelText("Project") as HTMLSelectElement;
    expect(project.value).toBe(SHOP);
    expect((screen.getByLabelText("Agent") as HTMLSelectElement).value).toBe("claude");
    expect(screen.getByRole("option", { name: "Grok Build (not available)" })).toHaveProperty("disabled", true);
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "opus" } });
    fireEvent.change(screen.getByLabelText("Reasoning effort"), { target: { value: "high" } });
    fireEvent.change(screen.getByLabelText("First message"), { target: { value: "Add Apple Pay" } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(onCreated).toHaveBeenCalledWith("new"));
    expect(calls.slice(1)).toEqual([
      { method: "session.create", params: { workspacePath: SHOP, agent: "claude", model: "opus", reasoningEffort: "high" } },
      { method: "turn.start", params: { sessionId: "new", prompt: "Add Apple Pay" } },
    ]);
  });

  it("asks to confirm a mode without approvals, and waits for an Agent still coming up", async () => {
    let refusals = 2;
    const { gateway, calls } = phoneGateway((method) => {
      if (method === "agent.list") return { agents };
      if (method === "session.create") return { sessionId: "new" };
      return refusals-- > 0 ? new PhoneRpcError(-32041, "This conversation is not ready to start a turn.") : { turnId: "t1" };
    });
    const onCreated = vi.fn();
    render(<LocaleProvider locale="en"><NewConversation catalog={catalog} gateway={gateway} onClose={vi.fn()} onCreated={onCreated} /></LocaleProvider>);
    fireEvent.change(await screen.findByLabelText("Permission mode"), { target: { value: "bypassPermissions" } });
    fireEvent.change(screen.getByLabelText("First message"), { target: { value: "Go" } });
    const start = screen.getByRole("button", { name: "Start" });
    expect(start).toHaveProperty("disabled", true);
    fireEvent.click(screen.getByRole("checkbox", { name: /without asking/ }));
    fireEvent.click(start);
    await waitFor(() => expect(onCreated).toHaveBeenCalledWith("new"), { timeout: 5000 });
    expect(calls.filter((call) => call.method === "session.create")).toEqual([{ method: "session.create", params: { workspacePath: SHOP, agent: "claude", permissionMode: "bypassPermissions", acknowledged: true } }]);
    expect(calls.filter((call) => call.method === "turn.start")).toHaveLength(3);
  });

  it("says so when the conversation started and the message did not go, and sends it again into the same one", async () => {
    let fail = true;
    const { gateway, calls } = phoneGateway((method) => method === "agent.list" ? { agents } : method === "session.create" ? { sessionId: "new" }
      : fail ? new PhoneRpcError(-32603, "Synchord could not complete this request.") : { turnId: "t1" });
    const onCreated = vi.fn();
    render(<LocaleProvider locale="zh-Hans"><NewConversation catalog={catalog} gateway={gateway} onClose={vi.fn()} onCreated={onCreated} /></LocaleProvider>);
    fireEvent.change(await screen.findByLabelText("第一条消息"), { target: { value: "开始" } });
    fireEvent.click(screen.getByRole("button", { name: "开始" }));
    expect((await screen.findByRole("alert")).textContent).toContain("对话已经开始，但消息没发出去");
    expect((screen.getByLabelText("Agent") as HTMLSelectElement).disabled).toBe(true);
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "开始" }));
    await waitFor(() => expect(onCreated).toHaveBeenCalledWith("new"));
    expect(calls.filter((call) => call.method === "session.create")).toHaveLength(1);
  });

  it("follows the desktop's rules for efforts and the first Agent", () => {
    expect(effortsFor(agents[0], "haiku")).toEqual([]);
    expect(effortsFor(agents[0], "opus")).toEqual(["low", "high"]);
    expect(firstAgent(agents, catalog)?.id).toBe("claude");
    expect(firstAgent(agents, { ...catalog, sessions: [summary({ agent: "grok", updatedAtUnixMs: 99 }), ...catalog.sessions] })?.id).toBe("claude");
    expect(firstAgent([agents[2]], catalog)).toBeUndefined();
  });
});

describe("a conversation's model and effort on the phone", () => {
  const options = [
    { id: "model", name: "Model", currentValue: "opus", choices: [{ value: "opus", name: "Opus" }, { value: "haiku", name: "Haiku" }], changeBehavior: "live" as const },
    { id: "reasoning_effort", name: "Effort", currentValue: "high", choices: [{ value: "low", name: "Low" }, { value: "high", name: "High" }], changeBehavior: "live" as const },
    { id: "mode", name: "Mode", currentValue: "default", choices: [{ value: "default", name: "Default" }], changeBehavior: "live" as const },
  ];

  it("are read from the state, then from what the Agent said after it", () => {
    const view = { snapshot: { seq: 5, configOptions: options } } as unknown as PhoneSessionView;
    const changed = (seq: number, value: string): SessionEvent => ({ sessionId: "s1", seq, event: { type: "config_options_changed", config_options: [{ ...options[0], currentValue: value }] } } as unknown as SessionEvent);
    expect(currentConfigOptions(view, [changed(4, "haiku")])[0].currentValue).toBe("opus");
    expect(currentConfigOptions(view, [changed(4, "haiku"), changed(6, "haiku")])[0].currentValue).toBe("haiku");
    expect(currentConfigOptions(undefined, [])).toEqual([]);
  });

  it("are changed in their sheet, once the turn is over", async () => {
    const { gateway, calls } = phoneGateway(() => ({ configId: "model", value: "haiku" }));
    const onChanged = vi.fn(async () => undefined);
    const onOpen = vi.fn();
    render(<LocaleProvider locale="en"><SettingsChip onOpen={onOpen} options={options} /></LocaleProvider>);
    fireEvent.click(screen.getByRole("button", { name: "Model and effort" }));
    expect(screen.getByText("Opus · High")).toBeTruthy();
    expect(onOpen).toHaveBeenCalled();
    cleanup();
    render(<LocaleProvider locale="en"><ConversationSettings gateway={gateway} onChanged={onChanged} onClose={vi.fn()} options={options} running={false} sessionId="s1" /></LocaleProvider>);
    expect(screen.queryByLabelText("Mode")).toBeNull();
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "haiku" } });
    await waitFor(() => expect(onChanged).toHaveBeenCalled());
    expect(calls).toEqual([{ method: "session.configure", params: { sessionId: "s1", configId: "model", value: "haiku" } }]);
    cleanup();
    render(<LocaleProvider locale="en"><ConversationSettings gateway={gateway} onChanged={onChanged} onClose={vi.fn()} options={options} running sessionId="s1" /></LocaleProvider>);
    expect((screen.getByLabelText("Model") as HTMLSelectElement).disabled).toBe(true);
    expect(screen.getByText("Change these once this turn ends.")).toBeTruthy();
  });
});

describe("photos from the phone", () => {
  const photo = (name: string, bytes = 1000): PickedImage => ({ id: name, name, url: `blob:${name}`, bytes, attachment: { type: "image", name, media_type: "image/jpeg", data_base64: "AAAA" } });
  const state = (overrides: Partial<PhoneSessionSummary> = {}): PhoneState => ({
    revision: 1, service: { connected: true, connectionId: "c1" }, catalog: { projects: catalog.projects, sessions: [summary(overrides)] } as unknown as PhoneCatalog,
    pending: [], tasks: [], workflows: { revision: 0, observing: false, runs: [] },
  });

  function conversation(accepts: boolean, overrides: Partial<PhoneSessionSummary> = {}) {
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: vi.fn(() => "blob:x"), revokeObjectURL: vi.fn() }));
    const { gateway, calls } = phoneGateway((method) => method === "session.inspect"
      ? { session: summary(overrides), snapshot: { seq: 0, workspacePath: SITE, turns: [], configOptions: [], acceptsImagePrompts: accepts }, live: true }
      : method === "session.events" ? { events: [], hasMore: false } : { turnId: "t1" });
    const socket = { generation: 1, open: true, watch: vi.fn(async () => ({ sessionIds: ["s1"], heads: { s1: 0 } })), unwatch: vi.fn(async () => ({})) } as unknown as PhoneSocket;
    render(<LocaleProvider locale="en"><SessionScreen feeds={new Set()} gateway={gateway} onBack={vi.fn()} operations pending={[]} sessionId="s1" socket={socket} state={state(overrides)} /></LocaleProvider>);
    return calls;
  }

  it("go with a new message, words or not, where the Agent takes images", async () => {
    const calls = conversation(true);
    const add = await screen.findByRole("button", { name: "Add photos" });
    images.next = [photo("a.jpg"), photo("b.jpg")];
    const input = add.parentElement!.querySelector("input[type=file]") as HTMLInputElement;
    await act(async () => { fireEvent.change(input, { target: { files: [new File(["a"], "a.jpg", { type: "image/jpeg" }), new File(["b"], "b.jpg", { type: "image/jpeg" })] } }); });
    const shown = await screen.findAllByRole("img", { name: /\.jpg/ });
    expect(shown).toHaveLength(2);
    fireEvent.click(within(shown[1].closest("li")!).getByRole("button", { name: "Remove this photo" }));
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(calls.some((call) => call.method === "turn.start")).toBe(true));
    expect(calls.find((call) => call.method === "turn.start")!.params).toEqual({ sessionId: "s1", prompt: "", attachments: [photo("a.jpg").attachment] });
    await waitFor(() => expect(screen.queryAllByRole("img", { name: /\.jpg/ })).toHaveLength(0));
  });

  it("are not offered where the Agent takes none, and say why one cannot go", async () => {
    conversation(false);
    await screen.findByRole("button", { name: "Send" });
    expect(screen.queryByRole("button", { name: "Add photos" })).toBeNull();
    cleanup();
    conversation(true);
    const add = await screen.findByRole("button", { name: "Add photos" });
    images.next = [new (await import("./images")).ImageRefused("unreadable")];
    const input = add.parentElement!.querySelector("input[type=file]") as HTMLInputElement;
    await act(async () => { fireEvent.change(input, { target: { files: [new File(["x"], "x.heic", { type: "image/heic" })] } }); });
    expect((await screen.findByRole("alert")).textContent).toBe("That file is not a photo this phone can read.");
  });

  it("stay within the desktop's limits", () => {
    expect(roomFor([], Array.from({ length: 8 }, (_, index) => photo(`${index}`)))).toBeUndefined();
    expect(roomFor([photo("a")], Array.from({ length: 8 }, (_, index) => photo(`${index}`)))).toBe("count");
    expect(roomFor([photo("a", 5 * 1024 * 1024)], [photo("b", 4 * 1024 * 1024)])).toBe("total");
    expect(fitted(4032, 3024)).toEqual({ width: 2048, height: 1536 });
    expect(fitted(1179, 2556)).toEqual({ width: 945, height: 2048 });
    expect(fitted(800, 600)).toEqual({ width: 800, height: 600 });
    expect(imageName("IMG_0001.HEIC", "image/jpeg")).toBe("IMG_0001.jpg");
    expect(imageName("folder/shot.png", "image/png")).toBe("shot.png");
  });
});
