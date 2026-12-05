/**
 * The service supervisor: one `agentd`, its stdio JSON-RPC connection, and the
 * ownership rules around it.
 *
 * This is the part of the Electron host that replaces `agentd_bridge.rs`, and
 * the rules it carries over are the consequential ones rather than the shape of
 * the code:
 *
 * - **One connection at a time.** Connect is serialised end to end, because
 *   checking "am I connected" and spawning under two separate locks lets two
 *   concurrent attempts both launch a service and one silently overwrite the
 *   other.
 * - **`client.ping` is answered here**, not by the workbench. A busy or
 *   reloading renderer must not look like a dead Desktop to `agentd`.
 * - **A reverse request belongs to the connection it arrived on**, is answered
 *   at most once, and a response for an id that is not pending is refused. A
 *   late answer to a previous connection's approval is not an approval.
 * - **Losing the workbench settles what is pending.** An approval nobody can
 *   answer is told so, rather than left hanging until the Agent's own timeout.
 *
 * Frames are dispatched in the order they are parsed, inside the stream's data
 * handler, so ordering is the stream's ordering and nothing is dropped to keep
 * up. The process spawn is injected so the whole lifecycle -- connect, reverse
 * request, stale answer, exit, crash cleanup -- is testable without Electron
 * and without a real `agentd`.
 */
import { randomUUID } from "node:crypto";
import { DecisionBroker, DecisionError, decisionDismiss } from "./phone/broker";
import type { PhoneDesktopRequest } from "../../src/phoneContract";
import type { AgentEnvironment } from "../../src/desktopHostContract";
import {
  FrameReader,
  INTERNAL_ERROR,
  METHOD_NOT_FOUND,
  RpcDecodeError,
  decodeMessage,
  encodeMessage,
  type RpcErrorBody,
  type RpcId,
} from "./jsonRpc";
import { callAgentdTimeoutMessage, callAgentdTimeoutMs } from "./rpcTimeout";
import type { DesktopClientCapabilities } from "../../src/generated/DesktopClientCapabilities";
import type { NativeHistoryLocation } from "../../src/generated/NativeHistoryLocation";
import type { ServiceIdentity } from "../../src/generated/ServiceIdentity";
import type { ServiceScope } from "../../src/generated/ServiceScope";
import {
  classifyExit,
  classifyWslText,
  connectFailure,
  encodeConnectFailure,
  type ConnectFailureReason,
} from "./wslText";

export interface ServiceStreams {
  stdin: NodeJS.WritableStream;
  stdout: NodeJS.ReadableStream;
  stderr: NodeJS.ReadableStream;
}

/**
 * A running service, reduced to what the bridge needs.
 *
 * Deliberately not `ChildProcess`: the supervisor's job is lifecycle and
 * ownership, and the tests that matter here are about a service that exits at
 * an awkward moment. A fake that implements five members exercises those
 * honestly; a fake that implements `ChildProcess` mostly exercises itself.
 */
export interface ServiceProcess extends ServiceStreams {
  readonly pid: number | undefined;
  onExit(listener: (code: number | null, signal: string | null) => void): void;
  onError(listener: (error: Error) => void): void;
  /** Ask it to stop. Bounded escalation to a hard kill is the host's job. */
  kill(): void;
}

export interface AgentdSink {
  request(event: { id: RpcId; method: string; params: unknown; requestId?: string; connectionId?: string }): boolean;
  notification(event: { method: string; params: unknown }): void;
  exit(event: { code: number | null }): void;
  stderr(line: string): void;
}

export type AgentdObservation =
  | { kind: "connection"; connectionId: string | null }
  | { kind: "notification"; connectionId: string; method: string; params: unknown }
  | { kind: "request"; connectionId: string; id: RpcId; method: string; params: unknown; requestId?: string }
  | { kind: "settled"; connectionId: string; id: RpcId; reason: "answered" | "unavailable" | "withdrawn" };

/** Retains the remote code without changing the desktop's existing error text. */
export class AgentdRpcError extends Error {
  constructor(readonly code: number, readonly remoteMessage: string, readonly data?: unknown) {
    super(`remote RPC error ${code}: ${remoteMessage}`);
    this.name = "AgentdRpcError";
  }
}

