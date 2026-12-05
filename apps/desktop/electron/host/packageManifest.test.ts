import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import {
  MANIFEST_PATH,
  REQUIRED,
  REQUIRED_ON_WINDOWS,
  checkShape,
  comparePayload,
  packedAppDirs,
  readPackage,
  verifyManifest,
  writeManifest,
} from "../../scripts/package-manifest.mjs";
import afterPack from "../../scripts/after-pack.mjs";
import afterAllArtifactBuild from "../../scripts/after-all-artifact-build.mjs";

const roots: string[] = [];

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function put(root: string, path: string, contents: string | Buffer): void {
  const full = join(root, path);
  mkdirSync(dirname(full), { recursive: true });
  writeFileSync(full, contents);
}

/** A minimal tree with the shape of a packaged application. */
function packaged(): string {
  const root = mkdtempSync(join(tmpdir(), "synchord-package-"));
  roots.push(root);
  put(root, "Synchord.exe", "MZ executable");
  for (const path of [...REQUIRED, ...REQUIRED_ON_WINDOWS]) {
    put(root, path, path.endsWith("agentd-linux") ? Buffer.from("\x7fELF\x02\x01\x01") : path.endsWith("agentd.exe") ? "MZ, the Windows service" : `contents of ${path}`);
  }
  put(root, "resources/app/dist/assets/main-abc123.js", "bundled renderer");
  return root;
}

/**
 * Hand-hashing a delivery answers "are these bytes what I think they are" only
 * for the files someone thought to name, and nobody else can repeat it. These
 * are the two questions a manifest has to answer instead, and the second is the
 * one a checksum list never could.
 */
describe("what each platform's package must carry", () => {
  // A-014: a Linux package runs its service in place; a copy that lost the
  // executable bit verified, and then could not start.
  it("asks a Linux package's service to be executable, and a Windows one's not", async () => {
    const linux = packaged();
    rmSync(join(linux, "Synchord.exe"));
    rmSync(join(linux, "resources/windows-ui.ps1"));
    rmSync(join(linux, "resources/icon.ico"));
    rmSync(join(linux, "resources/agentd.exe"));
    const files = (await readPackage(linux)).files.map((file) => file.path === "resources/agentd-linux" ? { ...file, executable: false } : file);
    expect(await checkShape(linux, files)).toContain("resources/agentd-linux is not executable");
    const windows = packaged();
    const windowsFiles = (await readPackage(windows)).files.map((file) => file.path === "resources/agentd-linux" ? { ...file, executable: false } : file);
    expect(await checkShape(windows, windowsFiles)).toEqual([]);
  });

  it("refuses a package with a symbolic link in it", async () => {
    const root = packaged();
    expect(await checkShape(root, (await readPackage(root)).files, ["resources/app/dist/escape"])).toContain("unexpected symbolic link: resources/app/dist/escape");
  });

  it("asks a Windows package for the Windows tool's helper and the tray's icon, and a Linux one not", async () => {
    const windows = packaged();
    rmSync(join(windows, "resources/windows-ui.ps1"));
    rmSync(join(windows, "resources/icon.ico"));
    expect(await checkShape(windows, (await readPackage(windows)).files)).toEqual(expect.arrayContaining([
      "missing required file: resources/windows-ui.ps1",
      "missing required file: resources/icon.ico",
    ]));
    const linux = packaged();
    rmSync(join(linux, "Synchord.exe"));
    rmSync(join(linux, "resources/windows-ui.ps1"));
    rmSync(join(linux, "resources/icon.ico"));
    put(linux, "synchord-desktop", "\x7fELF executable");
    expect(await checkShape(linux, (await readPackage(linux)).files)).toEqual([]);
  });
});

