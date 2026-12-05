import { randomUUID, verify } from "node:crypto";
import { describe, expect, it, vi } from "vitest";
import { FcmProvider, type FcmAttempt } from "./fcmProvider";
import type { GooglePushReply, GooglePushRequest } from "./fcmTransport";
import { fixtureFcmCredentials, fixtureFcmKey } from "./testFcm";
import mobileApp from "../../../../mobile/app.json";
const attempt = (): FcmAttempt => ({ token: "fixture-registration-token", registrationId: randomUUID(), event: { version: 1, eventId: randomUUID(), kind: "approval", sessionId: "/sensitive/private/project",
  requestId: randomUUID(), turnId: "private-turn", expiresAtUnixMs: 300000 }, now: () => 0, signal: new AbortController().signal, guard: vi.fn() });
const oauth = { status: 200, body: { token_type: "Bearer", access_token: "fixture-access-token", expires_in: 3600 } };
const accepted = { status: 200, body: { name: "projects/synchord-fixture/messages/fixture-1" } };
describe("personal desktop FCM authorization and minimal payload", () => {
  it("signs a messaging-only one-hour JWT, caches access in memory and recalculates TTL after the network yields", async () => {
    let now = 0; const calls: Array<{ input: GooglePushRequest; body: string; authorization?: string }> = [];
    const provider = new FcmProvider(fixtureFcmCredentials, async (input) => {
      now += 1000; const c = input.content(); calls.push({ input, body: c.body.toString(), authorization: c.authorization });
      return input.target === "oauth" ? oauth : accepted;
    });
    const f = attempt(); f.now = () => now; expect(await provider.send(f)).toEqual({ outcome: "accepted" });
    const fields = new URLSearchParams(calls[0].body), jwt = fields.get("assertion")!.split(".");
    expect(fields.get("grant_type")).toBe("urn:ietf:params:oauth:grant-type:jwt-bearer");
    expect(JSON.parse(Buffer.from(jwt[0], "base64url").toString())).toEqual({ alg: "RS256", typ: "JWT" });
    expect(JSON.parse(Buffer.from(jwt[1], "base64url").toString())).toEqual({ iss: fixtureFcmCredentials.clientEmail,
      scope: "https://www.googleapis.com/auth/firebase.messaging", aud: "https://oauth2.googleapis.com/token", iat: 0, exp: 3600 });
    expect(verify("RSA-SHA256", Buffer.from(`${jwt[0]}.${jwt[1]}`), fixtureFcmKey.publicKey, Buffer.from(jwt[2], "base64url"))).toBe(true);
    const body = JSON.parse(calls[1].body);
    expect(body.message.android).toMatchObject({ priority: "HIGH", ttl: "298s", restricted_package_name: mobileApp.expo.android.package,
      notification: { tag: `synchord:${f.event.eventId}`, channel_id: "synchord-events" } });
    expect(body.message.data).toEqual({ synchordVersion: "1", registrationId: f.registrationId, eventId: f.event.eventId, expiresAtUnixMs: "300000" });
    expect(body.message.notification).toEqual({ title: "Synchord", body: "A conversation needs approval." });
    expect(calls[1].authorization).toBe("fixture-access-token");
    for (const secret of [f.event.sessionId, f.event.requestId!, f.event.turnId!, fixtureFcmCredentials.clientEmail, "privateKey"]) expect(calls[1].body).not.toContain(secret);
    expect(await provider.send(f)).toEqual({ outcome: "accepted" }); expect(calls.map((c) => c.input.target)).toEqual(["oauth", "fcm", "fcm"]);
    provider.dispose(); await provider.send(f); expect(calls.at(-2)!.input.target).toBe("oauth");
  });
  it("writes the phone's language and keeps Google's delivery window to an hour", async () => {
    const bodies: string[] = [];
    const provider = new FcmProvider(fixtureFcmCredentials, async (input) => { if (input.target === "fcm") bodies.push(input.content().body.toString()); return input.target === "oauth" ? oauth : accepted; });
    const day = attempt(); day.event = { ...day.event, expiresAtUnixMs: 24 * 60 * 60 * 1000 }; day.locale = "zh-Hans";
    expect(await provider.send(day)).toEqual({ outcome: "accepted" });
    const sent = JSON.parse(bodies[0]);
    expect(sent.message.notification).toEqual({ title: "Synchord", body: "有一项操作等你批准。" });
    expect(sent.message.android.ttl).toBe("3600s"); expect(sent.message.data.expiresAtUnixMs).toBe(String(24 * 60 * 60 * 1000));
    for (const [locale, kind, words] of [["ja", "input", "Agent が回答を待っています。"], ["en", "turn_completed", "A conversation turn has finished."]] as const) {
      const other = attempt(); other.locale = locale; other.event = { ...other.event, kind, ...(kind === "turn_completed" ? { requestId: undefined } : {}) };
      if (kind === "turn_completed") delete (other.event as { requestId?: string }).requestId;
      await provider.send(other); expect(JSON.parse(bodies.at(-1)!).message.notification.body).toBe(words);
    }
    const unknown = attempt(); (unknown as { locale?: string }).locale = "fr";
    await expect(provider.send(unknown)).rejects.toThrow("authorization unavailable");
  });
  it("mints a new access token once when Google refuses a cached one", async () => {
    const calls: string[] = []; let refuse = 0;
    const provider = new FcmProvider(fixtureFcmCredentials, async (input) => {
      calls.push(input.target); if (input.target === "oauth") return oauth;
      return refuse-- > 0 ? { status: 401, body: {} } : accepted;
    });
    expect(await provider.send(attempt())).toEqual({ outcome: "accepted" });
    refuse = 1; expect(await provider.send(attempt())).toEqual({ outcome: "accepted" });
    expect(calls).toEqual(["oauth", "fcm", "fcm", "oauth", "fcm"]);
    refuse = 2; calls.length = 0; expect((await provider.send(attempt())).outcome).toBe("rejected");
    expect(calls).toEqual(["fcm", "oauth", "fcm"]);
  });
  it.each([
    [404, { error: { details: [{ "@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", errorCode: "UNREGISTERED" }] } }, "unregistered"],
    [404, { error: { message: "Sensitive missing project information" } }, "rejected"],
    [400, { error: { details: [{ "@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", errorCode: "INVALID_ARGUMENT" }] } }, "rejected"],
    [403, { error: { details: [{ "@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", errorCode: "SENDER_ID_MISMATCH" }] } }, "rejected"],
    [429, {}, "retry"], [503, {}, "retry"], [302, { location: "https://evil.example" }, "rejected"],
    [200, { name: "projects/other/messages/123" }, "retry"],
  ])("classifies status %i without exposing provider messages", async (status, body, outcome) => {
    const reply = { status, body } as GooglePushReply;
    const provider = new FcmProvider(fixtureFcmCredentials, async (input) => input.target === "oauth" ? oauth : reply);
    const value = await provider.send(attempt()); expect(value.outcome).toBe(outcome);
    if (status === 429) expect(value.minimumRetryMs).toBe(60000); expect(JSON.stringify(value)).not.toContain("Sensitive");
  });
  it("rechecks authority after OAuth, before FCM and after a provider response", async () => {
    let allowed = true; const calls: string[] = [], f = attempt(); f.guard = () => { if (!allowed) throw new Error("revoked"); };
    const provider = new FcmProvider(fixtureFcmCredentials, async (input) => { calls.push(input.target); allowed = false; return oauth; });
    await expect(provider.send(f)).rejects.toThrow("revoked"); expect(calls).toEqual(["oauth"]);
    allowed = true; const second = new FcmProvider(fixtureFcmCredentials, async (input) => { if (input.target === "oauth") return oauth; allowed = false; return accepted; });
    await expect(second.send(f)).rejects.toThrow("revoked");
  });
  it("expires network-delayed access, clears unauthorized tokens and refuses credential/response fallback", async () => {
    let now = 0, unauthorized = true; const calls: string[] = [];
    const provider = new FcmProvider(fixtureFcmCredentials, async (input) => {
      calls.push(input.target); return input.target === "oauth" ? oauth : unauthorized ? { status: 401, body: {} } : accepted;
    });
    const f = attempt(); f.now = () => now;
    expect((await provider.send(f)).outcome).toBe("rejected"); unauthorized = false;
    expect((await provider.send(f)).outcome).toBe("accepted"); expect(calls).toEqual(["oauth", "fcm", "oauth", "fcm"]);
    now = -1; await provider.send(f); expect(calls.at(-2)).toBe("oauth");
    const expired = new FcmProvider(fixtureFcmCredentials, async () => { now = 2000; return { ...oauth, body: { ...oauth.body, expires_in: 1 } }; });
    now = 0; await expect(expired.send(f)).rejects.toThrow("authorization unavailable");
    expect(() => new FcmProvider({ ...fixtureFcmCredentials, projectId: "../../private", privateKey: "sensitive-invalid-key" })).toThrow(/^Android push authorization unavailable$/);
    expect(() => new FcmProvider({ ...fixtureFcmCredentials, clientEmail: "sender@other.iam.gserviceaccount.com" })).toThrow();
    const malformed = new FcmProvider(fixtureFcmCredentials, async () => ({ ...oauth, body: { ...oauth.body, access_token: "unsafe\nheader" } }));
    await expect(malformed.send(attempt())).rejects.toThrow("authorization unavailable");
  });
});
