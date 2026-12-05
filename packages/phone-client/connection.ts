import { readRunView } from "./runs";
import type { PhoneBootstrap, PhoneFeature, PhonePending, PhoneRunView, PhoneState } from "../../apps/desktop/src/phoneContract";
import type { SessionEvent } from "../../apps/desktop/src/generated/SessionEvent";
import { Gateway, GatewayError } from "./gateway";
import { PhoneIdentityError, PhoneProtocolError, verifyPairedDesktop } from "./nativePairing";
import { PhoneActions, type PhoneActionObservation } from "./operations";
import { PhoneConversations } from "./conversations";
import { PhoneAccounts } from "./accounts";
import { PhoneSessionResults } from "./results";
import { PhoneSocket, type SocketStatus, type WatchResult } from "./socket";

export interface PhoneConnectionView {
  status: SocketStatus;
  /** Identity and state are fresh; an unavailable Agent service is separate. */
  ready: boolean;
  state?: PhoneState;
  /** What the paired desktop offers, from its bootstrap. */
  features?: readonly PhoneFeature[];
  error?: string;
}

export interface PhoneConnectionOptions {
  origin: string;
  serverId: string;
  deviceId: string;
  makeSocket(url: string, protocols: string[]): WebSocket;
  requestId(): string;
}

const BOOTSTRAP_BACKOFF_MS = [1000, 2000, 4000, 8000, 15000, 30000];
/** The reads `PhoneConnection.rpc` passes; everything else is a typed action. */
const READS = new Set(["session.inspect", "session.events", "agent.list", "session.quota"]);

/** One paired desktop's live state, history transport and operation owner. */
export class PhoneConnection {
  readonly actions: PhoneActions;
  readonly conversations: PhoneConversations;
  /** An Agent's account and its sign-in (the desktop's feature `accounts`). */
  readonly accounts: PhoneAccounts;
  private readonly socket: PhoneSocket;
  private readonly changes = new Set<() => void>();
  private readonly events = new Set<(event: SessionEvent) => void>();
  private readonly expected: Pick<PhoneConnectionOptions, "serverId" | "deviceId">;
  private viewValue: PhoneConnectionView = { status: "stopped", ready: false };
  private foreground = false;
  private disposed = false;
  private physicalStatus: SocketStatus = "stopped";
  private blocked?: "identity" | "protocol" | "revoked";
  private error?: string;
  private bootstrap?: PhoneBootstrap;
  private bootstrapGeneration?: number;
  private state?: PhoneState;
  private stateGeneration?: number;
  private epoch = 0;
  private generationValue = 0;
  private bootstrapAttempt = 0;
  private retry?: ReturnType<typeof setTimeout>;

  constructor(private readonly gateway: Gateway, options: PhoneConnectionOptions) {
    this.expected = { serverId: options.serverId, deviceId: options.deviceId };
    this.socket = new PhoneSocket(gateway, {
      status: (status) => this.status(status),
      state: (state) => {
        if (!this.foreground || this.blocked || this.disposed) return;
        if (this.state?.service.connectionId !== state.service.connectionId) {
          this.generationValue += 1; this.conversations.invalidate();
        }
        this.state = state; this.stateGeneration = this.socket.generation;
        this.publish();
      },
      event: (event) => {
        if (!this.open) return;
        this.conversations.observeEvent(event);
        for (const listener of this.events) listener(event);
      },
      request: (entry) => this.pending((items) => items.some((item) => item.requestId === entry.requestId) ? items : [...items, entry]),
      dismiss: (requestId) => this.pending((items) => items.filter((item) => item.requestId !== requestId)),
    }, options.makeSocket, options.origin, options.requestId);
    this.actions = new PhoneActions({ rpc: <T,>(method: string, params: Record<string, unknown>, id?: string) => this.request<T>(method, params, id) },
      () => this.observation(), options.requestId);
    this.conversations = new PhoneConversations({ rpc: <T,>(method: string, params: Record<string, unknown>, id?: string) => this.request<T>(method, params, id) },
      { rpc: <T,>(method: string, params: Record<string, unknown>) => this.rpc<T>(method, params) },
      () => this.observation(), () => this.generation, options.requestId, () => this.publish());
    this.accounts = new PhoneAccounts(async <T,>(method: string, params: Record<string, unknown>, id?: string) => {
      const generation = this.requireOpen();
      const result = await this.request<T>(method, params, id); this.checkGeneration(generation); return result;
    }, options.requestId);
  }

