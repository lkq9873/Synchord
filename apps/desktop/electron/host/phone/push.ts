import { createHash, randomUUID } from "node:crypto";
import type { PhonePushPayload, PhonePushStatus } from "../../../src/phoneContract";
import type { PhoneNotification, PhoneReadModel } from "./readModel";
import { base64url, encryptPush, receiverKey, VapidSigner } from "./pushCrypto";
import { pushUnavailable, subscriptionParams } from "./pushPolicy";
import { EncryptedPushStore, type PushEncryption, type PushState, type QueuedPush, type StoredSubscription } from "./pushStore";
import { sendWebPush, type PushSender } from "./pushTransport";
import { PhoneError, UUID } from "./policy";
import { identifier } from "./rpc";

export type PhonePushOptions = { directory: string; encryption: PushEncryption; model: PhoneReadModel;
  authorized(deviceId: string): boolean; changed(): void; now?: () => number; sender?: PushSender };
const kindDigest = (p: Pick<PhonePushPayload, "kind" | "sessionId" | "requestId" | "turnId">) => createHash("sha256")
  .update(JSON.stringify([p.kind, p.sessionId, p.requestId ?? null, p.turnId ?? null])).digest("hex");
type Job = { id: string; abort: AbortController };

/** The durable queue contains generic payloads only, encrypted alongside the
 * VAPID key and subscriptions. A new event is reserved before any send. */
