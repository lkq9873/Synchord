import { EventEmitter } from "node:events";
import type { ChildProcess } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

import { AgentBrowser, browserArguments, findAgentBrowser, readPortFile } from "./agentBrowser";

const folders: string[] = [];
const servers: Server[] = [];
afterEach(async () => {
  for (const folder of folders.splice(0)) rmSync(folder, { recursive: true, force: true });
  await Promise.all(servers.splice(0).map((server) => new Promise((resolve) => server.close(() => resolve(undefined)))));
});

function profile(): string {
  const created = mkdtempSync(join(tmpdir(), "synchord-agent-browser-"));
  folders.push(created);
  return created;
}

/** A browser program that writes its port file a moment after it starts. */
function fakeBrowser(write: (profile: string) => void, options: { exitAtOnce?: boolean } = {}) {
  const launches: { program: string; args: string[]; child: ChildProcess }[] = [];
  const spawn = vi.fn((program: string, args: string[]) => {
    const child = Object.assign(new EventEmitter(), { pid: 4242, exitCode: null as number | null, signalCode: null, kill: vi.fn() }) as unknown as ChildProcess;
    launches.push({ program, args, child });
    const dir = args.find((arg) => arg.startsWith("--user-data-dir="))!.slice("--user-data-dir=".length);
    setTimeout(() => {
      if (options.exitAtOnce) {
        (child as unknown as { exitCode: number }).exitCode = 0;
        child.emit("exit", 0, null);
      } else write(dir);
    }, 20);
    return child;
  });
  return { spawn: spawn as never, launches };
}

/** `/json/version` as a running browser answers it. */
async function versionServer(browser: string, path: string, userAgent = "", options: { goesAfterFirst?: boolean } = {}): Promise<number> {
  const server = createServer((request, response) => {
    if (request.url !== "/json/version") { response.statusCode = 404; response.end(); return; }
    const port = (server.address() as AddressInfo).port;
    response.setHeader("Content-Type", "application/json");
    response.setHeader("Connection", "close");
    response.end(JSON.stringify({ Browser: browser, "User-Agent": userAgent, webSocketDebuggerUrl: `ws://127.0.0.1:${port}${path}` }));
    // A browser that closes when asked: it answers no more.
    if (options.goesAfterFirst) { server.close(); server.closeAllConnections(); }
  });
  servers.push(server);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  return (server.address() as AddressInfo).port;
}