  /** Stable external-store callbacks; the native hook owns foreground events. */
  readonly subscribe = (listener: () => void): (() => void) => { this.changes.add(listener); return () => { this.changes.delete(listener); }; };
  readonly snapshot = (): PhoneConnectionView => this.viewValue;
  subscribeEvents(listener: (event: SessionEvent) => void): () => void { this.events.add(listener); return () => { this.events.delete(listener); }; }

  /** History watches also expire on an Agent-service change inside one socket. */
  get generation(): number { return this.generationValue; }
  get open(): boolean { return this.verified() && this.state?.service.connected === true; }

  setForeground(active: boolean): void {
    if (this.disposed || this.foreground === active) return;
    this.foreground = active;
    if (!active) this.socket.stop();
    else if (!this.blocked) this.socket.start();
    this.publish();
  }

  /** Explicit retry of the same pairing; revoked credentials are never retried. */
  reconnect(): void {
    if (this.disposed || this.blocked === "revoked") return;
    this.blocked = undefined; this.error = undefined;
    this.socket.stop();
    if (this.foreground) this.socket.start();
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true; this.foreground = false;
    this.socket.stop(); this.changes.clear(); this.events.clear();
  }

  private status(status: SocketStatus): void {
    this.epoch += 1; this.generationValue += 1;
    this.conversations.invalidate();
    clearTimeout(this.retry); this.retry = undefined;
    this.bootstrap = undefined; this.bootstrapGeneration = undefined;
    this.state = undefined; this.stateGeneration = undefined;
    this.physicalStatus = status;
    if (status === "revoked") this.blocked = "revoked";
    if (status === "incompatible") this.blocked = "protocol";
    this.publish();
    if (status === "open" && this.foreground && !this.blocked) {
      this.bootstrapAttempt = 0;
      void this.readBootstrap(this.epoch);
    }
  }

  private current(epoch: number): boolean {
    return !this.disposed && this.foreground && !this.blocked && this.socket.open && this.epoch === epoch;
  }

  private async readBootstrap(epoch: number): Promise<void> {
    try {
      const bootstrap = await this.gateway.bootstrap();
      if (!this.current(epoch)) return;
      verifyPairedDesktop(this.expected, bootstrap);
      this.bootstrap = bootstrap; this.bootstrapGeneration = this.socket.generation;
      this.error = undefined; this.publish();
    } catch (cause) {
      if (!this.current(epoch)) return;
      if (cause instanceof GatewayError && cause.unauthorized) { this.block("revoked", cause.message); return; }
      if (cause instanceof PhoneIdentityError || cause instanceof PhoneProtocolError) {
        this.block(cause instanceof PhoneIdentityError ? "identity" : "protocol", cause.message); return;
      }
      this.error = cause instanceof Error ? cause.message : "Could not confirm the desktop connection.";
      this.publish();
      const wait = cause instanceof GatewayError && cause.retryAfterSeconds !== undefined ? cause.retryAfterSeconds * 1000
        : BOOTSTRAP_BACKOFF_MS[Math.min(this.bootstrapAttempt++, BOOTSTRAP_BACKOFF_MS.length - 1)];
      this.retry = setTimeout(() => { this.retry = undefined; if (this.current(epoch)) void this.readBootstrap(epoch); }, wait);
    }
  }

