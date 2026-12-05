import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import type { PhoneLocalStatus } from "../../../src/phoneContract";
import { phoneCommand } from "./commands";
import { PhoneGateway } from "./gateway";
import {
  findTailscale, inspectTailscale, readServe, serveThroughTailscale, tailscaleExec, tailscalePage,
  type TailscaleExec, type TailscaleRun,
} from "./tailscale";

const HOST = "my-pc.example-tailnet.ts.net";
const CONSENT = "https://login.tailscale.com/f/serve?node=nTEST123";
const running = { BackendState: "Running", Self: { DNSName: `${HOST}.`, CapMap: { https: null } }, CertDomains: [HOST] };
const ok = (value: unknown): TailscaleRun => ({ code: 0, stdout: `${JSON.stringify(value)}\n`, stderr: "" });
const served = (port: number, https = "443", backend = `http://127.0.0.1:${port}`) => ({
  TCP: { [https]: { HTTPS: true } },
  Web: { [`${HOST}:${https}`]: { Handlers: { "/": { Proxy: backend } } } },
});

/**
 * A Tailscale that answers like the real CLI (shapes read from 1.102.4 on
 * the user's Windows, values made up), keeps the serve configuration that a
 * `serve --bg` changes, and records every command it was given.
 */
function fakeTailscale(options: {
  status?: unknown; statusRun?: TailscaleRun; serve?: unknown;
  onServe?(args: readonly string[], output?: (text: string) => void, signal?: AbortSignal): Promise<TailscaleRun> | TailscaleRun;
} = {}) {
  const calls: string[] = [];
  const state = { serve: options.serve ?? {} };
  const exec: TailscaleExec = async (args, run) => {
    calls.push(args.join(" "));
    if (args.join(" ") === "status --json") return options.statusRun ?? ok(options.status ?? running);
    if (args.join(" ") === "serve status --json") return ok(state.serve);
    if (args[0] === "serve" && args[1] === "--bg") {
      if (options.onServe) return options.onServe(args, run?.output, run?.signal);
      const https = args[2].replace("--https=", "");
      const added = served(Number(args[3].split(":").at(-1)), https);
      const before = state.serve as { TCP?: object; Web?: object };
      state.serve = { ...before, TCP: { ...before.TCP, ...added.TCP }, Web: { ...before.Web, ...added.Web } };
      run?.output?.(`Available within your tailnet:\n\nhttps://${HOST}${https === "443" ? "" : `:${https}`}/\n|-- proxy ${args[3]}\n\nServe started and running in the background.\n`);
      return { code: 0, stdout: "", stderr: "" };
    }
    throw new Error(`unexpected command: ${args.join(" ")}`);
  };
  return { exec, calls, state };
}

describe("finding Tailscale's command", () => {
  it("prefers where the Windows installer puts it, then PATH", () => {
    const env = { ProgramFiles: "C:\\Program Files", PATH: "C:\\Tools;relative\\dir" };
    expect(findTailscale("win32", env, (path) => path === "C:\\Program Files\\Tailscale\\tailscale.exe")).toBe("C:\\Program Files\\Tailscale\\tailscale.exe");
    expect(findTailscale("win32", env, (path) => path === "C:\\Tools\\tailscale.exe")).toBe("C:\\Tools\\tailscale.exe");
    // A relative PATH entry is never searched.
    expect(findTailscale("win32", env, (path) => path.startsWith("relative"))).toBeUndefined();
    expect(findTailscale("linux", { PATH: "/opt/bin" }, (path) => path === "/usr/bin/tailscale")).toBe("/usr/bin/tailscale");
    expect(findTailscale("linux", { PATH: "/opt/bin" }, () => false)).toBeUndefined();
  });
});