export type SpawnService = (
  distro: string | undefined,
  agentdPath: string,
  /** Where a Windows desktop runs it; the platform's own way when absent. */
  environment?: AgentEnvironment,
) => ServiceProcess;

/**
 * What the host answers for a service. `signal` ends with the workbench as
 * well (a reload renews it); `service` only with the connection, which is
 * the service's life: `agentd --stdio` stops everything once its desktop
 * goes. Two services at once share one host (phase 4), and what one of them
 * holds -- Antigravity's browser -- is told apart by it.
 */
export interface HostRequests {
  methods: ReadonlySet<string>;
  capabilities: DesktopClientCapabilities;
  request(method: string, params: unknown, signal: AbortSignal, service: AbortSignal): Promise<unknown>;
  notification(method: string, params: unknown, signal: AbortSignal, service: AbortSignal): void;
}

/** The reverse methods the workbench owns. Everything else is refused. */
const RENDERER_OWNED_REQUESTS = new Set(["approval.request", "input.request"]);

const INITIALIZE_TIMEOUT_MS = 10_000;
const SHUTDOWN_TIMEOUT_MS = 3_000;
/** How long a failed connection waits for the exit status that explains it. */
const EXIT_REPORT_GRACE_MS = 1_000;

interface PendingCall {
  method: string;
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

/** `agentd`'s code for a frame of another service or an ended instance. */
export const SERVICE_SCOPE_MISMATCH = -32090;

/** The scope a service named on initializing, when it names a whole one. */
export function serviceIdentityOf(initialized: unknown): ServiceIdentity | undefined {
  const service = (initialized as { service?: unknown } | null)?.service as Partial<ServiceIdentity> | undefined;
  const scope = service?.scope as Partial<ServiceScope> | undefined;
  const kind = (service?.environment as { kind?: unknown } | undefined)?.kind;
  if (!scope || typeof scope.serviceId !== "string" || !scope.serviceId || typeof scope.instanceId !== "string" || !scope.instanceId) return undefined;
  if (kind !== "windows" && kind !== "wsl" && kind !== "linux") return undefined;
  return service as ServiceIdentity;
}

function sameScope(received: unknown, bound: ServiceScope): boolean {
  const scope = received as Partial<ServiceScope> | null | undefined;
  return !!scope && typeof scope === "object" && scope.serviceId === bound.serviceId && scope.instanceId === bound.instanceId;
}

export class ConnectFailureError extends Error {
  readonly reason: ConnectFailureReason;

  constructor(reason: ConnectFailureReason, detail?: unknown) {
    // The workbench parses this back into a `ConnectFailure`, so the message
    // has to be the encoded object and nothing else -- no prefix, no wrapper.
    super(encodeConnectFailure(connectFailure(reason, detail)));
    this.name = "ConnectFailureError";
    this.reason = reason;
  }
}

/** How much of a failing service's own complaint is kept to explain it. */
const STDERR_TAIL_CHARS = 2048;

class Connection {
  readonly id = randomUUID();
  readonly pendingReverse = new Map<string, string>();
  readonly decisions = new DecisionBroker(this.id);
  readonly rendererRequests = this.decisions.requests;
  private readonly pendingCalls = new Map<number, PendingCall>();
  private readonly reader = new FrameReader();
  private nextId = 1;
  private closed = false;
  private exitCode: number | null | undefined;
  private exited = false;
  private stderrTail = "";
  private readonly exitWaiters: (() => void)[] = [];
  private hostLifetime = new AbortController();
  /** Ends only as the connection does, unlike `hostLifetime` (`HostRequests`). */
  private readonly serviceLifetime = new AbortController();
  /**
   * The service and run this pipe belongs to, from its initialization: every frame written carries it, and a
   * frame naming another is refused -- two services can both send id 1, and
   * one's answer must never settle the other's approval.
   */
  private scope: ServiceScope | undefined;
  private identity: ServiceIdentity | undefined;

