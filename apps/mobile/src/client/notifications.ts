import type { PhoneBootstrap, PhoneNativePushEvent, PhoneNotificationLocale } from "../../../desktop/src/phoneContract";
import { GatewayError, type Gateway } from "../../../../packages/phone-client/gateway";
import { verifyPairedDesktop } from "../../../../packages/phone-client/nativePairing";
import { liveHint, notificationEvent, notificationHint, NotificationTargetError, pushProject, pushToken, type NotificationHint } from "../../../../packages/phone-client/notification";
import { defaultNotifications, notificationOwner, notificationPreferences, readNotificationRecord, sameNotificationOwner,
  type NotificationOwner, type NotificationPreferences, type NotificationRecord, type NotificationStore } from "./notificationRecord";

export type NotificationResponse = { identifier: string; defaultAction: boolean; data: unknown };
export type NotificationPermission = { granted: boolean; canAskAgain: boolean };
export interface NotificationPort {
  projectId?: string;
  prepare(): Promise<void>;
  autoInit(enabled: boolean): Promise<void>;
  channel(): Promise<void>;
  permission(): Promise<NotificationPermission>;
  requestPermission(): Promise<NotificationPermission>;
  token(): Promise<string>;
  deleteToken(): Promise<void>;
  dismissAll(): Promise<void>;
  lastResponse(): NotificationResponse | undefined;
  clearResponse(identifier: string): void;
  responses(listener: (response: NotificationResponse) => void): () => void;
  tokens(listener: (token: string) => void): () => void;
  presentation(allowed: (data: unknown) => boolean): void;
}
export type NotificationProblem = "app_configuration" | "desktop_configuration" | "desktop_unavailable" | "project_mismatch" | "permission" | "permission_blocked"
  | "transport" | "storage" | "other_pairing" | "unsupported" | "revoked" | "token";
export type NotificationNotice = "expired" | "foreign" | "invalid" | "unavailable";
export type NotificationView = { loaded: boolean; connected: boolean; enabled: boolean; busy: boolean; registered: boolean; stopping: boolean;
  preferences: NotificationPreferences; owner?: NotificationOwner; projectId?: string; desktopProjectId?: string; problem?: NotificationProblem;
  notice?: NotificationNotice; pending: boolean; target?: PhoneNativePushEvent };
type PushGateway = Pick<Gateway, "bootstrap" | "registerNativePush" | "unregisterNativePush" | "nativePushEvent">;
const isSameHint = (a?: NotificationHint, b?: NotificationHint) => !!a && !!b && a.eventId === b.eventId && a.registrationId === b.registrationId;

/** Notifications are navigation hints. This owns consent, protected original
 * pairing/enrollment and retry state, never an approval or Agent operation. */
export class NativeNotifications {
  private record?: NotificationRecord;
  private owner?: NotificationOwner;
  private gateway?: PushGateway;
  private loaded = false;
  private storageFailed = false;
  private foreground = false;
  private epoch = 0;
  private network?: Promise<void>;
  private serial: Promise<unknown> = Promise.resolve();
  private requested = false;
  private fetchingToken = false;
  private consenting = false;
  private permission?: NotificationPermission;
  private bootstrap?: PhoneBootstrap;
  private problem?: NotificationProblem;
  private notice?: NotificationNotice;
  private target?: PhoneNativePushEvent;
  private registered = false;
  private retry?: ReturnType<typeof setTimeout>;
  private expiry?: ReturnType<typeof setTimeout>;
  private started?: Promise<void>;
  private portReady = false;
  private locale: PhoneNotificationLocale = "zh-Hans";
  private readonly changes = new Set<() => void>();
  private readonly stops: Array<() => void> = [];
  private viewValue: NotificationView = { loaded: false, connected: false, enabled: false, busy: false, registered: false, stopping: false, preferences: defaultNotifications, pending: false };
  constructor(private readonly store: NotificationStore, private readonly port: NotificationPort, private readonly now = Date.now) {}
  readonly subscribe = (listener: () => void) => { this.changes.add(listener); return () => { this.changes.delete(listener); }; };
  readonly snapshot = () => this.viewValue;

