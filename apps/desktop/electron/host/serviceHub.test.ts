import { PassThrough } from "node:stream";

import { describe, expect, it } from "vitest";

import { AgentdBridge, type AgentdSink, type ServiceProcess } from "./agentdBridge";
import { ServiceHub, sideOfPath, type HubObservation } from "./serviceHub";
import { parseConnectFailure } from "../../src/wslHost";

type Frame = Record<string, unknown>;

interface FakeAgentd extends ServiceProcess {
  stdin: PassThrough;
  stdout: PassThrough;
  stderr: PassThrough;
  sent: Frame[];
  scope: { serviceId: string; instanceId: string };
  /** Answers by method; a function sees the request. Unlisted methods go unanswered. */
  answers: Record<string, unknown | ((frame: Frame) => unknown)>;
  /** Said beside the handshake's own capabilities when it initializes. */
  capabilities: Record<string, unknown>;
  emit(message: Frame, scope?: unknown): Promise<void>;
  exit(code: number | null): void;
}

let instances = 0;

/**
 * A stand-in `agentd` that speaks the phase 4 handshake: it names its
 * durable service and this run's instance on initializing, and stamps every
 * frame it writes with them, as the real one does from its start.
 */
function fakeAgentd(serviceId: string, kind: "windows" | "wsl", options: { scoped?: boolean } = {}): FakeAgentd {
  const scoped = options.scoped ?? true;
  const stdin = new PassThrough();
  const stdout = new PassThrough();
  const stderr = new PassThrough();
  const sent: Frame[] = [];
  const scope = { serviceId, instanceId: `instance-${++instances}` };
  const exitListeners: ((code: number | null, signal: string | null) => void)[] = [];
  const write = (message: Frame, override?: unknown) => {
    const framed = scoped ? { ...message, serviceScope: override === undefined ? scope : override } : message;
    stdout.write(`${JSON.stringify(framed)}\n`);
  };
  const fake: FakeAgentd = {
    stdin, stdout, stderr, sent, scope, pid: 1,
    answers: {}, capabilities: {},
    onExit(listener) { exitListeners.push(listener); },
    onError() { /* none */ },
    kill() { /* the tests end services by exit */ },
    async emit(message, override) { write(message, override); await tick(); },
    exit(code) { for (const listener of exitListeners) listener(code, null); },
  };
  let buffered = "";
  stdin.on("data", (chunk: Buffer) => {
    buffered += chunk.toString("utf8");
    const lines = buffered.split("\n");
    buffered = lines.pop() ?? "";
    for (const line of lines) {
      if (!line.trim()) continue;
      const frame = JSON.parse(line) as Frame;
      sent.push(frame);
      if (typeof frame.method !== "string" || frame.id === undefined) continue;
      if (frame.method === "agentd.initialize") {
        const params = frame.params as { expectedServiceId?: string };
        if (params.expectedServiceId && params.expectedServiceId !== serviceId) {
          write({ jsonrpc: "2.0", id: frame.id, error: { code: -32090, message: "This is a different Synchord service; existing conversations cannot be rebound",
            data: { kind: "service_identity_mismatch" } } });
          continue;
        }
        write({ jsonrpc: "2.0", id: frame.id, result: { protocolVersion: 1, capabilities: { bidirectionalRpc: true, ...(scoped ? { serviceScopeV1: true } : {}), ...fake.capabilities },
          ...(scoped ? { service: { scope, environment: { kind, ...(kind === "wsl" ? { distribution: "Ubuntu" } : {}) } } } : {}) } });
        continue;
      }
      if (frame.method === "agentd.shutdown") { write({ jsonrpc: "2.0", id: frame.id, result: {} }); continue; }
      const answer = fake.answers[frame.method];
      if (answer === undefined) continue;
      const result = typeof answer === "function" ? (answer as (frame: Frame) => unknown)(frame) : answer;
      if (result instanceof Error) write({ jsonrpc: "2.0", id: frame.id, error: { code: -32000, message: result.message } });
      else write({ jsonrpc: "2.0", id: frame.id, result });
    }
  });
  return fake;
}

function tick(): Promise<void> {
  return new Promise((resolve) => setImmediate(resolve));
}

