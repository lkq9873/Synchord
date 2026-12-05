import type { SessionEvent } from "../../apps/desktop/src/generated/SessionEvent";
import type { PhoneDismissReason, PhonePending, PhoneState } from "../../apps/desktop/src/phoneContract";
import { API_BASE, Gateway, GatewayError, PhoneRpcError, newRequestId } from "./gateway";

/** Where the phone's live connection stands. */
export type SocketStatus = "connecting" | "open" | "reconnecting" | "revoked" | "incompatible" | "stopped";

export interface SocketHandlers {
  status(status: SocketStatus): void;
  state(state: PhoneState): void;
  event(event: SessionEvent): void;
  request(pending: PhonePending): void;
  dismiss(requestId: string, reason: PhoneDismissReason): void;
}

export type WatchResult = { sessionIds: string[]; heads: Record<string, number> };

type Call = { resolve(value: unknown): void; reject(error: Error): void; timer: ReturnType<typeof setTimeout> };
type MakeSocket = (url: string, protocols: string[]) => WebSocket;

/** Waits before reconnecting, longer each time, up to half a minute. */
const BACKOFF_MS = [1000, 2000, 4000, 8000, 15000, 30000];
const CALL_TIMEOUT_MS = 15000;
/** How long a connection the phone slept through has to answer before it is replaced. */
const WAKE_PING_MS = 4000;

/**
 * The phone's one WebSocket to the gateway: a fresh one-use
 * ticket for each connection, the live state and the watched conversations'
 * events, and reconnection with the state given afresh. A revoked phone stops
 * and says so; nothing is sent on the socket but watch and ping.
 */
export class PhoneSocket {
  private socket?: WebSocket;
  private stopped = true;
  private attempt = 0;
  private retry?: ReturnType<typeof setTimeout>;
  private readonly calls = new Map<string, Call>();
  private generationValue = 0;
  /** The newest state heard on this connection: an older one is not put back. */
  private revision = -1;
  /** Invalidates a ticket request from before a stop or another connection attempt. */
  private connectionAttempt = 0;

  constructor(
    private readonly gateway: Gateway,
    private readonly handlers: SocketHandlers,
    private readonly makeSocket: MakeSocket = (url, protocols) => new WebSocket(url, protocols),
    private readonly origin: string = location.origin,
    private readonly requestId: () => string = newRequestId,
  ) {}

  /** Each connection's number: a watch belongs to the connection it was made on. */
  get generation(): number {
    return this.generationValue;
  }

  get open(): boolean {
    return this.socket?.readyState === WebSocket.OPEN;
  }

  start(): void {
    if (!this.stopped) return;
    this.stopped = false;
    this.attempt = 0;
    void this.connect();
  }

  stop(): void {
    this.stopped = true;
    this.connectionAttempt += 1;
    clearTimeout(this.retry);
    const socket = this.socket;
    this.socket = undefined;
    socket?.close(1000);
    this.failCalls("The connection was closed.");
    this.handlers.status("stopped");
  }

  /**
   * Back in the foreground: reconnect at once rather than at the next try. A
   * connection that looks open is asked to answer first: iOS may have dropped
   * it while the page slept without closing it.
   */
  wake(): void {
    if (this.stopped) return;
    const socket = this.socket;
    if (!socket) {
      clearTimeout(this.retry);
      void this.connect();
      return;
    }
    if (socket.readyState !== WebSocket.OPEN) return;
    this.call("phone.ping", { nonce: this.requestId() }, WAKE_PING_MS).catch((cause) => {
      // A refusal is an answer too: only silence means the connection is gone.
      if (cause instanceof PhoneRpcError || this.socket !== socket || this.stopped) return;
      this.socket = undefined;
      socket.close();
      this.failCalls("The connection was closed.");
      this.attempt = 0;
      void this.connect();
    });
  }

  watch(sessionIds: string[]): Promise<WatchResult> {
    return this.call("phone.watch", { sessionIds }) as Promise<WatchResult>;
  }

  unwatch(sessionIds: string[]): Promise<{ sessionIds: string[] }> {
    return this.call("phone.unwatch", { sessionIds }) as Promise<{ sessionIds: string[] }>;
  }