describe("reading Tailscale, which changes nothing", () => {
  it("says it is not installed when there is no command", async () => {
    expect(await inspectTailscale(undefined, 8787)).toEqual({ state: "not_found", serveConfigured: null });
  });

  it("tells a service that does not answer, signed out and disconnected apart", async () => {
    const down = fakeTailscale({ statusRun: { code: 1, stdout: "", stderr: "failed to connect to local Tailscale service; is Tailscale running?\n" } });
    expect(await inspectTailscale(down.exec, 8787)).toEqual({ state: "not_running", serveConfigured: null, reason: "failed to connect to local Tailscale service; is Tailscale running?" });
    const out = fakeTailscale({ status: { BackendState: "NeedsLogin", AuthURL: "https://login.tailscale.com/a/abc123" } });
    expect(await inspectTailscale(out.exec, 8787)).toEqual({ state: "needs_login", serveConfigured: null, loginUrl: "https://login.tailscale.com/a/abc123" });
    // Only Tailscale's own pages become links.
    const elsewhere = fakeTailscale({ status: { BackendState: "NeedsLogin", AuthURL: "https://example.com/login" } });
    expect(await inspectTailscale(elsewhere.exec, 8787)).toEqual({ state: "needs_login", serveConfigured: null });
    const stopped = fakeTailscale({ status: { BackendState: "Stopped" } });
    expect(await inspectTailscale(stopped.exec, 8787)).toMatchObject({ state: "not_running", reason: "Tailscale is disconnected on this computer." });
    for (const fake of [down, out, elsewhere, stopped]) expect(fake.calls).toEqual(["status --json"]);
  });

  it("finds the phone page served over HTTPS, at its port, and whether Funnel puts it online", async () => {
    const at443 = fakeTailscale({ serve: served(8787) });
    expect(await inspectTailscale(at443.exec, 8787)).toEqual({ state: "running", serveConfigured: true, https: true, servedOrigin: `https://${HOST}`, funnel: false });
    expect(at443.calls).toEqual(["status --json", "serve status --json"]);
    const at8443 = fakeTailscale({ serve: { ...served(8787, "8443"), AllowFunnel: { [`${HOST}:8443`]: true } } });
    expect(await inspectTailscale(at8443.exec, 8787)).toMatchObject({ serveConfigured: true, servedOrigin: `https://${HOST}:8443`, funnel: true });
    const otherPort = fakeTailscale({ serve: served(3000) });
    expect(await inspectTailscale(otherPort.exec, 8787)).toEqual({ state: "running", serveConfigured: false, https: true });
    const nothing = fakeTailscale({ serve: null, status: { BackendState: "Running", Self: { DNSName: `${HOST}.` }, CertDomains: null } });
    expect(await inspectTailscale(nothing.exec, 8787)).toEqual({ state: "running", serveConfigured: false, https: false });
  });

  it("reads a terminal's foreground serve too, and what each port holds", () => {
    const reading = readServe({ TCP: { "10000": { TCPForward: "127.0.0.1:22" } }, Foreground: { session: served(8787, "8443") } }, 8787);
    expect(reading.origin).toBe(`https://${HOST}:8443`);
    expect([...reading.occupied].sort()).toEqual(["10000", "8443"]);
    // A plain-HTTP mapping is not the phone page's HTTPS address.
    expect(readServe({ TCP: { "80": { HTTP: true } }, Web: { [`${HOST}:80`]: { Handlers: { "/": { Proxy: "http://127.0.0.1:8787" } } } } }, 8787).origin).toBeUndefined();
  });

  it("offers only Tailscale's own https pages as links", () => {
    expect(tailscalePage(CONSENT)).toBe(CONSENT);
    expect(tailscalePage(`https://${HOST}/`)).toBeUndefined();
    expect(tailscalePage("http://login.tailscale.com/f/serve")).toBeUndefined();
    expect(tailscalePage("https://login.tailscale.com.evil.example/f")).toBeUndefined();
  });
});

