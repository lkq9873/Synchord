import { chmodSync, lstatSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { NATIVE_PUSH_EVENT_LIFETIME_MS, type PhoneNativePushEvent, type PhoneNativePushRegistration } from "../../../src/phoneContract";
import { nativeEvent, nativePushUnavailable, nativeRegistration, fcmProject } from "./fcmPolicy";
import { relayOrigin } from "../../../../../packages/phone-client/relay/pairingLink";
import { objectFields, publicOrigin, UUID } from "./policy";
import type { PushEncryption } from "./pushStore";
import { atomicWrite } from "./store";

export type NativeRegistration = { deviceId: string; generation: string; origin: string; params: PhoneNativePushRegistration; blocked?: true };
export type NativePushItem = { deviceId: string; generation: string; event: PhoneNativePushEvent;
  createdAt: number; nextAt: number; attempts: number; accepted?: true };
export type NativePushState = { version: 1; projectId: string; senderGeneration?: string; registrations: NativeRegistration[];
  seen: Array<{ deviceId: string; digest: string; expiresAt: number }>; items: NativePushItem[] };
const integer = (v: unknown) => Number.isSafeInteger(v) && Number(v) >= 0;
/** A registration is kept under the relay's address or, from before the relay, a Tailscale one. */
function registrationOrigin(value: string): boolean {
  try { if (publicOrigin(value) === value) return true; } catch { /* not a Tailscale address */ }
  try { return relayOrigin(value) === value; } catch { return false; }
}

function validate(raw: unknown): NativePushState {
  const s = objectFields(raw, ["version", "projectId", "senderGeneration", "registrations", "seen", "items"]);
  if (s.version !== 1 || !fcmProject(s.projectId) || !Array.isArray(s.registrations) || s.registrations.length > 16
    || (s.senderGeneration !== undefined && (typeof s.senderGeneration !== "string" || !UUID.test(s.senderGeneration)))
    || !Array.isArray(s.seen) || s.seen.length > 2048 || !Array.isArray(s.items) || s.items.length > 1024) throw nativePushUnavailable();
  const devices = new Map<string, string>(), generations = new Set<string>(), tokens = new Set<string>();
  for (const raw of s.registrations) {
    const r = objectFields(raw, ["deviceId", "generation", "origin", "params", "blocked"]);
    const params = nativeRegistration(r.params);
    if (typeof r.deviceId !== "string" || !UUID.test(r.deviceId) || devices.has(r.deviceId)
      || typeof r.generation !== "string" || !UUID.test(r.generation) || generations.has(r.generation)
      || typeof r.origin !== "string" || !registrationOrigin(r.origin)
      || (r.blocked !== undefined && r.blocked !== true) || params.projectId !== s.projectId || tokens.has(params.token)) throw nativePushUnavailable();
    devices.set(r.deviceId, r.generation); generations.add(r.generation); tokens.add(params.token);
  }
  const counts = new Map<string, number>(), seen = new Set<string>();
  for (const raw of s.seen) {
    const e = objectFields(raw, ["deviceId", "digest", "expiresAt"]), key = `${e.deviceId}/${e.digest}`;
    if (typeof e.deviceId !== "string" || !devices.has(e.deviceId) || typeof e.digest !== "string" || !/^[0-9a-f]{64}$/.test(e.digest)
      || !integer(e.expiresAt) || seen.has(key)) throw nativePushUnavailable();
    seen.add(key); counts.set(e.deviceId, (counts.get(e.deviceId) ?? 0) + 1);
    if (counts.get(e.deviceId)! > 128) throw nativePushUnavailable();
  }
  counts.clear(); const ids = new Set<string>();
  for (const raw of s.items) {
    const q = objectFields(raw, ["deviceId", "generation", "event", "createdAt", "nextAt", "attempts", "accepted"]), event = nativeEvent(q.event);
    if (typeof q.deviceId !== "string" || !devices.has(q.deviceId) || q.generation !== devices.get(q.deviceId)
      || ids.has(event.eventId) || !integer(q.createdAt) || !integer(q.nextAt) || !integer(q.attempts) || Number(q.attempts) > 4
      || (q.accepted !== undefined && q.accepted !== true) || (q.accepted && Number(q.attempts) === 0)
      || event.expiresAtUnixMs <= Number(q.createdAt) || event.expiresAtUnixMs > Number(q.createdAt) + NATIVE_PUSH_EVENT_LIFETIME_MS) throw nativePushUnavailable();
    ids.add(event.eventId); counts.set(q.deviceId, (counts.get(q.deviceId) ?? 0) + 1);
    if (counts.get(q.deviceId)! > 64) throw nativePushUnavailable();
  }
  return s as NativePushState;
}

/** Separate from the existing Apple Web Push format; no migration or plaintext
 * fallback. Provider credentials and OAuth access tokens are never stored here. */
export class EncryptedNativePushStore {
  private value: NativePushState | undefined;
  private usable = true;
  readonly path: string;
  constructor(private readonly directory: string, private readonly encryption: PushEncryption) {
    this.path = join(directory, "native-push.json");
    try {
      if (!encryption.available()) { this.usable = false; return; }
      let stat;
      try { stat = lstatSync(this.path); } catch (e) { if ((e as NodeJS.ErrnoException).code === "ENOENT") return; throw e; }
      if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 8 * 1024 * 1024) throw nativePushUnavailable();
      if (process.platform !== "win32") chmodSync(this.path, 0o600);
      const outer = objectFields(JSON.parse(readFileSync(this.path, "utf8")), ["version", "sealed"]);
      if (outer.version !== 1 || typeof outer.sealed !== "string" || !outer.sealed) throw nativePushUnavailable();
      const sealed = Buffer.from(outer.sealed, "base64");
      if (sealed.toString("base64") !== outer.sealed) throw nativePushUnavailable();
      const plain = encryption.decrypt(sealed);
      if (Buffer.byteLength(plain) > 6 * 1024 * 1024) throw nativePushUnavailable();
      this.value = validate(JSON.parse(plain));
    } catch { this.usable = false; }
  }
  get available(): boolean { try { return this.usable && this.encryption.available(); } catch { return false; } }
  get state(): NativePushState | undefined { return this.available ? this.value : undefined; }
  initialize(projectId: string, senderGeneration?: string): void {
    if (!this.available || !fcmProject(projectId) || (senderGeneration !== undefined && !UUID.test(senderGeneration))) throw nativePushUnavailable();
    if (!this.value || this.value.projectId !== projectId || this.value.senderGeneration !== senderGeneration)
      this.replace({ version: 1, projectId, ...(senderGeneration ? { senderGeneration } : {}), registrations: [], seen: [], items: [] });
  }
  replace(state: NativePushState): void {
    if (!this.available) throw nativePushUnavailable();
    try {
      validate(state); const text = JSON.stringify(state);
      if (Buffer.byteLength(text) > 6 * 1024 * 1024) throw nativePushUnavailable();
      const sealed = this.encryption.encrypt(text);
      if (sealed.length > 6 * 1024 * 1024) throw nativePushUnavailable();
      atomicWrite(this.directory, this.path, { version: 1, sealed: sealed.toString("base64") });
      this.value = structuredClone(state);
    } catch { this.usable = false; throw nativePushUnavailable(); }
  }
}
