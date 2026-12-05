import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import type { Socket } from "node:net";

import type { PhoneBootstrap, PhoneConfiguration, PhoneNativePushEvent, PhoneRpcRequest, PhoneRpcResponse } from "../../../src/phoneContract";
import { PhoneAuthorization } from "./auth";
import { RELAY_ORIGIN, RPC_BODY, SECURITY_HEADERS, checkAuthority, errorResponse, jsonBody, jsonResponse, singleHeader, viaRelay } from "./http";
import { PhoneError, invalidRequest, requestPath, UUID } from "./policy";
import { manifestAsset, pageAsset, phoneAsset } from "./static";
import type { StoredPhoneDevice } from "./store";
import type { PhoneReadModel } from "./readModel";
import { rpcRequest } from "./rpc";
import { PhoneSockets } from "./sockets";

interface PhoneServerOptions {
  authorization: PhoneAuthorization;
  model: PhoneReadModel;
  now?: () => number;
  pushSubscribe?(deviceId: string, body: unknown): { subscribed: true };
  pushUnsubscribe?(deviceId: string): { subscribed: false };
  nativePushRegister?(deviceId: string, body: unknown): { subscribed: true };
  nativePushUnregister?(deviceId: string): { subscribed: false };
  nativePushEvent?(deviceId: string, eventId: string): PhoneNativePushEvent;
  rpc(deviceId: string, request: PhoneRpcRequest, guard: () => void): Promise<PhoneRpcResponse>;
  staticRoot: string;
  configuration(): PhoneConfiguration;
  active(): boolean;
  bootstrap(device: StoredPhoneDevice): PhoneBootstrap;
  changed(): void;
  failed(error: PhoneError): void;
  /** Whether the desktop's relay tunnel runs, so that the requests it carries are accepted (`RELAY_ORIGIN`). */
  relayActive?(): boolean;
  /** A paired phone's own key to the relay's room. */
  relayKey?(deviceId: string): Promise<{ key: string }>;
}

/** Loopback-only admission, bounded reads and authenticated event sockets. */
export class PhoneServer {
  private readonly sockets = new Set<Socket>();
  private readonly phoneSockets: PhoneSockets;
  private readonly calls = new Map<string, number>();
  private readonly server = createServer({ maxHeaderSize: 16 * 1024 }, (request, response) => {
    void this.handle(request, response);
  });

  constructor(private readonly options: PhoneServerOptions) {
    this.phoneSockets = new PhoneSockets({ ...options, origin: () => options.configuration().publicOrigin,
      relayActive: () => options.relayActive?.() ?? false, relayRequest: (request) => viaRelay(request, options.configuration(), options.relayActive?.() ?? false) });
    this.server.maxConnections = 128;
    this.server.headersTimeout = 10_000;
    this.server.requestTimeout = 15_000;
    this.server.keepAliveTimeout = 5_000;
    this.server.maxRequestsPerSocket = 100;
    this.server.on("connection", (socket) => {
      this.sockets.add(socket);
      socket.once("close", () => this.sockets.delete(socket));
    });
    this.server.on("checkContinue", (request, response) => void this.handle(request, response));
    this.server.on("upgrade", (request, socket, head) => {
      let error: PhoneError;
      try {
        checkAuthority(request, options.configuration(), true, this.relay());
        if (!options.active()) throw this.unavailable();
        if (requestPath(request.url) !== "/phone/api/v1/ws") throw this.notFound();
        this.phoneSockets.upgrade(request, socket, head);
        return;
      } catch (cause) {
        error = cause instanceof PhoneError ? cause : this.notFound();
      }
      if (error.code === "storage_unavailable") this.options.failed(error);
      const body = JSON.stringify({ error: { code: error.code, message: error.message,
        ...(error.retryAfterSeconds !== undefined ? { retryAfterSeconds: error.retryAfterSeconds } : {}) } });
      const headers = Object.entries(SECURITY_HEADERS).map(([name, value]) => `${name}: ${value}\r\n`).join("");
      socket.end(`HTTP/1.1 ${error.status} Rejected\r\n${headers}Connection: close\r\n${error.retryAfterSeconds !== undefined ? `Retry-After: ${error.retryAfterSeconds}\r\n` : ""}Content-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`);
    });
  }