  initialize(): Promise<void> {
    return this.started ??= (async () => {
      try {
        await this.preparePort();
        await this.queue(async () => { const raw = await this.store.load(); this.record = raw === undefined ? undefined : readNotificationRecord(raw); });
        this.loaded = true; this.publish();
        const response = this.port.lastResponse(); if (response) await this.receive(response);
        this.refresh();
      } catch { this.storageFailed = true; this.loaded = true; this.problem = "storage"; this.publish(); }
    })();
  }
  private async preparePort(): Promise<void> {
    if (this.portReady) return;
    await this.port.prepare();
    this.port.presentation((data) => this.canPresent(data));
    this.stops.push(this.port.responses((response) => { void this.receive(response); }), this.port.tokens((token) => { void this.changedToken(token); }));
    this.portReady = true;
  }
  bind(owner?: NotificationOwner): void {
    if (sameNotificationOwner(this.owner, owner) || (!this.owner && !owner)) return;
    this.owner = owner ? notificationOwner(owner) : undefined;
    this.gateway = undefined; this.bootstrap = undefined; this.invalidate(); this.publish();
  }
  attach(gateway: PushGateway, owner: NotificationOwner): () => void {
    if (!sameNotificationOwner(this.owner, owner)) return () => {};
    this.gateway = gateway; this.invalidate(); this.refresh();
    return () => { if (this.gateway === gateway) { this.gateway = undefined; this.invalidate(); this.publish(); } };
  }
  /** Notification words follow the app's language; a change re-registers. */
  setLocale(locale: PhoneNotificationLocale): void {
    if (this.locale === locale) return;
    this.locale = locale;
    if (this.record?.enabled && this.owned()) { this.invalidate(); this.publish(); this.refresh(); }
  }
  setForeground(value: boolean): void {
    if (this.foreground === value) return;
    this.foreground = value; this.invalidate(); this.publish();
    if (value) { const response = this.loaded ? this.port.lastResponse() : undefined; if (response) void this.receive(response); this.refresh(); }
  }
  private owned() { return sameNotificationOwner(this.owner, this.record?.owner); }
  private current(epoch: number) { return epoch === this.epoch && this.loaded && !this.storageFailed && this.foreground && !!this.gateway && !!this.owner && (!this.record || this.owned()); }
  private invalidate() { this.epoch++; this.registered = false; this.target = undefined; clearTimeout(this.retry); this.retry = undefined; }
  private queue<T>(work: () => Promise<T>): Promise<T> { const next = this.serial.then(work); this.serial = next.catch(() => undefined); return next; }
  private async save(change: (record: NotificationRecord | undefined) => NotificationRecord | undefined): Promise<void> {
    try { await this.queue(async () => {
      if (this.storageFailed) throw new Error("storage");
      const next = change(this.record); if (!next) return;
      await this.store.save(readNotificationRecord(next)); this.record = next; this.publish();
    }); } catch { this.storageFailed = true; this.invalidate(); this.problem = "storage"; this.publish(); throw new Error("Secure notification storage unavailable"); }
  }
  async enable(): Promise<void> {
    if (this.consenting || !this.loaded || this.storageFailed || !this.owner || !this.gateway || !this.foreground || (this.record && !this.owned()) || !pushProject(this.port.projectId)) return;
    this.consenting = true; this.invalidate(); const epoch = this.epoch, owner = this.owner; this.problem = undefined; this.publish();
    try {
      await this.save((r) => !this.current(epoch) || !sameNotificationOwner(owner, this.owner) ? undefined
        : ({ ...(r ?? { version: 1, owner, preferences: { ...defaultNotifications }, handled: [] }), enabled: true, unregisterPending: false }));
      if (!this.current(epoch)) return;
      await this.port.channel(); if (!this.current(epoch) || !this.record?.enabled) return;
      this.permission = await this.port.permission(); if (!this.current(epoch)) return;
      if (!this.permission.granted && this.permission.canAskAgain) this.permission = await this.port.requestPermission();
      if (!this.current(epoch)) return;
      this.problem = this.permission.granted ? undefined : this.permission.canAskAgain ? "permission" : "permission_blocked";
      this.publish(); this.refresh();
    } catch { if (this.current(epoch)) this.problem = "token"; }
    finally { this.consenting = false; this.publish(); }
  }
  async preferences(value: NotificationPreferences): Promise<void> {
    const preferences = notificationPreferences(value);
    if (!this.loaded || this.storageFailed || !this.owned()) return;
    this.invalidate(); const owner = this.owner;
    await this.save((r) => r && sameNotificationOwner(owner, r.owner) && sameNotificationOwner(owner, this.owner)
      ? ({ ...r, preferences, registration: r.registration ? { projectId: r.registration.projectId, token: r.registration.token } : undefined, pending: undefined }) : undefined);
    this.refresh();
  }
  async disable(): Promise<void> {
    if (!this.loaded || this.storageFailed || !this.owned()) return;
    this.invalidate(); this.problem = undefined; const owner = this.owner;
    await this.save((r) => r && sameNotificationOwner(owner, r.owner) && sameNotificationOwner(owner, this.owner)
      ? ({ ...r, enabled: false, unregisterPending: true, pending: undefined, handled: [] }) : undefined);
    if (!sameNotificationOwner(owner, this.owner) || !sameNotificationOwner(owner, this.record?.owner) || this.record?.enabled !== false) return;
    if (pushProject(this.port.projectId)) try {
      await this.port.autoInit(false);
      if (sameNotificationOwner(owner, this.owner) && this.record?.enabled === false) await this.port.deleteToken();
    }
    catch { this.problem = "token"; this.publish(); }
    await this.port.dismissAll().catch(() => undefined); this.refresh();
  }
  /** Explicit reset/forget disables callbacks before deleting storage. A
   * disconnected desktop may still hold its token until revoked or expired. */
  async forget(): Promise<void> {
    const gateway = this.gateway, owner = this.owner;
    this.bind(undefined); this.invalidate(); this.problem = undefined; this.notice = undefined;
    await this.queue(async () => { await this.store.clear(); this.record = undefined; this.storageFailed = false; this.publish(); });
    if (pushProject(this.port.projectId)) await this.port.autoInit(false).catch(() => undefined);
    await this.port.dismissAll().catch(() => undefined);
    const response = this.port.lastResponse(); if (response) this.port.clearResponse(response.identifier);
    // Wait for an in-flight token read before erasing it. It cannot revive the
    // forgotten pairing, and cannot erase a newly requested token out of order.
    await this.network?.catch(() => undefined);
    if (gateway && owner) try { verifyPairedDesktop(owner, await gateway.bootstrap()); await gateway.unregisterNativePush(); } catch { /* Original desktop may be offline or revoked. */ }
    if (pushProject(this.port.projectId)) await this.port.deleteToken().catch(() => undefined);
  }
  async reset(): Promise<void> {
    const owner = this.owner, gateway = this.gateway;
    await this.forget(); await this.preparePort(); if (owner) { this.bind(owner); if (gateway) this.attach(gateway, owner); }
  }
  refresh(): void {
    if (!this.loaded || this.storageFailed) return;
    this.requested = true; clearTimeout(this.retry); this.retry = undefined;
    if (this.network) return;
    this.network = (async () => {
      while (this.requested && this.current(this.epoch)) {
        this.requested = false; const epoch = this.epoch;
        try { await this.reconcile(epoch); }
        catch (cause) {
          if (!this.current(epoch)) continue;
          this.problem = cause instanceof GatewayError && cause.unauthorized ? "revoked" : "transport";
          this.registered = false;
          if (this.problem !== "revoked") this.retry = setTimeout(() => { this.retry = undefined; this.refresh(); }, 30000);
        }
      }
    })().finally(() => { this.network = undefined; this.publish(); if (this.requested && this.current(this.epoch)) this.refresh(); });
    this.publish();
  }
  private async reconcile(epoch: number): Promise<void> {
    const gateway = this.gateway!, owner = this.owner!;
    const bootstrap = await gateway.bootstrap(); if (!this.current(epoch)) return;
    try { verifyPairedDesktop(owner, bootstrap); } catch { this.problem = "other_pairing"; this.gateway = undefined; this.invalidate(); this.publish(); return; }
    this.bootstrap = bootstrap; this.problem = undefined;
    if (!this.record?.enabled) {
      if (this.record?.unregisterPending) {
        if (pushProject(this.port.projectId)) { await this.port.autoInit(false); if (!this.current(epoch)) return; }
        await gateway.unregisterNativePush(); if (!this.current(epoch)) return;
        if (pushProject(this.port.projectId)) { await this.port.deleteToken(); if (!this.current(epoch)) return; }
        await this.save((r) => r && !r.enabled ? { ...r, registration: undefined, unregisterPending: false } : r);
      }
      this.publish(); return;
    }
    if (!pushProject(this.port.projectId)) { this.problem = "app_configuration"; this.publish(); return; }
    if (!bootstrap.nativePush) { this.problem = "unsupported"; this.publish(); return; }
    if (!bootstrap.nativePush.configured || !bootstrap.features.includes("native_push")) { this.problem = "desktop_configuration"; this.publish(); return; }
    // A sender is set up but cannot send yet: phone access is off, or no relay is connected.
    if (!bootstrap.nativePush.available) { this.problem = "desktop_unavailable"; this.publish(); return; }
    if (bootstrap.nativePush.projectId !== this.port.projectId) { this.problem = "project_mismatch"; this.publish(); return; }
    this.permission = await this.port.permission(); if (!this.current(epoch)) return;
    if (!this.permission.granted) { this.problem = this.permission.canAskAgain ? "permission" : "permission_blocked"; this.publish(); return; }
    await this.port.channel(); if (!this.current(epoch)) return;
    let token: string;
    this.fetchingToken = true;
    try { token = await this.port.token(); } catch { if (this.current(epoch)) { this.problem = "token"; this.publish(); } return; }
    finally { this.fetchingToken = false; }
    if (!this.current(epoch) || !this.record?.enabled) return;
    if (!pushToken(token)) { this.problem = "token"; this.publish(); return; }
    const projectId = this.port.projectId;
    if (this.record.registration?.token !== token || this.record.registration.projectId !== projectId) {
      await this.save((r) => this.current(epoch) && r?.enabled ? { ...r, registration: { projectId, token } } : undefined);
      if (!this.current(epoch)) return;
    }
    const receipt = await gateway.registerNativePush({ provider: "fcm", projectId, token, notifications: this.record.preferences, locale: this.locale });
    if (!this.current(epoch) || !this.record?.enabled) return;
    await this.save((r) => this.current(epoch) && r?.enabled && r.registration?.token === token ? { ...r, registration: { projectId, token, registrationId: receipt.registrationId } } : undefined);
    if (!this.current(epoch)) return;
    await this.port.autoInit(true); if (!this.current(epoch)) return;
    this.registered = true; this.publish(); await this.resolve(epoch, gateway);
  }
  private async changedToken(token: string): Promise<void> {
    if (this.fetchingToken || !this.record?.enabled || !this.owned() || !pushToken(token) || !pushProject(this.port.projectId) || this.record.registration?.token === token || this.storageFailed) return;
    this.invalidate(); const owner = this.owner!, projectId = this.port.projectId;
    await this.save((r) => r?.enabled && sameNotificationOwner(owner, r.owner) ? { ...r, registration: { projectId, token } } : r).catch(() => undefined);
    this.refresh();
  }
  async receive(response: NotificationResponse): Promise<void> {
    if (!this.loaded || this.storageFailed) return;
    const hint = response.defaultAction ? notificationHint(response.data) : undefined;
    if (!hint) { this.notice = "invalid"; this.port.clearResponse(response.identifier); this.publish(); return; }
    if (!liveHint(hint, this.now())) { this.notice = "expired"; this.port.clearResponse(response.identifier); this.publish(); return; }
    if (!this.record?.enabled || (this.record.registration?.registrationId && this.record.registration.registrationId !== hint.registrationId)) {
      this.notice = "foreign"; this.port.clearResponse(response.identifier); this.publish(); return;
    }
    if (this.record.handled.some((h) => isSameHint(h, hint))) { this.port.clearResponse(response.identifier); return; }
    const owner = this.record.owner;
    try {
      await this.save((r) => !r?.enabled || !sameNotificationOwner(owner, r.owner) || r.handled.some((h) => isSameHint(h, hint)) ? undefined : ({ ...r, pending: hint }));
      if (!sameNotificationOwner(owner, this.record?.owner)) return;
      this.port.clearResponse(response.identifier); this.target = undefined; this.publish(); this.refresh();
    } catch { /* Keep the SDK's last response for an explicit storage retry. */ }
  }
  private async resolve(epoch: number, gateway: PushGateway): Promise<void> {
    const hint = this.record?.pending; if (!hint) return;
    if (!liveHint(hint, this.now())) { await this.finish(hint, "expired"); return; }
    if (hint.registrationId !== this.record?.registration?.registrationId) { await this.finish(hint, "foreign"); return; }
    try {
      const event = notificationEvent(await gateway.nativePushEvent(hint.eventId), hint, this.now());
      if (!this.current(epoch) || !isSameHint(this.record?.pending, hint)) return;
      this.target = event; this.publish();
    } catch (cause) {
      if (!this.current(epoch) || !isSameHint(this.record?.pending, hint)) return;
      if (cause instanceof NotificationTargetError) await this.finish(hint, cause.expired ? "expired" : "invalid");
      else if (cause instanceof GatewayError && [404, 410].includes(cause.status)) await this.finish(hint, "unavailable");
      else throw cause;
    }
  }
  async opened(eventId: string, available = true): Promise<void> {
    const hint = this.record?.pending;
    if (hint?.eventId === eventId) await this.finish(hint, available ? undefined : "unavailable");
  }
  private async finish(hint: NotificationHint, notice?: NotificationNotice) {
    let applied = false;
    await this.save((r) => {
      if (!r || !isSameHint(r.pending, hint)) return undefined;
      applied = true;
      return { ...r, pending: undefined, handled: [...r.handled.filter((h) => liveHint(h, this.now()) && !isSameHint(h, hint)), hint].slice(-32) };
    });
    if (!applied) return;
    if (this.target?.eventId === hint.eventId) this.target = undefined;
    this.notice = notice; this.publish();
  }
  dismissNotice(): void { this.notice = undefined; this.publish(); }
  private canPresent(data: unknown): boolean {
    const h = notificationHint(data);
    return !!h && this.loaded && !this.storageFailed && this.foreground && this.owned() && !!this.record?.enabled && !!this.permission?.granted
      && h.registrationId === this.record.registration?.registrationId && liveHint(h, this.now());
  }
  private publish(): void {
    clearTimeout(this.expiry); this.expiry = undefined;
    if (this.target && this.target.expiresAtUnixMs <= this.now()) { this.target = undefined; this.notice = "expired"; }
    if (this.target) this.expiry = setTimeout(() => { const hint = this.record?.pending; this.target = undefined; this.notice = "expired"; if (hint) void this.finish(hint, "expired").catch(() => undefined); this.publish(); }, Math.max(1, this.target.expiresAtUnixMs - this.now()));
    const foreign = this.record && this.owner && !this.owned();
    const problem = this.storageFailed ? "storage" : foreign ? "other_pairing" : this.problem
      ?? (!pushProject(this.port.projectId) ? "app_configuration" : this.bootstrap && !this.bootstrap.nativePush ? "unsupported"
        : this.bootstrap && !this.bootstrap.nativePush?.configured ? "desktop_configuration"
          : this.bootstrap && !this.bootstrap.nativePush?.available ? "desktop_unavailable"
          : this.bootstrap?.nativePush?.projectId !== undefined && this.bootstrap.nativePush.projectId !== this.port.projectId ? "project_mismatch" : undefined);
    this.viewValue = { loaded: this.loaded, connected: !!this.gateway && this.foreground && !foreign, enabled: !foreign && !!this.record?.enabled, busy: !!this.network || this.consenting,
      registered: this.registered && !foreign, stopping: !foreign && !!this.record?.unregisterPending,
      preferences: { ...(this.record?.preferences ?? defaultNotifications) }, ...(this.port.projectId ? { projectId: this.port.projectId } : {}),
      ...(this.record ? { owner: { ...this.record.owner } } : {}),
      ...(this.bootstrap?.nativePush?.projectId ? { desktopProjectId: this.bootstrap.nativePush.projectId } : {}), ...(problem ? { problem } : {}),
      ...(this.notice ? { notice: this.notice } : {}), pending: !foreign && !!this.record?.enabled && !!this.record?.pending, ...(this.target ? { target: this.target } : {}) };
    for (const listener of this.changes) listener();
  }
  /** Tests and orderly cleanup can wait for the current bounded work. */
  async settled(): Promise<void> {
    for (;;) {
      const serial = this.serial, network = this.network;
      await serial; await network; await Promise.resolve();
      if (serial === this.serial && !this.network) return;
    }
  }
  dispose(): void { this.gateway = undefined; this.foreground = false; this.invalidate(); clearTimeout(this.expiry); for (const stop of this.stops.splice(0)) stop(); this.changes.clear(); }
}
