import { createPrivateKey, sign, type KeyObject } from "node:crypto";
import { NATIVE_PUSH_DELIVERY_TTL_MS, PHONE_NOTIFICATION_LOCALES, type PhoneNativePushEvent, type PhoneNotificationLocale } from "../../../src/phoneContract";
import { fcmProject, fcmToken, nativeBody, nativeEvent } from "./fcmPolicy";
import { sendGooglePush, type GooglePushReply, type GooglePushTransport } from "./fcmTransport";
import { UUID } from "./policy";

/** Trusted desktop memory only. No credential-file discovery, ADC, environment
 * fallback, impersonation, remote import or credential in the phone contract. */
export type FcmCredentials = { projectId: string; clientEmail: string; privateKey: string };
export type FcmAttempt = { token: string; registrationId: string; event: PhoneNativePushEvent; locale?: PhoneNotificationLocale;
  signal: AbortSignal; now(): number; guard(): void };
export type FcmResult = { outcome: "accepted" | "unregistered" | "retry" | "rejected"; retryAfter?: string; minimumRetryMs?: number };
export type FcmSender = (input: FcmAttempt) => Promise<FcmResult>;
const failure = () => new Error("Android push authorization unavailable");
const SCOPE = "https://www.googleapis.com/auth/firebase.messaging";
const AUDIENCE = "https://oauth2.googleapis.com/token";
function result(reply: GooglePushReply, projectId: string): FcmResult {
  const body = reply.body as any;
  if (reply.status === 200 && typeof body?.name === "string" && body.name.startsWith(`projects/${projectId}/messages/`)
    && body.name.length <= 512 && !/[\x00-\x20\x7f]/.test(body.name)) return { outcome: "accepted" };
  const details = Array.isArray(body?.error?.details) ? body.error.details : [];
  if (reply.status === 404 && details.some((d: any) => d?.["@type"] === "type.googleapis.com/google.firebase.fcm.v1.FcmError"
    && d.errorCode === "UNREGISTERED")) return { outcome: "unregistered" };
  if (reply.status === 429 || reply.status >= 500 || (reply.status >= 200 && reply.status < 300)) {
    return { outcome: "retry", ...(reply.retryAfter ? { retryAfter: reply.retryAfter } : {}), ...(reply.status === 429 ? { minimumRetryMs: 60000 } : {}) };
  }
  return { outcome: "rejected" };
}

export class FcmProvider {
  readonly projectId: string;
  private readonly email: string;
  private readonly key: KeyObject;
  private cache: { value: string; mintedAt: number; expiresAt: number } | undefined;
  constructor(credentials: FcmCredentials, private readonly transport: GooglePushTransport = sendGooglePush) {
    try {
      if (!fcmProject(credentials.projectId) || typeof credentials.clientEmail !== "string" || credentials.clientEmail.length > 254
        || !/^[a-z0-9][a-z0-9-]*@[a-z0-9-]+\.iam\.gserviceaccount\.com$/.test(credentials.clientEmail)
        || !credentials.clientEmail.endsWith(`@${credentials.projectId}.iam.gserviceaccount.com`)
        || typeof credentials.privateKey !== "string" || credentials.privateKey.length > 16384) throw failure();
      const key = createPrivateKey(credentials.privateKey), bits = key.asymmetricKeyDetails?.modulusLength;
      if (key.asymmetricKeyType !== "rsa" || !bits || bits < 2048 || bits > 4096) throw failure();
      this.key = key; this.projectId = credentials.projectId; this.email = credentials.clientEmail;
    } catch { throw failure(); }
  }
  dispose(): void { this.cache = undefined; }
  /** An access token from memory, or a newly minted one (`minted`). */
  private async authorize(input: FcmAttempt, check: () => void): Promise<{ value: string; minted: boolean } | FcmResult> {
    const now = input.now();
    if (this.cache && this.cache.mintedAt <= now && this.cache.expiresAt > now + 60000) return { value: this.cache.value, minted: false };
    this.cache = undefined;
    const iat = Math.floor(now / 1000);
    const header = Buffer.from(JSON.stringify({ alg: "RS256", typ: "JWT" })).toString("base64url");
    const claims = Buffer.from(JSON.stringify({ iss: this.email, scope: SCOPE, aud: AUDIENCE, iat, exp: iat + 3600 })).toString("base64url");
    const assertion = `${header}.${claims}.${sign("RSA-SHA256", Buffer.from(`${header}.${claims}`), this.key).toString("base64url")}`;
    const reply = await this.transport({ target: "oauth", projectId: this.projectId, signal: input.signal,
      now: input.now, expiresAt: input.event.expiresAtUnixMs, guard: check,
      content: () => ({ body: Buffer.from(new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer", assertion }).toString()) }) });
    check();
    if (reply.status !== 200) return result(reply, this.projectId);
    const token = reply.body as any;
    if (token?.token_type !== "Bearer" || typeof token.access_token !== "string" || !/^[\x21-\x7e]{1,8192}$/.test(token.access_token)
      || !Number.isInteger(token.expires_in) || token.expires_in < 1 || token.expires_in > 3600) throw failure();
    // Count the network exchange against the token lifetime conservatively.
    this.cache = { value: token.access_token, mintedAt: now, expiresAt: now + token.expires_in * 1000 };
    if (this.cache.expiresAt <= input.now()) { this.cache = undefined; throw failure(); }
    return { value: this.cache.value, minted: true };
  }
  readonly send: FcmSender = async (input) => {
    if (!fcmToken(input.token) || !UUID.test(input.registrationId)
      || (input.locale !== undefined && !PHONE_NOTIFICATION_LOCALES.includes(input.locale))) throw failure();
    nativeEvent(input.event);
    const check = () => { input.signal.throwIfAborted(); input.guard(); if (input.now() >= input.event.expiresAtUnixMs) throw failure(); };
    check();
    // Google refusing a cached access token (revoked or expired early) is
    // retried once with a new one. Refusing a new one refuses the sender.
    for (let retried = false; ; retried = true) {
      const access = await this.authorize(input, check);
      if ("outcome" in access) return access;
      check();
      const reply = await this.transport({ target: "fcm", projectId: this.projectId, signal: input.signal,
        now: input.now, expiresAt: input.event.expiresAtUnixMs, guard: check,
        content: () => {
          check();
          // The receipt outlives delivery: a phone offline for hours is not
          // reminded of what has long since been seen on the desktop.
          const ttl = Math.max(0, Math.floor(Math.min(input.event.expiresAtUnixMs - input.now(), NATIVE_PUSH_DELIVERY_TTL_MS) / 1000));
          const body = { message: { token: input.token, notification: { title: "Synchord", body: nativeBody(input.event.kind, input.locale) },
            data: { synchordVersion: "1", registrationId: input.registrationId, eventId: input.event.eventId, expiresAtUnixMs: String(input.event.expiresAtUnixMs) },
            android: { priority: input.event.kind === "turn_completed" ? "NORMAL" : "HIGH", ttl: `${ttl}s`,
              restricted_package_name: "app.synchord.mobile", notification: { tag: `synchord:${input.event.eventId}`, channel_id: "synchord-events" } } } };
          return { authorization: access.value, body: Buffer.from(JSON.stringify(body)) };
        } });
      check();
      if (reply.status === 401) {
        this.cache = undefined;
        if (!access.minted && !retried) continue;
      }
      return result(reply, this.projectId);
    }
  };
}