  constructor(
    readonly service: ServiceProcess,
    private readonly sink: AgentdSink,
    private readonly onClosed: (connection: Connection) => void,
    private readonly hostRequests?: HostRequests,
    private readonly observe?: (event: AgentdObservation) => void,
    private readonly retainDecisions: () => boolean = () => false,
    private readonly shareDecisions: () => boolean = () => false,
  ) {
    service.stdin.on("error", () => this.finish());
    service.stdout.on("data", (chunk: Buffer) => this.onStdout(chunk));
    service.stdout.on("end", () => this.finish());
    service.stdout.on("error", (error: Error) => {
      this.sink.stderr(`protocol error: ${error.message}`);
      this.finish();
    });
    service.stderr.setEncoding("utf8");
    let stderrTail = "";
    service.stderr.on("data", (chunk: string) => {
      // Kept as well as forwarded. When a connection fails before it is up, the
      // service's own complaint -- "No such file or directory", "cannot execute
      // binary file" -- is the only thing that says *which* failure it was, and
      // the RPC layer only knows that the stream closed.
      this.stderrTail = (this.stderrTail + chunk).slice(-STDERR_TAIL_CHARS);
      stderrTail += chunk;
      const lines = stderrTail.split("\n");
      stderrTail = lines.pop() ?? "";
      for (const line of lines) this.sink.stderr(line.replace(/\r$/, ""));
    });
    service.stderr.on("end", () => {
      if (stderrTail) this.sink.stderr(stderrTail);
      stderrTail = "";
    });
    service.onExit((code) => {
      this.exitCode = code;
      this.exited = true;
      for (const waiter of this.exitWaiters.splice(0)) waiter();
      this.finish();
    });
    service.onError((error) => {
      this.sink.stderr(`agentd process error: ${error.message}`);
      this.finish();
    });
  }

  get hasExited(): boolean {
    return this.exited;
  }

  get lastExitCode(): number | null | undefined {
    return this.exitCode;
  }

  get stderrSoFar(): string {
    return this.stderrTail;
  }

  get serviceIdentity(): ServiceIdentity | undefined {
    return this.identity;
  }

