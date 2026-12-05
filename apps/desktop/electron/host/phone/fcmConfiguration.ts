import { randomUUID } from "node:crypto";
import { chmodSync, lstatSync, readFileSync } from "node:fs";
import { lstat, open } from "node:fs/promises";
import { constants } from "node:fs";
import { join } from "node:path";
import type { PhoneFcmImport, PhoneFcmSetup } from "../../../src/phoneContract";
import { FcmProvider, type FcmCredentials } from "./fcmProvider";
import { objectFields, PhoneError, UUID } from "./policy";
import type { PushEncryption } from "./pushStore";
import { atomicWrite } from "./store";

const MAX_FILE = 65536;
const unavailable = () => new PhoneError(503, "fcm_configuration_unavailable", "Secure Firebase configuration is unavailable. Remove the saved sender and import it again.");
const invalid = () => new PhoneError(400, "fcm_import_invalid", "Choose a Firebase service-account JSON file with a valid RSA private key for its project.");
const expired = () => new PhoneError(409, "fcm_import_expired", "This Firebase import has expired or was cancelled. Choose the file again.");
type Configuration = { version: 1; generation: string; credentials: FcmCredentials | null };

function credentials(raw: unknown): FcmCredentials {
  const p = objectFields(raw, ["projectId", "clientEmail", "privateKey"]);
  const result = { projectId: p.projectId, clientEmail: p.clientEmail, privateKey: p.privateKey } as FcmCredentials;
  // Validate without contacting Google or minting an access token.
  const provider = new FcmProvider(result); provider.dispose();
  return result;
}

/** Parse only Google's service-account format. URLs in the file are metadata,
 * never destinations for credential exchange or notification sending. */
export function firebaseCredentials(text: string): FcmCredentials {
  try {
    if (Buffer.byteLength(text) > MAX_FILE) throw invalid();
    const p = objectFields(JSON.parse(text), ["type", "project_id", "private_key_id", "private_key", "client_email", "client_id",
      "auth_uri", "token_uri", "auth_provider_x509_cert_url", "client_x509_cert_url", "universe_domain"]);
    if (p.type !== "service_account" || (p.universe_domain !== undefined && p.universe_domain !== "googleapis.com")) throw invalid();
    for (const name of ["private_key_id", "client_id", "auth_uri", "token_uri", "auth_provider_x509_cert_url", "client_x509_cert_url"])
      if (p[name] !== undefined && (typeof p[name] !== "string" || p[name].length > 2048)) throw invalid();
    return credentials({ projectId: p.project_id, clientEmail: p.client_email, privateKey: p.private_key });
  } catch { throw invalid(); }
}

/** A path supplied by the native file chooser only, never by renderer/phone
 * IPC. Read a bounded regular file, without following a symbolic link. */
export async function readFirebaseImport(path: string): Promise<FcmCredentials> {
  let file: Awaited<ReturnType<typeof open>> | undefined;
  try {
    const before = await lstat(path);
    if (!before.isFile() || before.isSymbolicLink() || before.size > MAX_FILE) throw invalid();
    file = await open(path, constants.O_RDONLY | (process.platform === "win32" ? 0 : constants.O_NOFOLLOW));
    const stat = await file.stat();
    if (!stat.isFile() || stat.size > MAX_FILE || stat.dev !== before.dev || stat.ino !== before.ino) throw invalid();
    const buffer = Buffer.alloc(MAX_FILE + 1); let length = 0;
    while (length < buffer.length) {
      const { bytesRead } = await file.read(buffer, length, buffer.length - length, null);
      if (!bytesRead) break; length += bytesRead;
    }
    if (length > MAX_FILE) throw invalid();
    return firebaseCredentials(new TextDecoder("utf-8", { fatal: true }).decode(buffer.subarray(0, length)));
  } catch { throw invalid(); }
  finally { await file?.close().catch(() => undefined); }
}

