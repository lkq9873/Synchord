import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { posix, win32 } from "node:path";

import type { PhoneTailscale } from "../../../src/phoneContract";

/**
 * Tailscale, as Settings, then Phone reads and uses it.
 *
 * Reading is `tailscale status --json` and `tailscale serve status --json`,
 * which change nothing. The one change is a single `tailscale serve --bg`
 * that serves the phone gateway's loopback port at an HTTPS port of this
 * computer's tailnet name, run only when the user clicks Set up, and only on
 * a port nothing is served on yet: Serve replaces a mapping without asking,
 * so an occupied port is never used. Never `up`, `login`, `funnel`, `reset`
 * or `cert`.
 */

export interface TailscaleRun { code: number | null; stdout: string; stderr: string }
export type TailscaleExec = (args: readonly string[], options?: {
  timeoutMs?: number; signal?: AbortSignal; output?(text: string): void;
}) => Promise<TailscaleRun>;

const READ_TIMEOUT_MS = 10_000;
/** Long enough to turn HTTPS on in the browser while `serve` waits for it. */
export const SETUP_TIMEOUT_MS = 10 * 60_000;
const OUTPUT_LIMIT = 256 * 1024;
/** HTTPS ports tried in turn; the first nothing is served on is used. */
const HTTPS_PORTS = ["443", "8443", "10000"];

/**
 * The CLI the Windows installer puts in Program Files, else the first on
 * PATH; on Linux, the packages' and then PATH's.
 */
export function findTailscale(
  platform: NodeJS.Platform = process.platform,
  env: NodeJS.ProcessEnv = process.env,
  exists: (path: string) => boolean = existsSync,
): string | undefined {
  const windows = platform === "win32";
  const path = windows ? win32 : posix;
  const name = windows ? "tailscale.exe" : "tailscale";
  const installed = windows
    ? [env.ProgramFiles, env.ProgramW6432].filter((root): root is string => !!root).map((root) => path.join(root, "Tailscale", name))
    : ["/usr/bin/tailscale", "/usr/local/bin/tailscale"];
  const onPath = (env.PATH ?? env.Path ?? "").split(windows ? ";" : ":").filter((dir) => path.isAbsolute(dir)).map((dir) => path.join(dir, name));
  return [...installed, ...onPath].find((candidate) => exists(candidate));
}

/** Runs the CLI with no shell and no window; its output is kept bounded. */
export function tailscaleExec(cli: string): TailscaleExec {
  return (args, options = {}) => new Promise((resolve, reject) => {
    if (options.signal?.aborted) return reject(new Error("Cancelled."));
    const child = spawn(cli, [...args], { windowsHide: true, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    const stop = () => child.kill();
    const timer = setTimeout(stop, options.timeoutMs ?? READ_TIMEOUT_MS);
    options.signal?.addEventListener("abort", stop, { once: true });
    const settle = () => { clearTimeout(timer); options.signal?.removeEventListener("abort", stop); };
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (text: string) => { if (stdout.length < OUTPUT_LIMIT) stdout += text; options.output?.(text); });
    child.stderr.on("data", (text: string) => { if (stderr.length < OUTPUT_LIMIT) stderr += text; options.output?.(text); });
    child.on("error", (error) => { settle(); reject(error); });
    child.on("close", (code) => { settle(); resolve({ code, stdout, stderr }); });
  });
}

interface TailscaleStatus {
  BackendState?: string;
  AuthURL?: string;
  Self?: { DNSName?: string; CapMap?: Record<string, unknown> | null } | null;
  CertDomains?: string[] | null;
}
interface ServeConfig {
  TCP?: Record<string, { HTTPS?: boolean; HTTP?: boolean; TCPForward?: string } | null> | null;
  Web?: Record<string, { Handlers?: Record<string, { Proxy?: string } | null> | null } | null> | null;
  AllowFunnel?: Record<string, boolean> | null;
  Foreground?: Record<string, ServeConfig | null> | null;
}

function json(text: string): unknown {
  try { return JSON.parse(text); } catch { return undefined; }
}

/** One line of what the CLI said, for a person to read. */
function said(run: TailscaleRun): string | undefined {
  const line = `${run.stderr}\n${run.stdout}`.split(/\r?\n/).map((text) => text.trim()).find(Boolean);
  return line ? line.slice(0, 300) : undefined;
}

/** A page of Tailscale's own that a click may open; nothing else is offered as a link. */
export function tailscalePage(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 2048) return undefined;
  try {
    const url = new URL(value);
    return url.protocol === "https:" && (url.hostname === "tailscale.com" || url.hostname.endsWith(".tailscale.com")) && !url.username && !url.password ? url.href : undefined;
  } catch { return undefined; }
}

function proxiesTo(proxy: unknown, port: number): boolean {
  if (typeof proxy !== "string") return false;
  try {
    const url = new URL(proxy);
    return url.protocol === "http:" && (url.hostname === "127.0.0.1" || url.hostname === "localhost")
      && Number(url.port) === port && (url.pathname === "/" || url.pathname === "");
  } catch { return false; }
}

interface ServeReading { origin?: string; funnel: boolean; occupied: Set<string> }