  /**
   * Wait a little for the exit code before explaining a failure.
   *
   * A process that could not start closes its pipes before the kernel reports
   * its status, so reading the code the instant the stream ends usually reads
   * nothing -- and a connection that failed because `agentd` was not there gets
   * explained as a protocol mismatch, sending the user to look in the wrong
   * place. Found by running this host against the real service.
   */
  async waitForExit(timeoutMs: number): Promise<number | null | undefined> {
    if (this.exited) return this.exitCode;
    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        const at = this.exitWaiters.indexOf(settle);
        if (at !== -1) this.exitWaiters.splice(at, 1);
        resolve();
      }, timeoutMs);
      timer.unref?.();
      const settle = () => {
        clearTimeout(timer);
        resolve();
      };
      this.exitWaiters.push(settle);
    });
    return this.exitCode;
  }

  private dismissDecision(entry: PhoneDesktopRequest): void {
    try { this.sink.notification(decisionDismiss(entry)); } catch { /* Renderer loss cannot block a phone answer. */ }
  }

  requestEvent(entry: PhoneDesktopRequest): { id: RpcId; method: string; params: unknown; requestId?: string; connectionId?: string } {
    return this.shareDecisions() ? entry : { id: entry.id, method: entry.method, params: entry.params };
  }

  call(method: string, params: unknown, timeoutMs = callAgentdTimeoutMs(method)): Promise<unknown> {
    if (this.closed) return Promise.reject(new Error("agentd is not connected"));
    const id = this.nextId++;
    return new Promise<unknown>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingCalls.delete(id);
        reject(new Error(callAgentdTimeoutMessage(method)));
      }, timeoutMs);
      // `unref` so a pending deadline never keeps the process alive at quit.
      timer.unref?.();
      this.pendingCalls.set(id, { method, resolve, reject, timer });
      try {
        this.write({ jsonrpc: "2.0", id, method, params });
      } catch (error) {
        clearTimeout(timer);
        this.pendingCalls.delete(id);
        reject(error as Error);
      }
    });
  }

  /**
   * Answer a reverse request, once.
   *
   * The entry is removed before the frame is written, so a double click, a
   * duplicated IPC message and a replayed answer all find nothing pending and
   * are refused. An id from a previous connection is not in this map at all.
   */
  respond(id: RpcId, result: unknown, owner: "renderer" | "host" = "renderer", requestId?: string, connectionId?: string): boolean {
    const method = this.pendingReverse.get(String(id));
    if (!method || (owner === "renderer" && !RENDERER_OWNED_REQUESTS.has(method))) return false;
    const decision = owner === "renderer" && this.shareDecisions() ? this.decisions.claim(id, result, requestId, connectionId) : undefined;
    this.rendererRequests.delete(String(id));
    if (!this.pendingReverse.delete(String(id))) return false;
    if (decision) this.dismissDecision(decision);
    try {
      this.write({ jsonrpc: "2.0", id, result });
      this.observe?.({ kind: "settled", connectionId: this.id, id, reason: "answered" });
    } catch (error) {
      this.observe?.({ kind: "settled", connectionId: this.id, id, reason: "unavailable" });
      throw error;
    }
    return true;
  }

  respondError(id: RpcId, code: number, message: string): void {
    this.write({ jsonrpc: "2.0", id, error: { code, message } satisfies RpcErrorBody });
  }

  /**
   * Tell every pending reverse request that nobody is going to answer it.
   *
   * Called when the workbench goes away. The alternative is an Agent blocked on
   * a dialog that no longer exists until its own timeout, which reads to the
   * user as a hung session.
   */
  settlePendingReverse(message: string, keepDecisions = false): number {
    this.hostLifetime.abort();
    this.hostLifetime = new AbortController();
    const outstanding = [...this.pendingReverse.keys()].filter((id) => !keepDecisions || !this.rendererRequests.has(id));
    for (const id of outstanding) {
      this.pendingReverse.delete(id);
      const decision = this.rendererRequests.get(id);
      if (decision) {
        this.rendererRequests.delete(id); if (this.shareDecisions()) this.dismissDecision(decision);
        this.observe?.({ kind: "settled", connectionId: this.id, id: decision.id, reason: "unavailable" });
      }
    }
    for (const id of outstanding) {
      const numeric = Number(id);
      this.respondError(Number.isNaN(numeric) || String(numeric) !== id ? id : numeric, INTERNAL_ERROR, message);
    }
    return outstanding.length;
  }

  close(): void {
    this.closed = true;
    this.hostLifetime.abort();
    this.serviceLifetime.abort();
    for (const [, call] of this.pendingCalls) {
      clearTimeout(call.timer);
      call.reject(new Error("agentd connection closed"));
    }
    this.pendingCalls.clear();
    this.pendingReverse.clear();
    this.rendererRequests.clear();
  }

  private write(message: object): void {
    if (this.closed) throw new Error("agentd is not connected");
    this.service.stdin.write(encodeMessage(this.scope ? { ...message, serviceScope: this.scope } : message));
  }

  /**
   * Bind the pipe to the service its initialization named, before any later
   * frame of the same chunk is dispatched: a reverse request read right
   * after the answer is already checked against it.
   */
  private bind(initialized: unknown): void {
    const identity = serviceIdentityOf(initialized);
    if (!identity) return;
    this.identity = identity;
    this.scope = { serviceId: identity.scope.serviceId, instanceId: identity.scope.instanceId };
  }

  private onStdout(chunk: Buffer): void {
    // A connection that has been torn down keeps its stream handlers until the
    // pipe actually closes, and `agentd` may still have frames in flight. They
    // belong to a session this host no longer owns: a late `session/update` for
    // a replaced connection would write into the wrong transcript, and a late
    // reverse request would open a dialog nobody can answer.
    if (this.closed) return;
    let frames: string[];
    try {
      frames = this.reader.push(chunk);
    } catch (error) {
      this.sink.stderr(`protocol error: ${(error as Error).message}`);
      this.finish();
      return;
    }
    for (const frame of frames) this.dispatch(frame);
  }

  private forgetWithdrawn(method: string, params: unknown): void {
    const p = params as { approvalId?: unknown; inputId?: unknown; sessionId?: unknown;
      event?: { sessionId?: unknown; turnId?: unknown; event?: { type?: unknown } } } | null;
    for (const [key, request] of this.rendererRequests) {
      const r = request.params as { approvalId?: unknown; inputId?: unknown; sessionId?: unknown; turnId?: unknown } | null;
      if (!r) continue;
      const withdrawn = (method === "approval.dismiss" && typeof p?.approvalId === "string" && r.approvalId === p.approvalId)
        || (method === "input.dismiss" && typeof p?.inputId === "string" && r.inputId === p.inputId)
        || (method === "session.released" && typeof p?.sessionId === "string" && r.sessionId === p.sessionId)
        || (method === "session.event" && r.sessionId === p?.event?.sessionId
          && (p?.event?.event?.type === "agent_exited"
            || (p?.event?.event?.type === "turn_completed" && typeof p?.event?.turnId === "string" && r.turnId === p.event.turnId)));
      if (!withdrawn) continue;
      this.rendererRequests.delete(key);
      if (!this.pendingReverse.delete(key)) continue;
      // agentd's reverse call still needs a response after its caller withdraws
      // the dialog. Claim first, then refuse: an omitted approval option never
      // grants consent, and a cancelled question supplies no accepted values.
      try {
        this.write({ jsonrpc: "2.0", id: request.id,
          result: request.method === "approval.request" ? {} : { action: "cancel", values: {} } });
      } finally {
        if (this.shareDecisions()) this.dismissDecision(request);
        this.observe?.({ kind: "settled", connectionId: this.id, id: request.id, reason: "withdrawn" });
      }
    }
  }

  private dispatch(frame: string): void {
    let message;
    try {
      message = decodeMessage(frame);
    } catch (error) {
      const detail = error instanceof RpcDecodeError ? error.message : String(error);
      this.sink.stderr(`protocol error: ${detail}`);
      return;
    }
    if (this.scope && !sameScope(message.serviceScope, this.scope)) {
      // Another service's frame, or one of an instance that has ended: never
      // delivered, and a request is told so in this pipe's own scope.
      this.sink.stderr(`protocol error: a frame named another Synchord service (${JSON.stringify(message.serviceScope ?? null)})`);
      if (message.kind === "request") {
        this.write({ jsonrpc: "2.0", id: message.request.id, error: { code: SERVICE_SCOPE_MISMATCH,
          message: "This message belongs to another Synchord service or an expired service instance; use its original connection",
          data: { kind: "service_scope_mismatch" } } });
      }
      return;
    }
    switch (message.kind) {
      case "success": {
        const call = this.pendingCalls.get(asNumericId(message.id));
        if (!call) return;
        this.pendingCalls.delete(asNumericId(message.id));
        clearTimeout(call.timer);
        if (call.method === "agentd.initialize" && !this.scope) this.bind(message.result);
        call.resolve(message.result);
        return;
      }
      case "error": {
        const call = this.pendingCalls.get(asNumericId(message.id));
        if (!call) return;
        this.pendingCalls.delete(asNumericId(message.id));
        clearTimeout(call.timer);
        call.reject(new AgentdRpcError(message.error.code, message.error.message, message.error.data));
        return;
      }
      case "notification":
        this.forgetWithdrawn(message.notification.method, message.notification.params);
        this.observe?.({ kind: "notification", connectionId: this.id, ...message.notification });
        this.hostRequests?.notification(message.notification.method, message.notification.params, this.hostLifetime.signal, this.serviceLifetime.signal);
        this.sink.notification({ method: message.notification.method, params: message.notification.params });
        return;
      case "request": {
        const { id, method, params } = message.request;
        if (method === "client.ping") {
          const nonce = (params as { nonce?: unknown } | null)?.nonce;
          if (typeof nonce === "string") this.write({ jsonrpc: "2.0", id, result: { pong: nonce } });
          else this.respondError(id, -32602, "client.ping requires a string nonce");
          return;
        }
        if (this.hostRequests?.methods.has(method)) {
          const signal = this.hostLifetime.signal;
          this.pendingReverse.set(String(id), method);
          void this.hostRequests.request(method, params, signal, this.serviceLifetime.signal).then(
            (result) => {
              if (!this.closed && !signal.aborted) this.respond(id, result, "host");
            },
            (error: unknown) => {
              if (!this.closed && !signal.aborted && this.pendingReverse.delete(String(id))) {
                this.respondError(id, INTERNAL_ERROR, error instanceof Error ? error.message : String(error));
              }
            },
          );
          return;
        }
        if (!RENDERER_OWNED_REQUESTS.has(method)) {
          this.respondError(id, METHOD_NOT_FOUND, `Desktop does not support ${method}`);
          return;
        }
        this.pendingReverse.set(String(id), method);
        const decision = this.decisions.offer(id, method as "approval.request" | "input.request", params);
        this.observe?.({ kind: "request", connectionId: this.id, ...this.requestEvent(decision) });
        if (!this.sink.request(this.requestEvent(decision)) && !this.retainDecisions()) {
          this.pendingReverse.delete(String(id));
          this.rendererRequests.delete(String(id));
          this.observe?.({ kind: "settled", connectionId: this.id, id, reason: "unavailable" });
          this.respondError(id, METHOD_NOT_FOUND, "Desktop request handler unavailable");
        }
        return;
      }
    }
  }

  private finish(): void {
    if (this.closed) return;
    this.close();
    this.onClosed(this);
  }
}

