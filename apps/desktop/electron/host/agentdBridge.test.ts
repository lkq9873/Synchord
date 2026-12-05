import { PassThrough } from "node:stream";

import { afterEach, describe, expect, it, vi } from "vitest";

import { AgentdBridge, AgentdRpcError, type AgentdObservation, type AgentdSink, type ServiceProcess, type HostRequests } from "./agentdBridge";
import { parseConnectFailure, type ConnectFailure } from "../../src/wslHost";

interface Fake extends ServiceProcess {
  stdin: PassThrough;
  stdout: PassThrough;
  stderr: PassThrough;
  /** Every frame the host wrote, decoded. */
  sent: Record<string, unknown>[];
  /** Push a frame as if `agentd` had written it. */
  emit(message: unknown): Promise<void>;
  emitRaw(text: string): Promise<void>;
  exit(code: number | null): void;
  killed: boolean;
  stdinEnded: boolean;
}

/**
 * A stand-in `agentd`.
 *
 * It answers `agentd.shutdown` by default, because a real one does and a test
 * that waits out the host's three-second grace for every disconnect is a test
 * suite nobody runs. `answerShutdown: false` is the unresponsive service.
 */
function fakeService(options: { answerShutdown?: boolean } = {}): Fake {
  const answerShutdown = options.answerShutdown ?? true;
  const stdin = new PassThrough();
  const stdout = new PassThrough();
  const stderr = new PassThrough();
  const sent: Record<string, unknown>[] = [];
  let buffered = "";
  stdin.on("data", (chunk: Buffer) => {
    buffered += chunk.toString("utf8");
    const lines = buffered.split("\n");
    buffered = lines.pop() ?? "";
    for (const line of lines) {
      if (!line.trim()) continue;
      const frame = JSON.parse(line);
      sent.push(frame);
      if (answerShutdown && frame.method === "agentd.shutdown") {
        stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id: frame.id, result: {} })}\n`);
      }
    }
  });
  const exitListeners: ((code: number | null, signal: string | null) => void)[] = [];
  const fake: Fake = {
    stdin,
    stdout,
    stderr,
    pid: 4242,
    sent,
    killed: false,
    stdinEnded: false,
    onExit(listener) {
      exitListeners.push(listener);
    },
    onError() {
      // Nothing under test emits a spawn error after the process exists.
    },
    kill() {
      fake.killed = true;
    },
    async emit(message) {
      stdout.write(`${JSON.stringify(message)}\n`);
      await tick();
    },
    async emitRaw(text) {
      stdout.write(text);
      await tick();
    },
    exit(code) {
      for (const listener of exitListeners) listener(code, null);
    },
  };
  stdin.on("end", () => {
    fake.stdinEnded = true;
  });
  return fake;
}

/** The failure a connection ended in -- and an error if it did not fail. */
async function failureOf(connecting: Promise<unknown>): Promise<ConnectFailure> {
  try {
    await connecting;
  } catch (error) {
    return parseConnectFailure(error);
  }
  throw new Error("the connection succeeded where a failure was expected");
}

function tick(): Promise<void> {
  return new Promise((resolve) => setImmediate(resolve));
}

function recordingSink(): AgentdSink & {
  requests: { id: number | string; method: string; params: unknown }[];
  notifications: { method: string; params: unknown }[];
  exits: { code: number | null }[];
  errors: string[];
  accept: boolean;
} {
  const sink = {
    requests: [] as { id: number | string; method: string; params: unknown }[],
    notifications: [] as { method: string; params: unknown }[],
    exits: [] as { code: number | null }[],
    errors: [] as string[],
    accept: true,
    request(event: { id: number | string; method: string; params: unknown }) {
      if (!sink.accept) return false;
      sink.requests.push(event);
      return true;
    },
    notification(event: { method: string; params: unknown }) {
      sink.notifications.push(event);
    },
    exit(event: { code: number | null }) {
      sink.exits.push(event);
    },
    stderr(line: string) {
      sink.errors.push(line);
    },
  };
  return sink;
}

/** Bring a bridge up to "connected", the way every other test needs it. */
async function connected(sink = recordingSink(), options: { answerShutdown?: boolean } = {}) {
  const service = fakeService(options);
  const bridge = new AgentdBridge(() => service);
  bridge.attach(sink);
  const connecting = bridge.connect(undefined, "agentd");
  await tick();
  const initialize = service.sent.find((frame) => frame.method === "agentd.initialize");
  expect(initialize).toBeDefined();
  await service.emit({ jsonrpc: "2.0", id: initialize!.id, result: { protocolVersion: 3 } });
  const initialized = await connecting;
  return { bridge, service, sink, initialized };
}

afterEach(() => {
  vi.useRealTimers();
});

describe("host-owned reverse requests", () => {
  it("negotiates browser support and keeps execution replies out of renderer ownership", async () => {
    const service = fakeService();
    let complete!: (value: unknown) => void;
    const handlers: HostRequests = {
      methods: new Set(["browser.execute"]), capabilities: { browserToolsV1: true, windowsToolsV1: false, agentBrowserV1: false },
      notification: vi.fn(), request: () => new Promise((resolve) => { complete = resolve; }),
    };
    const bridge = new AgentdBridge(() => service, handlers);
    const sink = recordingSink();
    bridge.attach(sink);
    const connecting = bridge.connect(undefined, "agentd");
    expect(service.sent[0].params).toEqual({ clientCapabilities: { browserToolsV1: true, windowsToolsV1: false, agentBrowserV1: false } });
    await service.emit({ jsonrpc: "2.0", id: service.sent[0].id, result: {} });
    await connecting;
    await service.emit({ jsonrpc: "2.0", id: 71, method: "browser.execute", params: {} });
    expect(sink.requests).toHaveLength(0);
    expect(() => bridge.respond(71, { success: true })).toThrow("no longer pending");
    complete({ success: true, text: "owned result" });
    await tick();
    expect(service.sent.find((frame) => frame.id === 71)?.result).toEqual({ success: true, text: "owned result" });
    await bridge.disconnect();
  });

  // The Codex desktop app's store, found by the host.
  it("names the history stores the host found when it initializes the service, and only those", async () => {
    const capabilities = { browserToolsV1: true, windowsToolsV1: false, agentBrowserV1: false };
    const handlers: HostRequests = { methods: new Set(), capabilities, notification: vi.fn(), request: vi.fn() };
    const desktop = { agent: "codex" as const, sourceId: "desktop", directory: "/mnt/c/Users/person/.codex" };
    for (const [locations, expected] of [
      [[desktop], { clientCapabilities: capabilities, nativeHistoryLocations: [desktop] }],
      [[], { clientCapabilities: capabilities }],
    ] as const) {
      const service = fakeService();
      const bridge = new AgentdBridge(() => service, handlers);
      bridge.attach(recordingSink());
      const connecting = bridge.connect(undefined, "agentd", { nativeHistoryLocations: [...locations] });
      expect(service.sent[0].params).toEqual(expected);
      await service.emit({ jsonrpc: "2.0", id: service.sent[0].id, result: {} });
      await connecting;
      await bridge.disconnect();
    }
  });

  // What a service holds of the host (Antigravity's browser) is its own until
  // the service ends; a lost workbench renews only the work's signal.
  it("gives host work the service's life, which outlives a lost workbench and ends with the connection", async () => {
    const service = fakeService();
    const seen: { method: string; signal: AbortSignal; service: AbortSignal }[] = [];
    const bridge = new AgentdBridge(() => service, {
      methods: new Set(["agentBrowser.ensure"]), capabilities: { browserToolsV1: true, windowsToolsV1: false, agentBrowserV1: true },
      notification: (method, _params, signal, life) => { seen.push({ method, signal, service: life }); },
      request: (method, _params, signal, life) => { seen.push({ method, signal, service: life }); return new Promise(() => undefined); },
    });
    bridge.attach(recordingSink());
    const connecting = bridge.connect(undefined, "agentd");
    await service.emit({ jsonrpc: "2.0", id: service.sent[0].id, result: {} });
    await connecting;
    await service.emit({ jsonrpc: "2.0", id: 72, method: "agentBrowser.ensure", params: {} });
    bridge.rendererLost("the workbench reloaded");
    await service.emit({ jsonrpc: "2.0", method: "agentBrowser.release", params: {} });
    expect(seen.map((entry) => entry.method)).toEqual(["agentBrowser.ensure", "agentBrowser.release"]);
    expect(seen[0].signal.aborted).toBe(true);
    expect(seen[1].signal.aborted).toBe(false);
    expect(seen[1].service).toBe(seen[0].service);
    expect(seen[0].service.aborted).toBe(false);
    await bridge.disconnect();
    expect(seen[0].service.aborted).toBe(true);
  });

  it("aborts host work on disconnect and ignores its late answer after reconnection", async () => {
    const services = [fakeService(), fakeService()];
    let index = 0;
    let complete!: (value: unknown) => void;
    let signal!: AbortSignal;
    const bridge = new AgentdBridge(() => services[index++], {
      methods: new Set(["browser.execute"]), capabilities: { browserToolsV1: true, windowsToolsV1: false, agentBrowserV1: false }, notification: vi.fn(),
      request: (_method, _params, current) => { signal = current; return new Promise((resolve) => { complete = resolve; }); },
    });
    for (const service of services) {
      const connecting = bridge.connect(undefined, "agentd");
      await service.emit({ jsonrpc: "2.0", id: service.sent[0].id, result: {} });
      await connecting;
      if (service === services[0]) {
        await service.emit({ jsonrpc: "2.0", id: 71, method: "browser.execute", params: {} });
        await bridge.disconnect();
        expect(signal.aborted).toBe(true);
      }
    }
    complete({ success: true });
    await tick();
    expect(services[1].sent.some((frame) => frame.id === 71)).toBe(false);
    expect(services[0].sent.find((frame) => frame.id === 71)).toHaveProperty("error");
    await bridge.disconnect();
  });
});

describe("connecting", () => {
  it("reports an initialized generation, keeps it on reattach, and replaces it on reconnect", async () => {
    const services = [fakeService(), fakeService()];
    let index = 0;
    const bridge = new AgentdBridge(() => services[index++]);
    expect(bridge.connectionId).toBeNull();
    let previous: string | null = null;
    for (const service of services) {
      const pending = bridge.connect(undefined, "agentd");
      expect(bridge.connectionId).toBeNull();
      await service.emit({ jsonrpc: "2.0", id: service.sent[0].id, result: {} });
      await pending;
      const generation = bridge.connectionId;
      expect(generation).toMatch(/^[0-9a-f-]{36}$/);
      expect(generation).not.toBe(previous);
      bridge.attach(recordingSink());
      await bridge.connect(undefined, "agentd");
      expect(bridge.connectionId).toBe(generation);
      previous = generation;
      await bridge.disconnect();
      expect(bridge.connectionId).toBeNull();
    }
  });
  it("initializes, and answers with what agentd sent", async () => {
    const { initialized } = await connected();
    expect(initialized).toEqual({ protocolVersion: 3 });
  });

  it("refuses a connection to another service rather than replacing the first silently", async () => {
    const { bridge } = await connected();
    await expect(bridge.connect(undefined, "/other/agentd")).rejects.toThrow();
    expect((await failureOf(bridge.connect("Debian", "agentd"))).reason).toBe("alreadyConnected");
  });

  /**
   * A reloaded workbench connects again to the service it left running. It
   * used to be refused, and the workbench disconnected to recover -- which
   * stopped every Agent that service was running.
   */
  it("takes up the service it is already running when asked for it again", async () => {
    let spawned = 0;
    const service = fakeService();
    const bridge = new AgentdBridge(() => { spawned += 1; return service; });
    bridge.attach(recordingSink());
    const connecting = bridge.connect(undefined, "agentd");
    await tick();
    const initialize = service.sent.find((frame) => frame.method === "agentd.initialize");
    await service.emit({ jsonrpc: "2.0", id: initialize!.id, result: { protocolVersion: 3 } });
    await connecting;
    expect(await bridge.connect(undefined, " agentd ")).toEqual({ protocolVersion: 3 });
    expect(spawned).toBe(1);
    expect(service.sent.filter((frame) => frame.method === "agentd.initialize")).toHaveLength(1);
    expect(bridge.connected).toBe(true);
    await bridge.disconnect();
  });

  it("refuses an empty path before starting anything", async () => {
    let spawned = 0;
    const bridge = new AgentdBridge(() => {
      spawned += 1;
      return fakeService();
    });
    expect((await failureOf(bridge.connect(undefined, "  "))).reason).toBe("emptyPath");
    expect(spawned).toBe(0);
  });

  /**
   * The sentence the user needs is the one that says WSL is missing, not a
   * generic spawn failure. It survives only if the error message is the encoded
   * failure and nothing wraps it.
   */
  it("reports a missing wsl.exe as a missing host", async () => {
    const bridge = new AgentdBridge(() => {
      const error: NodeJS.ErrnoException = new Error("spawn wsl.exe ENOENT");
      error.code = "ENOENT";
      throw error;
    });
    expect((await failureOf(bridge.connect("Ubuntu", "agentd"))).reason).toBe("wslMissing");
  });

  it("reads an exit during initialization as a missing service", async () => {
    const service = fakeService();
    const bridge = new AgentdBridge(() => service);
    bridge.attach(recordingSink());
    const connecting = bridge.connect(undefined, "agentd");
    await tick();
    service.exit(127);
    expect((await failureOf(connecting)).reason).toBe("agentdMissing");
    expect(bridge.connected).toBe(false);
  });

  /**
   * Found by running this host against the real service: a process that could
   * not start closes its pipes before the kernel reports its status, so the RPC
   * layer only knows that the stream ended. Reading that as a protocol mismatch
   * told the user to reinstall a service that was simply not at the path they
   * had typed.
   */
  it("explains a failed start from what the service itself said", async () => {
    const service = fakeService();
    const bridge = new AgentdBridge(() => service);
    bridge.attach(recordingSink());
    const connecting = bridge.connect(undefined, "/nowhere/agentd");
    await tick();
    service.stderr.write("/bin/sh: 12: /nowhere/agentd: not found\n");
    service.stdout.end();
    await tick();
    const failure = await failureOf(connecting);
    expect(failure.reason).toBe("agentdMissing");
    expect(failure.detail).toContain("/nowhere/agentd");
  });

  it("waits for the exit status that explains a stream which just ended", async () => {
    const service = fakeService();
    const bridge = new AgentdBridge(() => service);
    bridge.attach(recordingSink());
    const connecting = bridge.connect(undefined, "agentd");
    await tick();
    service.stdout.end();
    // The status arrives after the pipes close, which is the ordering that
    // made this classification wrong before.
    setTimeout(() => service.exit(126), 20);
    expect((await failureOf(connecting)).reason).toBe("agentdNotExecutable");
  });

  it("gives up on initialization rather than hanging", async () => {
    vi.useFakeTimers();
    const service = fakeService();
    const bridge = new AgentdBridge(() => service);
    bridge.attach(recordingSink());
    const connecting = bridge.connect(undefined, "agentd");
    const failed = failureOf(connecting);
    await vi.advanceTimersByTimeAsync(10_001);
    await vi.advanceTimersByTimeAsync(3_001);
    expect((await failed).reason).toBe("initializeTimeout");
  });
});

describe("reverse requests", () => {
  it("answers client.ping in the host, without involving the workbench", async () => {
    const { service, sink } = await connected();
    await service.emit({ jsonrpc: "2.0", id: "p1", method: "client.ping", params: { nonce: "abc" } });
    expect(service.sent.at(-1)).toEqual({ jsonrpc: "2.0", id: "p1", result: { pong: "abc" } });
    expect(sink.requests).toHaveLength(0);
  });

  it("hands an approval to the workbench and sends its answer once", async () => {
    const { bridge, service, sink } = await connected();
    await service.emit({ jsonrpc: "2.0", id: 9, method: "approval.request", params: { detail: {} } });
    expect(sink.requests).toEqual([{ id: 9, method: "approval.request", params: { detail: {} } }]);

    bridge.respond(9, { decision: "approve" });
    expect(service.sent.at(-1)).toEqual({ jsonrpc: "2.0", id: 9, result: { decision: "approve" } });

    // A second answer -- a double click, a replayed IPC message -- is refused,
    // because the first one already decided.
    expect(() => bridge.respond(9, { decision: "deny" })).toThrow(/no longer pending/);
    expect(service.sent.filter((frame) => frame.id === 9)).toHaveLength(1);
  });

  it("refuses an answer to a request that belongs to a previous connection", async () => {
    const first = await connected();
    await first.service.emit({ jsonrpc: "2.0", id: 5, method: "approval.request", params: {} });
    await first.bridge.disconnect();

    const second = await connected();
    // Same id, different connection. It is not an approval for this session.
    expect(() => second.bridge.respond(5, { decision: "approve" })).toThrow(/no longer pending/);
  });

  it("discards events from a connection that is no longer current", async () => {
    const { bridge, service, sink } = await connected();
    await bridge.disconnect();
    sink.notifications.length = 0;
    await service.emit({ jsonrpc: "2.0", method: "session.event", params: { late: true } });
    expect(sink.notifications).toHaveLength(0);
  });

  it("tells agentd when the workbench cannot take the request", async () => {
    const sink = recordingSink();
    const { service, bridge } = await connected(sink);
    sink.accept = false;
    await service.emit({ jsonrpc: "2.0", id: 11, method: "input.request", params: {} });
    expect(service.sent.at(-1)).toMatchObject({ id: 11, error: { message: "Desktop request handler unavailable" } });
    expect(bridge.pendingReverseCount()).toBe(0);
  });

  /**
   * Losing the workbench has to settle what is pending. An approval nobody can
   * answer, left hanging, reads to the user as a hung session.
   */
  it("settles pending approvals when the workbench goes away", async () => {
    const { bridge, service } = await connected();
    await service.emit({ jsonrpc: "2.0", id: 21, method: "approval.request", params: {} });
    await service.emit({ jsonrpc: "2.0", id: 22, method: "input.request", params: {} });
    expect(bridge.pendingReverseCount()).toBe(2);

    expect(bridge.settlePendingReverse("the Synchord workbench stopped")).toBe(2);
    expect(service.sent.slice(-2)).toEqual([
      { jsonrpc: "2.0", id: 21, error: { code: -32603, message: "the Synchord workbench stopped" } },
      { jsonrpc: "2.0", id: 22, error: { code: -32603, message: "the Synchord workbench stopped" } },
    ]);
    expect(bridge.pendingReverseCount()).toBe(0);
  });

  it("refuses a reverse method the Desktop does not implement", async () => {
    const { service, sink } = await connected();
    await service.emit({ jsonrpc: "2.0", id: 3, method: "browser.act", params: {} });
    expect(service.sent.at(-1)).toMatchObject({ id: 3, error: { code: -32601, message: "Desktop does not support browser.act" } });
    expect(sink.requests).toHaveLength(0);
  });
});

describe("streaming and failure", () => {
  it("delivers notifications in the order agentd wrote them, including a split frame", async () => {
    const { service, sink } = await connected();
    await service.emitRaw('{"jsonrpc":"2.0","method":"a","params":1}\n{"jsonrpc":"2.0","method":"b","par');
    await service.emitRaw('ams":2}\n{"jsonrpc":"2.0","method":"c","params":3}\n');
    expect(sink.notifications.map((event) => event.method)).toEqual(["a", "b", "c"]);
  });

  it("reports a malformed frame without dropping the connection", async () => {
    const { service, sink } = await connected();
    await service.emitRaw("not json at all\n");
    await service.emit({ jsonrpc: "2.0", method: "still.here", params: {} });
    expect(sink.errors.some((line) => line.startsWith("protocol error:"))).toBe(true);
    expect(sink.notifications.map((event) => event.method)).toEqual(["still.here"]);
  });

  it("forwards the service's stderr line by line", async () => {
    const { service, sink } = await connected();
    service.stderr.write("agentd ready on stdio\npartial");
    await tick();
    expect(sink.errors).toContain("agentd ready on stdio");
    expect(sink.errors).not.toContain("partial");
  });

  it("tells the workbench when the service exits, with its code", async () => {
    const { bridge, service, sink } = await connected();
    service.exit(3);
    await tick();
    expect(sink.exits).toEqual([{ code: 3 }]);
    expect(bridge.connected).toBe(false);
    await expect(bridge.call("state.snapshot", {})).rejects.toThrow(/not connected/);
  });

  it("bounds a request that agentd never answers", async () => {
    const { bridge } = await connected();
    vi.useFakeTimers();
    const call = bridge.call("state.snapshot", {});
    const failed = call.catch((error: Error) => error.message);
    await vi.advanceTimersByTimeAsync(20_001);
    expect(await failed).toContain("state.snapshot timed out after 20s");
  });
});

describe("shutting down", () => {
  it("asks agentd to stop, closes its input and only then kills it", async () => {
    const { bridge, service } = await connected();
    await bridge.disconnect();
    expect(service.sent.some((frame) => frame.method === "agentd.shutdown")).toBe(true);
    await tick();
    expect(service.stdinEnded).toBe(true);
    expect(service.killed).toBe(true);
    expect(bridge.connected).toBe(false);
  });

  it("does not kill a service that already exited on its own", async () => {
    const { bridge, service } = await connected();
    service.exit(0);
    await tick();
    await bridge.disconnect();
    expect(service.killed).toBe(false);
  });

  /**
   * A broken stream ends the connection while its service may still run, with
   * its Agents and its hold on the state. It used to be forgotten, and the next
   * connection started a second service beside it.
   */
  it("stops a service whose connection broke, and starts the next only after it", async () => {
    const services = [fakeService(), fakeService()];
    let spawned = 0;
    const bridge = new AgentdBridge(() => services[spawned++]);
    const sink = recordingSink();
    bridge.attach(sink);
    const first = bridge.connect(undefined, "agentd");
    await services[0].emit({ jsonrpc: "2.0", id: services[0].sent[0].id, result: {} });
    await first;
    // Only the grace is simulated; the streams' own callbacks run as they do.
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    // A frame that is not UTF-8 cannot be read past: the connection ends.
    services[0].stdout.write(Buffer.from([0xc3, 0x28, 0x0a]));
    await vi.advanceTimersByTimeAsync(0);
    expect(sink.exits).toHaveLength(1);
    expect(services[0].stdinEnded).toBe(true);
    const reconnecting = bridge.connect(undefined, "agentd");
    await vi.advanceTimersByTimeAsync(1_000);
    // Not yet: the first service has not exited, and has not been killed.
    expect(spawned).toBe(1);
    expect(services[0].killed).toBe(false);
    await vi.advanceTimersByTimeAsync(2_001);
    expect(services[0].killed).toBe(true);
    expect(spawned).toBe(2);
    await services[1].emit({ jsonrpc: "2.0", id: services[1].sent[0].id, result: {} });
    await reconnecting;
    expect(bridge.connected).toBe(true);
  });

  it("does not kill a service that exits once its input closes", async () => {
    const { bridge, service } = await connected();
    service.stdout.write(Buffer.from([0xff, 0x0a]));
    await tick();
    service.exit(0);
    await tick();
    expect(service.stdinEnded).toBe(true);
    expect(service.killed).toBe(false);
    expect(bridge.connected).toBe(false);
  });

  it("stops waiting for a shutdown that never comes", async () => {
    const { bridge, service } = await connected(recordingSink(), { answerShutdown: false });
    vi.useFakeTimers();
    const disconnecting = bridge.disconnect();
    await vi.advanceTimersByTimeAsync(3_001);
    await disconnecting;
    expect(service.killed).toBe(true);
  });
});

describe.each([false, true])("withdrawn reverse requests (shared broker: %s)", (shared) => {
  it.each([
    ["approval.dismiss", "approval", { method: "approval.dismiss", params: { approvalId: "approval" } }],
    ["input.dismiss", "input", { method: "input.dismiss", params: { inputId: "question" } }],
    ["session.released", "approval", { method: "session.released", params: { sessionId: "session" } }],
    ["session.released", "input", { method: "session.released", params: { sessionId: "session" } }],
    ["turn_completed", "approval", { method: "session.event", params: { event: { sessionId: "session", turnId: "turn", event: { type: "turn_completed" } } } }],
    ["turn_completed", "input", { method: "session.event", params: { event: { sessionId: "session", turnId: "turn", event: { type: "turn_completed" } } } }],
    ["agent_exited", "approval", { method: "session.event", params: { event: { sessionId: "session", event: { type: "agent_exited" } } } }],
    ["agent_exited", "input", { method: "session.event", params: { event: { sessionId: "session", event: { type: "agent_exited" } } } }],
  ] as const)("responds to %s with one safe %s refusal", async (_cause, kind, notification) => {
    const { bridge, service, sink } = await connected();
    if (shared) { bridge.enableDecisionBroker(); bridge.setRetainDecisions(true); }
    const id = kind === "approval" ? 71 : "input-rpc";
    const otherId = kind === "approval" ? 72 : "other-input-rpc";
    const params = kind === "approval"
      ? { sessionId: "session", turnId: "turn", approvalId: "approval", title: "Allow", options: [{ optionId: "allow_once", label: "Allow once" }] }
      : { sessionId: "session", turnId: "turn", inputId: "question", title: "Choose", fields: [] };
    await service.emit({ jsonrpc: "2.0", id, method: `${kind}.request`, params });
    await service.emit({ jsonrpc: "2.0", id: otherId, method: `${kind}.request`,
      params: { ...params, sessionId: "unrelated", approvalId: "other-approval", inputId: "other-question" } });
    const request = bridge.getPendingRequests().requests.find((entry) => entry.id === id)!;
    const observations: AgentdObservation[] = [];
    bridge.observe((event) => observations.push(event));
    const refusal = kind === "approval" ? {} : { action: "cancel", values: {} };
    await service.emit({ jsonrpc: "2.0", ...notification });
    // Repeated native dismissals and a later session release must not answer
    // the same RPC again or touch another session's request.
    await service.emit({ jsonrpc: "2.0", ...notification });
    await service.emit({ jsonrpc: "2.0", method: "session.released", params: { sessionId: "session" } });
    const lateAnswer = kind === "approval" ? { optionId: "allow_once" } : { action: "accept", values: {} };
    expect(() => bridge.respond(id, refusal)).toThrow("no longer pending");
    expect(() => bridge.respond(id, lateAnswer, request.requestId, request.connectionId)).toThrow("no longer pending");
    expect(() => bridge.respondDecision(kind, request.requestId, lateAnswer, request.connectionId)).toThrow("no longer pending");
    expect(service.sent.filter((frame) => frame.id === id)).toEqual([{ jsonrpc: "2.0", id, result: refusal }]);
    expect(service.sent.filter((frame) => frame.id === otherId)).toEqual([]);
    expect(bridge.pendingReverseCount()).toBe(1);
    expect(bridge.getPendingRequests().requests.map((entry) => entry.id)).toEqual([otherId]);
    expect(observations.filter((event) => event.kind === "settled")).toEqual([
      { kind: "settled", connectionId: request.connectionId, id, reason: "withdrawn" },
    ]);
    expect(sink.notifications.filter((event) => (event.params as { requestId?: string })?.requestId === request.requestId)).toEqual(shared ? [
      { method: `${kind}.dismiss`, params: { requestId: request.requestId, connectionId: request.connectionId,
        ...(kind === "approval" ? { approvalId: "approval" } : { inputId: "question" }) } },
    ] : []);
    const late: AgentdObservation[] = [];
    bridge.observe((event) => late.push(event));
    expect(late.filter((event) => event.kind === "request").map((event) => event.id)).toEqual([otherId]);
    await bridge.disconnect();
    expect(service.sent.filter((frame) => frame.id === id)).toEqual([{ jsonrpc: "2.0", id, result: refusal }]);
  });

  it("completes only the matching turn and preserves other turns and unbound questions", async () => {
    const { bridge, service } = await connected();
    if (shared) bridge.enableDecisionBroker();
    for (const [id, sessionId, turnId] of [[81, "session", "turn"], [82, "session", "other-turn"], [83, "session", null], [84, "other-session", "turn"]] as const) {
      await service.emit({ jsonrpc: "2.0", id, method: "input.request", params: { sessionId, turnId, inputId: `question-${id}`, fields: [] } });
    }
    await service.emit({ jsonrpc: "2.0", method: "session.event", params: { event: { sessionId: "session", turnId: "turn", event: { type: "turn_completed" } } } });
    expect(service.sent.filter((frame) => frame.id === 81)).toEqual([{ jsonrpc: "2.0", id: 81, result: { action: "cancel", values: {} } }]);
    expect(bridge.getPendingRequests().requests.map((entry) => entry.id)).toEqual([82, 83, 84]);
    bridge.respond(82, { action: "cancel", values: {} });
    // Session exit also withdraws questions with no turn, but not other sessions.
    await service.emit({ jsonrpc: "2.0", method: "session.event", params: { event: { sessionId: "session", event: { type: "agent_exited" } } } });
    expect(service.sent.filter((frame) => frame.id === 82)).toHaveLength(1);
    expect(service.sent.filter((frame) => frame.id === 83)).toEqual([{ jsonrpc: "2.0", id: 83, result: { action: "cancel", values: {} } }]);
    expect(bridge.getPendingRequests().requests.map((entry) => entry.id)).toEqual([84]);
    await bridge.disconnect();
  });
});

describe("passive host observers", () => {
  it("replays pending requests without replacing the workbench and observes answers exactly once", async () => {
    const { bridge, service, sink } = await connected();
    const payload = { sessionId: "session", turnId: "turn", approvalId: "approval", title: "Allow", options: [] };
    await service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: payload });
    const observations: AgentdObservation[] = [];
    const stop = bridge.observe((event) => observations.push(event));
    expect(observations).toEqual([
      { kind: "connection", connectionId: bridge.connectionId },
      { kind: "request", connectionId: bridge.connectionId, id: 71, method: "approval.request", params: payload },
    ]);
    bridge.respond(71, {});
    expect(observations.at(-1)).toEqual({ kind: "settled", connectionId: bridge.connectionId, id: 71, reason: "answered" });
    expect(() => bridge.respond(71, {})).toThrow("no longer pending");
    bridge.observe(() => { throw new Error("broken observer"); });
    await service.emit({ jsonrpc: "2.0", method: "session.event", params: { event: "fixture" } });
    expect(sink.notifications.at(-1)).toEqual({ method: "session.event", params: { event: "fixture" } });
    const count = observations.length; stop();
    await service.emit({ jsonrpc: "2.0", method: "session.released", params: {} });
    expect(observations).toHaveLength(count);
    await bridge.disconnect();
  });
  it("retains requests next to initialization and never replays a withdrawn request to a late observer", async () => {
    const service = fakeService(), bridge = new AgentdBridge(() => service); bridge.attach(recordingSink());
    const observations: AgentdObservation[] = []; bridge.observe((event) => observations.push(event));
    const first = bridge.connect(undefined, "agentd");
    const pending = { jsonrpc: "2.0", id: 99, method: "input.request", params: { sessionId: "session", inputId: "question", title: "Trust", fields: [] } };
    await service.emitRaw(`${JSON.stringify({ jsonrpc: "2.0", id: 1, result: { protocolVersion: 1 } })}\n${JSON.stringify(pending)}\n`);
    await first;
    const connectionIndex = observations.findIndex((event) => event.kind === "connection" && event.connectionId !== null);
    expect(observations.slice(connectionIndex + 1)).toContainEqual({ kind: "request", connectionId: bridge.connectionId, id: 99, method: "input.request", params: pending.params });
    await service.emit({ jsonrpc: "2.0", method: "input.dismiss", params: { inputId: "question" } });
    expect(() => bridge.respond(99, {})).toThrow("no longer pending");
    const late: AgentdObservation[] = []; bridge.observe((event) => late.push(event));
    expect(late).toEqual([{ kind: "connection", connectionId: bridge.connectionId }]);
    await bridge.disconnect();
  });
  it("preserves numeric RPC errors and separates connection generations", async () => {
    const service = fakeService(), next = fakeService(), services = [service, next];
    const bridge = new AgentdBridge(() => services.shift()!); bridge.attach(recordingSink());
    const first = bridge.connect(undefined, "agentd");
    await service.emit({ jsonrpc: "2.0", id: 1, result: { protocolVersion: 1 } }); await first;
    const observations: AgentdObservation[] = []; bridge.observe((event) => observations.push(event));
    const result = bridge.call("session.inspect", { sessionId: "missing" }).catch((error) => error);
    const request = service.sent.at(-1)!;
    await service.emit({ jsonrpc: "2.0", id: request.id, error: { code: -32004, message: "Not found", data: { fixture: true } } });
    const error = await result; expect(error).toBeInstanceOf(AgentdRpcError);
    expect(error).toMatchObject({ code: -32004, remoteMessage: "Not found", data: { fixture: true } });
    const generation = bridge.connectionId;
    await bridge.disconnect(); expect(observations.at(-1)).toMatchObject({ kind: "connection", connectionId: null });
    const reconnect = bridge.connect(undefined, "agentd"); await tick();
    const initialize = next.sent.at(-1)!;
    await next.emit({ jsonrpc: "2.0", id: initialize.id, result: { protocolVersion: 1 } });
    await reconnect; expect(bridge.connectionId).not.toBe(generation); await bridge.disconnect();
  });
});