function sink(): AgentdSink & { requests: Frame[]; errors: string[]; exits: number } {
  const recorded = {
    requests: [] as Frame[], errors: [] as string[], exits: 0,
    request(event: Frame) { recorded.requests.push(event); return true; },
    notification() { /* not under test */ },
    exit() { recorded.exits += 1; },
    stderr(line: string) { recorded.errors.push(line); },
  };
  return recorded as AgentdSink & { requests: Frame[]; errors: string[]; exits: number };
}

/** Two sides, each with its own fake service, both connected strictly. */
async function twoServices(options: { windowsScoped?: boolean } = {}) {
  const wsl = fakeAgentd("service-wsl", "wsl");
  const windows = fakeAgentd("service-windows", "windows", { scoped: options.windowsScoped });
  const spawned: Record<string, FakeAgentd> = { wsl, windows };
  const wslBridge = new AgentdBridge((_distro, _path, environment) => spawned[environment ?? "wsl"]);
  const windowsBridge = new AgentdBridge((_distro, _path, environment) => spawned[environment ?? "windows"]);
  const sinks = { wsl: sink(), windows: sink() };
  wslBridge.attach(sinks.wsl);
  windowsBridge.attach(sinks.windows);
  const hub = new ServiceHub({ wsl: wslBridge, windows: windowsBridge }, "wsl");
  await hub.connect("wsl", "Ubuntu", (bridge, expectedServiceId) => bridge.connect("Ubuntu", "/agentd", { environment: "wsl", requireServiceScope: true, ...(expectedServiceId ? { expectedServiceId } : {}) }));
  return { hub, wsl, windows, sinks,
    connectWindows: () => hub.connect("windows", "windows", (bridge, expectedServiceId) => bridge.connect(undefined, "C:\\agentd.exe", { environment: "windows", requireServiceScope: true, ...(expectedServiceId ? { expectedServiceId } : {}) })) };
}

