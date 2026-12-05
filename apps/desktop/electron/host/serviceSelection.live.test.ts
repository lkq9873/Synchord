import { execFileSync } from "node:child_process";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { BUNDLED_AGENTD_PATH } from "../../src/serviceSelection";
import { AgentdBridge } from "./agentdBridge";
import { spawnAgentdService } from "./serviceProcess";
import { resolveAgentdPath } from "./serviceSelection";
import { probeHost } from "./wslProbe";

const bundle = process.env.SYNCHORD_LIVE_BUNDLED_AGENTD;
const distro = process.env.SYNCHORD_LIVE_DISTRO || "Ubuntu";
const enabled = process.platform === "win32" && Boolean(bundle);

// Match the executable, not another user's running service or the test's shell.
function runningBundle(path: string): number {
  const script = [
    "import pathlib, sys",
    "count = 0",
    "for proc in pathlib.Path('/proc').iterdir():",
    " if not proc.name.isdigit(): continue",
    " try:",
    "  args = (proc / 'cmdline').read_bytes().split(b'\\0')",
    "  if args[:2] == [sys.argv[1].encode(), b'--stdio']: count += 1",
    " except (OSError, PermissionError): pass",
    "print(count)",
  ].join("\n");
  return Number(execFileSync("wsl.exe", ["--distribution", distro, "--exec", "python3", "-c", script, path], { encoding: "utf8", windowsHide: true }).trim());
}

describe.skipIf(!enabled)("the packaged Linux service through the Windows host", () => {
  const previous = { state: process.env.SYNCHORD_STATE_DIR, wslenv: process.env.WSLENV };
  const state = `/tmp/synchord-bundled-host-${process.pid}-${Date.now()}`;

  beforeAll(() => {
    process.env.SYNCHORD_STATE_DIR = state;
    process.env.WSLENV = [previous.wslenv, "SYNCHORD_STATE_DIR"].filter(Boolean).join(":");
  });

  afterAll(() => {
    if (previous.state === undefined) delete process.env.SYNCHORD_STATE_DIR;
    else process.env.SYNCHORD_STATE_DIR = previous.state;
    if (previous.wslenv === undefined) delete process.env.WSLENV;
    else process.env.WSLENV = previous.wslenv;
    execFileSync("wsl.exe", ["--distribution", distro, "--exec", "/bin/rm", "-rf", state], { windowsHide: true });
  });

  it("probes and starts the carried file, then leaves no carried process behind", async () => {
    const embedded = { available: true, path: bundle!, desktopVersion: "0.1.0" };
    const path = await resolveAgentdPath("win32", distro, BUNDLED_AGENTD_PATH, embedded);
    expect(path).toMatch(/^\/mnt\//);
    const status = await probeHost({ distro, agentdPath: BUNDLED_AGENTD_PATH }, embedded);
    expect(status.serviceSource).toBe("bundled");
    expect(status.agentd.status).toBe("found");
    expect(status.agentd.path).toBe(path);

    const before = runningBundle(path);
    const bridge = new AgentdBridge(spawnAgentdService);
    bridge.attach({ request: () => true, notification: () => {}, exit: () => {}, stderr: () => {} });
    try {
      await bridge.connect(distro, path);
      expect(runningBundle(path)).toBe(before + 1);
      const snapshot = await bridge.call("state.snapshot", {}) as { projects: unknown[]; sessions: unknown[] };
      expect(snapshot.projects).toEqual([]);
      expect(snapshot.sessions).toEqual([]);
    } finally {
      await bridge.disconnect();
    }
    await expect.poll(() => runningBundle(path), { timeout: 10_000 }).toBe(before);
  }, 120_000);
});