export class PhonePush {
  private readonly store: EncryptedPushStore;
  private readonly now: () => number;
  private readonly sender: PushSender;
  private readonly unlisten: () => void;
  private signer: VapidSigner | undefined;
  private origin: string | null = null;
  private active = false;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private readonly jobs = new Map<string, Job>();
  private lastError: string | undefined;
  constructor(private readonly options: PhonePushOptions) {
    this.now = options.now ?? Date.now; this.sender = options.sender ?? sendWebPush;
    this.store = new EncryptedPushStore(options.directory, options.encryption);
    this.unlisten = options.model.subscribe((event) => this.observed(event));
  }
  status(): PhonePushStatus {
    if (!this.store.available) return { available: false, reason: "Secure Web Push storage is unavailable.", ...(this.lastError ? { lastError: this.lastError } : {}) };
    if (!this.store.state) return { available: false, reason: "Enable the phone gateway to initialize Web Push." };
    const lastError = this.lastError ?? (this.store.state.subscriptions.some((s) => s.blocked)
      ? "A Web Push subscription is suspended. Re-subscribe on that phone." : undefined);
    return { available: true, applicationServerKey: this.store.state.key.publicKey, ...(lastError ? { lastError } : {}) };
  }
  hasSubscription(deviceId: string): boolean {
    return this.store.available && !!this.store.state?.subscriptions.some((s) => s.deviceId === deviceId && this.options.authorized(deviceId)
      && (this.origin === null || s.origin === this.origin) && (s.params.subscription.expirationTime === null || s.params.subscription.expirationTime > this.now()));
  }
  start(origin: string | null): void {
    if (this.active && this.origin === origin) { this.schedule(); return; }
    this.abortAll(); this.origin = origin; this.active = !!origin;
    if (!this.active) return;
    try {
      this.store.initialize(); this.signer ??= new VapidSigner(this.store.state!.key, this.store.state!.vapid);
      const state = this.store.state!;
      const subscriptions = state.subscriptions.filter((s) => s.origin === origin && this.options.authorized(s.deviceId));
      // A new service generation has new request IDs. Retain a decision only
      // if the current live broker snapshot still owns that exact request.
      const pending = new Set(this.options.model.state().pending.map((p) => p.requestId));
      const queue = state.queue.filter((q) => q.attempts < 4 && subscriptions.some((s) => s.generation === q.generation)
        && (q.payload.kind === "turn_completed" || pending.has(q.payload.requestId!)));
      this.persist({ ...state, subscriptions, queue }); this.pump();
    } catch { this.failure("Secure Web Push storage is unavailable."); }
  }
  pause(clear: boolean): void {
    this.active = false; this.abortAll();
    if (this.store.available && this.store.state) {
      const state = this.store.state;
      try { this.persist({ ...state, queue: clear ? [] : state.queue.filter((q) => q.payload.kind === "turn_completed") }); }
      catch { this.failure("Secure Web Push storage is unavailable."); }
    }
  }
  dispose(): void { this.pause(false); this.unlisten(); }
  subscribe(deviceId: string, body: unknown): { subscribed: true } {
    const params = subscriptionParams(body, this.now());
    if (!this.active || !this.origin || !this.store.available || !this.store.state) throw pushUnavailable();
    const state = this.store.state;
    if (state.subscriptions.some((s) => s.deviceId !== deviceId && this.options.authorized(s.deviceId)
      && s.params.subscription.endpoint === params.subscription.endpoint)) {
      throw new PhoneError(409, "subscription_conflict", "This push endpoint is already paired to another device. Revoke that device on the desktop.");
    }
    const entry: StoredSubscription = { deviceId, generation: randomUUID(), origin: this.origin, params };
    this.persist({ ...state, subscriptions: [...state.subscriptions.filter((s) => s.deviceId !== deviceId && this.options.authorized(s.deviceId)), entry],
      queue: state.queue.filter((q) => q.deviceId !== deviceId) });
    this.abortDevice(deviceId); this.lastError = undefined; this.options.changed(); this.schedule(); return { subscribed: true };
  }
  unsubscribe(deviceId: string): { subscribed: false } {
    if (!this.store.available || !this.store.state) throw pushUnavailable();
    this.remove(deviceId); return { subscribed: false };
  }
  revoke(deviceId: string): void {
    this.abortDevice(deviceId);
    if (!this.store.available || !this.store.state) return;
    try { this.remove(deviceId); } catch { this.failure("Secure Web Push storage is unavailable."); }
  }
  private remove(deviceId: string): void {
    const state = this.store.state!;
    this.persist({ ...state, subscriptions: state.subscriptions.filter((s) => s.deviceId !== deviceId),
      queue: state.queue.filter((q) => q.deviceId !== deviceId), seen: state.seen.filter((s) => s.deviceId !== deviceId) });
    this.abortDevice(deviceId); this.schedule();
  }
  private observed(event: PhoneNotification): void {
    if (!this.active || !this.store.available || !this.store.state) return;
    try {
      if (event.method === "phone.connection") { this.cancelDecisions(); return; }
      const p = event.params as any;
      if (event.method === "approval.dismiss" || event.method === "input.dismiss") { this.cancelDecisions(p?.requestId); return; }
      if (event.method === "approval.request" || event.method === "input.request") {
        if (!identifier(p?.request?.sessionId) || typeof p?.requestId !== "string" || !UUID.test(p.requestId)) return;
        this.enqueue({ kind: event.method === "approval.request" ? "approval" : "input", sessionId: p.request.sessionId,
          requestId: p.requestId, ...(identifier(p.request.turnId) ? { turnId: p.request.turnId } : {}) });
      } else if (event.method === "session.event" && p?.event?.event?.type === "turn_completed"
        && identifier(p.event.sessionId) && identifier(p.event.turnId)) {
        this.enqueue({ kind: "turn_completed", sessionId: p.event.sessionId, turnId: p.event.turnId });
      }
    } catch { this.failure("Web Push could not store a notification. Check the desktop."); }
  }
  private enqueue(event: Pick<PhonePushPayload, "kind" | "sessionId" | "turnId" | "requestId">): void {
    this.clean(); const now = this.now(), state = this.store.state!, digest = kindDigest(event);
    const queue = [...state.queue], seen = [...state.seen], previousError = this.lastError; let added = false;
    for (const s of state.subscriptions) {
      const preference = event.kind === "turn_completed" ? "turnCompleted" : event.kind;
      if (!this.options.authorized(s.deviceId) || s.blocked || s.origin !== this.origin || !s.params.notifications[preference]
        || seen.some((e) => e.deviceId === s.deviceId && e.digest === digest)
        || queue.some((q) => q.deviceId === s.deviceId && kindDigest(q.payload) === digest)) continue;
      if (queue.filter((q) => q.deviceId === s.deviceId).length >= 64) { this.lastError = "The Web Push queue is full."; continue; }
      const id = randomUUID();
      const payload: PhonePushPayload = { version: 1, eventId: id, ...event, title: "Synchord",
        body: event.kind === "approval" ? "A conversation needs approval." : event.kind === "input" ? "A conversation needs your answer." : "A conversation turn has finished.",
        url: `/phone/#session=${encodeURIComponent(event.sessionId)}`, tag: `synchord:${event.kind}:${event.requestId ?? event.turnId}`, sentAtUnixMs: now };
      queue.push({ id, deviceId: s.deviceId, generation: s.generation, payload,
        expiresAt: Math.min(now + (event.kind === "turn_completed" ? 3600000 : 300000), s.params.subscription.expirationTime ?? Infinity), nextAt: now, attempts: 0 });
      const old = seen.filter((e) => e.deviceId === s.deviceId);
      if (old.length >= 128) seen.splice(seen.findIndex((e) => e === old[0]), 1);
      seen.push({ deviceId: s.deviceId, digest, expiresAt: now + 86400000 }); added = true;
    }
    if (added) this.persist({ ...state, queue, seen });
    else if (previousError !== this.lastError) this.options.changed();
    this.schedule();
  }
  private cancelDecisions(requestId?: string): void {
    const state = this.store.state!;
    const removed = state.queue.filter((q) => q.payload.kind !== "turn_completed" && (!requestId || q.payload.requestId === requestId));
    if (!removed.length) return;
    this.persist({ ...state, queue: state.queue.filter((q) => !removed.some((e) => e.id === q.id)) });
    for (const [deviceId, job] of this.jobs) if (removed.some((q) => q.id === job.id)) this.abortDevice(deviceId);
    this.schedule();
  }
  private clean(): void {
    if (!this.store.available || !this.store.state) return;
    const state = this.store.state, now = this.now();
    const subscriptions = state.subscriptions.filter((s) => this.options.authorized(s.deviceId) && s.origin === this.origin
      && (s.params.subscription.expirationTime === null || s.params.subscription.expirationTime > now));
    const queue = state.queue.filter((q) => q.expiresAt > now && subscriptions.some((s) => s.generation === q.generation));
    const seen = state.seen.filter((e) => e.expiresAt > now && this.options.authorized(e.deviceId));
    if (subscriptions.length !== state.subscriptions.length || queue.length !== state.queue.length || seen.length !== state.seen.length) {
      this.persist({ ...state, subscriptions, queue, seen });
      for (const [deviceId, job] of this.jobs) if (!queue.some((q) => q.id === job.id)) this.abortDevice(deviceId);
    }
  }
  private pump(): void {
    clearTimeout(this.timer); this.timer = undefined;
    if (!this.active || !this.store.available || !this.store.state) return;
    try {
      this.clean();
      for (const q of this.store.state!.queue) {
        if (this.jobs.size >= 2) break;
        const s = this.store.state!.subscriptions.find((s) => s.deviceId === q.deviceId && s.generation === q.generation);
        if (!s || s.blocked || this.jobs.has(q.deviceId) || q.nextAt > this.now() || q.attempts >= 4) continue;
        const job = { id: q.id, abort: new AbortController() }; this.jobs.set(q.deviceId, job);
        void this.deliver(q, s, job).finally(() => {
          if (this.jobs.get(q.deviceId) === job) this.jobs.delete(q.deviceId);
          this.schedule();
        });
      }
      this.schedule();
    } catch { this.failure("Secure Web Push storage is unavailable."); }
  }
  private async deliver(q: QueuedPush, s: StoredSubscription, job: Job): Promise<void> {
    const guard = () => {
      if (!this.active || job.abort.signal.aborted || !this.store.available || s.origin !== this.origin || !this.options.authorized(q.deviceId)
        || !this.store.state?.queue.some((e) => e.id === q.id && e.expiresAt > this.now())
        || !this.store.state?.subscriptions.some((e) => e.deviceId === q.deviceId && e.generation === s.generation && !e.blocked)) throw pushUnavailable();
    };
    try {
      guard(); const now = this.now();
      // A crash after submission counts as one attempt and waits before retry.
      const authorization = this.signer!.authorization("https://web.push.apple.com", `${this.origin}/phone/`, now);
      this.persist({ ...this.store.state!, vapid: this.signer!.cached(), queue: this.store.state!.queue.map((e) => e.id === q.id ? { ...e, attempts: e.attempts + 1, nextAt: now + 30000 } : e) });
      const result = await this.sender({ endpoint: s.params.subscription.endpoint, signal: job.abort.signal, guard, expiresAt: q.expiresAt, now: this.now,
        body: encryptPush(Buffer.from(JSON.stringify(q.payload)), receiverKey(s.params.subscription.keys.p256dh), base64url(s.params.subscription.keys.auth, 16)),
        headers: { Authorization: authorization,
          "Content-Encoding": "aes128gcm", "Content-Type": "application/octet-stream", TTL: String(Math.max(0, Math.floor((q.expiresAt - now) / 1000))), Urgency: "normal" } });
      guard();
      if (result.status >= 200 && result.status < 300) this.drop(q.id);
      else if (result.status === 404 || result.status === 410) this.remove(q.deviceId);
      else if (result.status === 429 || result.status >= 500) this.retry(q.id, result.retryAfter);
      else {
        this.lastError = `The Web Push provider rejected a request (${result.status}). Re-subscribe on the phone.`;
        const state = this.store.state!;
        this.persist({ ...state, subscriptions: state.subscriptions.map((e) => e.deviceId === q.deviceId ? { ...e, blocked: true } : e),
          queue: state.queue.filter((e) => e.deviceId !== q.deviceId) });
      }
    } catch {
      if (!job.abort.signal.aborted && this.active && this.store.available) {
        try { this.retry(q.id); } catch { this.failure("Secure Web Push storage is unavailable."); }
      }
    }
  }
  private retry(id: string, header?: string): void {
    const state = this.store.state!, entry = state.queue.find((q) => q.id === id); if (!entry) return;
    const seconds = header && /^\d+$/.test(header) ? Number(header) : header ? (Date.parse(header) - this.now()) / 1000 : 0;
    const delay = Math.max(1000 * 4 ** (entry.attempts - 1), Math.min(60000, Math.max(0, Number.isFinite(seconds) ? seconds * 1000 : 0)));
    const nextAt = this.now() + delay;
    this.lastError = "The Web Push transport is temporarily unavailable.";
    this.persist({ ...state, queue: entry.attempts >= 4 || nextAt >= entry.expiresAt ? state.queue.filter((q) => q.id !== id)
      : state.queue.map((q) => q.id === id ? { ...q, nextAt } : q) });
  }
  private drop(id: string): void { const state = this.store.state!; this.persist({ ...state, queue: state.queue.filter((q) => q.id !== id) }); }
  private persist(state: PushState): void { this.store.replace(state); this.options.changed(); }
  private schedule(): void {
    clearTimeout(this.timer); this.timer = undefined;
    if (!this.active || !this.store.available || !this.store.state) return;
    const state = this.store.state, now = this.now(); let next = now + 30000;
    if (this.jobs.size < 2) for (const q of state.queue) {
      if (!this.jobs.has(q.deviceId) && q.attempts < 4 && !state.subscriptions.find((s) => s.deviceId === q.deviceId)?.blocked) next = Math.min(next, q.nextAt);
    }
    for (const s of state.subscriptions) if (s.params.subscription.expirationTime !== null) next = Math.min(next, s.params.subscription.expirationTime);
    for (const q of state.queue) next = Math.min(next, q.expiresAt);
    this.timer = setTimeout(() => this.pump(), Math.max(1, next - now)); this.timer.unref();
  }
  private abortDevice(deviceId: string): void { this.jobs.get(deviceId)?.abort.abort(); this.jobs.delete(deviceId); }
  private abortAll(): void { clearTimeout(this.timer); this.timer = undefined; for (const job of this.jobs.values()) job.abort.abort(); this.jobs.clear(); }
  private failure(message: string): void { this.lastError = message; this.active = false; this.abortAll(); this.options.changed(); }
}
