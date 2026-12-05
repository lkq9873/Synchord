import { lookup } from "node:dns/promises";
import { request, type RequestOptions } from "node:https";
import { isIP } from "node:net";
import { publicAddress } from "./pushTransport";
import { fcmProject } from "./fcmPolicy";

export type GooglePushRequest = {
  target: "oauth" | "fcm"; projectId: string; signal: AbortSignal; expiresAt: number; now(): number;
  guard(): void; content(): { body: Buffer; authorization?: string };
};
export type GooglePushReply = { status: number; body: unknown; retryAfter?: string };
export type GooglePushTransport = (input: GooglePushRequest) => Promise<GooglePushReply>;
const unavailable = () => new Error("Android push transport unavailable");

/** Two fixed Google hosts, checked/pinned public DNS, TLS verification, no
 * redirects, bounded bodies and a final ownership check before submission. */
export const sendGooglePush: GooglePushTransport = async (input) => {
  if (!fcmProject(input.projectId) || !["oauth", "fcm"].includes(input.target)) throw unavailable();
  const hostname = input.target === "oauth" ? "oauth2.googleapis.com" : "fcm.googleapis.com";
  const left = input.expiresAt - input.now();
  if (left <= 0 || !Number.isSafeInteger(left)) throw unavailable();
  const signal = AbortSignal.any([input.signal, AbortSignal.timeout(Math.min(15000, left))]);
  const check = () => { signal.throwIfAborted(); if (input.now() >= input.expiresAt) throw unavailable(); input.guard(); };
  check();
  let stop!: () => void;
  const cancelled = new Promise<never>((_resolve, reject) => {
    stop = () => reject(unavailable()); signal.addEventListener("abort", stop, { once: true });
  });
  let addresses;
  try { addresses = await Promise.race([lookup(hostname, { all: true, verbatim: true }), cancelled]); }
  catch { throw unavailable(); }
  finally { signal.removeEventListener("abort", stop); }
  if (!addresses.length || addresses.some((a) => ![4, 6].includes(a.family) || isIP(a.address) !== a.family || !publicAddress(a.address))) throw unavailable();
  const address = addresses.find((a) => a.family === 4) ?? addresses[0];
  check();
  // TTL and payload are made after DNS. No credential/body from a phone can
  // choose an endpoint or request header.
  const content = input.content();
  if (content.body.length > 16384 || (content.authorization !== undefined && !/^[\x21-\x7e]{1,8192}$/.test(content.authorization))) throw unavailable();
  check();
  return new Promise((resolve, reject) => {
    // Node accepts this net option; the cached HTTPS declarations omit it.
    const options: RequestOptions & { autoSelectFamily: boolean } = { hostname, servername: hostname, port: "443", method: "POST", agent: false, signal,
      path: input.target === "oauth" ? "/token" : `/v1/projects/${input.projectId}/messages:send`,
      rejectUnauthorized: true, family: address.family, autoSelectFamily: false,
      lookup: (_name, opts, done) => opts.all ? done(null, [address]) : done(null, address.address, address.family),
      headers: { "Content-Type": input.target === "oauth" ? "application/x-www-form-urlencoded" : "application/json",
        "Content-Length": String(content.body.length), ...(content.authorization ? { Authorization: `Bearer ${content.authorization}` } : {}) },
    };
    const req = request(options, (res) => {
      const retryAfter = res.headers["retry-after"];
      // Do not follow redirects, even on an apparently trusted provider.
      if (res.statusCode! >= 300 && res.statusCode! < 400) {
        res.destroy(); resolve({ status: res.statusCode!, body: null }); return;
      }
      const chunks: Buffer[] = []; let size = 0;
      const failed = () => reject(unavailable());
      res.on("error", failed); res.on("aborted", failed);
      res.on("data", (chunk: Buffer) => {
        size += chunk.length;
        if (size > 32768) { res.destroy(); failed(); return; }
        chunks.push(chunk);
      });
      res.on("end", () => {
        try {
          check(); const text = new TextDecoder("utf-8", { fatal: true }).decode(Buffer.concat(chunks));
          resolve({ status: res.statusCode!, body: text ? JSON.parse(text) : null,
            ...(typeof retryAfter === "string" && retryAfter.length <= 128 ? { retryAfter } : {}) });
        } catch { failed(); }
      });
    });
    req.on("error", () => reject(unavailable())); req.end(content.body);
  });
};