function asNumericId(id: RpcId): number {
  return typeof id === "number" ? id : Number.NaN;
}

export class AgentdBridge {
  private connection: Connection | undefined;
  private connecting = false;
  private readonly observers = new Set<(event: AgentdObservation) => void>();
  private sink: AgentdSink | undefined;
  /** The service the connection runs, and what it answered on initializing. */
  private established: { distro: string | undefined; path: string; environment: AgentEnvironment | undefined; scoped: boolean; initialized: unknown } | undefined;
  /** A service whose connection failed while it still ran, being stopped. */
  private stopping: Promise<void> | undefined;
  private retainDecisions = false;
  private sharedDecisions = false;

  constructor(private readonly spawn: SpawnService, private readonly hostRequests?: HostRequests) {}

  /** The workbench that owns sessions. Replacing it replaces the destination. */
  attach(sink: AgentdSink): void {
    this.sink = sink;
  }

  get connected(): boolean {
    return this.connection !== undefined;
  }

  /** Initialized transport generation, stable across a renderer reload. */
  get connectionId(): string | null {
    return this.established ? this.connection?.id ?? null : null;
  }

  /** The service and run the connection is bound to, once initialized; none from a service older than scopes. */
  get service(): ServiceIdentity | undefined {
    return this.established ? this.connection?.serviceIdentity : undefined;
  }