  private block(reason: "identity" | "protocol" | "revoked", message: string): void {
    this.blocked = reason; this.error = message;
    this.socket.stop();
  }

  private observation(): PhoneActionObservation {
    return { foreground: this.foreground && !this.disposed, socketOpen: this.socket.open && !this.blocked,
      socketGeneration: this.socket.generation, bootstrapGeneration: this.bootstrapGeneration, stateGeneration: this.stateGeneration,
      bootstrap: this.bootstrap, state: this.state };
  }

  private verified(): boolean {
    const observed = this.observation();
    return observed.foreground && observed.socketOpen && !!this.bootstrap && !!this.state
      && this.bootstrapGeneration === this.socket.generation && this.stateGeneration === this.socket.generation;
  }

  private publish(): void {
    const ready = this.verified();
    const status = this.blocked === "revoked" ? "revoked" : this.blocked === "protocol" ? "incompatible" : this.blocked === "identity" ? "stopped"
      : this.physicalStatus === "open" ? ready ? "open" : "connecting" : this.physicalStatus;
    this.viewValue = { status, ready, state: ready ? this.state : this.viewValue.state, ...(this.bootstrap ? { features: this.bootstrap.features } : this.viewValue.features ? { features: this.viewValue.features } : {}), ...(this.error ? { error: this.error } : {}) };
    for (const listener of this.changes) listener();
  }

  private pending(update: (items: PhonePending[]) => PhonePending[]): void {
    if (!this.foreground || this.blocked || !this.state || this.disposed) return;
    this.state = { ...this.state, pending: update(this.state.pending) }; this.publish();
  }

  private requireOpen(): number {
    if (!this.open) throw new Error("Wait for the desktop's verified connection and Agent service.");
    return this.generation;
  }

  private checkGeneration(generation: number): void {
    if (!this.open || generation !== this.generation) throw new Error("The conversation connection changed. Read its state again.");
  }

  private async request<T>(method: string, params: Record<string, unknown>, id?: string): Promise<T> {
    const epoch = this.epoch;
    try { return await this.gateway.rpc<T>(method, params, id); }
    catch (cause) {
      if (cause instanceof GatewayError && cause.unauthorized && this.current(epoch)) this.block("revoked", cause.message);
      throw cause;
    }
  }

  /** Read-only discovery/history. Mutations go through ownership-bound intents.
   * `session.quota` is a read too: its `refresh` asks the Agent for the
   * allowance again and changes nothing (left out of this list from 2026-10-17
   * to 2026-11-13, the usage sheet failed on every phone). */
  async rpc<T>(method: string, params: Record<string, unknown>): Promise<T> {
    if (!READS.has(method)) throw new Error("Use a typed phone action for this operation.");
    const generation = this.requireOpen();
    const result = await this.request<T>(method, params); this.checkGeneration(generation); return result;
  }

  /** One collaboration run, whole but for its patches (the desktop's `run.read`). */
  async readRun(runId: string): Promise<PhoneRunView> {
    const generation = this.requireOpen();
    const result = readRunView(await this.request<unknown>("run.read", { runId }), runId); this.checkGeneration(generation); return result;
  }

  /** A result handle never carries a page cursor into a replacement connection. */
  results(sessionId: string): PhoneSessionResults {
    const generation = this.requireOpen();
    return new PhoneSessionResults(sessionId, async <T,>(method: string, params: Record<string, unknown>): Promise<T> => {
      this.checkGeneration(generation);
      const result = await this.request<T>(method, params); this.checkGeneration(generation); return result;
    });
  }

  async watch(sessionIds: string[]): Promise<WatchResult> {
    const generation = this.requireOpen();
    const result = await this.socket.watch(sessionIds); this.checkGeneration(generation); return result;
  }

  async unwatch(sessionIds: string[]): Promise<unknown> {
    const generation = this.requireOpen();
    const result = await this.socket.unwatch(sessionIds); this.checkGeneration(generation); return result;
  }
}