/** Where the gateway's port is served over HTTPS, and which ports serve something. */
export function readServe(config: ServeConfig | null, port: number): ServeReading {
  const reading: ServeReading = { funnel: false, occupied: new Set() };
  for (const each of [config, ...Object.values(config?.Foreground ?? {})]) {
    for (const tcp of Object.keys(each?.TCP ?? {})) reading.occupied.add(tcp);
    for (const [hostPort, web] of Object.entries(each?.Web ?? {})) {
      const at = hostPort.lastIndexOf(":");
      const host = hostPort.slice(0, at);
      const https = hostPort.slice(at + 1);
      reading.occupied.add(https);
      if (reading.origin || !each?.TCP?.[https]?.HTTPS || !proxiesTo(web?.Handlers?.["/"]?.Proxy, port)) continue;
      reading.origin = `https://${host}${https === "443" ? "" : `:${https}`}`;
      reading.funnel = each?.AllowFunnel?.[hostPort] === true;
    }
  }
  return reading;
}

interface Reading { status: PhoneTailscale; occupied?: Set<string> }

async function read(exec: TailscaleExec | undefined, port: number): Promise<Reading> {
  if (!exec) return { status: { state: "not_found", serveConfigured: null } };
  let run: TailscaleRun;
  try { run = await exec(["status", "--json"], { timeoutMs: READ_TIMEOUT_MS }); } catch {
    return { status: { state: "unknown", serveConfigured: null, reason: "Tailscale's command could not be started." } };
  }
  const status = json(run.stdout) as TailscaleStatus | undefined;
  if (run.code !== 0 || !status || typeof status !== "object") {
    return { status: { state: "not_running", serveConfigured: null, reason: said(run) ?? "Tailscale's service does not answer." } };
  }
  const backend = status.BackendState;
  if (backend === "NeedsLogin" || backend === "NeedsMachineAuth") {
    const loginUrl = tailscalePage(status.AuthURL);
    return { status: { state: "needs_login", serveConfigured: null, ...(loginUrl ? { loginUrl } : {}),
      ...(backend === "NeedsMachineAuth" ? { reason: "This computer waits for the tailnet admin's approval." } : {}) } };
  }
  if (backend !== "Running") {
    return { status: { state: "not_running", serveConfigured: null,
      reason: backend === "Stopped" ? "Tailscale is disconnected on this computer." : `Tailscale is ${String(backend ?? "starting")}.` } };
  }
  const https = (status.CertDomains?.length ?? 0) > 0 || Object.hasOwn(status.Self?.CapMap ?? {}, "https");
  let serve: TailscaleRun;
  try { serve = await exec(["serve", "status", "--json"], { timeoutMs: READ_TIMEOUT_MS }); } catch {
    return { status: { state: "running", serveConfigured: null, https, reason: "Tailscale's command could not be started." } };
  }
  const config = json(serve.stdout);
  if (serve.code !== 0 || config === undefined || typeof config !== "object") {
    return { status: { state: "running", serveConfigured: null, https, reason: said(serve) ?? "Tailscale did not say what it serves." } };
  }
  const reading = readServe(config as ServeConfig | null, port);
  return {
    status: { state: "running", serveConfigured: !!reading.origin, https,
      ...(reading.origin ? { servedOrigin: reading.origin, funnel: reading.funnel } : {}) },
    occupied: reading.occupied,
  };
}

/** Read-only: whether Tailscale is here, signed in, and serving the gateway's port. */
export async function inspectTailscale(exec: TailscaleExec | undefined, port: number): Promise<PhoneTailscale> {
  return (await read(exec, port)).status;
}

export interface TailscaleSetupResult {
  status: PhoneTailscale;
  /** Set when the setup ended without the port served. */
  error?: string;
  consentUrl?: string;
}

/**
 * The user's click: serve the gateway's port at the first free HTTPS port,
 * passing on the page where Tailscale asks to turn HTTPS on, then read back
 * what it serves. `serve` can end without serving -- it may print that page
 * and exit 0 -- so only the reading after it counts.
 */
export async function serveThroughTailscale(exec: TailscaleExec | undefined, port: number, options: {
  signal: AbortSignal; consent(url: string): void;
}): Promise<TailscaleSetupResult> {
  const before = await read(exec, port);
  if (before.status.state !== "running" || before.status.servedOrigin) return { status: before.status };
  if (!before.occupied) return { status: before.status, error: before.status.reason ?? "Tailscale did not say what it serves." };
  const https = HTTPS_PORTS.find((candidate) => !before.occupied!.has(candidate));
  if (!https) {
    return { status: before.status, error: `Tailscale already serves other things on ports ${HTTPS_PORTS.join(", ")}; serve the phone page on another one with the commands below.` };
  }
  let consentUrl: string | undefined;
  let printed = "";
  let run: TailscaleRun | undefined;
  let failure: string | undefined;
  try {
    run = await exec!(["serve", "--bg", `--https=${https}`, `http://127.0.0.1:${port}`], {
      timeoutMs: SETUP_TIMEOUT_MS, signal: options.signal,
      output: (text) => {
        if (consentUrl || printed.length > OUTPUT_LIMIT) return;
        printed += text;
        const page = printed.match(/https:\/\/[^\s"'<>]+/g)?.map(tailscalePage).find(Boolean);
        if (page) { consentUrl = page; options.consent(page); }
      },
    });
  } catch {
    failure = "Tailscale's command could not be started.";
  }
  const after = await read(exec, port);
  if (after.status.servedOrigin) return { status: after.status };
  return {
    status: after.status,
    error: options.signal.aborted ? "Cancelled." : failure ?? (run && said(run)) ?? "Tailscale did not serve the phone page.",
    ...(consentUrl ? { consentUrl } : {}),
  };
}
