import { spawn as spawnProcess, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { posix, win32 } from "node:path";
import type { AgentBrowserEndpoint } from "../../src/generated/AgentBrowserEndpoint";

/**
 * The browser the desktop starts for an Agent that drives one itself:
 * Antigravity's browser subagent, which the service connects through to it
 * (`agentd`'s `antigravity_server::browser`). Started only when the subagent
 * first connects, in a profile of its own that the person's browsers never
 * see; headless unless the person chose to see its window, in which case
 * they can watch it and sign in to a site for it (the profile keeps that).
 */
export interface AgentBrowserOptions {
  /** The browser program; none means this computer has none to offer. */
  executable: string | undefined;
  /** The profile kept for it, beside the desktop's own state. */
  profile: string;
  /** The person's switch: show its window, or run it headless. */
  visible(): boolean;
  platform?: NodeJS.Platform;
  spawn?: typeof spawnProcess;
  /** Ends the program and its children when asking it to close did not. */
  terminate?(child: ChildProcess): void;
  /** How long a start may take before it is given up. */
  startTimeoutMs?: number;
}

interface Running {
  endpoint: AgentBrowserEndpoint;
  visible: boolean;
  /** Absent for one an earlier desktop left running and this one took over. */
  child?: ChildProcess;
}

const PORT_FILE = "DevToolsActivePort";

export class AgentBrowser {
  private running?: Running;
  private starting?: Promise<AgentBrowserEndpoint>;
  private closing?: Promise<void>;
  /**
   * The services that asked for it and have not let it go, each by its
   * connection's life (`HostRequests`): with WSL's and Windows' at once, one
   * idle service's release must not close what the other is using.
   */
  private readonly holders = new Set<AbortSignal>();
  /** The lives already watched for their end, once each however often they ask. */
  private readonly watched = new WeakSet<AbortSignal>();
  private readonly platform: NodeJS.Platform;
  private readonly spawn: typeof spawnProcess;

  constructor(private readonly options: AgentBrowserOptions) {
    this.platform = options.platform ?? process.platform;
    this.spawn = options.spawn ?? spawnProcess;
  }

  get available(): boolean {
    return Boolean(this.options.executable);
  }

  /**
   * Its endpoint, starting it (or taking over one already running) first.
   * `holder`: the asking service's life, which holds it until that service
   * releases it or ends.
   */
  ensure(holder?: AbortSignal): Promise<AgentBrowserEndpoint> {
    if (holder?.aborted) return Promise.reject(new Error("The service that asked for Antigravity's browser has stopped."));
    if (holder) {
      this.holders.add(holder);
      if (!this.watched.has(holder)) {
        this.watched.add(holder);
        holder.addEventListener("abort", () => this.release(holder), { once: true });
      }
    }
    this.starting ??= this.start().finally(() => { this.starting = undefined; });
    return this.starting;
  }

  /**
   * A service says nothing of its own has used it for a while, or it ended:
   * once no service holds it, a headless one goes; a window stays for the
   * person, who may be signing in to something. Without a holder, every
   * hold goes (one service, as before).
   */
  release(holder?: AbortSignal): void {
    if (holder) this.holders.delete(holder); else this.holders.clear();
    if (this.holders.size > 0) return;
    if (this.running && !this.running.visible) void this.close();
    // Released while it was starting: once started, it goes unless asked for again.
    else if (this.starting) void this.starting.then(() => { if (this.holders.size === 0) this.release(); }, () => undefined);
  }

  /** Closes it: the switch changed, or the desktop is quitting. */
  close(): Promise<void> {
    const running = this.running;
    this.running = undefined;
    if (!running) return this.closing ?? Promise.resolve();
    const closing = (async () => {
      const closed = await closeByDevTools(running.endpoint);
      const child = running.child;
      if (child && child.exitCode === null && child.signalCode === null) {
        if (!closed || !(await exited(child, 3000))) this.terminate(child);
      }
    })().finally(() => { if (this.closing === closing) this.closing = undefined; });
    this.closing = closing;
    return closing;
  }

  private async start(): Promise<AgentBrowserEndpoint> {
    await this.closing;
    const visible = this.options.visible();
    const running = this.running;
    if (running && running.visible === visible && await answers(running.endpoint)) return running.endpoint;
    if (running) await this.close();
    const executable = this.options.executable;
    if (!executable) throw new Error("No Chrome or Edge was found on this computer for Antigravity's browser.");
    mkdirSync(this.options.profile, { recursive: true });
    // A browser an earlier desktop left running holds the profile: take it
    // over when it is in the mode wanted, or close it to start afresh.
    const left = readPortFile(this.options.profile, this.platform);
    if (left) {
      const mode = await headless(left);
      if (mode === !visible) {
        this.running = { endpoint: left, visible };
        return left;
      }
      if (mode !== undefined) {
        await closeByDevTools(left);
        // Until it lets go of the profile, a new start would only hand its
        // arguments to it and end.
        const deadline = Date.now() + 5000;
        while (Date.now() < deadline && await answers(left)) await new Promise((resolve) => setTimeout(resolve, 200));
      }
    }
    rmSync(this.portFile(), { force: true });
    const child = this.spawn(executable, browserArguments(this.options.profile, visible), {
      stdio: "ignore",
      windowsHide: !visible,
      detached: this.platform !== "win32",
    });
    child.on("error", () => undefined);
    const endpoint = await this.awaitPortFile(child);
    const started: Running = { endpoint, visible, child };
    this.running = started;
    child.once("exit", () => { if (this.running === started) this.running = undefined; });
    return endpoint;
  }

  private portFile(): string {
    return (this.platform === "win32" ? win32 : posix).join(this.options.profile, PORT_FILE);
  }

  /** Chrome writes its port once it listens; a program that ends first failed. */
  private async awaitPortFile(child: ChildProcess): Promise<AgentBrowserEndpoint> {
    const deadline = Date.now() + (this.options.startTimeoutMs ?? 20_000);
    while (Date.now() < deadline) {
      const endpoint = readPortFile(this.options.profile, this.platform);
      if (endpoint) return endpoint;
      if (child.exitCode !== null || child.signalCode !== null) {
        throw new Error("Antigravity's browser ended as it started; another program may be using its profile.");
      }
      await new Promise((resolve) => setTimeout(resolve, 150));
    }
    this.terminate(child);
    throw new Error("Antigravity's browser did not start in time.");
  }

  private terminate(child: ChildProcess): void {
    if (this.options.terminate) return this.options.terminate(child);
    if (child.pid === undefined) return;
    try {
      if (this.platform === "win32") {
        // Its renderers and helpers go with it.
        this.spawn("taskkill.exe", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore", windowsHide: true }).on("error", () => undefined);
      } else {
        process.kill(-child.pid, "SIGKILL");
      }
    } catch {
      child.kill("SIGKILL");
    }
  }
}

/** Its own profile and DevTools on the loopback; nothing of the person's. */
export function browserArguments(profile: string, visible: boolean): string[] {
  return [
    `--user-data-dir=${profile}`,
    "--remote-debugging-port=0",
    "--remote-debugging-address=127.0.0.1",
    "--no-first-run",
    "--no-default-browser-check",
    "--disk-cache-size=104857600",
    ...(visible ? ["--new-window"] : ["--headless=new"]),
    "about:blank",
  ];
}

/** The browser program for Agents on this computer: Edge, which every
 * Windows has, before Chrome; on Linux whichever Chromium is on the path. */
export function findAgentBrowser(platform: NodeJS.Platform, env: NodeJS.ProcessEnv, exists: (path: string) => boolean = existsSync): string | undefined {
  const candidates: string[] = [];
  if (platform === "win32") {
    const under = (root: string | undefined, ...parts: string[]) => { if (root) candidates.push(win32.join(root, ...parts)); };
    for (const root of [env["ProgramFiles(x86)"], env.ProgramFiles]) under(root, "Microsoft", "Edge", "Application", "msedge.exe");
    for (const root of [env.ProgramFiles, env["ProgramFiles(x86)"], env.LOCALAPPDATA]) under(root, "Google", "Chrome", "Application", "chrome.exe");
  } else if (platform === "darwin") {
    candidates.push("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge");
  } else {
    const directories = (env.PATH ?? "").split(":").filter(Boolean);
    for (const name of ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge", "microsoft-edge-stable"]) {
      for (const directory of directories) candidates.push(posix.join(directory, name));
    }
  }
  return candidates.find((candidate) => exists(candidate));
}

/** The port and path Chrome wrote, if they are whole and plausible. */
export function readPortFile(profile: string, platform: NodeJS.Platform = process.platform): AgentBrowserEndpoint | undefined {
  try {
    const [rawPort, path] = readFileSync((platform === "win32" ? win32 : posix).join(profile, PORT_FILE), "utf8").split("\n").map((line) => line.trim());
    const port = Number(rawPort);
    if (!Number.isInteger(port) || port <= 0 || port > 65535) return undefined;
    if (!path || !/^\/devtools\/browser\/[A-Za-z0-9-]+$/.test(path) || path.length > 200) return undefined;
    return { port, path };
  } catch {
    return undefined;
  }
}

/** Whether that browser answers on its port, and whether it is headless;
 * `undefined` when nothing answers there as that browser. */
async function headless(endpoint: AgentBrowserEndpoint): Promise<boolean | undefined> {
  try {
    const response = await fetch(`http://127.0.0.1:${endpoint.port}/json/version`, { signal: AbortSignal.timeout(1500) });
    if (!response.ok) return undefined;
    const version = await response.json() as { Browser?: unknown; "User-Agent"?: unknown; webSocketDebuggerUrl?: unknown };
    if (typeof version.webSocketDebuggerUrl !== "string" || !version.webSocketDebuggerUrl.endsWith(endpoint.path)) return undefined;
    // Headless Edge 155 names itself "Edg/155…" and says it in its user agent.
    const agent = typeof version["User-Agent"] === "string" ? version["User-Agent"] : "";
    return (typeof version.Browser === "string" && version.Browser.startsWith("Headless")) || agent.includes("HeadlessChrome");
  } catch {
    return undefined;
  }
}

async function answers(endpoint: AgentBrowserEndpoint): Promise<boolean> {
  return (await headless(endpoint)) !== undefined;
}

/** Asks the browser itself to close, as its own menu would. */
function closeByDevTools(endpoint: AgentBrowserEndpoint): Promise<boolean> {
  return new Promise((resolve) => {
    let settled = false;
    const done = (closed: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(closed);
    };
    let socket: WebSocket;
    try {
      socket = new WebSocket(`ws://127.0.0.1:${endpoint.port}${endpoint.path}`);
    } catch {
      resolve(false);
      return;
    }
    const timer = setTimeout(() => { try { socket.close(); } catch { /* already gone */ } done(false); }, 3000);
    socket.onopen = () => socket.send(JSON.stringify({ id: 1, method: "Browser.close" }));
    socket.onmessage = () => done(true);
    socket.onclose = () => done(true);
    socket.onerror = () => done(false);
  });
}

function exited(child: ChildProcess, ms: number): Promise<boolean> {
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve(true);
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    child.once("exit", () => { clearTimeout(timer); resolve(true); });
  });
}