describe("setting up on the user's click", () => {
  const allowed = (calls: string[]) => calls.every((call) => /^(status --json|serve status --json|serve --bg --https=(443|8443|10000) http:\/\/127\.0\.0\.1:\d+)$/.test(call));

  it("serves the gateway's port at 443 and reads back the address", async () => {
    const fake = fakeTailscale();
    const result = await serveThroughTailscale(fake.exec, 8787, { signal: new AbortController().signal, consent: () => { throw new Error("no consent asked"); } });
    expect(result).toEqual({ status: { state: "running", serveConfigured: true, https: true, servedOrigin: `https://${HOST}`, funnel: false } });
    expect(fake.calls).toEqual(["status --json", "serve status --json", "serve --bg --https=443 http://127.0.0.1:8787", "status --json", "serve status --json"]);
  });

  it("never takes a port something else is served on", async () => {
    const fake = fakeTailscale({ serve: served(3000) });
    const result = await serveThroughTailscale(fake.exec, 8787, { signal: new AbortController().signal, consent: () => undefined });
    expect(result.status.servedOrigin).toBe(`https://${HOST}:8443`);
    expect(fake.calls).toContain("serve --bg --https=8443 http://127.0.0.1:8787");
    expect(fake.state.serve).toHaveProperty(["Web", `${HOST}:443`, "Handlers", "/", "Proxy"], "http://127.0.0.1:3000");
    const full = fakeTailscale({ serve: { TCP: { "443": { HTTPS: true }, "8443": { HTTPS: true }, "10000": { TCPForward: "127.0.0.1:22" } } } });
    const refused = await serveThroughTailscale(full.exec, 8787, { signal: new AbortController().signal, consent: () => undefined });
    expect(refused.error).toMatch(/443, 8443, 10000/);
    expect(full.calls).toEqual(["status --json", "serve status --json"]);
  });

  it("runs nothing when the page is served already, or Tailscale is not ready", async () => {
    const already = fakeTailscale({ serve: served(8787) });
    expect((await serveThroughTailscale(already.exec, 8787, { signal: new AbortController().signal, consent: () => undefined })).status.servedOrigin).toBe(`https://${HOST}`);
    expect(already.calls).toEqual(["status --json", "serve status --json"]);
    const signedOut = fakeTailscale({ status: { BackendState: "NeedsLogin" } });
    expect((await serveThroughTailscale(signedOut.exec, 8787, { signal: new AbortController().signal, consent: () => undefined })).status.state).toBe("needs_login");
    expect(signedOut.calls).toEqual(["status --json"]);
    expect((await serveThroughTailscale(undefined, 8787, { signal: new AbortController().signal, consent: () => undefined })).status.state).toBe("not_found");
  });

  it("passes on Tailscale's page for turning HTTPS on, and goes on once it is on", async () => {
    const consents: string[] = [];
    const fake = fakeTailscale({
      onServe: async (args, output) => {
        output?.(`\nServe is not enabled on your tailnet.\nTo enable, visit:\n\n         ${CONSENT}\n\n`);
        output?.(`Success.\nAvailable within your tailnet:\n\nhttps://${HOST}/\n`);
        fake.state.serve = served(8787);
        return { code: 0, stdout: "", stderr: "" };
      },
    });
    const result = await serveThroughTailscale(fake.exec, 8787, { signal: new AbortController().signal, consent: (url) => consents.push(url) });
    expect(consents).toEqual([CONSENT]);
    expect(result.status.servedOrigin).toBe(`https://${HOST}`);
    expect(allowed(fake.calls)).toBe(true);
  });

  it("keeps the page when Tailscale asks for HTTPS and ends without serving", async () => {
    const fake = fakeTailscale({ onServe: (args, output) => {
      output?.(`\nServe is not enabled on your tailnet.\nTo enable, visit:\n\n         ${CONSENT}\n\n`);
      return { code: 0, stdout: `\nServe is not enabled on your tailnet.\nTo enable, visit:\n\n         ${CONSENT}\n\n`, stderr: "" };
    } });
    const result = await serveThroughTailscale(fake.exec, 8787, { signal: new AbortController().signal, consent: () => undefined });
    expect(result).toMatchObject({ error: "Serve is not enabled on your tailnet.", consentUrl: CONSENT, status: { serveConfigured: false } });
  });
});

describe("the CLI as a process", () => {
  // Node stands in for the CLI: no shell, its output streamed and kept.
  it("streams output and is stopped by its deadline or a cancel", async () => {
    const exec = tailscaleExec(process.execPath);
    const seen: string[] = [];
    expect(await exec(["-e", "console.log('{\"BackendState\":\"Running\"}')"], { output: (text) => seen.push(text) })).toEqual({ code: 0, stdout: "{\"BackendState\":\"Running\"}\n", stderr: "" });
    expect(seen.join("")).toContain("Running");
    const slow = await exec(["-e", "setTimeout(() => {}, 30000)"], { timeoutMs: 200 });
    expect(slow.code).not.toBe(0);
    const controller = new AbortController();
    const cancelled = exec(["-e", "console.log('waiting'); setTimeout(() => {}, 30000)"], { output: () => controller.abort() , signal: controller.signal });
    expect((await cancelled).code).not.toBe(0);
  }, 20_000);
});