describe("recording a package", () => {
  it("hashes every file and leaves itself out of its own record", async () => {
    const root = packaged();
    const manifest = await writeManifest(root, { product: "synchord-desktop", appVersion: "0.1.0" });
    expect(manifest.totals.files).toBe(manifest.files.length);
    expect(manifest.files.every((file) => /^[0-9a-f]{64}$/.test(file.sha256))).toBe(true);
    expect(manifest.files.some((file) => file.path === MANIFEST_PATH)).toBe(false);
    // Re-reading the package now finds the manifest on disk but still excludes it.
    expect((await readPackage(root)).files.some((file) => file.path === MANIFEST_PATH)).toBe(false);
    expect(await verifyManifest(root)).toMatchObject({ ok: true });
  });

  it("refuses to record a package that is already incomplete", async () => {
    const root = packaged();
    rmSync(join(root, "resources/app/dist-electron/preload.companion.cjs"));
    await expect(writeManifest(root)).rejects.toThrow(/preload\.companion\.cjs/);
  });
});

describe("verifying a package", () => {
  it("names a changed file, a missing one and an unexpected one separately", async () => {
    const root = packaged();
    await writeManifest(root);
    put(root, "resources/app/dist-electron/main.cjs", "tampered");
    rmSync(join(root, "resources/app/dist/assets/main-abc123.js"));
    put(root, "resources/app/dist/assets/extra.js", "not in the manifest");
    const result = await verifyManifest(root);
    expect(result.ok).toBe(false);
    expect(result.problems).toContain("changed: resources/app/dist-electron/main.cjs");
    expect(result.problems).toContain("missing: resources/app/dist/assets/main-abc123.js");
    expect(result.problems).toContain("unexpected: resources/app/dist/assets/extra.js");
  });

  /**
   * The failure a checksum list cannot see. A package that lost a preload still
   * hashes perfectly against a manifest generated from that same broken tree,
   * so completeness is checked against the files on disk instead.
   */
  it("still fails when the manifest agrees with a broken package", async () => {
    const root = packaged();
    rmSync(join(root, "resources/app/dist/companion.html"));
    const files = (await readPackage(root)).files;
    writeFileSync(
      join(root, MANIFEST_PATH),
      JSON.stringify({ format: "synchord.package.manifest", version: 1, createdAt: "now", totals: { files: files.length, bytes: 0 }, files }),
    );
    const result = await verifyManifest(root);
    expect(result.ok).toBe(false);
    expect(result.problems).toContain("missing required file: resources/app/dist/companion.html");
  });

  it("rejects a shipped dependency tree and a truncated file", async () => {
    const root = packaged();
    put(root, "resources/app/node_modules/react/index.js", "should not ship");
    put(root, "resources/app/dist/assets/empty.js", "");
    const problems = await checkShape(root, (await readPackage(root)).files);
    expect(problems).toContain("unexpected packaged file: resources/app/node_modules/react/index.js");
    expect(problems).toContain("empty packaged file: resources/app/dist/assets/empty.js");
  });

  it("rejects a carried service that is not a Linux binary", async () => {
    const root = packaged();
    put(root, "resources/agentd-linux", "MZ, a Windows executable");
    const problems = await checkShape(root, (await readPackage(root)).files);
    expect(problems).toContain("resources/agentd-linux is not a Linux ELF");
  });

  // The Agents can run on Windows itself: a Windows
  // package carries that service too, and it is a Windows executable.
  it("asks a Windows package for its Windows service, and refuses one that is not a Windows executable", async () => {
    const missing = packaged();
    rmSync(join(missing, "resources/agentd.exe"));
    expect(await checkShape(missing, (await readPackage(missing)).files)).toContain("missing required file: resources/agentd.exe");
    const linuxInstead = packaged();
    put(linuxInstead, "resources/agentd.exe", Buffer.from("\x7fELF\x02\x01\x01"));
    expect(await checkShape(linuxInstead, (await readPackage(linuxInstead)).files)).toContain("resources/agentd.exe is not a Windows executable");
  });

  it("says so when a package carries no manifest at all", async () => {
    const result = await verifyManifest(packaged());
    expect(result).toMatchObject({ ok: false });
    expect(result.problems[0]).toContain(MANIFEST_PATH);
  });
});

