import { chmodSync, lstatSync, readFileSync } from "node:fs";
import { join } from "node:path";
import type { PhonePushPayload, PhonePushSubscriptionParams } from "../../../src/phoneContract";
import { atomicWrite } from "./store";
import { objectFields, publicOrigin, UUID } from "./policy";
import { identifier } from "./rpc";
import { generateVapidKey, validVapidKey, validVapidCache, type VapidCache, type VapidKey } from "./pushCrypto";
import { pushUnavailable, subscriptionParams } from "./pushPolicy";

/** Production injects Electron safeStorage; no plaintext/basic_text fallback. */
export interface PushEncryption { available(): boolean; encrypt(text: string): Buffer; decrypt(bytes: Buffer): string }
export type StoredSubscription = { deviceId: string; generation: string; origin: string; params: PhonePushSubscriptionParams; blocked?: true };
export type QueuedPush = { id: string; deviceId: string; generation: string; payload: PhonePushPayload;
  expiresAt: number; nextAt: number; attempts: number };
export type PushState = { version: 1; key: VapidKey; vapid?: VapidCache; subscriptions: StoredSubscription[];
  seen: Array<{ deviceId: string; digest: string; expiresAt: number }>; queue: QueuedPush[] };
const integer = (value: unknown) => Number.isSafeInteger(value) && Number(value) >= 0;
export function validPushPayload(raw: unknown): raw is PhonePushPayload {
  try {
    const p = objectFields(raw, ["version", "eventId", "kind", "sessionId", "turnId", "requestId", "title", "body", "url", "tag", "sentAtUnixMs"]);
    if (p.version !== 1 || typeof p.eventId !== "string" || !UUID.test(p.eventId) || !identifier(p.sessionId)
      || typeof p.kind !== "string" || !["approval", "input", "turn_completed"].includes(p.kind) || p.title !== "Synchord" || !integer(p.sentAtUnixMs)
      || (p.turnId !== undefined && !identifier(p.turnId)) || (p.requestId !== undefined && (typeof p.requestId !== "string" || !UUID.test(p.requestId)))) return false;
    const decision = p.kind !== "turn_completed";
    if (decision ? !p.requestId : !p.turnId) return false;
    const body = p.kind === "approval" ? "A conversation needs approval." : p.kind === "input" ? "A conversation needs your answer." : "A conversation turn has finished.";
    return p.body === body && p.url === `/phone/#session=${encodeURIComponent(p.sessionId)}`
      && p.tag === `synchord:${p.kind}:${decision ? p.requestId : p.turnId}` && Buffer.byteLength(JSON.stringify(p)) <= 2048;
  } catch { return false; }
}
function validate(raw: unknown): PushState {
  const s = objectFields(raw, ["version", "key", "vapid", "subscriptions", "seen", "queue"]);
  const key = objectFields(s.key, ["publicKey", "privateKey"]) as VapidKey;
  if (s.version !== 1 || !validVapidKey(key) || !Array.isArray(s.subscriptions) || s.subscriptions.length > 16
    || !Array.isArray(s.seen) || s.seen.length > 2048 || !Array.isArray(s.queue) || s.queue.length > 1024) throw pushUnavailable();
  if (s.vapid !== undefined) {
    const cache = objectFields(s.vapid, ["origin", "subject", "mintedAt", "expiresAt", "value"]) as VapidCache;
    const url = new URL(cache.subject);
    if (publicOrigin(url.origin) !== url.origin || url.pathname !== "/phone/" || url.search || url.hash || url.username || url.password
      || !validVapidCache(cache, key)) throw pushUnavailable();
  }
  const devices = new Set<string>(), endpoints = new Set<string>(), generations = new Map<string, string>();
  for (const raw of s.subscriptions) {
    const entry = objectFields(raw, ["deviceId", "generation", "origin", "params", "blocked"]);
    if (typeof entry.deviceId !== "string" || !UUID.test(entry.deviceId) || devices.has(entry.deviceId)
      || typeof entry.generation !== "string" || !UUID.test(entry.generation) || typeof entry.origin !== "string"
      || publicOrigin(entry.origin) !== entry.origin || (entry.blocked !== undefined && entry.blocked !== true)) throw pushUnavailable();
    const p = subscriptionParams(entry.params, -1);
    if (endpoints.has(p.subscription.endpoint)) throw pushUnavailable();
    endpoints.add(p.subscription.endpoint); devices.add(entry.deviceId); generations.set(entry.deviceId, entry.generation);
  }
  const seen = new Set<string>(), counts = new Map<string, number>();
  for (const raw of s.seen) {
    const entry = objectFields(raw, ["deviceId", "digest", "expiresAt"]);
    if (typeof entry.deviceId !== "string" || !UUID.test(entry.deviceId) || typeof entry.digest !== "string" || !/^[0-9a-f]{64}$/.test(entry.digest)
      || !integer(entry.expiresAt) || seen.has(`${entry.deviceId}/${entry.digest}`)) throw pushUnavailable();
    seen.add(`${entry.deviceId}/${entry.digest}`); counts.set(entry.deviceId, (counts.get(entry.deviceId) ?? 0) + 1);
    if (counts.get(entry.deviceId)! > 128) throw pushUnavailable();
  }
  const ids = new Set<string>(); counts.clear();
  for (const raw of s.queue) {
    const entry = objectFields(raw, ["id", "deviceId", "generation", "payload", "expiresAt", "nextAt", "attempts"]);
    if (typeof entry.id !== "string" || !UUID.test(entry.id) || ids.has(entry.id) || typeof entry.deviceId !== "string"
      || typeof entry.generation !== "string" || !UUID.test(entry.generation) || !generations.has(entry.deviceId) || generations.get(entry.deviceId) !== entry.generation || !validPushPayload(entry.payload) || entry.payload.eventId !== entry.id
      || !integer(entry.expiresAt) || !integer(entry.nextAt) || !integer(entry.attempts) || Number(entry.attempts) > 4
      || Number(entry.expiresAt) > entry.payload.sentAtUnixMs + (entry.payload.kind === "turn_completed" ? 3600000 : 300000)) throw pushUnavailable();
    ids.add(entry.id); counts.set(entry.deviceId, (counts.get(entry.deviceId) ?? 0) + 1);
    if (counts.get(entry.deviceId)! > 64) throw pushUnavailable();
  }
  return s as PushState;
}
export class EncryptedPushStore {
  private value: PushState | undefined;
  private usable = true;
  readonly path: string;
  constructor(private readonly directory: string, private readonly encryption: PushEncryption) {
    this.path = join(directory, "push.json");
    try {
      if (!encryption.available()) { this.usable = false; return; }
      let stat;
      try { stat = lstatSync(this.path); } catch (error) { if ((error as NodeJS.ErrnoException).code === "ENOENT") return; throw error; }
      if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 8 * 1024 * 1024) throw pushUnavailable();
      if (process.platform !== "win32") chmodSync(this.path, 0o600);
      const outer = objectFields(JSON.parse(readFileSync(this.path, "utf8")), ["version", "sealed"]);
      if (outer.version !== 1 || typeof outer.sealed !== "string" || !outer.sealed) throw pushUnavailable();
      const sealed = Buffer.from(outer.sealed, "base64"); if (sealed.toString("base64") !== outer.sealed) throw pushUnavailable();
      const text = encryption.decrypt(sealed); if (Buffer.byteLength(text) > 6 * 1024 * 1024) throw pushUnavailable();
      this.value = validate(JSON.parse(text));
    } catch { this.usable = false; }
  }
  get available(): boolean { try { return this.usable && this.encryption.available(); } catch { return false; } }
  get state(): PushState | undefined { return this.value; }
  initialize(): void {
    if (!this.available) throw pushUnavailable();
    if (!this.value) this.replace({ version: 1, key: generateVapidKey(), subscriptions: [], seen: [], queue: [] });
  }
  replace(next: PushState): void {
    if (!this.available) throw pushUnavailable();
    try {
      const sealed = this.encryption.encrypt(JSON.stringify(next)).toString("base64");
      atomicWrite(this.directory, this.path, { version: 1, sealed });
    } catch { this.usable = false; throw pushUnavailable(); }
    this.value = structuredClone(next);
  }
}
