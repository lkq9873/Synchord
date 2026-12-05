import { createHash, randomUUID } from "node:crypto";
import { NATIVE_PUSH_EVENT_LIFETIME_MS, type PhoneNativePushEvent, type PhoneNativePushReceipt, type PhoneNativePushStatus } from "../../../src/phoneContract";
import { FcmProvider, type FcmCredentials, type FcmSender } from "./fcmProvider";
import { nativePushUnavailable, nativeRegistration } from "./fcmPolicy";
import { EncryptedNativePushStore, type NativePushItem, type NativePushState, type NativeRegistration } from "./nativePushStore";
import { PhoneError, UUID } from "./policy";
import type { PushEncryption } from "./pushStore";
import type { PhoneNotification, PhoneReadModel } from "./readModel";
import { identifier } from "./rpc";

type Event = Pick<PhoneNativePushEvent, "kind" | "sessionId" | "turnId" | "requestId">;
const digest = (e: Event) => createHash("sha256").update(JSON.stringify([e.kind, e.sessionId, e.turnId ?? null, e.requestId ?? null])).digest("hex");
type Job = { id: string; abort: AbortController };
export type NativePushOptions = { directory: string; encryption: PushEncryption; model: PhoneReadModel;
  credentials?: FcmCredentials; senderGeneration?: string; sender?: FcmSender; now?: () => number; authorized(deviceId: string): boolean; changed(): void };

/** Private per-device event lookup and a bounded, encrypted FCM queue. Accepted
 * means accepted by the provider; it is never reported as phone delivery. */