  /** Independent of renderer attachment; subscribing never owns a reverse call. */
  observe(observer: (event: AgentdObservation) => void): () => void {
    this.observers.add(observer);
    try {
      observer({ kind: "connection", connectionId: this.connectionId });
      if (this.connectionId && this.connection) {
        for (const request of this.connection.rendererRequests.values()) {
          observer({ kind: "request", connectionId: this.connectionId, ...this.connection.requestEvent(request) });
        }
      }
    } catch { /* The observer is isolated from the existing service and renderer. */ }
    return () => this.observers.delete(observer);
  }

  private observed(event: AgentdObservation): void {
    for (const observer of this.observers) {
      try { observer(event); } catch { /* An observer cannot break stdio delivery. */ }
    }
  }

  /**
   * `nativeHistoryLocations`: stores the host found that agentd cannot, in
   * the Agents' namespace (the Codex desktop app's, on Windows).
   * `environment`: where a Windows desktop runs this service, WSL or Windows.
   * `requireServiceScope`: the connection is one of two services at once: every frame must then carry its
   * service, and a service that cannot say which it is is refused, not
   * used as if it could. `expectedServiceId`: a reconnection, which must
   * reach the same durable service it had.
   */
  async connect(distro: string | undefined, agentdPath: string, initialize: { nativeHistoryLocations?: NativeHistoryLocation[]; environment?: AgentEnvironment; requireServiceScope?: boolean; expectedServiceId?: string } = {}): Promise<unknown> {
    const path = agentdPath.trim();
    if (!path) throw new ConnectFailureError("emptyPath");
    // A workbench that reloaded asks again for the service it left running:
    // that one is taken up, not refused. Refused, the workbench disconnected
    // to recover, which stopped every Agent the service was running.
    const established = this.established;
    if (this.connection && !this.connecting && established && established.distro === distro && established.path === path && established.environment === initialize.environment
      && established.scoped === !!initialize.requireServiceScope) {
      return established.initialized;
    }
    // Reserve the whole spawn + initialize sequence, not just the check.
    if (this.connecting || this.connection) throw new ConnectFailureError("alreadyConnected");
    this.connecting = true;
    let connection: Connection;
    try {
      // A failed connection's service stops first: a second one would find
      // the state it holds and wait for it, or fail.
      const stopping = this.stopping;
      if (stopping) {
        await stopping;
        if (this.stopping === stopping) this.stopping = undefined;
      }
      const sink = this.sink ?? silentSink();
      let service: ServiceProcess;
      try {
        service = this.spawn(distro, path, initialize.environment);
      } catch (error) {
        throw spawnFailure(error as NodeJS.ErrnoException);
      }
      connection = new Connection(service, sink, (closed) => this.onConnectionClosed(closed), this.hostRequests, (event) => this.observed(event), () => this.retainDecisions, () => this.sharedDecisions);
      this.connection = connection;
    } finally {
      this.connecting = false;
    }

    try {
      const locations = initialize.nativeHistoryLocations ?? [];
      const params = {
        ...(this.hostRequests ? { clientCapabilities: this.hostRequests.capabilities } : {}),
        ...(locations.length > 0 ? { nativeHistoryLocations: locations } : {}),
        ...(initialize.requireServiceScope ? { requireServiceScope: true } : {}),
        ...(initialize.requireServiceScope && initialize.expectedServiceId ? { expectedServiceId: initialize.expectedServiceId } : {}),
      };
      let initialized: unknown;
      try {
        initialized = await connection.call("agentd.initialize", params, INITIALIZE_TIMEOUT_MS);
      } catch (error) {
        // Another durable service than the one this desktop had, or one that
        // cannot hold its state alone: either way not this connection's.
        if (error instanceof AgentdRpcError && error.code === SERVICE_SCOPE_MISMATCH) {
          throw new ConnectFailureError("serviceChanged", error.remoteMessage);
        }
        throw error;
      }
      if (this.connection !== connection) {
        throw new ConnectFailureError("protocolMismatch", "agentd closed its RPC stream during initialization");
      }
      if (initialize.requireServiceScope) {
        const capable = (initialized as { capabilities?: { serviceScopeV1?: unknown } } | null)?.capabilities?.serviceScopeV1 === true;
        const identity = connection.serviceIdentity;
        if (!capable || !identity) throw new ConnectFailureError("protocolMismatch", "This agentd cannot run beside another service: it does not say which service it is.");
        if (initialize.expectedServiceId && identity.scope.serviceId !== initialize.expectedServiceId) {
          throw new ConnectFailureError("serviceChanged", `expected ${initialize.expectedServiceId}, reached ${identity.scope.serviceId}`);
        }
      }
      this.established = { distro, path, environment: initialize.environment, scoped: !!initialize.requireServiceScope, initialized };
      this.observed({ kind: "connection", connectionId: connection.id });
      // An initialization result and a reverse request may share one stdout
      // chunk: replay those retained while the generation was not established.
      for (const request of connection.rendererRequests.values()) {
        this.observed({ kind: "request", connectionId: connection.id, ...connection.requestEvent(request) });
      }
      return initialized;
    } catch (error) {
      const timedOut = (error as Error).message.includes("timed out");
      const exit = await connection.waitForExit(EXIT_REPORT_GRACE_MS);
      const stderr = connection.stderrSoFar;
      await this.teardown(connection);
      if (error instanceof ConnectFailureError) throw error;
      throw initializeFailure((error as Error).message, stderr, exit, timedOut);
    }
  }

