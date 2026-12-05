import { request } from "node:http";
import { expect } from "vitest";
import { ORIGIN } from "./testOperations";

/** Only tests map the pinned HTTPS endpoint to their owned loopback gateway. */
export function loopbackTransport(port: number): typeof fetch {
  return async (input, init = {}) => {
    const url = new URL(String(input));
    expect(url.origin).toBe(ORIGIN);
    const headers = Object.fromEntries(new Headers(init.headers).entries());
    return await new Promise<Response>((resolve, reject) => {
      const req = request({ host: "127.0.0.1", port, path: url.pathname, method: init.method ?? "GET", agent: false,
        headers: { ...headers, host: `127.0.0.1:${port}` } }, (res) => {
        const chunks: Buffer[] = [];
        res.on("data", (chunk) => chunks.push(chunk));
        res.on("error", reject);
        res.on("end", () => resolve(new Response(Buffer.concat(chunks).toString(), { status: res.statusCode })));
      });
      req.on("error", reject);
      req.end(init.body === undefined ? undefined : String(init.body));
    });
  };
}