export class PhoneNativePush {
  private readonly store: EncryptedNativePushStore;
  private readonly provider: FcmProvider | undefined;
  private readonly sender: FcmSender | undefined;
  private readonly now: () => number;
  private readonly unlisten: () => void;
  private readonly jobs = new Map<string, Job>();
  private origin: string | null = null;
  private active = false;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private lastError: string | undefined;
  constructor(private readonly options: NativePushOptions) {
    this.now = options.now ?? Date.now; this.store = new EncryptedNativePushStore(options.directory, options.encryption);
    try { if (options.credentials) this.provider = new FcmProvider(options.credentials); }
    catch { this.lastError = "The desktop Firebase sender configuration is invalid."; }
    this.sender = this.provider ? options.sender ?? this.provider.send : undefined;
    this.unlisten = options.model.subscribe((e) => this.observed(e));
  }
  status(): PhoneNativePushStatus {
    const base = { provider: "fcm" as const, configured: !!this.provider, ...(this.provider ? { projectId: this.provider.projectId } : {}) };
    const reason = !this.provider ? "Configure a personal Firebase sender on the desktop first."
      : !this.store.available ? "Secure Android notification storage is unavailable."
      : !this.active ? "Turn on phone access and connect the relay first." : undefined;
    const lastError = this.lastError ?? (this.store.state?.registrations.some((r) => r.blocked) ? "Android notifications are suspended. Check Firebase and register again on the phone." : undefined);
    return { ...base, available: !reason, ...(reason ? { reason } : {}), ...(lastError ? { lastError } : {}) };
  }
  hasRegistration(id: string): boolean {
    return !!this.provider && this.store.state?.projectId === this.provider.projectId
      && this.store.state.senderGeneration === this.options.senderGeneration
      && this.store.state.registrations.some((r) => r.deviceId === id && !r.blocked && this.options.authorized(id) && (this.origin === null || r.origin === this.origin));
  }
  start(origin: string | null): void {
    if (this.active && this.origin === origin) { this.schedule(); return; }
    this.abortAll(); this.origin = origin; this.active = !!origin && !!this.provider && this.store.available;
    if (!this.active) return;
    try { this.store.initialize(this.provider!.projectId, this.options.senderGeneration); this.clean(); this.pump(); }
    catch { this.failure(); }
  }
  pause(clear: boolean): void {
    this.active = false; this.abortAll(); this.provider?.dispose();
    const state = this.store.state;
    if (state) try { this.persist({ ...state, items: clear ? [] : state.items.filter((q) => q.event.kind === "turn_completed") }); }
    catch { this.failure(); }
  }
  dispose(): void { this.pause(false); this.unlisten(); }
  register(id: string, raw: unknown): PhoneNativePushReceipt {
    const params = nativeRegistration(raw);
    if (!this.status().available || !this.origin || !this.store.state || !this.options.authorized(id)) throw nativePushUnavailable();
    if (params.projectId !== this.provider!.projectId) throw new PhoneError(409, "push_project_mismatch", "The phone and desktop must use the same Firebase project.");
    this.clean(); const state = this.store.state!, previous = state.registrations.find((r) => r.deviceId === id);
    if (state.registrations.some((r) => r.deviceId !== id && r.params.token === params.token)) throw new PhoneError(409, "subscription_conflict", "This Android registration belongs to another paired device. Revoke it on the desktop.");
    if (previous && !previous.blocked && JSON.stringify(previous.params) === JSON.stringify(params)) return { subscribed: true, registrationId: previous.generation };
    const entry: NativeRegistration = { deviceId: id, generation: randomUUID(), origin: this.origin, params };
    this.abortDevice(id);
    this.persist({ ...state, registrations: [...state.registrations.filter((r) => r.deviceId !== id), entry], items: state.items.filter((q) => q.deviceId !== id) });
    this.lastError = undefined; this.options.changed(); this.schedule(); return { subscribed: true, registrationId: entry.generation };
  }
  unregister(id: string): { subscribed: false } {
    this.abortDevice(id); const s = this.store.state;
    if (s) this.persist({ ...s, registrations: s.registrations.filter((r) => r.deviceId !== id),
      items: s.items.filter((q) => q.deviceId !== id), seen: s.seen.filter((e) => e.deviceId !== id) });
    else if (!this.store.available) throw nativePushUnavailable();
    this.schedule(); return { subscribed: false };
  }
  event(id: string, eventId: string): PhoneNativePushEvent {
    if (!this.active || !this.store.available || !this.options.authorized(id)) throw nativePushUnavailable();
    this.clean(); const q = this.store.state!.items.find((q) => q.deviceId === id && q.event.eventId === eventId);
    if (!q || !this.current(q.event)) throw new PhoneError(404, "notification_unavailable", "This notification has expired or is no longer available.");
    return structuredClone(q.event);
  }
  private current(event: PhoneNativePushEvent): boolean {
    return event.expiresAtUnixMs > this.now() && (event.kind === "turn_completed" || this.options.model.state().pending.some((p) => p.kind === event.kind
      && p.requestId === event.requestId && p.request.sessionId === event.sessionId
      && (identifier(p.request.turnId) ? p.request.turnId : undefined) === event.turnId));
  }
  private observed(notification: PhoneNotification): void {
    if (!this.active || !this.store.state) return;
    try {
      const p = notification.params as any;
      if (["phone.connection", "approval.dismiss", "input.dismiss"].includes(notification.method)) { this.clean(); return; }
      if (["approval.request", "input.request"].includes(notification.method) && identifier(p?.request?.sessionId) && typeof p.requestId === "string" && UUID.test(p.requestId)) {
        this.enqueue({ kind: notification.method === "approval.request" ? "approval" : "input", sessionId: p.request.sessionId,
          requestId: p.requestId, ...(identifier(p.request.turnId) ? { turnId: p.request.turnId } : {}) });
      } else if (notification.method === "session.event" && p?.event?.event?.type === "turn_completed" && identifier(p.event.sessionId) && identifier(p.event.turnId)) {
        this.enqueue({ kind: "turn_completed", sessionId: p.event.sessionId, turnId: p.event.turnId });
      }
    } catch { this.failure(); }
  }
  private enqueue(event: Event): void {
    this.clean(); const state = this.store.state!, now = this.now(), hash = digest(event);
    const items = [...state.items], seen = [...state.seen]; let added = false;
    for (const r of state.registrations) {
      const preference = event.kind === "turn_completed" ? "turnCompleted" : event.kind;
      if (r.blocked || !r.params.notifications[preference] || seen.some((e) => e.deviceId === r.deviceId && e.digest === hash)) continue;
      const mine = items.filter((q) => q.deviceId === r.deviceId);
      if (mine.length >= 64) {
        // Make room from the oldest: a reminder already handed to Google first,
        // then one not being sent. A busy day must not silence new ones.
        const sending = this.jobs.get(r.deviceId)?.id;
        const oldest = mine.find((q) => q.accepted) ?? mine.find((q) => q.event.eventId !== sending);
        if (!oldest) { this.lastError = "The Android notification queue is full."; this.options.changed(); continue; }
        items.splice(items.indexOf(oldest), 1);
      }
      items.push({ deviceId: r.deviceId, generation: r.generation, createdAt: now, nextAt: now, attempts: 0,
        event: { version: 1, eventId: randomUUID(), ...event, expiresAtUnixMs: now + NATIVE_PUSH_EVENT_LIFETIME_MS } });
      const old = seen.filter((e) => e.deviceId === r.deviceId);
      if (old.length >= 128) seen.splice(seen.indexOf(old[0]), 1);
      seen.push({ deviceId: r.deviceId, digest: hash, expiresAt: now + 86400000 }); added = true;
    }
    if (added) this.persist({ ...state, items, seen }); this.schedule();
  }
  private clean(): void {
    const s = this.store.state; if (!s) return; const now = this.now();
    const registrations = s.registrations.filter((r) => r.origin === this.origin && this.options.authorized(r.deviceId));
    const items = s.items.filter((q) => q.createdAt <= now && this.current(q.event) && registrations.some((r) => r.deviceId === q.deviceId && r.generation === q.generation));
    const seen = s.seen.filter((e) => e.expiresAt > now && e.expiresAt <= now + 86400000 && registrations.some((r) => r.deviceId === e.deviceId));
    if (registrations.length !== s.registrations.length || items.length !== s.items.length || seen.length !== s.seen.length) this.persist({ ...s, registrations, items, seen });
    for (const [id, job] of this.jobs) if (!items.some((q) => q.event.eventId === job.id)) this.abortDevice(id);
  }
  private pump(): void {
    clearTimeout(this.timer); this.timer = undefined;
    if (!this.active || !this.store.state) return;
    try {
      this.clean();
      for (const q of this.store.state!.items) {
        if (this.jobs.size >= 2) break;
        const r = this.store.state!.registrations.find((r) => r.deviceId === q.deviceId && r.generation === q.generation);
        if (!r || r.blocked || q.accepted || this.jobs.has(q.deviceId) || q.attempts >= 4 || q.nextAt > this.now()) continue;
        const job = { id: q.event.eventId, abort: new AbortController() }; this.jobs.set(q.deviceId, job);
        void this.deliver(q, r, job).finally(() => { if (this.jobs.get(q.deviceId) === job) this.jobs.delete(q.deviceId); this.schedule(); });
      }
      this.schedule();
    } catch { this.failure(); }
  }
  private async deliver(q: NativePushItem, registration: NativeRegistration, job: Job): Promise<void> {
    const guard = () => {
      if (!this.active || job.abort.signal.aborted || !this.store.available || !this.current(q.event) || registration.origin !== this.origin
        || !this.options.authorized(q.deviceId) || !this.store.state?.items.some((i) => i.event.eventId === q.event.eventId && !i.accepted)
        || !this.store.state?.registrations.some((r) => r.deviceId === q.deviceId && r.generation === registration.generation && !r.blocked)) throw nativePushUnavailable();
    };
    try {
      guard(); this.update(q.event.eventId, (q) => ({ ...q, attempts: q.attempts + 1, nextAt: this.now() + 60000 })); guard();
      const result = await this.sender!({ token: registration.params.token, registrationId: registration.generation, event: q.event,
        ...(registration.params.locale ? { locale: registration.params.locale } : {}), signal: job.abort.signal, now: this.now, guard }); guard();
      if (result.outcome === "accepted") this.update(q.event.eventId, (q) => ({ ...q, accepted: true }));
      else if (result.outcome === "unregistered") this.unregister(q.deviceId);
      else if (result.outcome === "retry") this.retry(q.event.eventId, result.retryAfter, result.minimumRetryMs);
      else {
        this.lastError = "Firebase rejected Android notifications. Check the sender configuration and register again on the phone.";
        const s = this.store.state!; this.persist({ ...s, registrations: s.registrations.map((r) => r.deviceId === q.deviceId ? { ...r, blocked: true } : r), items: s.items.filter((i) => i.deviceId !== q.deviceId) });
      }
    } catch {
      if (!job.abort.signal.aborted && this.active) try { this.retry(q.event.eventId); } catch { this.failure(); }
    }
  }
  private retry(id: string, header?: string, minimum = 1000): void {
    this.lastError = "The Android notification transport is temporarily unavailable.";
    const seconds = header && /^\d+$/.test(header) ? Number(header) : header ? (Date.parse(header) - this.now()) / 1000 : 0;
    this.update(id, (q) => ({ ...q, nextAt: this.now() + Math.max(minimum, 1000 * 4 ** (q.attempts - 1), Math.min(3600000, Math.max(0, Number.isFinite(seconds) ? seconds * 1000 : 0))) }));
  }
  private update(id: string, change: (q: NativePushItem) => NativePushItem): void {
    const s = this.store.state; if (!s) throw nativePushUnavailable();
    this.persist({ ...s, items: s.items.map((q) => q.event.eventId === id ? change(q) : q) });
  }
  private persist(s: NativePushState): void {
    try { this.store.replace(s); } catch { this.failure(); throw nativePushUnavailable(); }
    this.options.changed();
  }
  private schedule(): void {
    clearTimeout(this.timer); this.timer = undefined;
    if (!this.active || !this.store.state) return; const now = this.now(); let next = now + 30000;
    for (const q of this.store.state.items) {
      next = Math.min(next, q.event.expiresAtUnixMs);
      if (!q.accepted && q.attempts < 4 && this.jobs.size < 2 && !this.jobs.has(q.deviceId)
        && !this.store.state.registrations.find((r) => r.deviceId === q.deviceId)?.blocked) next = Math.min(next, q.nextAt);
    }
    this.timer = setTimeout(() => this.pump(), Math.max(1, next - now)); this.timer.unref();
  }
  private abortDevice(id: string): void { this.jobs.get(id)?.abort.abort(); this.jobs.delete(id); }
  private abortAll(): void { clearTimeout(this.timer); this.timer = undefined; for (const job of this.jobs.values()) job.abort.abort(); this.jobs.clear(); }
  private failure(): void { this.lastError = "Secure Android notification storage is unavailable."; this.active = false; this.abortAll(); this.options.changed(); }
}