  listen(port: number): Promise<void> {
    return new Promise((resolve, reject) => {
      const failed = (cause: NodeJS.ErrnoException) => {
        this.server.off("listening", started);
        reject(new PhoneError(503, "service_unavailable", cause.code === "EADDRINUSE"
          ? "The phone port is already in use. Choose another port on the desktop."
          : "The phone listener could not start. Check the desktop."));
      };
      const started = () => { this.server.off("error", failed); resolve(); };
      this.server.once("error", failed);
      this.server.once("listening", started);
      this.server.listen(port, "127.0.0.1");
    });
  }

  revoke(deviceId: string): void { this.phoneSockets.revoke(deviceId); }
  originChanged(): void { this.phoneSockets.reset(); }
  relayDown(): void { this.phoneSockets.relayDown(); }

  close(): Promise<void> {
    this.phoneSockets.close();
    return new Promise((resolve) => {
      this.server.close(() => resolve());
      for (const socket of this.sockets) {
        if (socket.writableEnded && !socket.writableFinished) socket.once("finish", () => socket.destroy());
        else socket.destroy();
      }
    });
  }

  private relay(): boolean { return this.options.relayActive?.() ?? false; }

  private unavailable(): PhoneError {
    return new PhoneError(503, "service_unavailable", "The phone gateway is not running.");
  }
  private notFound(): PhoneError { return new PhoneError(404, "not_found", "The phone resource was not found."); }
  private notImplemented(): PhoneError {
    return new PhoneError(501, "not_implemented", "This phone capability is not implemented yet.");
  }

  private async handle(request: IncomingMessage, response: ServerResponse): Promise<void> {
    try {
      if (!this.options.active()) throw this.unavailable();
      const mutation = !["GET", "HEAD"].includes(request.method ?? "");
      checkAuthority(request, this.options.configuration(), mutation, this.relay());
      const path = requestPath(request.url);
      if (path.startsWith("/phone/api/")) {
        await this.api(request, response, path);
        return;
      }
      if (!["GET", "HEAD"].includes(request.method ?? "")) throw this.notFound();
      if (Number(request.headers["content-length"] ?? 0) > 0 || request.headers["transfer-encoding"]) invalidRequest();
      if (path === "/" || path === "/phone") {
        response.writeHead(302, { ...SECURITY_HEADERS, Location: "/phone/", "Cache-Control": "no-cache" });
        response.end();
        return;
      }
      const head = request.method === "HEAD";
      const query = request.url?.includes("?") ? request.url.slice(request.url.indexOf("?")) : "";
      let asset;
      try {
        asset = path === "/phone/manifest.webmanifest" ? await manifestAsset(this.options.staticRoot, query, head)
          : path === "/phone/" ? await pageAsset(this.options.staticRoot, query, head)
          : await phoneAsset(this.options.staticRoot, path, head);
      } catch (error) {
        // A page the computer does not have, opened as a page (a link to a
        // file, say): back to the phone page. A Home Screen app has no Back,
        // and reopened it returns to the same address. Files stay missing.
        if (!(error instanceof PhoneError && error.status === 404 && navigation(request))) throw error;
        response.writeHead(302, { ...SECURITY_HEADERS, Location: "/phone/", "Cache-Control": "no-store" });
        response.end();
        return;
      }
      if (!this.options.active()) throw this.unavailable();
      response.writeHead(200, { ...SECURITY_HEADERS, ...asset.headers });
      response.end(asset.body);
    } catch (error) {
      if (error instanceof PhoneError && error.code === "storage_unavailable") this.options.failed(error);
      if (!response.headersSent && !response.destroyed) errorResponse(response, error);
      else response.destroy();
    }
  }