  async disconnect(): Promise<void> {
    const connection = this.connection;
    if (!connection) return;
    await this.teardown(connection);
  }

  call(method: string, params: unknown): Promise<unknown> {
    const connection = this.connection;
    if (!connection) return Promise.reject(new Error("agentd is not connected"));
    return connection.call(method, params);
  }

  respond(id: RpcId, result: unknown, requestId?: string, connectionId?: string): void {
    const connection = this.connection;
    if (!connection) throw new Error("agentd is not connected");
    if (!connection.respond(id, result, "renderer", requestId, connectionId)) throw new Error("the agentd request is no longer pending");
  }

  /** Enabled gateway owns user decisions across renderer loss, not host tools. */
  /** Installed once by the gateway; standalone supervisors retain their old wire sink. */
  enableDecisionBroker(): void { this.sharedDecisions = true; }
  setRetainDecisions(enabled: boolean): void { this.retainDecisions = enabled; }
  rendererLost(message: string): number { return this.connection?.settlePendingReverse(message, this.retainDecisions) ?? 0; }
  getPendingRequests(): { connectionId: string | null; requests: PhoneDesktopRequest[] } {
    return { connectionId: this.connectionId, requests: this.connectionId
      ? [...(this.connection?.rendererRequests.values() ?? [])] : [] };
  }
  respondDecision(kind: "approval" | "input", requestId: string, result: unknown, generation: string): void {
    const connection = this.connection;
    if (!connection || generation !== this.connectionId) throw new DecisionError(-32040, "This request is no longer pending.");
    const entry = connection.decisions.find(requestId, kind);
    this.respond(entry.id, result, entry.requestId, generation);
  }

