import { randomBytes } from "node:crypto";
import { chmodSync, lstatSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";

import { relayOrigin } from "../../../../../packages/phone-client/relay/pairingLink";
import { PhoneError, objectFields } from "../phone/policy";
import type { PushEncryption } from "../phone/pushStore";
import { atomicWrite } from "../phone/store";

/**
 * This desktop's room on the person's relay: where it is, the secret
 * that claimed it (the desktop's alone), each paired phone's own key to it,
 * and the room's one key from before phones had their own (`pairSecret`, in
 * every QR code until then), honoured while `legacy` for a phone to fetch its
 * own key. `claim` is the relay's deployment key, which a new
 * room is claimed with. Kept sealed by the system's protected storage,
 * as Firebase's sender is; without that storage there is no relay.
 */
export interface RelayRoom {
  url: string;
  room: string;
  hostSecret: string;
  pairSecret: string;
  /** Device id to its key, base64url. */
  deviceKeys: Record<string, string>;
  legacy: boolean;
  claim?: string;
}

const MAX_FILE = 16384;
const NAME = /^[A-Za-z0-9_-]{22,64}$/;
const SECRET = /^[A-Za-z0-9_-]{43}$/;
const CLAIM = /^[A-Za-z0-9_-]{32,128}$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** As many as the gateway pairs (`auth.ts`). */
const MAX_DEVICES = 16;
const unavailable = () => new PhoneError(503, "relay_storage_unavailable", "Secure storage for the relay is unavailable on this desktop. Set the relay up again.");

/**
 * A new room on this relay, every part of it random. Its one key stays for an
 * older relay, which knows no phone's own; a relay that does takes it only
 * for fetching one, as from a room set up before.
 */
export function newRelayRoom(url: string, claim?: string): RelayRoom {
  return { url: relayOrigin(url), room: randomBytes(24).toString("base64url"), hostSecret: randomBytes(32).toString("base64url"),
    pairSecret: randomBytes(32).toString("base64url"), deviceKeys: {}, legacy: true, ...(claim ? { claim } : {}) };
}

/** A deployment key as it may be entered: what `wrangler secret put` was given. */
export function relayClaim(value: string): string {
  const claim = value.trim();
  if (!CLAIM.test(claim)) throw new PhoneError(400, "relay_claim_invalid", "The deployment key is 32 to 128 letters, digits, - or _.");
  return claim;
}

/** Version 1 is a room from before phones had keys of their own: every phone then holds its one key. */
function room(value: unknown): RelayRoom {
  const version = (value as { version?: unknown } | null)?.version;
  const p = objectFields(value, version === 1 ? ["version", "url", "room", "hostSecret", "pairSecret"] : ["version", "url", "room", "hostSecret", "pairSecret", "deviceKeys", "legacy", "claim"]);
  if ((p.version !== 1 && p.version !== 2) || typeof p.url !== "string" || typeof p.room !== "string" || typeof p.hostSecret !== "string" || typeof p.pairSecret !== "string"
    || relayOrigin(p.url) !== p.url || !NAME.test(p.room) || !SECRET.test(p.hostSecret) || !SECRET.test(p.pairSecret)) throw unavailable();
  if (p.version === 1) return { url: p.url, room: p.room, hostSecret: p.hostSecret, pairSecret: p.pairSecret, deviceKeys: {}, legacy: true };
  const keys = p.deviceKeys;
  if (!keys || typeof keys !== "object" || Array.isArray(keys) || Object.keys(keys).length > MAX_DEVICES
    || !Object.entries(keys).every(([id, key]) => UUID.test(id) && typeof key === "string" && SECRET.test(key))
    || typeof p.legacy !== "boolean" || (p.claim !== undefined && (typeof p.claim !== "string" || !CLAIM.test(p.claim)))) throw unavailable();
  return { url: p.url, room: p.room, hostSecret: p.hostSecret, pairSecret: p.pairSecret, deviceKeys: { ...(keys as Record<string, string>) }, legacy: p.legacy,
    ...(typeof p.claim === "string" ? { claim: p.claim } : {}) };
}

export class RelayRoomStore {
  readonly path: string;
  private saved: RelayRoom | undefined;
  private usable = true;

  constructor(private readonly directory: string, private readonly encryption: PushEncryption) {
    this.path = join(directory, "relay-room.json");
    try {
      let stat;
      try { stat = lstatSync(this.path); } catch (error) { if ((error as NodeJS.ErrnoException).code === "ENOENT") return; throw error; }
      if (!this.encryption.available() || !stat.isFile() || stat.isSymbolicLink() || stat.size > MAX_FILE) throw unavailable();
      if (process.platform !== "win32") chmodSync(this.path, 0o600);
      const outer = objectFields(JSON.parse(readFileSync(this.path, "utf8")), ["version", "sealed"]);
      if (outer.version !== 1 || typeof outer.sealed !== "string" || !outer.sealed) throw unavailable();
      const bytes = Buffer.from(outer.sealed, "base64");
      if (bytes.toString("base64") !== outer.sealed) throw unavailable();
      this.saved = room(JSON.parse(this.encryption.decrypt(bytes)));
    } catch { this.usable = false; }
  }

  /** Whether a room can be kept: protected storage works, and what is saved could be read. */
  get available(): boolean { try { return this.usable && this.encryption.available(); } catch { return false; } }
  /** A file that could not be read is not shown as no relay: setting up again replaces it. */
  get damaged(): boolean { return !this.usable; }
  get current(): RelayRoom | undefined { return this.available ? this.saved : undefined; }

  /** Keep this room, or none; a damaged file is replaced either way. */
  save(next: RelayRoom | null): void {
    if (!this.encryption.available()) throw unavailable();
    try {
      if (next === null) {
        rmSync(this.path, { force: true });
      } else {
        const sealed = this.encryption.encrypt(JSON.stringify({ version: 2, ...room({ version: 2, ...next }) }));
        if (!sealed.length || sealed.length > MAX_FILE) throw unavailable();
        atomicWrite(this.directory, this.path, { version: 1, sealed: sealed.toString("base64") });
      }
      this.saved = next ?? undefined;
      this.usable = true;
    } catch {
      this.saved = undefined;
      this.usable = false;
      throw unavailable();
    }
  }
}