  private async connect(): Promise<void> {
    if (this.stopped) return;
    const connectionAttempt = ++this.connectionAttempt;
    this.handlers.status(this.attempt === 0 ? "connecting" : "reconnecting");
    let ticket;
    try {
      ticket = await this.gateway.socketTicket();
    } catch (error) {
      if (this.stopped || this.connectionAttempt !== connectionAttempt) return;
      if (error instanceof GatewayError && error.unauthorized) {
        this.end("revoked");
        return;
      }
      this.schedule(error instanceof GatewayError ? error.retryAfterSeconds : undefined);
      return;
    }
    if (this.stopped || this.connectionAttempt !== connectionAttempt) return;
    const url = `${this.origin.replace(/^http/, "ws")}${API_BASE}/ws`;
    let socket: WebSocket;
    try {
      socket = this.makeSocket(url, [ticket.protocol, `auth.${ticket.ticket}`]);
    } catch {
      this.schedule();
      return;
    }
    this.socket = socket;
    this.generationValue += 1;
    this.revision = -1;
    socket.onopen = () => {
      if (this.socket !== socket) return;
      this.attempt = 0;
      this.handlers.status("open");
    };
    socket.onmessage = (message) => {
      if (this.socket === socket && typeof message.data === "string") this.receive(message.data);
    };
    socket.onclose = (close) => {
      if (this.socket !== socket) return;
      this.socket = undefined;
      this.failCalls("The connection was closed.");
      if (close.code === 4401 || close.code === 4403) this.end("revoked");
      else if (close.code === 4406) this.end("incompatible");
      else this.schedule();
    };
  }

  private end(status: "revoked" | "incompatible"): void {
    this.stopped = true;
    clearTimeout(this.retry);
    this.handlers.status(status);
  }

  private schedule(retryAfterSeconds?: number): void {
    if (this.stopped) return;
    const wait = retryAfterSeconds !== undefined
      ? retryAfterSeconds * 1000
      : BACKOFF_MS[Math.min(this.attempt, BACKOFF_MS.length - 1)];
    this.attempt += 1;
    this.handlers.status("reconnecting");
    clearTimeout(this.retry);
    this.retry = setTimeout(() => void this.connect(), wait);
  }

  private call(method: string, params: Record<string, unknown>, timeout = CALL_TIMEOUT_MS): Promise<unknown> {
    const socket = this.socket;
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error("Not connected to the computer."));
    }
    const id = this.requestId();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.calls.delete(id);
        reject(new Error("The computer did not answer in time."));
      }, timeout);
      this.calls.set(id, { resolve, reject, timer });
      socket.send(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
    });
  }

  private failCalls(reason: string): void {
    for (const [id, call] of this.calls) {
      clearTimeout(call.timer);
      call.reject(new Error(reason));
      this.calls.delete(id);
    }
  }

  private receive(data: string): void {
    let message: { id?: unknown; method?: unknown; params?: Record<string, unknown>; result?: unknown; error?: { code?: number; message?: string } };
    try {
      message = JSON.parse(data);
    } catch {
      return;
    }
    if (typeof message.id === "string" && ("result" in message || "error" in message)) {
      const call = this.calls.get(message.id);
      if (!call) return;
      this.calls.delete(message.id);
      clearTimeout(call.timer);
      if (message.error) call.reject(new PhoneRpcError(message.error.code ?? -32603, message.error.message ?? "The computer refused."));
      else call.resolve(message.result);
      return;
    }
    const params = message.params ?? {};
    switch (message.method) {
      case "phone.state": {
        // The newest within one connection. A new connection's first is taken
        // as it comes: the computer counts from the start when it restarts.
        const revision = Number(params.revision);
        if (revision < this.revision) break;
        if (Number.isFinite(revision)) this.revision = revision;
        this.handlers.state(params as unknown as PhoneState);
        break;
      }
      case "session.event":
        if (params.event) this.handlers.event(params.event as SessionEvent);
        break;
      case "approval.request":
        this.handlers.request({ kind: "approval", requestId: String(params.requestId), request: params.request } as PhonePending);
        break;
      case "input.request":
        this.handlers.request({ kind: "input", requestId: String(params.requestId), request: params.request } as PhonePending);
        break;
      case "approval.dismiss":
      case "input.dismiss":
        this.handlers.dismiss(String(params.requestId), params.reason as PhoneDismissReason);
        break;
      default:
        break;
    }
  }
}