describe("ServiceHub", () => {
  it("binds each connection to the service it reached and stamps every frame with it", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    expect(wsl.sent[0]).toMatchObject({ method: "agentd.initialize", params: { requireServiceScope: true } });
    expect(wsl.sent[0].serviceScope).toBeUndefined();
    wsl.answers["agent.list"] = { agents: [] };
    windows.answers["agent.list"] = { agents: [] };
    await hub.call("agent.list", {});
    await hub.call("agent.list", {}, { side: "windows" });
    expect(wsl.sent.at(-1)).toMatchObject({ method: "agent.list", serviceScope: wsl.scope });
    expect(windows.sent.at(-1)).toMatchObject({ method: "agent.list", serviceScope: windows.scope });
    expect(hub.status().map(({ side, primary, state, serviceId }) => ({ side, primary, state, serviceId }))).toEqual([
      { side: "wsl", primary: true, state: "connected", serviceId: "service-wsl" },
      { side: "windows", primary: false, state: "connected", serviceId: "service-windows" },
    ]);
  });

  it("reads lists from both and sends what a service reported back to that service", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    wsl.answers["state.snapshot"] = { schemaVersion: 1, settings: { preferredAgent: "codex" },
      projects: [{ workspaceRoot: "root-wsl", workspacePath: "/home/me/app", environment: { serviceId: "service-wsl", kind: "wsl" } }],
      sessions: [{ sessionId: "session-wsl", workspaceRoot: "root-wsl", workspacePath: "/home/me/app" }] };
    windows.answers["state.snapshot"] = { schemaVersion: 1, settings: { preferredAgent: "grok" },
      projects: [{ workspaceRoot: "root-windows", workspacePath: "C:\\work\\site", environment: { serviceId: "service-windows", kind: "windows" } }],
      sessions: [{ sessionId: "session-windows", workspaceRoot: "root-windows", workspacePath: "C:\\work\\site" }] };
    const state = await hub.call("state.snapshot", {}) as { settings: unknown; projects: { workspaceRoot: string }[]; sessions: { sessionId: string }[] };
    // The primary's settings; each side's projects and conversations, kept apart.
    expect(state.settings).toEqual({ preferredAgent: "codex" });
    expect(state.projects.map((project) => project.workspaceRoot)).toEqual(["root-wsl", "root-windows"]);
    expect(state.sessions.map((session) => session.sessionId)).toEqual(["session-wsl", "session-windows"]);

    wsl.answers["session.open"] = { side: "wsl" };
    windows.answers["session.open"] = { side: "windows" };
    expect(await hub.call("session.open", { sessionId: "session-windows" })).toEqual({ side: "windows" });
    expect(await hub.call("session.open", { sessionId: "session-wsl" })).toEqual({ side: "wsl" });
    // A project by its root; a folder by how it is written.
    windows.answers["project.update"] = { side: "windows" };
    expect(await hub.call("project.update", { workspaceRoot: "root-windows", name: "Site" })).toEqual({ side: "windows" });
    windows.answers["git.status"] = { side: "windows" };
    wsl.answers["git.status"] = { side: "wsl" };
    expect(await hub.call("git.status", { workspacePath: "C:\\work\\site" })).toEqual({ side: "windows" });
    expect(await hub.call("git.status", { workspacePath: "\\\\server\\share\\repo" })).toEqual({ side: "windows" });
    expect(await hub.call("git.status", { workspacePath: "/home/me/app" })).toEqual({ side: "wsl" });
    // A terminal opened by a conversation's owner, then named by its own id.
    windows.answers["terminal.open"] = { terminalId: "terminal-windows" };
    await hub.call("terminal.open", { owner: { type: "session", session_id: "session-windows" }, cols: 80, rows: 24, profile: "default" });
    windows.answers["terminal.write"] = { side: "windows" };
    expect(await hub.call("terminal.write", { terminalId: "terminal-windows", data: [] })).toEqual({ side: "windows" });
    // What names nothing either service reported goes to the one in front.
    wsl.answers["usage.today"] = { side: "wsl" };
    expect(await hub.call("usage.today", {})).toEqual({ side: "wsl" });
  });

  // No side is the default: both sides' reviews and scheduled
  // tasks are listed, and a task's controls go to the side that holds it.
  it("reads both sides' reviews and scheduled tasks, and sends a task's controls to its side", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    wsl.answers["review.list"] = { reviews: [{ reviewId: "review-wsl", implementerSessionId: "implementer-wsl", reviewerSessionId: "reviewer-wsl" }] };
    windows.answers["review.list"] = { reviews: [{ reviewId: "review-windows", implementerSessionId: "implementer-windows", reviewerSessionId: "reviewer-windows" }] };
    const reviews = await hub.call("review.list", {}) as { reviews: { reviewId: string }[] };
    expect(reviews.reviews.map((review) => review.reviewId)).toEqual(["review-wsl", "review-windows"]);
    windows.answers["review.cancel"] = { side: "windows" };
    expect(await hub.call("review.cancel", { reviewId: "review-windows" })).toEqual({ side: "windows" });

    const task = (id: string, workspace: string) => ({ id, revision: 3, paused: false, deleted: false, nextRunAtUnixMs: null, createdAtUnixMs: 1, updatedAtUnixMs: 2,
      definition: { name: id, prompt: "Check the build", timing: { type: "manual" }, selection: {}, destination: { type: "new_session", workspace_path: workspace, agent: "codex", transport: "native", worktree: false } } });
    wsl.answers["schedule.list"] = { tasks: [task("task-wsl", "/home/me/app")], activeRuns: [] };
    windows.answers["schedule.list"] = { tasks: [task("task-windows", "C:\\work\\site")], activeRuns: [{ id: "run-windows", taskId: "task-windows" }] };
    const listed = await hub.call("schedule.list", {}) as { tasks: { id: string }[]; activeRuns: { id: string }[] };
    expect(listed.tasks.map((item) => item.id)).toEqual(["task-wsl", "task-windows"]);
    expect(listed.activeRuns.map((run) => run.id)).toEqual(["run-windows"]);
    wsl.answers["schedule.pause"] = { side: "wsl" };
    windows.answers["schedule.pause"] = { side: "windows" };
    expect(await hub.call("schedule.pause", { taskId: "task-windows", revision: 3 })).toEqual({ side: "windows" });
    expect(await hub.call("schedule.pause", { taskId: "task-wsl", revision: 3 })).toEqual({ side: "wsl" });
  });

  it("says what each side's service offers of the Agents' own histories, for History", async () => {
    const { hub, windows, connectWindows } = await twoServices();
    windows.capabilities = { nativeHistoryAgents: ["claude", 3], nativeHistory: [{ agent: "claude", search: false, preview: true, resume: true }] };
    await connectWindows();
    const status = hub.status();
    expect(status.find((entry) => entry.side === "windows")).toMatchObject({ nativeHistoryAgents: ["claude"], nativeHistory: [{ agent: "claude" }] });
    // A service that said none says none.
    expect(status.find((entry) => entry.side === "wsl")?.nativeHistoryAgents).toBeUndefined();
  });

  it("asks the side a folder runs on for what it lists, the phone's Agents", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    wsl.answers["agent.list"] = { agents: [{ id: "claude", version: "2.1.322" }] };
    windows.answers["agent.list"] = { agents: [{ id: "claude", version: "2.1.325" }] };
    expect(await hub.callForPath("C:\\work\\site", "agent.list", { cached: true })).toEqual({ agents: [{ id: "claude", version: "2.1.325" }] });
    expect(await hub.callForPath("/home/me/app", "agent.list", { cached: true })).toEqual({ agents: [{ id: "claude", version: "2.1.322" }] });
    expect(windows.sent.at(-1)).toMatchObject({ method: "agent.list", params: { cached: true } });
  });

  it("saves the person's settings on both sides, answering from the side in front", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    const settings = { generateSessionTitles: false, hiddenBuiltinAgents: [], builtinAgentOrder: ["claude", "codex"] };
    wsl.answers["settings.update"] = { settings: { ...settings, preferredAgent: "codex" } };
    windows.answers["settings.update"] = new Error("refused");
    expect(await hub.call("settings.update", { settings })).toEqual({ settings: { ...settings, preferredAgent: "codex" } });
    expect(windows.sent.at(-1)).toMatchObject({ method: "settings.update", params: { settings } });
    expect(wsl.sent.at(-1)).toMatchObject({ method: "settings.update", params: { settings } });
  });

  it("asks one side by name, the phone's accounts page, and refuses one it does not run", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    wsl.answers["agent.health"] = { agents: [{ id: "codex", account: { email: "wsl@example.invalid" } }] };
    windows.answers["agent.health"] = { agents: [{ id: "codex", account: { email: "windows@example.invalid" } }] };
    windows.answers["session.list"] = { projects: [], sessions: [] };
    expect(await hub.callForSide("windows", "agent.health", { agents: ["codex"] })).toEqual({ agents: [{ id: "codex", account: { email: "windows@example.invalid" } }] });
    // A list asked of one side is that side's alone, not both sides' together.
    expect(await hub.callForSide("windows", "session.list", {})).toEqual({ projects: [], sessions: [] });
    expect(wsl.sent.some((frame) => frame.method === "session.list" || frame.method === "agent.health")).toBe(false);
    expect(hub.connectionOfSide("windows")).toEqual(expect.any(String));
    expect(hub.connectionOfSide("windows")).not.toBe(hub.connectionOfSide("wsl"));
    await expect(hub.callForSide("local", "agent.health", {})).rejects.toThrow("runs no Synchord service there");
    expect(hub.connectionOfSide("local")).toBeNull();
  });

  it("creates a scheduled task on the side of the conversation or folder it names", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    wsl.answers["schedule.create"] = { side: "wsl" };
    windows.answers["schedule.create"] = { side: "windows" };
    const definition = (destination: unknown) => ({ name: "Nightly", prompt: "Check the build", timing: { type: "manual" }, selection: {}, destination });
    const folder = (path: string) => definition({ type: "new_session", workspace_path: path, agent: "codex", transport: "native", worktree: false });
    expect(await hub.call("schedule.create", { requestId: "one", paused: false, definition: folder("C:\\work\\site") })).toEqual({ side: "windows" });
    expect(await hub.call("schedule.create", { requestId: "two", paused: false, definition: folder("/home/me/app") })).toEqual({ side: "wsl" });
    wsl.answers["state.snapshot"] = { schemaVersion: 1, settings: {}, projects: [], sessions: [] };
    windows.answers["state.snapshot"] = { schemaVersion: 1, settings: {}, projects: [], sessions: [{ sessionId: "session-windows", workspacePath: "C:\\work\\site" }] };
    await hub.call("state.snapshot", {});
    expect(await hub.call("schedule.create", { requestId: "three", paused: false, definition: definition({ type: "same_session", session_id: "session-windows" }) })).toEqual({ side: "windows" });
  });

  it("learns a conversation a service created, and one it announced", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    windows.answers["session.create"] = { snapshot: { sessionId: "created-on-windows" } };
    await hub.call("session.create", { workspacePath: "C:\\work\\site", agent: "codex" });
    windows.answers["turn.start"] = { turnId: "t1" };
    expect(await hub.call("turn.start", { sessionId: "created-on-windows", prompt: [] })).toEqual({ turnId: "t1" });
    // A conversation started from a phone: its first event names it.
    await windows.emit({ jsonrpc: "2.0", method: "session.event", params: { event: { sessionId: "from-phone", seq: 1, event: { type: "turn_started" } } } });
    windows.answers["session.snapshot"] = { sessionId: "from-phone" };
    expect(await hub.call("session.snapshot", { sessionId: "from-phone" })).toEqual({ sessionId: "from-phone" });
    expect(wsl.sent.some((frame) => frame.method === "session.snapshot")).toBe(false);
  });

  it("keeps a list whole when the other side fails to answer", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    wsl.answers["state.snapshot"] = { schemaVersion: 1, settings: {}, projects: [], sessions: [{ sessionId: "kept" }] };
    windows.answers["state.snapshot"] = new Error("busy");
    expect(await hub.call("state.snapshot", {})).toMatchObject({ sessions: [{ sessionId: "kept" }] });
    // The primary's failure is the call's.
    wsl.answers["state.snapshot"] = new Error("primary down");
    await expect(hub.call("state.snapshot", {})).rejects.toThrow(/primary down/);
  });

  it("answers each service's request id 1 on the connection that asked", async () => {
    const { hub, wsl, windows, sinks, connectWindows } = await twoServices();
    await connectWindows();
    const approval = (sessionId: string) => ({ sessionId, turnId: "t", approvalId: `approval-${sessionId}`, title: "Run",
      options: [{ optionId: "allow", name: "Allow", kind: "allow_once" }, { optionId: "deny", name: "Deny", kind: "reject_once" }] });
    await wsl.emit({ jsonrpc: "2.0", id: 1, method: "approval.request", params: approval("a") });
    await windows.emit({ jsonrpc: "2.0", id: 1, method: "approval.request", params: approval("b") });
    const fromWindows = sinks.windows.requests[0] as { id: number; requestId: string; connectionId: string };
    const fromWsl = sinks.wsl.requests[0] as { id: number; requestId: string; connectionId: string };
    expect(fromWindows.connectionId).not.toBe(fromWsl.connectionId);
    // Without saying which connection, an id two services wait on is a guess: refused.
    expect(() => hub.respond(1, { optionId: "allow" })).toThrow(/no longer pending/);
    hub.respond(1, { optionId: "allow" }, fromWindows.requestId, fromWindows.connectionId);
    await tick();
    const answered = windows.sent.find((frame) => frame.id === 1 && "result" in frame);
    expect(answered).toMatchObject({ result: { optionId: "allow" }, serviceScope: windows.scope });
    expect(wsl.sent.some((frame) => frame.id === 1 && "result" in frame)).toBe(false);
    // The other is still pending on its own connection.
    expect(hub.pendingReverseCount()).toBe(1);
    hub.respond(1, { optionId: "deny" }, fromWsl.requestId, fromWsl.connectionId);
    await tick();
    expect(wsl.sent.find((frame) => frame.id === 1 && "result" in frame)).toMatchObject({ result: { optionId: "deny" }, serviceScope: wsl.scope });
  });

  it("refuses a frame that names another service or an ended instance", async () => {
    const { hub, wsl, sinks } = await twoServices();
    wsl.answers["agent.list"] = undefined;
    const pending = hub.call("agent.list", {});
    await tick();
    const request = wsl.sent.find((frame) => frame.method === "agent.list")!;
    // Another service's success for the same id settles nothing.
    await wsl.emit({ jsonrpc: "2.0", id: request.id, result: { agents: ["foreign"] } }, { serviceId: "service-windows", instanceId: "x" });
    // An ended instance's reverse request is refused in this pipe's own scope.
    await wsl.emit({ jsonrpc: "2.0", id: 9, method: "approval.request", params: {} }, { serviceId: "service-wsl", instanceId: "ended" });
    expect(sinks.wsl.requests).toEqual([]);
    expect(wsl.sent.find((frame) => frame.id === 9)).toMatchObject({ error: { code: -32090 }, serviceScope: wsl.scope });
    expect(sinks.wsl.errors.some((line) => line.includes("another Synchord service"))).toBe(true);
    await wsl.emit({ jsonrpc: "2.0", id: request.id, result: { agents: ["own"] } });
    expect(await pending).toEqual({ agents: ["own"] });
  });

  it("refuses a second connection to a service another side already holds", async () => {
    const wsl = fakeAgentd("same-service", "wsl");
    const windows = fakeAgentd("same-service", "windows");
    const hub = new ServiceHub({ wsl: new AgentdBridge(() => wsl), windows: new AgentdBridge(() => windows) }, "wsl");
    await hub.connect("wsl", "Ubuntu", (bridge) => bridge.connect("Ubuntu", "/agentd", { requireServiceScope: true }));
    const failure = await hub.connect("windows", "windows", (bridge) => bridge.connect(undefined, "C:\\agentd.exe", { environment: "windows", requireServiceScope: true }))
      .then(() => undefined, (error: unknown) => parseConnectFailure(error));
    expect(failure?.reason).toBe("serviceChanged");
    expect(hub.connected("windows")).toBe(false);
    expect(hub.status()[1]).toMatchObject({ side: "windows", state: "failed" });
    expect(hub.connected("wsl")).toBe(true);
  });

  it("reconnects only to the durable service it had", async () => {
    const first = fakeAgentd("service-a", "windows");
    const second = fakeAgentd("service-b", "windows");
    const services = [first, second];
    const wsl = fakeAgentd("service-wsl", "wsl");
    const hub = new ServiceHub({ wsl: new AgentdBridge(() => wsl), windows: new AgentdBridge(() => services.shift()!) }, "wsl");
    const open = () => hub.connect("windows", "windows", (bridge, expectedServiceId) => bridge.connect(undefined, "C:\\agentd.exe", { environment: "windows", requireServiceScope: true, ...(expectedServiceId ? { expectedServiceId } : {}) }));
    await open();
    first.exit(1);
    await tick();
    expect(hub.connected("windows")).toBe(false);
    const failure = await open().then(() => undefined, (error: unknown) => parseConnectFailure(error));
    expect(failure?.reason).toBe("serviceChanged");
    expect(second.sent[0]).toMatchObject({ params: { requireServiceScope: true, expectedServiceId: "service-a" } });
  });

  it("refuses to run beside another a service that cannot say which it is", async () => {
    const { hub, connectWindows } = await twoServices({ windowsScoped: false });
    const failure = await connectWindows().then(() => undefined, (error: unknown) => parseConnectFailure(error));
    expect(failure?.reason).toBe("protocolMismatch");
    expect(hub.connected("windows")).toBe(false);
  });

  it("ends one side alone, its observers told which", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    const seen: HubObservation[] = [];
    hub.observe((event) => seen.push(event));
    const composite = hub.connectionId!;
    expect(composite.split("+")).toHaveLength(2);
    await wsl.emit({ jsonrpc: "2.0", id: 4, method: "approval.request", params: { sessionId: "a", approvalId: "keep", options: [] } });
    windows.exit(1);
    await tick();
    expect(seen.filter((event) => event.kind === "connection").at(-1)).toMatchObject({ connectionId: null, side: "windows" });
    expect(hub.connected("wsl")).toBe(true);
    expect(hub.pendingReverseCount()).toBe(1);
    expect(hub.connectionId).not.toBe(composite);
    // A call for the ended side's conversation is not sent to the other.
    await expect(hub.call("session.open", {}, { side: "windows" })).rejects.toThrow(/not connected/);
  });

  it("brings the other side to the front without restarting either", async () => {
    const { hub, wsl, windows, connectWindows } = await twoServices();
    await connectWindows();
    hub.setPrimary("windows");
    windows.answers["agent.list"] = { side: "windows" };
    expect(await hub.call("agent.list", {})).toEqual({ side: "windows" });
    expect(hub.sideNames()).toEqual(["windows", "wsl"]);
    expect(hub.connected("wsl")).toBe(true);
    expect(wsl.sent.some((frame) => frame.method === "agentd.shutdown")).toBe(false);
  });

  it("tells a folder's side by how it is written", () => {
    expect(sideOfPath("C:\\Users\\me")).toBe("windows");
    expect(sideOfPath("d:/work")).toBe("windows");
    expect(sideOfPath("\\\\wsl.localhost\\Ubuntu\\home")).toBe("windows");
    expect(sideOfPath("/mnt/c/work")).toBe("posix");
    expect(sideOfPath("src/main.rs")).toBeUndefined();
  });
});
