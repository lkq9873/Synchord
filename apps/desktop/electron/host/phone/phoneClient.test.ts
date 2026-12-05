import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionEvent } from "../../../src/generated/SessionEvent";
import { SessionFeed, type FeedState } from "../../../src/phone/feed";
import { CommandId, Gateway, GatewayError, PhoneRpcError, RPC_ERRORS, pairDevice } from "../../../src/phone/gateway";
import { disableNotifications, enableNotifications } from "../../../src/phone/notifications";
import { PhoneSocket, type SocketHandlers, type SocketStatus } from "../../../src/phone/socket";
import type { PhonePending, PhoneState } from "../../../src/phoneContract";
import { workflowSummaries } from "../../../src/phoneWorkflows";
import type { SequentialRun } from "../../../src/sequentialWorkflow";
import { approval, gatewayFixture, ORIGIN } from "./testOperations";
import { pushSubscription, testEncryption } from "./testPush";

/*
 * The phone page's own client (`src/phone`) against this gateway, over real
 * HTTP and a real WebSocket on loopback: what each side takes the other to
 * say is otherwise written twice and checked against stand-ins of itself.
 */

type Fixture = Awaited<ReturnType<typeof gatewayFixture>>;
/** What a call was refused with: the computer's code, whichever kind of refusal. */
const refusal = (call: Promise<unknown>) => call.then(() => { throw new Error("The computer took it."); }, (cause: PhoneRpcError | GatewayError) => cause);
const closers: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  for (const close of closers.splice(0).reverse()) await close();
  vi.unstubAllGlobals();
});

/** The page's `fetch`: a browser names the page's origin on anything but a read. */
function pageFetch(port: number, lose?: (path: string, init?: RequestInit) => boolean): typeof fetch {
  return async (input, init) => {
    const read = (init?.method ?? "GET") === "GET";
    const response = await fetch(`http://127.0.0.1:${port}${String(input)}`, {
      ...init, headers: { ...(init?.headers as Record<string, string> | undefined), ...(read ? {} : { Origin: ORIGIN }) },
    });
    // Reached and done there, but the answer never arrives: a phone going out of range.
    if (lose?.(String(input), init)) throw new TypeError("Load failed");
    return response;
  };
}

async function phone(options: Parameters<typeof gatewayFixture>[0] = {}, lose?: Parameters<typeof pageFetch>[1]) {
  const f = await gatewayFixture(options);
  closers.push(() => f.close());
  const request = pageFetch(f.port, lose);
  const { code } = await f.gateway.createPairingCode();
  const paired = await pairDevice(code, "iPhone", request);
  const gateway = new Gateway(paired.token, request);
  return { f, gateway, paired, request };
}

function connect(f: Fixture, gateway: Gateway) {
  const statuses: SocketStatus[] = [];
  const states: PhoneState[] = [];
  const events: SessionEvent[] = [];
  const requests: PhonePending[] = [];
  const dismissed: Array<[string, string]> = [];
  const frames: Array<Record<string, any>> = [];
  const made: WebSocket[] = [];
  const feeds = new Set<SessionFeed>();
  const handlers: SocketHandlers = {
    status: (status) => statuses.push(status),
    state: (state) => states.push(state),
    event: (event) => { events.push(event); for (const feed of feeds) feed.receive(event); },
    request: (pending) => requests.push(pending),
    dismiss: (requestId, reason) => dismissed.push([requestId, reason]),
  };
  const socket = new PhoneSocket(gateway, handlers, (url, protocols) => {
    // Node's WebSocket takes the headers a browser sets by itself.
    const next = new WebSocket(url, { protocols, headers: { Origin: ORIGIN } } as unknown as string[]);
    next.addEventListener("message", (message) => frames.push(JSON.parse(String(message.data))));
    made.push(next);
    return next;
  }, `http://127.0.0.1:${f.port}`);
  closers.push(() => socket.stop());
  socket.start();
  return { socket, statuses, states, events, requests, dismissed, frames, made, feeds };
}

