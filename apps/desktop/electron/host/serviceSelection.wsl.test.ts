import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BUNDLED_AGENTD_PATH } from "../../src/serviceSelection";

const child = vi.hoisted(() => ({ execFile: vi.fn() }));
vi.mock("node:child_process", () => ({ execFile: child.execFile }));

const roots: string[] = [];
let bundle: { available: boolean; path: string };

beforeEach(async () => {
  vi.resetModules();
  child.execFile.mockReset();
  const root = await mkdtemp(join(tmpdir(), "synchord-wsl-")); roots.push(root);
  bundle = { available: true, path: join(root, "agentd-linux") };
  await writeFile(bundle.path, Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
});
afterEach(async () => { await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true }))); });

function answer(stdout: string, error?: Error) {
  child.execFile.mockImplementationOnce((_program: string, _args: string[], _options: unknown, done: (error: Error | null, stdout: string, stderr: string) => void) => {
    setTimeout(() => done(error ?? null, stdout, ""), 5);
  });
}

describe("the bundled service inside WSL", () => {
  it("is asked of wsl.exe once, and the launch's question serves the connection", async () => {
    const { prewarmBundledAgentd, resolveAgentdPath } = await import("./serviceSelection");
    answer("/mnt/c/Synchord/resources/agentd-linux\n");
    prewarmBundledAgentd("win32", bundle);
    await vi.waitFor(() => expect(child.execFile).toHaveBeenCalledTimes(1));
    const [program, args] = child.execFile.mock.calls[0];
    expect([program, ...args]).toEqual(["wsl.exe", "--exec", "wslpath", "-a", "-u", bundle.path]);
    expect(await resolveAgentdPath("win32", undefined, BUNDLED_AGENTD_PATH, bundle)).toBe("/mnt/c/Synchord/resources/agentd-linux");
    expect(await resolveAgentdPath("win32", undefined, BUNDLED_AGENTD_PATH, bundle)).toBe("/mnt/c/Synchord/resources/agentd-linux");
    expect(child.execFile).toHaveBeenCalledTimes(1);
    // Another distro is its own question.
    answer("/mnt/c/Synchord/resources/agentd-linux\n");
    await resolveAgentdPath("win32", "Debian", BUNDLED_AGENTD_PATH, bundle);
    expect(child.execFile.mock.calls[1][1].slice(0, 2)).toEqual(["--distribution", "Debian"]);
  });

  it("does not keep a failure, and is not warmed away from Windows", async () => {
    const { prewarmBundledAgentd, resolveAgentdPath } = await import("./serviceSelection");
    answer("", new Error("WSL is not running"));
    await expect(resolveAgentdPath("win32", undefined, BUNDLED_AGENTD_PATH, bundle)).rejects.toThrow("spawnFailed");
    answer("/mnt/c/agentd-linux\n");
    expect(await resolveAgentdPath("win32", undefined, BUNDLED_AGENTD_PATH, bundle)).toBe("/mnt/c/agentd-linux");
    expect(child.execFile).toHaveBeenCalledTimes(2);
    prewarmBundledAgentd("linux", bundle);
    prewarmBundledAgentd("win32", { available: false, path: bundle.path });
    expect(child.execFile).toHaveBeenCalledTimes(2);
  });
});