function packContext(appOutDir: string) {
  return {
    appOutDir,
    electronPlatformName: "win32",
    arch: 1,
    packager: { appInfo: { productName: "Synchord", version: "0.1.0" } },
  };
}

/**
 * Why the two hooks are separate, kept as a test because the first version had
 * them as one and the package failed its own verification.
 */
describe("the build hooks", () => {
  afterEach(() => packedAppDirs.splice(0));

  it("stops the build as soon as the packaged files are incomplete", async () => {
    const root = packaged();
    rmSync(join(root, "resources/agentd-linux"));
    await expect(afterPack(packContext(root))).rejects.toThrow(/agentd-linux/);
    expect(packedAppDirs).toHaveLength(0);
  });

  /**
   * On Windows the NSIS target re-signs the executable and adds `elevate.exe`
   * after `afterPack` returns. A manifest recorded there describes a package
   * that no longer exists, so recording waits until every target is finished.
   */
  it("records the manifest only after the targets stop changing the directory", async () => {
    const root = packaged();
    await afterPack(packContext(root));
    expect(packedAppDirs).toHaveLength(1);
    // What NSIS does between the two hooks.
    put(root, "Synchord.exe", "MZ executable, signed");
    put(root, "resources/elevate.exe", "added by the installer target");
    await afterAllArtifactBuild();
    expect(packedAppDirs).toHaveLength(0);
    expect(await verifyManifest(root)).toMatchObject({ ok: true });
  });
});

/**
 * The manifest cannot ride inside the installer -- it can only be written once
 * NSIS has finished re-signing the executable and adding `elevate.exe`, which
 * is after the installer was built from that directory. So the installer is
 * checked the other way round: extract its payload and compare it against the
 * manifest of the directory it came from.
 */
describe("comparing an installer's payload with the package", () => {
  function copyTree(from: string, to: string, skip: string[] = []): void {
    for (const file of [...REQUIRED, ...REQUIRED_ON_WINDOWS, "Synchord.exe", "resources/app/dist/assets/main-abc123.js"]) {
      if (skip.includes(file)) continue;
      put(to, file, readFileSync(join(from, file)));
    }
  }

  it("accepts a payload that carries every packaged file", async () => {
    const root = packaged();
    await writeManifest(root);
    const payload = mkdtempSync(join(tmpdir(), "synchord-payload-"));
    roots.push(payload);
    copyTree(root, payload);
    // The manifest itself is expected to be absent, and is the only allowed gap.
    // Every required file plus the executable and one renderer asset.
    expect(await comparePayload(payload, root)).toMatchObject({ ok: true, compared: REQUIRED.length + REQUIRED_ON_WINDOWS.length + 2 });
  });

  it("names a file the installer dropped, changed or added", async () => {
    const root = packaged();
    await writeManifest(root);
    const payload = mkdtempSync(join(tmpdir(), "synchord-payload-"));
    roots.push(payload);
    copyTree(root, payload, ["resources/app/dist/companion.html"]);
    put(payload, "resources/app/dist-electron/main.cjs", "a different build");
    put(payload, "resources/stowaway.dll", "not in the package");
    const result = await comparePayload(payload, root);
    expect(result.ok).toBe(false);
    expect(result.problems).toContain("installer omits: resources/app/dist/companion.html");
    expect(result.problems).toContain("installer delivers a different resources/app/dist-electron/main.cjs");
    expect(result.problems).toContain("installer adds: resources/stowaway.dll");
  });

  it("refuses to compare against a package that does not verify", async () => {
    const root = packaged();
    await writeManifest(root);
    put(root, "Synchord.exe", "tampered after the manifest");
    const result = await comparePayload(root, root);
    expect(result.ok).toBe(false);
    expect(result.problems[0]).toContain("the reference package does not verify");
  });
});