  /** How many approvals or questions are waiting for the workbench right now. */
  pendingReverseCount(): number {
    return this.connection?.pendingReverse.size ?? 0;
  }

  settlePendingReverse(message: string): number {
    return this.connection?.settlePendingReverse(message) ?? 0;
  }

  /**
   * Stop the service on the way out.
   *
   * Graceful first -- `agentd.shutdown`, then stdin EOF, which is what its
   * stdio loop actually waits on -- and only then a kill. Killing `wsl.exe`
   * alone does not prove the Linux side ended, so the ordering matters more
   * here than the signal does.
   */
  private async teardown(connection: Connection): Promise<void> {
    if (this.connection === connection) {
      this.connection = undefined;
      this.established = undefined;
      this.observed({ kind: "connection", connectionId: null });
    }
    connection.settlePendingReverse("The desktop disconnected before the request finished.");
    if (!connection.hasExited) {
      await Promise.race([
        connection.call("agentd.shutdown", {}, SHUTDOWN_TIMEOUT_MS).catch(() => undefined),
        delay(SHUTDOWN_TIMEOUT_MS),
      ]);
    }
    connection.close();
    try {
      connection.service.stdin.end();
    } catch {
      // A service that already exited has no stdin left to close.
    }
    if (!connection.hasExited) connection.service.kill();
  }

  private onConnectionClosed(connection: Connection): void {
    if (this.connection !== connection) return;
    this.connection = undefined;
    this.established = undefined;
    this.observed({ kind: "connection", connectionId: null });
    // A broken stream or a malformed frame ends the connection while its
    // service may still run, with its Agents and its hold on the state. Nobody
    // else holds it any more, so it is stopped here.
    if (!connection.hasExited) this.stopping = release(connection);
    this.sink?.exit({ code: connection.lastExitCode ?? null });
  }
}

/**
 * Stop a service whose connection is gone: close its input, which is what its
 * stdio loop waits on -- it then closes its conversations and exits -- and kill
 * it if it has not exited by the shutdown grace.
 */
async function release(connection: Connection): Promise<void> {
  try {
    connection.service.stdin.end();
  } catch {
    // Its input is already closed.
  }
  await connection.waitForExit(SHUTDOWN_TIMEOUT_MS);
  if (!connection.hasExited) connection.service.kill();
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    const timer = setTimeout(resolve, ms);
    timer.unref?.();
  });
}

function silentSink(): AgentdSink {
  return {
    request: () => false,
    notification: () => undefined,
    exit: () => undefined,
    stderr: () => undefined,
  };
}

export function spawnFailure(error: NodeJS.ErrnoException): ConnectFailureError {
  if (error.code === "ENOENT") return new ConnectFailureError("wslMissing");
  return new ConnectFailureError("spawnFailed", error.message);
}

/**
 * Say what actually went wrong, in the order the evidence is trustworthy.
 *
 * The service's own stderr is read first because it is the only source that
 * names the cause -- "No such file or directory", "Permission denied",
 * "cannot execute binary file". The RPC error is next, then the exit code. A
 * bare "the stream closed" is the weakest evidence there is, and treating it as
 * a protocol mismatch was sending users to reinstall a service that was simply
 * not at the path they had typed.
 */
export function initializeFailure(
  message: string,
  stderr: string,
  exit: number | null | undefined,
  timedOut: boolean,
): ConnectFailureError {
  const detail = stderr.trim() ? `${message}\n${stderr.trim()}` : message;
  const fromService = classifyWslText(stderr);
  if (fromService) return new ConnectFailureError(fromService, detail);
  const textual = classifyWslText(message);
  if (textual) return new ConnectFailureError(textual, detail);
  if (typeof exit === "number" && exit !== 0) {
    return new ConnectFailureError(classifyExit(exit, timedOut), detail);
  }
  if (timedOut) return new ConnectFailureError("initializeTimeout");
  return new ConnectFailureError("protocolMismatch", detail);
}
