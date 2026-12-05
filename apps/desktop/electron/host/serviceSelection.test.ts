import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { BUNDLED_AGENTD_PATH } from "../../src/serviceSelection";
import { resolveAgentdPath, resolveWindowsService, windowsServiceFailure } from "./serviceSelection";
import { connectFailure, encodeConnectFailure } from "./wslText";

const roots: string[] = [];
afterEach(async () => { await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true }))); });

describe("service selection", () => {
  it("uses the carried executable even with an installed service on PATH", async () => {
    const root = await mkdtemp(join(tmpdir(), "synchord-bundled-")); roots.push(root);
    const path = join(root, "agentd-linux");
    await writeFile(path, Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
    expect(await resolveAgentdPath("linux", undefined, BUNDLED_AGENTD_PATH, { available: true, path })).toBe(path);
  });

  it("preserves an explicit path or PATH selection", async () => {
    for (const path of ["agentd", "/home/user/custom service/agentd"]) {
      expect(await resolveAgentdPath("win32", "Ubuntu", path, { available: true, path: "/ignored" })).toBe(path);
    }
  });

  it("refuses a missing or invalid bundle without falling back", async () => {
    await expect(resolveAgentdPath("linux", undefined, BUNDLED_AGENTD_PATH, { available: false })).rejects.toThrow("noEmbeddedAgentd");
    const root = await mkdtemp(join(tmpdir(), "synchord-invalid-")); roots.push(root);
    const path = join(root, "agentd-linux");
    await writeFile(path, "not an executable");
    await expect(resolveAgentdPath("linux", undefined, BUNDLED_AGENTD_PATH, { available: true, path })).rejects.toThrow("noEmbeddedAgentd");
  });
});

describe("the Windows service", () => {
  it("is the carried Windows executable, and nothing stands in for it", async () => {
    const root = await mkdtemp(join(tmpdir(), "synchord-windows-service-")); roots.push(root);
    const path = join(root, "agentd.exe");
    await writeFile(path, Buffer.from("MZ\x90\x00", "latin1"));
    expect(await resolveWindowsService("win32", { available: true, path })).toBe(path);
    await expect(resolveWindowsService("win32", { available: false })).rejects.toThrow("windowsServiceMissing");
    await expect(resolveWindowsService("linux", { available: true, path })).rejects.toThrow("windowsServiceMissing");
    await expect(resolveWindowsService("win32", { available: true, path: join(root, "gone.exe") })).rejects.toThrow("windowsServiceMissing");
    const linux = join(root, "agentd-linux");
    await writeFile(linux, Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
    await expect(resolveWindowsService("win32", { available: true, path: linux })).rejects.toThrow("not a Windows executable");
  });
});

describe("a failed start of the Windows service", () => {
  it("is said as the Windows service's, keeping what explains it", () => {
    const fromBridge = new Error(encodeConnectFailure(connectFailure("spawnFailed", "spawn EACCES")));
    expect(JSON.parse(windowsServiceFailure(fromBridge).message)).toEqual({ reason: "windowsServiceFailed", message: "Synchord could not start its Windows service.", detail: "spawn EACCES" });
    expect(JSON.parse(windowsServiceFailure(new Error("plain words")).message)).toMatchObject({ reason: "windowsServiceFailed", detail: "plain words" });
    const missing = new Error(encodeConnectFailure(connectFailure("windowsServiceMissing")));
    expect(windowsServiceFailure(missing)).toBe(missing);
  });
});

