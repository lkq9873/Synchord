import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

import { afterAll, beforeAll, describe, expect, it } from "vitest";

import type { AgentdInitializeResponse } from "../../src/generated/AgentdInitializeResponse";
import { AgentdBridge, type AgentdSink } from "./agentdBridge";
import { agentdSpawnPlan } from "./agentdCommand";
import { spawnAgentdService } from "./serviceProcess";
import { parseAgentdVersion } from "./wslText";

/**
 * The Electron host against the real service.
 *
 * Everything else in this directory tests the host's logic against fakes, which
 * is where the framing and ownership rules belong. This one exists because the
 * migration's claim is specifically that *this* host can drive *that* unchanged
 * `agentd` -- the spawn path, the discovery prologue, the newline framing, the
 * shutdown handshake and the process cleanup, end to end, with no fake in the
 * middle.
 *
 * It runs on both hosts and exercises the one that is under it. On Linux the
 * service is native and found in the checkout. On Windows it is reached through
 * `wsl.exe`, so the Linux path has to be named: set `SYNCHORD_LIVE_AGENTD` to
 * it, and the test runs; leave it unset and the Windows half is skipped rather
 * than silently passing.
 *
 * Agent discovery can start vendor CLIs for metadata. Disable every vendor
 * executable explicitly and verify that discovery reports them unavailable.
 * Forward those overrides and the throwaway state directory through `WSLENV`
 * so this test cannot start an installed CLI or touch real sessions in WSL.
 */
const WINDOWS = process.platform === "win32";
const LINUX_SERVICE = resolve(import.meta.dirname, "../../../../target/release/agentd");
const SERVICE = WINDOWS ? process.env.SYNCHORD_LIVE_AGENTD : LINUX_SERVICE;
const available = Boolean(SERVICE) && (WINDOWS || existsSync(LINUX_SERVICE));
const VENDOR_PATH_VARIABLES = [
  "SYNCHORD_GROK_PATH",
  "SYNCHORD_MUSE_PATH",
  "SYNCHORD_CODEX_PATH",
  "SYNCHORD_CLAUDE_PATH",
  // Antigravity is its desktop server, not a CLI. Left out, this check found
  // the server the user had installed that afternoon, started it with their
  // sign-in to list the models, and failed 1.9.1's packaging on "no Agent is
  // available".
  "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
] as const;

/** Run a command on the Agent machine, whichever machine that is. */
function onAgentMachine(args: string[]): string {
  if (!WINDOWS) return execFileSync(SERVICE!, args, { encoding: "utf8" });
  return execFileSync("wsl.exe", ["--exec", SERVICE!, ...args], { encoding: "utf8", windowsHide: true });
}

function collectingSink(): AgentdSink & { notifications: unknown[]; errors: string[]; exits: unknown[] } {
  const sink = {
    notifications: [] as unknown[],
    errors: [] as string[],
    exits: [] as unknown[],
    request: () => true,
    notification: (event: unknown) => void sink.notifications.push(event),
    exit: (event: unknown) => void sink.exits.push(event),
    stderr: (line: string) => void sink.errors.push(line),
  };
  return sink;
}

/** Count this executable, including packaged names such as agentd-linux. */
function runningServices(): number {
  const text = WINDOWS
    ? execFileSync("wsl.exe", ["--exec", "ps", "-ww", "-eo", "args="], { encoding: "utf8", windowsHide: true })
    : execFileSync("ps", ["-ww", "-eo", "args="], { encoding: "utf8" });
  return text.split("\n").filter((line) => line.trim() === `${SERVICE} --stdio`).length;
}