  private async api(request: IncomingMessage, response: ServerResponse, path: string): Promise<void> {
    const authorization = singleHeader(request, "authorization");
    const pair = path === "/phone/api/v1/pair" && request.method === "POST";
    if (!pair) this.options.authorization.authenticate(authorization);
    const hasBody = ["POST", "PUT"].includes(request.method ?? "");
    // Only an authenticated device's RPC may be large (a turn's images).
    const body = hasBody ? await jsonBody(request, response, !pair && path === "/phone/api/v1/rpc" ? RPC_BODY : undefined) : undefined;
    if (!hasBody && (Number(request.headers["content-length"] ?? 0) > 0 || request.headers["transfer-encoding"])) invalidRequest();
    // Body reads yield: revoke, disable and origin changes must win before any
    // resulting command or token is issued.
    if (!this.options.active()) throw this.unavailable();
    checkAuthority(request, this.options.configuration(), hasBody || request.method === "DELETE", this.relay());
    if (pair) {
      const result = this.options.authorization.pair(body);
      this.options.changed();
      jsonResponse(response, 201, result);
      return;
    }
    const device = this.options.authorization.authenticate(authorization);
    if (path === "/phone/api/v1/bootstrap" && request.method === "GET") {
      this.options.authorization.seen(device.id);
      const current = this.options.authorization.authenticate(authorization);
      this.options.changed();
      jsonResponse(response, 200, this.options.bootstrap(current));
      return;
    }
    if (path === "/phone/api/v1/rpc" && request.method === "POST") {
      const rpc = rpcRequest(body);
      const active = this.calls.get(device.id) ?? 0;
      if (active >= 8) throw new PhoneError(429, "rate_limited", "Too many pending phone requests.", 1);
      this.calls.set(device.id, active + 1);
      try {
        const guard = () => {
          if (!this.options.active()) throw this.unavailable();
          checkAuthority(request, this.options.configuration(), true, this.relay());
          this.options.authorization.authenticate(authorization);
        };
        const result = await this.options.rpc(device.id, rpc, guard);
        if (!this.options.active()) throw this.unavailable();
        checkAuthority(request, this.options.configuration(), true, this.relay());
        this.options.authorization.authenticate(authorization);
        jsonResponse(response, 200, result);
      } finally {
        const count = (this.calls.get(device.id) ?? 1) - 1;
        if (count) this.calls.set(device.id, count); else this.calls.delete(device.id);
      }
      return;
    }
    if (path === "/phone/api/v1/relay-key" && request.method === "POST") {
      if (!body || typeof body !== "object" || Array.isArray(body) || Object.keys(body).length) invalidRequest();
      if (!this.options.relayKey) throw new PhoneError(409, "relay_not_set_up", "This desktop has no relay.");
      const answer = await this.options.relayKey(device.id);
      // A revocation while the relay was told wins: no key goes to a phone no longer paired.
      if (!this.options.active()) throw this.unavailable();
      this.options.authorization.authenticate(authorization);
      jsonResponse(response, 200, answer);
      return;
    }
    if (path === "/phone/api/v1/ws-ticket" && request.method === "POST") {
      if (!body || typeof body !== "object" || Array.isArray(body) || Object.keys(body).length) invalidRequest();
      // A ticket is for the way it was asked for: through the relay, or at the public origin.
      jsonResponse(response, 201, this.phoneSockets.ticket(device, viaRelay(request, this.options.configuration(), this.relay()) ? RELAY_ORIGIN : undefined));
      return;
    }
    if (path === "/phone/api/v1/ws" && request.method === "GET") {
      throw new PhoneError(400, "invalid_request", "Use a WebSocket upgrade with a phone ticket.");
    }
    if (path === "/phone/api/v1/push-subscription" && ["PUT", "DELETE"].includes(request.method ?? "")) {
      if (request.method === "PUT" && this.options.pushSubscribe) {
        jsonResponse(response, 200, this.options.pushSubscribe(device.id, body)); return;
      }
      if (request.method === "DELETE" && this.options.pushUnsubscribe) {
        jsonResponse(response, 200, this.options.pushUnsubscribe(device.id)); return;
      }
      throw this.notImplemented();
    }
    if (path === "/phone/api/v1/native-push-registration" && ["PUT", "DELETE"].includes(request.method ?? "")) {
      if (request.method === "PUT" && this.options.nativePushRegister) {
        jsonResponse(response, 200, this.options.nativePushRegister(device.id, body)); return;
      }
      if (request.method === "DELETE" && this.options.nativePushUnregister) {
        jsonResponse(response, 200, this.options.nativePushUnregister(device.id)); return;
      }
      throw this.notImplemented();
    }
    const eventId = path.slice("/phone/api/v1/native-push-events/".length);
    if (request.method === "GET" && path.startsWith("/phone/api/v1/native-push-events/") && UUID.test(eventId)) {
      if (!this.options.nativePushEvent) throw this.notImplemented();
      jsonResponse(response, 200, this.options.nativePushEvent(device.id, eventId)); return;
    }
    throw this.notFound();
  }
}

/** A request for a page to show, not for a file a page loads. */
function navigation(request: IncomingMessage): boolean {
  const mode = request.headers["sec-fetch-mode"];
  if (typeof mode === "string") return mode === "navigate";
  return /\btext\/html\b/.test(String(request.headers.accept ?? ""));
}
