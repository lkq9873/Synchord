import { createHash, randomBytes, randomUUID, timingSafeEqual } from "node:crypto";

import type { PhonePairResponse, PhonePairingCode } from "../../../src/phoneContract";
import { PhoneError, invalidRequest, objectFields, validDeviceName } from "./policy";
import { PhoneStore, publicDevice, type StoredPhoneDevice } from "./store";

const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LIFETIME_MS = 5 * 60_000;
const digest = (text: string) => createHash("sha256").update(text).digest();

export class PhoneAuthorization {
  private pairing: { digest: Buffer; expiresAtUnixMs: number; failures: number } | undefined;
  private failures: number[] = [];

  constructor(private readonly store: PhoneStore, private readonly now = Date.now) {}

  createCode(origin: string): PhonePairingCode {
    this.store.requireAvailable();
    const code = [...randomBytes(12)].map((byte) => ALPHABET[byte & 31]).join("");
    const expiresAtUnixMs = this.now() + CODE_LIFETIME_MS;
    this.pairing = { digest: digest(code), expiresAtUnixMs, failures: 0 };
    return { code, expiresAtUnixMs, url: `${origin}/phone/#pair=${code}` };
  }

  cancelCode(): boolean {
    const present = this.pairing !== undefined && this.pairing.expiresAtUnixMs > this.now();
    this.pairing = undefined;
    return present;
  }

  pair(body: unknown): PhonePairResponse {
    this.store.requireAvailable();
    const fields = objectFields(body, ["code", "name"]);
    if (typeof fields.code !== "string" || fields.code.length > 80 || !validDeviceName(fields.name)) invalidRequest();
    const now = this.now();
    this.failures = this.failures.filter((at) => at > now - 60_000);
    if (this.failures.length >= 10) {
      throw new PhoneError(429, "rate_limited", "Try pairing again later.", Math.max(1, Math.ceil((this.failures[0] + 60_000 - now) / 1000)));
    }
    const normalized = fields.code.replace(/-/g, "").toUpperCase();
    const pairing = this.pairing;
    const matches = timingSafeEqual(digest(normalized), pairing?.digest ?? Buffer.alloc(32));
    if (!pairing || pairing.expiresAtUnixMs <= now || pairing.failures >= 30
      || !/^[0-9A-HJKMNP-TV-Z]{12}$/.test(normalized) || !matches) {
      this.failures.push(now);
      if (pairing) pairing.failures += 1;
      throw new PhoneError(401, "invalid_pairing_code", "The pairing code is invalid or expired.");
    }
    const devices = this.store.devices;
    if (devices.length >= 16) throw new PhoneError(409, "device_limit", "Revoke a device on the desktop before pairing another.");
    const token = randomBytes(32).toString("base64url");
    const device: StoredPhoneDevice = {
      id: randomUUID(), name: fields.name, createdAtUnixMs: now, lastSeenAtUnixMs: now,
      pushSubscribed: false, tokenDigest: digest(token).toString("hex"),
    };
    // No await between validation, persistence and consumption: concurrent
    // exchanges/retries cannot turn one code into two devices.
    this.store.replace({ devices: [...devices, device] });
    this.pairing = undefined;
    return { device: publicDevice(device), token, serverId: this.store.serverId, protocolVersion: 1 };
  }

  authenticate(header: string | undefined): StoredPhoneDevice {
    this.store.requireAvailable();
    const token = /^Bearer ([A-Za-z0-9_-]{43})$/.exec(header ?? "")?.[1];
    const incoming = digest(token ?? "");
    let match: StoredPhoneDevice | undefined;
    for (const device of this.store.devices) {
      if (timingSafeEqual(incoming, Buffer.from(device.tokenDigest, "hex"))) match = device;
    }
    if (!token || !match) throw new PhoneError(401, "unauthorized", "A paired device token is required.");
    return match;
  }

  device(deviceId: string): StoredPhoneDevice {
    this.store.requireAvailable();
    const device = this.store.devices.find((item) => item.id === deviceId);
    if (!device) throw new PhoneError(401, "unauthorized", "A paired device token is required.");
    return device;
  }

  seen(deviceId: string): void {
    const devices = this.store.devices;
    const device = devices.find((item) => item.id === deviceId);
    if (!device) throw new PhoneError(401, "unauthorized", "A paired device token is required.");
    const now = this.now();
    if (now - device.lastSeenAtUnixMs >= 60_000) {
      device.lastSeenAtUnixMs = now;
      this.store.replace({ devices });
    }
  }

  revoke(deviceId: string): void {
    this.store.requireAvailable();
    const devices = this.store.devices;
    const next = devices.filter((device) => device.id !== deviceId);
    if (next.length !== devices.length) this.store.replace({ devices: next });
  }
}