function processAlive(pid: number | undefined): boolean {
  if (pid === undefined) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

describe.skipIf(!available)(`the Electron host against a real agentd (${WINDOWS ? "through WSL" : "native"})`, () => {
  let stateDir: string;
  const previous = { state: process.env.SYNCHORD_STATE_DIR, wslenv: process.env.WSLENV };
  const previousVendorPaths = new Map(VENDOR_PATH_VARIABLES.map((name) => [name, process.env[name]]));

  beforeAll(() => {
    // One writer per state directory, and never the user's. On Windows the
    // variable has to cross the `wsl.exe` boundary to reach `agentd` at all,
    // which is what `WSLENV` is for -- without it the service would quietly use
    // the real state root and this test would be writing into live sessions.
    if (WINDOWS) {
      stateDir = `/tmp/synchord-electron-live-${process.pid}-${Date.now()}`;
      const forwarded = new Set<string>(["SYNCHORD_STATE_DIR", ...VENDOR_PATH_VARIABLES]);
      // Replace existing entries for these variables, including any /p flags:
      // these values are already Linux paths and must cross WSL unchanged.
      const otherEntries = (previous.wslenv ?? "").split(":")
        .filter((entry) => entry && !forwarded.has(entry.split("/")[0]));
      process.env.WSLENV = [...otherEntries, ...forwarded].join(":");
    } else {
      stateDir = mkdtempSync(join(tmpdir(), "synchord-electron-live-"));
    }
    process.env.SYNCHORD_STATE_DIR = stateDir;
    for (const name of VENDOR_PATH_VARIABLES) process.env[name] = `${stateDir}/vendor-not-installed`;
  });

  afterAll(() => {
    if (previous.state === undefined) delete process.env.SYNCHORD_STATE_DIR;
    else process.env.SYNCHORD_STATE_DIR = previous.state;
    if (previous.wslenv === undefined) delete process.env.WSLENV;
    else process.env.WSLENV = previous.wslenv;
    for (const [name, value] of previousVendorPaths) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
    if (WINDOWS) {
      try {
        execFileSync("wsl.exe", ["--exec", "/bin/rm", "-rf", stateDir], { windowsHide: true });
      } catch {
        // A throwaway directory under /tmp is not worth failing a run over.
      }
    } else {
      rmSync(stateDir, { recursive: true, force: true });
    }
  });

  it("starts the service the way this host will, not some other way", () => {
    const plan = agentdSpawnPlan(process.platform, undefined, SERVICE!);
    expect(plan.program).toBe(WINDOWS ? "wsl.exe" : "/bin/sh");
    expect(plan.args).toContain(SERVICE);
  });

  it("reads the service's own version the way the probe does", () => {
    const parsed = parseAgentdVersion(onAgentMachine(["--version"]));
    expect(parsed?.version).toMatch(/^\d+\.\d+\.\d+$/);
    expect(parsed?.protocolVersion).toBeGreaterThanOrEqual(1);
  });

  it("connects, initializes and answers real requests over the same stdio protocol", async () => {
    const sink = collectingSink();
    const bridge = new AgentdBridge(spawnAgentdService);
    bridge.attach(sink);

    try {
      const initialized = (await bridge.connect(undefined, SERVICE!)) as AgentdInitializeResponse;
      expect(initialized.protocolVersion).toBeGreaterThanOrEqual(1);
      expect(initialized.capabilities.bidirectionalRpc).toBe(true);
      expect(initialized).not.toHaveProperty("maxLiveAgentSessions");
      // Exercise real discovery while proving the vendor overrides reached WSL.
      const agents = (await bridge.call("agent.list", {})) as { agents: { id: string; available: boolean }[] };
      expect(agents.agents.map((agent) => agent.id)).toContain("codex");
      expect(agents.agents.every((agent) => agent.available === false)).toBe(true);
      const durable = (await bridge.call("state.snapshot", {})) as { schemaVersion: number };
      expect(durable.schemaVersion).toBeGreaterThanOrEqual(1);
    } finally {
      await bridge.disconnect();
    }
    expect(bridge.connected).toBe(false);
    expect(sink.errors.join("\n")).toContain("agentd ready on stdio");
  }, 120_000);

  /**
   * Closing the host must not leave a service behind.
   *
   * This is the failure the previous host's `kill_on_drop` existed to prevent,
   * and the one a framework migration is most likely to reintroduce quietly: a
   * Synchord that exits while its `agentd` keeps running, holding the state
   * directory and any Agent it had started.
   *
   * On Windows the pid here is `wsl.exe`'s, and its death is not proof the
   * Linux side ended -- which is why the graceful shutdown and the stdin EOF
   * come first, and why the Linux half is checked separately.
   */
  it("leaves no service process behind after a graceful disconnect", async () => {
    let pid: number | undefined;
    const bridge = new AgentdBridge((distro, path) => {
      const service = spawnAgentdService(distro, path);
      pid = service.pid;
      return service;
    });
    bridge.attach(collectingSink());
    const before = runningServices();
    try {
      await bridge.connect(undefined, SERVICE!);
      expect(processAlive(pid)).toBe(true);
      expect(runningServices(), "the connection did not start a service").toBeGreaterThan(before);
    } finally {
      await bridge.disconnect();
    }
    for (let attempt = 0; attempt < 100 && processAlive(pid); attempt += 1) {
      await new Promise((settle) => setTimeout(settle, 50));
    }
    expect(processAlive(pid), "the service host outlived the desktop host").toBe(false);

    // The wrapper is gone; make sure the service it started is too.
    //
    // Counted back down to the baseline rather than to zero, because the
    // machine may legitimately be running the user's own Synchord, and polled
    // rather than sampled once, because exiting takes a moment. Matching the
    // exact command also excludes the process-listing command itself.
    let remaining = runningServices();
    for (let attempt = 0; attempt < 100 && remaining > before; attempt += 1) {
      await new Promise((settle) => setTimeout(settle, 50));
      remaining = runningServices();
    }
    expect(remaining, "the service is still running on the Agent machine").toBe(before);
  }, 120_000);

  it("refuses a path that is not a service, with a reason the workbench can show", async () => {
    const bridge = new AgentdBridge(spawnAgentdService);
    bridge.attach(collectingSink());
    let reason: string | undefined;
    try {
      await bridge.connect(undefined, "/nonexistent/synchord-agentd");
    } catch (error) {
      reason = (JSON.parse((error as Error).message) as { reason: string }).reason;
    }
    expect(reason).toBe("agentdMissing");
    expect(bridge.connected).toBe(false);
  }, 120_000);
});
