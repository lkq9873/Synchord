import { existsSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { AgentdBridge } from "./agentdBridge";
import { setWindowsService } from "./agentdCommand";
import { spawnAgentdService } from "./serviceProcess";
import { resolveWindowsService } from "./serviceSelection";
import { probeHost } from "./wslProbe";

/**
 * The packaged Windows service through the host that runs it: probed and started directly, without WSL, in a
 * Windows home and state folder of its own, and gone once disconnected.
 * Every Agent is pointed at a path that is not there, so nothing of the
 * person's starts: not their CLIs, not their Antigravity server.
 */
const service = process.env.SYNCHORD_LIVE_WINDOWS_AGENTD;
const enabled = process.platform === "win32" && Boolean(service);
const VENDOR_PATH_VARIABLES = ["SYNCHORD_GROK_PATH", "SYNCHORD_MUSE_PATH", "SYNCHORD_CODEX_PATH", "SYNCHORD_CLAUDE_PATH", "SYNCHORD_ANTIGRAVITY_SERVER_PATH"] as const;

function alive(pid: number | undefined): boolean {
  if (pid === undefined) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

describe.skipIf(!enabled)("the packaged Windows service through the Windows host", () => {
  const previous = Object.fromEntries(VENDOR_PATH_VARIABLES.map((name) => [name, process.env[name]]));
  let root: string;

  beforeAll(() => {
    root = mkdtempSync(join(tmpdir(), "synchord-windows-service-"));
    for (const name of VENDOR_PATH_VARIABLES) process.env[name] = join(root, "absent", `${name}.exe`);
    setWindowsService({ stateDir: join(root, "home", "AppData", "Local", "Synchord", "state"), home: join(root, "home") });
  });

  afterAll(() => {
    setWindowsService(undefined);
    for (const name of VENDOR_PATH_VARIABLES) {
      if (previous[name] === undefined) delete process.env[name];
      else process.env[name] = previous[name];
    }
    rmSync(root, { recursive: true, force: true });
  });

  it("probes and starts the carried executable, keeps its state where it was told, and leaves nothing running", async () => {
    const embedded = { available: true, path: service!, desktopVersion: "0.1.0" };
    const path = await resolveWindowsService("win32", embedded);
    const status = await probeHost({ agentdPath: "@bundled" }, embedded, { environment: "windows", service: embedded });
    expect(status).toMatchObject({ hostKind: "windows", presence: "available", agentd: { status: "found", path } });

    let pid: number | undefined;
    const bridge = new AgentdBridge((distro, agentdPath, environment) => {
      const started = spawnAgentdService(distro, agentdPath, environment);
      pid = started.pid;
      return started;
    });
    bridge.attach({ request: () => true, notification: () => {}, exit: () => {}, stderr: () => {} });
    try {
      const initialized = await bridge.connect(undefined, path, { environment: "windows" }) as { protocolVersion: number };
      expect(initialized.protocolVersion).toBeGreaterThan(0);
      expect(alive(pid)).toBe(true);
      const snapshot = await bridge.call("state.snapshot", {}) as { projects: unknown[]; sessions: unknown[] };
      expect(snapshot.projects).toEqual([]);
      expect(snapshot.sessions).toEqual([]);
      const listed = await bridge.call("agent.list", {}) as { agents: { id: string; available: boolean }[] };
      expect(listed.agents.filter((agent) => agent.available)).toEqual([]);
    } finally {
      await bridge.disconnect();
    }
    expect(existsSync(join(root, "home", "AppData", "Local", "Synchord", "state"))).toBe(true);
    expect(readdirSync(join(root, "home", "AppData", "Local", "Synchord", "state")).length).toBeGreaterThan(0);
    await expect.poll(() => alive(pid), { timeout: 10_000 }).toBe(false);
  }, 120_000);
});