/** This profile's protected sender, separate from Android registrations and
 * Apple Web Push. Corrupt/unencrypted state is preserved until explicit removal.
 * Successful replacement changes its generation even for the same project:
 * queued work and registrations from the former sender cannot resume. */
export class FcmConfiguration {
  readonly path: string;
  private configuration: Configuration | undefined;
  private usable = true;
  private stored = false;
  private pending: { preview: PhoneFcmImport; credentials: FcmCredentials; issuedAt: number } | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;
  constructor(private readonly directory: string, private readonly encryption: PushEncryption, private readonly now = Date.now) {
    this.path = join(directory, "fcm-sender.json");
    try {
      let stat;
      try { stat = lstatSync(this.path); } catch (e) { if ((e as NodeJS.ErrnoException).code === "ENOENT") return; throw e; }
      this.stored = true;
      if (!this.available || !stat.isFile() || stat.isSymbolicLink() || stat.size > MAX_FILE) throw unavailable();
      if (process.platform !== "win32") chmodSync(this.path, 0o600);
      const outer = objectFields(JSON.parse(readFileSync(this.path, "utf8")), ["version", "sealed"]);
      if (outer.version !== 1 || typeof outer.sealed !== "string" || !outer.sealed) throw unavailable();
      const bytes = Buffer.from(outer.sealed, "base64");
      if (bytes.toString("base64") !== outer.sealed) throw unavailable();
      const text = encryption.decrypt(bytes);
      if (Buffer.byteLength(text) > 32768) throw unavailable();
      const p = objectFields(JSON.parse(text), ["version", "generation", "credentials"]);
      if (p.version !== 1 || typeof p.generation !== "string" || !UUID.test(p.generation)) throw unavailable();
      this.configuration = { version: 1, generation: p.generation, credentials: p.credentials === null ? null : credentials(p.credentials) };
      this.stored = this.configuration.credentials !== null;
    } catch { this.usable = false; }
  }
  get available(): boolean { try { return this.usable && this.encryption.available(); } catch { return false; } }
  get current(): Configuration | undefined { return this.available ? this.configuration : undefined; }
  status(): PhoneFcmSetup { return { available: this.available, stored: this.stored, ...(!this.available ? { reason: unavailable().message } : {}) }; }
  stage(value: FcmCredentials): PhoneFcmImport {
    if (!this.available) throw unavailable(); this.cancel();
    const now = this.now(), preview = { importId: randomUUID(), projectId: value.projectId, replacing: this.stored, expiresAtUnixMs: now + 300000 };
    this.pending = { preview, credentials: credentials(value), issuedAt: now };
    this.timer = setTimeout(() => this.cancel(), 300000); this.timer.unref();
    return { ...preview };
  }
  take(importId: string): FcmCredentials {
    const pending = this.pending;
    if (!pending || pending.preview.importId !== importId) throw expired();
    this.cancel();
    if (this.now() < pending.issuedAt || this.now() >= pending.preview.expiresAtUnixMs) throw expired();
    return pending.credentials;
  }
  cancel(importId?: string): void {
    if (importId !== undefined && this.pending?.preview.importId !== importId) return;
    if (this.timer) clearTimeout(this.timer); this.timer = undefined; this.pending = undefined;
  }
  save(value: FcmCredentials | null): void {
    this.cancel();
    // Explicit removal may repair corrupt storage; it still requires actual OS
    // encryption. A null tombstone removes the key without a plaintext fallback.
    try {
      if (!this.encryption.available() || (value !== null && !this.usable)) throw unavailable();
      const next: Configuration = { version: 1, generation: randomUUID(), credentials: value === null ? null : credentials(value) };
      const sealed = this.encryption.encrypt(JSON.stringify(next));
      if (!sealed.length || sealed.length > 32768) throw unavailable();
      atomicWrite(this.directory, this.path, { version: 1, sealed: sealed.toString("base64") });
      this.configuration = next; this.stored = value !== null; this.usable = true;
    } catch { this.usable = false; this.configuration = undefined; throw unavailable(); }
  }
}
