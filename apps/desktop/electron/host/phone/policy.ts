import type { PhoneConfiguration } from "../../../src/phoneContract";

export const DEFAULT_PHONE_CONFIGURATION: PhoneConfiguration = {
  enabled: false, port: 8787, publicOrigin: null,
};
export const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** Only these messages cross HTTP/IPC; underlying errors may contain secrets. */
export class PhoneError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    readonly retryAfterSeconds?: number,
  ) { super(message); }
}

export function invalidRequest(): never {
  throw new PhoneError(400, "invalid_request", "The phone request is invalid.");
}

export function objectFields(value: unknown, allowed: readonly string[]): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)
    || Object.keys(value).some((key) => !allowed.includes(key))) invalidRequest();
  return value as Record<string, unknown>;
}

export function validDeviceName(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0
    && Array.from(value).length <= 80 && !/[\p{Cc}\p{Cs}]/u.test(value);
}

/** The setting is an origin, never a URL from an incoming header or body. */
export function publicOrigin(value: unknown, testMode = false): string | null {
  if (value === null) return null;
  if (typeof value !== "string" || value.length > 512) invalidRequest();
  try {
    const url = new URL(value);
    const tailnet = url.protocol === "https:" && url.hostname.endsWith(".ts.net")
      && url.hostname.split(".").every((label) => /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label));
    const development = testMode && url.protocol === "http:" && url.hostname === "127.0.0.1";
    if ((!tailnet && !development) || url.username || url.password || url.search || url.hash
      || (url.pathname !== "/" && url.pathname !== "")) invalidRequest();
    return url.origin;
  } catch { return invalidRequest(); }
}

export function configurationChange(value: unknown, testMode = false): Partial<PhoneConfiguration> {
  const fields = objectFields(value, ["enabled", "port", "publicOrigin"]);
  const change: Partial<PhoneConfiguration> = {};
  if ("enabled" in fields) {
    if (typeof fields.enabled !== "boolean") invalidRequest();
    change.enabled = fields.enabled;
  }
  if ("port" in fields) {
    if (typeof fields.port !== "number" || !Number.isInteger(fields.port)
      || fields.port < 1 || fields.port > 65535) invalidRequest();
    change.port = fields.port;
  }
  if ("publicOrigin" in fields) change.publicOrigin = publicOrigin(fields.publicOrigin, testMode);
  return change;
}

/** Inspect the raw request target before URL parsers can normalize dot paths. */
export function requestPath(raw: string | undefined): string {
  if (!raw || raw.length > 8192 || !raw.startsWith("/") || raw.startsWith("//")
    || raw.includes("#") || /[\x00-\x20\x7f\\]/.test(raw)) invalidRequest();
  const encoded = raw.split("?", 1)[0];
  if (/%(?:2f|5c)/i.test(encoded)) invalidRequest();
  let path: string;
  try { path = decodeURIComponent(encoded); } catch { return invalidRequest(); }
  if (/[\p{Cc}\p{Cs}\\%]/u.test(path)
    || path.split("/").some((part) => part === "." || part === "..")) invalidRequest();
  if (path.startsWith("/phone/api/") && raw.includes("?")) invalidRequest();
  return path;
}