describe("the phone page's client and the gateway", () => {
  it("pairs, connects, stays connected through a wake, and follows a conversation", async () => {
    const { f, gateway, paired } = await phone();
    const bootstrap = await gateway.bootstrap();
    expect(bootstrap).toMatchObject({ protocolVersion: 1, device: { id: paired.device.id, name: "iPhone" }, service: { connected: true } });
    expect(bootstrap.features).toEqual(expect.arrayContaining(["pairing", "sessions", "operations", "workflows"]));

    const live = connect(f, gateway);
    await expect.poll(() => live.statuses.at(-1)).toBe("open");
    await expect.poll(() => live.states.at(-1)?.catalog?.sessions.map((session) => session.sessionId)).toEqual(["session"]);

    // Back in the foreground: the gateway answers the ping, and the connection is kept.
    live.socket.wake();
    await expect.poll(() => live.frames.some((frame) => typeof frame.result?.pong === "string")).toBe(true);
    expect(live.made).toHaveLength(1);
    expect(live.statuses.at(-1)).toBe("open");

    // History up to the head the watch reports, then what arrives live, each once.
    f.service.sessions[0].seq = 2;
    const recorded = [
      { sessionId: "session", seq: 1, turnId: "turn", event: { type: "turn_started", prompt: "Why does login fail?", attachments: [] } },
      { sessionId: "session", seq: 2, turnId: "turn", event: { type: "agent_message_chunk", text: "The cookie is never set." } },
    ];
    f.service.override((method) => method === "session.events" ? { events: recorded, hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false } : undefined);
    let shown: FeedState = { events: [], loading: true };
    const feed = new SessionFeed({
      get generation() { return live.socket.generation; },
      get open() { return live.socket.open; },
      watch: (sessionIds) => live.socket.watch(sessionIds),
      unwatch: (sessionIds) => live.socket.unwatch(sessionIds),
      rpc: (method, params) => gateway.rpc(method, params),
    }, "session", (state) => { shown = state; });
    live.feeds.add(feed);
    await feed.sync();
    expect(shown.error).toBeUndefined();
    expect(shown.view?.session.sessionId).toBe("session");
    expect(shown.events.map((event) => event.seq)).toEqual([1, 2]);
    f.service.emit({ jsonrpc: "2.0", method: "session.event", params: { event: { sessionId: "session", seq: 3, turnId: "turn", event: { type: "agent_message_chunk", text: " Fixed." } } } });
    await expect.poll(() => shown.events.map((event) => event.seq)).toEqual([1, 2, 3]);
    feed.stop();
  });

  it("does a command once, however often the phone has to ask", async () => {
    let lost = 0;
    const { f, gateway } = await phone({}, (path, init) => path.endsWith("/rpc") && String(init?.body).includes("turn.start") && lost++ === 0);
    const command = new CommandId();
    const send = () => command.run<{ turnId: string }>(gateway, "turn.start", { sessionId: "session", prompt: "Continue with the fix." });
    await expect(send()).rejects.toThrow("Load failed");
    await expect(send()).resolves.toEqual({ turnId: "turn" });
    expect(f.service.sent.filter((frame) => frame.method === "turn.start")).toHaveLength(1);
    // The turn it started takes more words, and a stop, by its own id.
    await expect(new CommandId().run(gateway, "turn.steer", { sessionId: "session", turnId: "turn", prompt: "Also the tests." })).resolves.toEqual({ accepted: true });
    await expect(new CommandId().run(gateway, "turn.cancel", { sessionId: "session", turnId: "turn" })).resolves.toEqual({ cancelled: true });
    // Refused for a turn that is not the conversation's: the computer's own words and code.
    const refused = await refusal(new CommandId().run(gateway, "turn.cancel", { sessionId: "session", turnId: "turn" }));
    expect(refused).toBeInstanceOf(PhoneRpcError);
    expect(refused.code).toBe(RPC_ERRORS.capabilityUnavailable);
  });

  it("starts a conversation, changes its model and sends photos, as the page asks", async () => {
    const { f, gateway } = await phone();
    const project = "/home/you/projects/shop";
    const created: unknown[] = [];
    f.service.override((method, params) => {
      if (method === "agent.list") return { agents: [{ id: "codex", name: "Codex", available: true, capabilities: ["model_selection", "reasoning_effort"], models: ["gpt-5"], reasoningEfforts: ["low", "high"] }] };
      if (method === "session.list") return { projects: [{ workspaceRoot: "shop", workspacePath: project, lastOpenedAtUnixMs: 1 }], sessions: f.service.sessions };
      if (method === "session.create") { created.push(params); return { snapshot: { ...f.service.snapshot(), sessionId: "session" } }; }
      if (method === "session.inspect") return { session: f.service.sessions[0], snapshot: { ...f.service.snapshot(), acceptsImagePrompts: true,
        configOptions: [{ id: "model", name: "Model", currentValue: "gpt-5", choices: [{ value: "gpt-5", name: "GPT-5" }, { value: "gpt-5-mini", name: "GPT-5 mini" }], changeBehavior: "live" }] } };
      if (method === "session.setConfigOption") return { configOptions: [] };
      return undefined;
    });
    const { agents } = await gateway.rpc<{ agents: Array<{ id: string; launch: { model: boolean } }> }>("agent.list", {});
    expect(agents).toEqual([expect.objectContaining({ id: "codex", launch: { model: true, reasoningEffort: true, permissionMode: false } })]);
    await expect(new CommandId().run(gateway, "session.create", { workspacePath: project, agent: "codex", model: "gpt-5", reasoningEffort: "high" })).resolves.toEqual({ sessionId: "session" });
    expect(created).toEqual([{ workspacePath: project, agent: "codex", model: "gpt-5", reasoningEffort: "high" }]);
    await expect(new CommandId().run(gateway, "session.configure", { sessionId: "session", configId: "model", value: "gpt-5-mini" })).resolves.toEqual({ configId: "model", value: "gpt-5-mini" });
    // Photos, larger than any other request the page makes.
    const photo = { type: "image", name: "screen.png", media_type: "image/png", data_base64: Buffer.alloc(2 * 1024 * 1024, 1).toString("base64") };
    await expect(new CommandId().run(gateway, "turn.start", { sessionId: "session", prompt: "", attachments: [photo, { ...photo, name: "two.png" }] })).resolves.toEqual({ turnId: "turn" });
    expect(f.service.sent.find((frame) => frame.method === "turn.start").params.attachments.map((item: { name: string }) => item.name)).toEqual(["screen.png", "two.png"]);
    // Refused in the computer's words and code: a project it does not have.
    const refused = await refusal(new CommandId().run(gateway, "session.create", { workspacePath: "/elsewhere", agent: "codex" }));
    expect(refused).toBeInstanceOf(PhoneRpcError);
    expect(refused.code).toBe(-32602);
  });

  // Antigravity runs on its desktop server since 1.9.0: one route, models
  // named by their labels, no effort apart from the model, three modes.
  it("starts an Antigravity conversation on its desktop server, answers its approval and stops it", async () => {
    const { f, gateway } = await phone();
    const live = connect(f, gateway);
    await expect.poll(() => live.statuses.at(-1)).toBe("open");
    const project = "/home/you/projects/shop";
    const models = ["Gemini 3.6 Flash (Low)", "Gemini 3.6 Flash (High)"];
    const modes = [{ value: "full-access", name: "Full access" }, { value: "always-approve", name: "Automatic in sandbox" }, { value: "ask", name: "Ask before actions" }];
    const server = (available: boolean) => ({ id: "antigravity", name: "Antigravity", available, capabilities: ["model_selection", "approvals", "launch_permission_mode"], models: available ? models : [], reasoningEfforts: [], permissionModes: modes,
      transports: [{ id: "antigravity_server", name: "Antigravity desktop server", available, preferred: true, capabilities: ["model_selection", "approvals", "launch_permission_mode"], models: available ? models : [], reasoningEfforts: [], description: "" }] });
    let installed = true;
    const created: unknown[] = [];
    f.service.override((method, params) => {
      if (method === "agent.list") return { agents: [server(installed)] };
      if (method === "session.list") return { projects: [{ workspaceRoot: "shop", workspacePath: project, lastOpenedAtUnixMs: 1 }], sessions: f.service.sessions };
      if (method === "session.create") { created.push(params); return { snapshot: { ...f.service.snapshot(), sessionId: "session" } }; }
      if (method === "session.inspect") return { session: f.service.sessions[0], snapshot: { ...f.service.snapshot(),
        configOptions: [{ id: "model", name: "Model", currentValue: models[0], choices: models.map((value) => ({ value, name: value })), changeBehavior: "live" }] } };
      if (method === "session.setConfigOption") return { configOptions: [] };
      return undefined;
    });
    const { agents } = await gateway.rpc<{ agents: Array<Record<string, unknown>> }>("agent.list", {});
    expect(agents).toEqual([expect.objectContaining({ id: "antigravity", available: true, transport: "antigravity_server", models, reasoningEfforts: [],
      launch: { model: true, reasoningEffort: false, permissionMode: true }, dangerousPermissionModes: ["full-access", "always-approve"] })]);
    // A model by its label, and the mode that asks: started on the server's route.
    await expect(new CommandId().run(gateway, "session.create", { workspacePath: project, agent: "antigravity", model: models[0], permissionMode: "ask" })).resolves.toEqual({ sessionId: "session" });
    expect(created).toEqual([{ workspacePath: project, agent: "antigravity", model: models[0], permissionMode: "ask", transport: "antigravity_server" }]);
    // A mode that asks nothing is confirmed first, as on the desktop.
    expect((await refusal(new CommandId().run(gateway, "session.create", { workspacePath: project, agent: "antigravity", permissionMode: "full-access" }))).code).toBe(-32602);
    await expect(new CommandId().run(gateway, "session.create", { workspacePath: project, agent: "antigravity", permissionMode: "full-access", acknowledged: true })).resolves.toEqual({ sessionId: "session" });
    // It has no effort to choose, and its model changes in place.
    expect((await refusal(new CommandId().run(gateway, "session.create", { workspacePath: project, agent: "antigravity", model: models[0], reasoningEffort: "high" }))).code).toBe(-32602);
    await expect(new CommandId().run(gateway, "session.configure", { sessionId: "session", configId: "model", value: models[1] })).resolves.toEqual({ configId: "model", value: models[1] });

    // Its approval card, with the server adapter's three choices: refused from the phone.
    const card = { ...approval, title: "Running printf command", options: [{ optionId: "allow_once", label: "Allow once" }, { optionId: "allow_conversation", label: "Allow this action in this conversation" }, { optionId: "deny", label: "Deny" }] };
    f.service.emit({ jsonrpc: "2.0", id: 21, method: "approval.request", params: card });
    await expect.poll(() => live.requests.length).toBe(1);
    expect(live.requests[0]).toMatchObject({ kind: "approval", request: { title: "Running printf command", options: card.options } });
    await expect(new CommandId().run(gateway, "approval.respond", { requestId: live.requests[0].requestId, response: { optionId: "deny" } })).resolves.toEqual({ answered: true });
    expect(f.service.sent).toContainEqual({ jsonrpc: "2.0", id: 21, result: { optionId: "deny" } });
    // And its turn stops by its own id.
    await expect(new CommandId().run(gateway, "turn.start", { sessionId: "session", prompt: "Run the tests." })).resolves.toEqual({ turnId: "turn" });
    await expect(new CommandId().run(gateway, "turn.cancel", { sessionId: "session", turnId: "turn" })).resolves.toEqual({ cancelled: true });

    // Its component not installed yet: listed as unavailable on its own route, and not started.
    installed = false;
    const missing = (await gateway.rpc<{ agents: Array<Record<string, unknown>> }>("agent.list", {})).agents;
    expect(missing).toEqual([expect.objectContaining({ id: "antigravity", available: false, transport: "antigravity_server", models: [] })]);
    expect((await refusal(new CommandId().run(gateway, "session.create", { workspacePath: project, agent: "antigravity" }))).code).toBe(-32602);
    expect(created).toHaveLength(2);
  });

  it("answers an approval once, and is told it is settled", async () => {
    const { f, gateway } = await phone();
    const live = connect(f, gateway);
    await expect.poll(() => live.statuses.at(-1)).toBe("open");
    f.service.emit({ jsonrpc: "2.0", id: 9, method: "approval.request", params: approval });
    await expect.poll(() => live.requests.length).toBe(1);
    const [pending] = live.requests;
    expect(pending).toMatchObject({ kind: "approval", request: { approvalId: "approval", title: "Allow command" } });
    await expect(new CommandId().run(gateway, "approval.respond", { requestId: pending.requestId, response: { optionId: "allow" } })).resolves.toEqual({ answered: true });
    await expect.poll(() => live.dismissed).toEqual([[pending.requestId, "answered"]]);
    expect(f.service.sent).toContainEqual({ jsonrpc: "2.0", id: 9, result: { optionId: "allow" } });
    // Answered already, here or on the computer: said so by its code.
    const late = await refusal(new CommandId().run(gateway, "approval.respond", { requestId: pending.requestId, response: {} }));
    expect(late).toBeInstanceOf(PhoneRpcError);
    expect(late.code).toBe(RPC_ERRORS.requestResolved);
  });

  it("stops a workflow the workbench told of, as it was seen", async () => {
    const { f, gateway } = await phone();
    const live = connect(f, gateway);
    await expect.poll(() => live.statuses.at(-1)).toBe("open");
    const run: SequentialRun = {
      id: "run-1", recipeId: "recipe", recipeName: "Login fix", createdAtUnixMs: 1, updatedAtUnixMs: 2, currentStepIndex: 0, status: "running", taskPrompt: "Fix the login",
      steps: [
        { id: "st1", role: "implement", sessionId: "session", workspacePath: "/agent/worktree", status: "running", turnId: "turn" },
        { id: "st2", role: "review", sessionId: "session", workspacePath: "/agent/worktree", status: "pending" },
      ],
    };
    f.gateway.publishWorkflows({ runs: workflowSummaries([run], run.id) });
    await expect.poll(() => live.states.at(-1)?.workflows.runs.map((item) => [item.id, item.canStop])).toEqual([["run-1", true]]);
    const seen = live.states.at(-1)!.workflows;
    expect(seen.observing).toBe(true);

    const stopping = new CommandId().run(gateway, "workflow.stop", { runId: "run-1", workflowRevision: seen.revision });
    await expect.poll(() => f.workflowStops.length).toBe(1);
    expect(f.workflowStops[0]).toMatchObject({ runId: "run-1", workflowRevision: seen.revision });
    f.gateway.completeWorkflowStop({ requestId: f.workflowStops[0].requestId, accepted: true });
    await expect(stopping).resolves.toEqual({ accepted: true });

    // Seen before it changed: refused by the code the page takes for "look again".
    f.gateway.publishWorkflows({ runs: workflowSummaries([{ ...run, updatedAtUnixMs: 3 }], run.id) });
    const stale = await refusal(new CommandId().run(gateway, "workflow.stop", { runId: "run-1", workflowRevision: seen.revision }));
    expect(stale).toBeInstanceOf(PhoneRpcError);
    expect(stale.code).toBe(RPC_ERRORS.workflowUnavailable);
    expect(f.workflowStops).toHaveLength(1);
  });

  it("turns notifications on and off, and gets its own subscription beside an earlier pairing's", async () => {
    const { f, gateway, paired, request } = await phone({ encryption: testEncryption(), pushSender: async () => ({ status: 201 }) });
    const bootstrap = await gateway.bootstrap();
    expect(bootstrap.features).toContain("push");
    expect(bootstrap.push).toMatchObject({ available: true, applicationServerKey: expect.any(String) });

    // An iPhone's Home Screen page, as far as Web Push goes.
    const first = pushSubscription("https://web.push.apple.com/first"), second = pushSubscription("https://web.push.apple.com/second");
    const asked: Array<{ userVisibleOnly: boolean; applicationServerKey: Uint8Array }> = [];
    const browserSubscription = (made: ReturnType<typeof pushSubscription>, gone: () => void) => ({
      options: { applicationServerKey: Uint8Array.from(Buffer.from(bootstrap.push.applicationServerKey!, "base64url")).buffer },
      toJSON: () => made.params.subscription,
      unsubscribe: async () => { gone(); return true; },
    });
    let current: ReturnType<typeof browserSubscription> | null = browserSubscription(first, () => { current = null; });
    const registration = { pushManager: {
      getSubscription: async () => current,
      subscribe: async (options: (typeof asked)[number]) => { asked.push(options); current = browserSubscription(second, () => { current = null; }); return current; },
    } };
    vi.stubGlobal("Notification", { permission: "default", requestPermission: async () => "granted" });
    vi.stubGlobal("navigator", { serviceWorker: { getRegistration: async () => registration, ready: Promise.resolve(registration) } });

    // The fixture's first phone is an earlier pairing of this same one, still listed and still holding its subscription.
    await new Gateway(f.token, request).subscribePush(first.params);
    const pushOf = (id: string) => f.gateway.getStatus().devices.find((device) => device.id === id)?.pushSubscribed;
    expect(pushOf(f.device.id)).toBe(true);

    await expect(enableNotifications(gateway, bootstrap)).resolves.toBe(true);
    expect(asked).toHaveLength(1);
    expect(asked[0].userVisibleOnly).toBe(true);
    expect(Buffer.from(asked[0].applicationServerKey).toString("base64url")).toBe(bootstrap.push.applicationServerKey);
    expect(pushOf(paired.device.id)).toBe(true);
    expect((await gateway.bootstrap()).device.pushSubscribed).toBe(true);

    await disableNotifications(gateway);
    expect(pushOf(paired.device.id)).toBe(false);
    expect(current).toBeNull();
    // Off already: the computer says so again rather than refusing.
    await expect(gateway.unsubscribePush()).resolves.toBeUndefined();

    // A refusal keeps its code for the page to tell apart.
    const refused = await refusal(gateway.subscribePush({ ...first.params, subscription: { ...first.params.subscription, endpoint: "https://example.com/push" } }));
    expect(refused).toBeInstanceOf(GatewayError);
    expect(refused.code).toBe("invalid_request");
  });
});