describe("Settings, then Phone, through the gateway", () => {
  const folders: string[] = [];
  const gateways: PhoneGateway[] = [];
  afterEach(async () => {
    for (const gateway of gateways.splice(0)) await gateway.stop();
    for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true });
  });
  function gateway(exec: TailscaleExec | undefined) {
    const root = mkdtempSync(join(tmpdir(), "synchord-phone-tailscale-"));
    folders.push(root);
    const statuses: PhoneLocalStatus[] = [];
    const value = new PhoneGateway({
      directory: join(root, "phone"), staticRoot: join(root, "dist", "phone"),
      service: () => ({ connected: false, connectionId: null }), status: (status) => statuses.push(status),
      tailscale: () => exec,
    });
    gateways.push(value);
    return { gateway: value, statuses };
  }

  it("reads Tailscale on request and sets it up on a click: on, served, the address saved", async () => {
    const fake = fakeTailscale();
    const { gateway: phone, statuses } = gateway(fake.exec);
    expect(phone.getStatus().tailscale).toEqual({ state: "unknown", serveConfigured: null });
    expect((await phoneCommand(phone, "phoneCheckTailscale", {}) as PhoneLocalStatus).tailscale).toEqual({ state: "running", serveConfigured: false, https: true });
    // Setting up turns phone access on, so the gateway needs a free port.
    const free = createServer();
    await new Promise<void>((resolve) => free.listen(0, "127.0.0.1", resolve));
    const port = (free.address() as { port: number }).port;
    await new Promise<void>((resolve) => free.close(() => resolve()));
    await phone.configure({ port });
    const status = await phoneCommand(phone, "phoneSetUpTailscale", {}) as PhoneLocalStatus;
    expect(fake.calls).toContain(`serve --bg --https=443 http://127.0.0.1:${port}`);
    expect(status).toMatchObject({ enabled: true, listening: true, publicOrigin: `https://${HOST}`, pageUrl: `https://${HOST}/phone/` });
    expect(status.tailscale).toEqual({ state: "running", serveConfigured: true, https: true, servedOrigin: `https://${HOST}`, funnel: false });
    expect(statuses.some((each) => each.tailscale.setup?.running)).toBe(true);
    await expect(phoneCommand(phone, "phoneCheckTailscale", { extra: true })).rejects.toThrow();
  });

  it("shows Tailscale's HTTPS page while it waits, and stops waiting on Cancel", async () => {
    let waiting!: () => void;
    const fake = fakeTailscale({ onServe: (args, output, signal) => new Promise<TailscaleRun>((resolve) => {
      output?.(`\nServe is not enabled on your tailnet.\nTo enable, visit:\n\n         ${CONSENT}\n\n`);
      waiting();
      signal?.addEventListener("abort", () => resolve({ code: null, stdout: "", stderr: "" }));
    }) });
    const { gateway: phone, statuses } = gateway(fake.exec);
    const asked = new Promise<void>((resolve) => { waiting = resolve; });
    const setup = phone.setUpTailscale();
    await asked;
    expect(statuses.at(-1)?.tailscale.setup).toEqual({ running: true, consentUrl: CONSENT });
    await expect(phone.setUpTailscale()).rejects.toThrow(/already/);
    expect(phone.cancelTailscaleSetup()).toEqual({ cancelled: true });
    const status = await setup;
    expect(status.tailscale.setup).toEqual({ running: false, cancelled: true, consentUrl: CONSENT });
    expect(status).toMatchObject({ enabled: false, publicOrigin: null });
    expect(phone.cancelTailscaleSetup()).toEqual({ cancelled: false });
  });

  it("says what is missing when Tailscale is not on this computer", async () => {
    const { gateway: phone } = gateway(undefined);
    expect((await phone.setUpTailscale()).tailscale).toEqual({ state: "not_found", serveConfigured: null });
    expect((await phone.checkTailscale()).tailscale).toEqual({ state: "not_found", serveConfigured: null });
  });
});
