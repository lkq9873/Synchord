import { lookup } from "node:dns/promises";
import type { LookupAddress } from "node:dns";
import { request, type RequestOptions } from "node:https";
import { BlockList, isIP } from "node:net";

export type PushAttempt = { endpoint: string; body: Buffer; headers: Record<string, string>; signal: AbortSignal; expiresAt: number; now?: () => number; guard(): void };
export type PushResult = { status: number; retryAfter?: string };
export type PushSender = (attempt: PushAttempt) => Promise<PushResult>;
const blocked = new BlockList();
for (const [address, prefix] of [["0.0.0.0", 8], ["10.0.0.0", 8], ["100.64.0.0", 10], ["127.0.0.0", 8], ["169.254.0.0", 16],
  ["172.16.0.0", 12], ["192.0.0.0", 24], ["192.0.2.0", 24], ["192.88.99.0", 24], ["192.168.0.0", 16],
  ["198.18.0.0", 15], ["198.51.100.0", 24], ["203.0.113.0", 24], ["224.0.0.0", 4], ["240.0.0.0", 4]] as const) blocked.addSubnet(address, prefix, "ipv4");
// Accept globally routed IPv6 unicast only; reject mapped/transition/documentation ranges.
for (const [address, prefix] of [["2001::", 23], ["2001:db8::", 32], ["2002::", 16], ["3fff::", 20]] as const) blocked.addSubnet(address, prefix, "ipv6");
const globalV6 = new BlockList(); globalV6.addSubnet("2000::", 3, "ipv6");
export function publicAddress(address: string): boolean {
  const family = isIP(address);
  return family === 4 ? !blocked.check(address, "ipv4") : family === 6 && globalV6.check(address, "ipv6") && !blocked.check(address, "ipv6");
}
type PushResolver = (hostname: string, options: { all: true; verbatim: true }) => Promise<LookupAddress[]>;
export async function resolvePushAddress(resolve: PushResolver = lookup): Promise<LookupAddress> {
  const addresses = await resolve("web.push.apple.com", { all: true, verbatim: true });
  if (!addresses.length || addresses.some(({ address, family }) => !publicAddress(address) || family !== isIP(address))) throw new Error("Unsafe push resolution");
  return addresses.find((address) => address.family === 4) ?? addresses[0];
}
/** Resolves once per attempt, pins the socket to that public IP, retains TLS
 * SNI/hostname verification, uses HTTP/1.1, and never follows redirects. */
export const sendWebPush: PushSender = async (attempt) => {
  const endpoint = new URL(attempt.endpoint);
  if (endpoint.origin !== "https://web.push.apple.com" || endpoint.username || endpoint.password || endpoint.hash) throw new Error("Invalid push endpoint");
  const deadline = AbortSignal.timeout(15000), signal = AbortSignal.any([attempt.signal, deadline]);
  signal.throwIfAborted();
  const address = await new Promise<{ address: string; family: number }>((resolve, reject) => {
    const aborted = () => reject(new Error("Push attempt cancelled"));
    signal.addEventListener("abort", aborted, { once: true });
    void resolvePushAddress().then(resolve, reject).finally(() => signal.removeEventListener("abort", aborted));
  });
  signal.throwIfAborted(); attempt.guard();
  return new Promise((resolve, reject) => {
    // Node supports net connection options here, including autoSelectFamily;
    // the cached HTTPS declarations do not include that optional net field.
    const options: RequestOptions & { autoSelectFamily: boolean } = { hostname: "web.push.apple.com", servername: "web.push.apple.com", port: "443",
      path: endpoint.pathname + endpoint.search, method: "POST", agent: false, signal, rejectUnauthorized: true,
      family: address.family, autoSelectFamily: false, lookup: (_hostname, options, callback) => options.all
        ? callback(null, [address]) : callback(null, address.address, address.family),
      headers: { ...attempt.headers, TTL: String(Math.max(0, Math.min(Number(attempt.headers.TTL), Math.floor((attempt.expiresAt - (attempt.now?.() ?? Date.now())) / 1000)))), "Content-Length": String(attempt.body.length) } };
    const req = request(options, (res) => {
      const result = { status: res.statusCode ?? 0, ...(typeof res.headers["retry-after"] === "string" ? { retryAfter: res.headers["retry-after"] } : {}) };
      // No untrusted provider body or URL enters a log/status/error. Acceptance
      // is in the response headers; destroy the connection instead of buffering.
      res.destroy(); resolve(result);
    }); req.on("error", () => reject(new Error("Push transport unavailable"))); req.end(attempt.body);
  });
};
