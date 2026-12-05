import type { IncomingMessage, ServerResponse } from "node:http";

import type { PhoneConfiguration, PhoneHttpError } from "../../../src/phoneContract";
import { PhoneError, invalidRequest } from "./policy";

export const BODY_LIMIT = 64 * 1024;
/**
 * An authenticated RPC may carry a turn's images (8 MiB at most, base64) and
 * takes the time a phone's uplink needs for them; everything else stays small.
 */
export const RPC_BODY = { limit: 12 * 1024 * 1024, deadlineMs: 120_000 };
export const SECURITY_HEADERS = {
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "no-referrer",
  "Content-Security-Policy": "default-src 'none'; script-src 'self'; style-src 'self'; style-src-elem 'self' 'unsafe-inline'; style-src-attr 'unsafe-inline'; connect-src 'self'; img-src 'self' blob: data:; font-src 'self'; worker-src 'self'; manifest-src 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'none'",
};

export function singleHeader(request: IncomingMessage, name: string): string | undefined {
  let count = 0;
  for (let i = 0; i < request.rawHeaders.length; i += 2) {
    if (request.rawHeaders[i].toLowerCase() === name) count += 1;
  }
  const value = request.headers[name];
  if (count > 1 || Array.isArray(value)) invalidRequest();
  return value;
}

/**
 * The origin the desktop's own relay tunnel (host/relay) gives the
 * requests it carries from a phone. No page can claim it, and a process on
 * this computer could already claim the public origin, so it adds no way in:
 * the device token still decides. Accepted only while the tunnel runs, and
 * only on the loopback address the tunnel calls.
 */
export const RELAY_ORIGIN = "synchord-relay://tunnel";

/** Whether this request is one the running relay tunnel carries. */
export function viaRelay(request: IncomingMessage, configuration: PhoneConfiguration, relay: boolean): boolean {
  return relay && singleHeader(request, "origin") === RELAY_ORIGIN
    && singleHeader(request, "host")?.toLowerCase() === `127.0.0.1:${configuration.port}`;
}

export function checkAuthority(request: IncomingMessage, configuration: PhoneConfiguration, mutation: boolean, relay = false): void {
  if (viaRelay(request, configuration, relay)) return;
  const host = singleHeader(request, "host")?.toLowerCase();
  const origin = singleHeader(request, "origin");
  const publicHost = configuration.publicOrigin ? new URL(configuration.publicOrigin).host : undefined;
  if (!host || (host !== publicHost && host !== `127.0.0.1:${configuration.port}`)
    || (origin !== undefined && origin !== configuration.publicOrigin)
    || (mutation && (!configuration.publicOrigin || origin !== configuration.publicOrigin))) {
    throw new PhoneError(403, "origin_not_allowed", "This origin is not allowed to use the phone gateway.");
  }
}

export function jsonResponse(response: ServerResponse, status: number, body: unknown): void {
  const json = JSON.stringify(body);
  response.writeHead(status, {
    ...SECURITY_HEADERS, "Content-Type": "application/json; charset=utf-8",
    "Cache-Control": "no-store", "Content-Length": String(Buffer.byteLength(json)),
  });
  response.end(json);
}

export function errorResponse(response: ServerResponse, cause: unknown): void {
  const error = cause instanceof PhoneError ? cause
    : new PhoneError(500, "storage_unavailable", "The phone gateway could not complete the request. Check the desktop.");
  const body: PhoneHttpError = { error: { code: error.code, message: error.message } };
  if (error.retryAfterSeconds !== undefined) {
    body.error.retryAfterSeconds = error.retryAfterSeconds;
    response.setHeader("Retry-After", String(error.retryAfterSeconds));
  }
  // Errors may reject before consuming a body. Close instead of retaining an
  // unauthenticated socket that can keep streaming arbitrary data.
  response.setHeader("Connection", "close");
  jsonResponse(response, error.status, body);
}

export async function jsonBody(request: IncomingMessage, response: ServerResponse,
  { limit, deadlineMs }: { limit: number; deadlineMs: number } = { limit: BODY_LIMIT, deadlineMs: 15_000 }): Promise<unknown> {
  const tooLarge = () => new PhoneError(413, "payload_too_large", `The phone request exceeds ${limit >= 1024 * 1024 ? `${limit / (1024 * 1024)} MiB` : `${limit / 1024} KiB`}.`);
  const type = singleHeader(request, "content-type");
  if (!/^application\/json(?:\s*;\s*charset=(?:utf-8|"utf-8"))?$/i.test(type ?? "")) {
    throw new PhoneError(415, "unsupported_media_type", "Use application/json for phone requests.");
  }
  const length = singleHeader(request, "content-length");
  if (length !== undefined && (!/^\d+$/.test(length) || Number(length) > limit)) throw tooLarge();
  if (request.headers.expect === "100-continue") response.writeContinue();
  const bytes = await new Promise<Buffer>((resolve, reject) => {
    const chunks: Buffer[] = [];
    let size = 0;
    const cleanup = () => {
      clearTimeout(timer);
      request.off("data", data);
      request.off("end", end);
      request.off("error", failed);
      request.off("aborted", aborted);
    };
    const failed = (cause: unknown) => { cleanup(); request.pause(); reject(cause); };
    const aborted = () => failed(new PhoneError(400, "invalid_request", "The phone request was interrupted."));
    const data = (chunk: Buffer) => {
      size += chunk.length;
      if (size > limit) failed(tooLarge());
      else chunks.push(chunk);
    };
    const end = () => { cleanup(); resolve(Buffer.concat(chunks)); };
    const timer = setTimeout(aborted, deadlineMs);
    timer.unref();
    request.on("data", data);
    request.once("end", end);
    request.once("error", failed);
    request.once("aborted", aborted);
  });
  try { return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes)); }
  catch { return invalidRequest(); }
}