describe("the desktop's browser for Agents", () => {
  it("is Edge on Windows, Chrome where there is no Edge, and whatever Chromium Linux has", () => {
    const env = { "ProgramFiles(x86)": "C:\\Program Files (x86)", ProgramFiles: "C:\\Program Files", LOCALAPPDATA: "C:\\Users\\me\\AppData\\Local" };
    const edge = "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";
    const chrome = "C:\\Users\\me\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe";
    expect(findAgentBrowser("win32", env, (path) => path === edge || path === chrome)).toBe(edge);
    expect(findAgentBrowser("win32", env, (path) => path === chrome)).toBe(chrome);
    expect(findAgentBrowser("win32", env, () => false)).toBeUndefined();
    expect(findAgentBrowser("linux", { PATH: "/usr/local/bin:/usr/bin" }, (path) => path === "/usr/bin/chromium")).toBe("/usr/bin/chromium");
    expect(findAgentBrowser("linux", { PATH: "/usr/bin" }, () => false)).toBeUndefined();
  });

  it("starts headless in its own profile unless its window is wanted", () => {
    const headless = browserArguments("/p", false);
    expect(headless).toContain("--user-data-dir=/p");
    expect(headless).toContain("--remote-debugging-port=0");
    expect(headless).toContain("--headless=new");
    expect(headless.at(-1)).toBe("about:blank");
    const shown = browserArguments("/p", true);
    expect(shown).not.toContain("--headless=new");
    expect(shown).toContain("--new-window");
  });

  it("reads only a whole, plausible port file", () => {
    const dir = profile();
    expect(readPortFile(dir, "linux")).toBeUndefined();
    writeFileSync(join(dir, "DevToolsActivePort"), "51349\n/devtools/browser/1c819f3b-312f-4caa-b527-f8e0bed6526c");
    expect(readPortFile(dir, "linux")).toEqual({ port: 51349, path: "/devtools/browser/1c819f3b-312f-4caa-b527-f8e0bed6526c" });
    for (const broken of ["0\n/devtools/browser/a", "70000\n/devtools/browser/a", "51349\n/json/version", "51349\n", "x\n/devtools/browser/a"]) {
      writeFileSync(join(dir, "DevToolsActivePort"), broken);
      expect(readPortFile(dir, "linux"), broken).toBeUndefined();
    }
  });

  it("starts once however many connections ask at the same time", async () => {
    const dir = profile();
    const fake = fakeBrowser((at) => writeFileSync(join(at, "DevToolsActivePort"), "40001\n/devtools/browser/abc-1"));
    const browser = new AgentBrowser({ executable: "/usr/bin/chromium", profile: dir, visible: () => false, platform: "linux", spawn: fake.spawn, terminate: vi.fn() });
    const [first, second] = await Promise.all([browser.ensure(), browser.ensure()]);
    expect(first).toEqual({ port: 40001, path: "/devtools/browser/abc-1" });
    expect(second).toEqual(first);
    expect(fake.launches).toHaveLength(1);
    expect(fake.launches[0].args).toContain("--headless=new");
  });

  it("says so when the program ends before it listens, or there is none", async () => {
    const fake = fakeBrowser(() => undefined, { exitAtOnce: true });
    const browser = new AgentBrowser({ executable: "/usr/bin/chromium", profile: profile(), visible: () => false, platform: "linux", spawn: fake.spawn, terminate: vi.fn() });
    await expect(browser.ensure()).rejects.toThrow("another program may be using its profile");
    const none = new AgentBrowser({ executable: undefined, profile: profile(), visible: () => false, platform: "linux" });
    expect(none.available).toBe(false);
    await expect(none.ensure()).rejects.toThrow("No Chrome or Edge was found");
  });

  it("gives up a start that never listens, ending the program", async () => {
    const terminate = vi.fn();
    const fake = fakeBrowser(() => undefined);
    const browser = new AgentBrowser({ executable: "/usr/bin/chromium", profile: profile(), visible: () => false, platform: "linux", spawn: fake.spawn, terminate, startTimeoutMs: 200 });
    await expect(browser.ensure()).rejects.toThrow("did not start in time");
    expect(terminate).toHaveBeenCalledWith(fake.launches[0].child);
  });

  it("closes a headless one when the service says it is idle, and keeps a window", async () => {
    const terminate = vi.fn();
    let visible = false;
    const fake = fakeBrowser((at) => writeFileSync(join(at, "DevToolsActivePort"), "1\n/devtools/browser/abc-2"));
    const browser = new AgentBrowser({ executable: "/usr/bin/chromium", profile: profile(), visible: () => visible, platform: "linux", spawn: fake.spawn, terminate });
    await browser.ensure();
    browser.release();
    // Nothing answers on port 1, so asking it to close fails and the program is ended.
    await vi.waitFor(() => expect(terminate).toHaveBeenCalledTimes(1));
    visible = true;
    await browser.ensure();
    expect(fake.launches[1].args).toContain("--new-window");
    browser.release();
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(terminate).toHaveBeenCalledTimes(1);
    await browser.close();
    expect(terminate).toHaveBeenCalledTimes(2);
  });

  // WSL's and Windows' services share the desktop's
  // browser; one going idle (or ending) left the other's task without it.
  it("stays while another service holds it, and goes once every service has let go or ended", async () => {
    const terminate = vi.fn();
    // It answers as headless, so a second ask finds it running.
    const port = await versionServer("HeadlessChrome/155.0.0.0", "/devtools/browser/abc-3");
    const fake = fakeBrowser((at) => writeFileSync(join(at, "DevToolsActivePort"), `${port}\n/devtools/browser/abc-3`));
    const browser = new AgentBrowser({ executable: "/usr/bin/chromium", profile: profile(), visible: () => false, platform: "linux", spawn: fake.spawn, terminate });
    const wsl = new AbortController();
    const windows = new AbortController();
    await browser.ensure(wsl.signal);
    await browser.ensure(windows.signal);
    browser.release(wsl.signal);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(terminate).not.toHaveBeenCalled();
    // Asked for again by the first, released by the second: still held.
    await browser.ensure(wsl.signal);
    browser.release(windows.signal);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(terminate).not.toHaveBeenCalled();
    expect(fake.launches).toHaveLength(1);
    // The holding service ends: nothing holds it.
    wsl.abort();
    await vi.waitFor(() => expect(terminate).toHaveBeenCalledTimes(1));
    await expect(browser.ensure(wsl.signal)).rejects.toThrow("has stopped");
    expect(fake.launches).toHaveLength(1);
  });

  it("goes once started when its only service let it go while it was starting", async () => {
    const terminate = vi.fn();
    const fake = fakeBrowser((at) => writeFileSync(join(at, "DevToolsActivePort"), "1\n/devtools/browser/abc-4"));
    const browser = new AgentBrowser({ executable: "/usr/bin/chromium", profile: profile(), visible: () => false, platform: "linux", spawn: fake.spawn, terminate });
    const service = new AbortController();
    const starting = browser.ensure(service.signal);
    browser.release(service.signal);
    await starting;
    await vi.waitFor(() => expect(terminate).toHaveBeenCalledTimes(1));
  });

  it("takes over one an earlier desktop left running in the mode wanted", async () => {
    const dir = profile();
    // As headless Edge 155 answered on 2026-10-10.
    const port = await versionServer("Edg/155.0.4283.45", "/devtools/browser/left-1",
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/155.0.0.0 Safari/537.36 Edg/155.0.0.0");
    writeFileSync(join(dir, "DevToolsActivePort"), `${port}\n/devtools/browser/left-1`);
    const fake = fakeBrowser(() => undefined);
    const browser = new AgentBrowser({ executable: "/usr/bin/chromium", profile: dir, visible: () => false, platform: "linux", spawn: fake.spawn, terminate: vi.fn() });
    expect(await browser.ensure()).toEqual({ port, path: "/devtools/browser/left-1" });
    expect(fake.launches).toHaveLength(0);
  });

  it("starts afresh rather than take over a window when headless is wanted", async () => {
    const dir = profile();
    const port = await versionServer("Edg/155.0.4283.45", "/devtools/browser/left-2",
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36 Edg/155.0.0.0", { goesAfterFirst: true });
    writeFileSync(join(dir, "DevToolsActivePort"), `${port}\n/devtools/browser/left-2`);
    const fake = fakeBrowser((at) => writeFileSync(join(at, "DevToolsActivePort"), "40003\n/devtools/browser/new-1"));
    const browser = new AgentBrowser({ executable: "/usr/bin/chromium", profile: dir, visible: () => false, platform: "linux", spawn: fake.spawn, terminate: vi.fn() });
    expect(await browser.ensure()).toEqual({ port: 40003, path: "/devtools/browser/new-1" });
    expect(fake.launches).toHaveLength(1);
  });
});
