import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { builtinModules } from "node:module";
import { describe, expect, it } from "vitest";

const BUILD = join(import.meta.dirname, "../../dist-electron");
const CONFIG = JSON.parse(readFileSync(join(import.meta.dirname, "../../electron-builder.json"), "utf8")) as {
  files: string[];
  asar: boolean;
  afterPack: string;
  win: { target: string[]; extraResources: { from: string; to: string; filter: string[] }[] };
  linux: { target: string[]; extraResources: { from: string; to: string; filter: string[] }[] };
  nsis: Record<string, unknown>;
  extraMetadata: { desktopName: string };
  deb: { depends: string[] };
};

const built = existsSync(join(BUILD, "main.cjs"));
const NODE = new Set([...builtinModules, ...builtinModules.map((name) => `node:${name}`)]);

function requires(file: string): string[] {
  const source = readFileSync(join(BUILD, file), "utf8");
  return [...source.matchAll(/\brequire\("([^"]+)"\)/g)].map((match) => match[1]);
}

/**
 * What the packaged application is allowed to depend on.
 *
 * The package ships `dist` and `dist-electron` and deliberately not
 * `node_modules`: Vite bundles every renderer dependency into `dist`, and the
 * host bundles its own. Leaving the tree in added 154 MB of source that nothing
 * loads. That is only safe while the host really does require nothing but
 * `electron` and the Node built-ins, so this checks rather than assumes -- a
 * stray runtime dependency would otherwise ship a package that crashes on the
 * user's machine and works on every machine that has a checkout.
 */
describe.skipIf(!built)("the packaged host's dependencies", () => {
  it("requires nothing but electron and Node built-ins", () => {
    for (const file of ["main.cjs", "preload.workbench.cjs", "preload.companion.cjs"]) {
      for (const dependency of requires(file)) {
        expect(
          dependency === "electron" || NODE.has(dependency),
          `${file} requires ${dependency}, which the package does not ship`,
        ).toBe(true);
      }
    }
  });

  /**
   * A sandboxed preload's `require` reaches `electron` and a few polyfilled
   * built-ins -- not a relative file. A preload split into chunks loads nothing
   * at all, and the window comes up with no bridge and no explanation.
   */
  it("keeps the preload in one file", () => {
    for (const file of ["preload.workbench.cjs", "preload.companion.cjs"]) for (const dependency of requires(file)) {
      expect(dependency.startsWith("."), `the preload requires ${dependency}`).toBe(false);
    }
  });
});

describe("the package's contents", () => {
  /**
   * The manifest is written by the build, not by a command someone remembers to
   * run afterwards. A hook that quietly disappears takes the completeness check
   * with it and leaves the hand-hashing it replaced.
   */
  it("records a manifest from inside the build", () => {
    expect(CONFIG.afterPack).toBe("scripts/after-pack.mjs");
  });

  it("builds an installer for Windows rather than only a directory", () => {
    expect(CONFIG.win.target).toContain("nsis");
    // Per-user, with a visible destination: this must never need an
    // administrator, and must not silently overwrite an existing install.
    expect(CONFIG.nsis).toMatchObject({ oneClick: false, perMachine: false, allowToChangeInstallationDirectory: true });
  });

  it("ships the built renderer and host, and not the dependency tree", () => {
    expect(CONFIG.files).toContain("dist/**/*");
    expect(CONFIG.files).toContain("dist-electron/**/*");
    expect(CONFIG.files).toContain("!node_modules/**/*");
  });

  /**
   * The Linux service is a resource beside the application, not a byte array
   * inside it. The previous host embedded it in the executable; here it can be
   * hashed, replaced and piped into WSL as an ordinary file.
   */
  it("carries the Linux service outside the application", () => {
    for (const platform of [CONFIG.win, CONFIG.linux]) {
      expect(platform.extraResources.some((resource) => resource.from === "electron/resources")).toBe(true);
    }
    expect(CONFIG.asar, "an unpacked application keeps the renderer readable through file URLs").toBe(false);
  });

  /**
   * The Linux package (E6) is a .deb: its install script gives Chromium's
   * sandbox what it needs, an AppArmor profile on Ubuntu 24 and later, where
   * an AppImage would have to run without it. It leaves out the Windows
   * tool's helper, and its windows find their menu entry by the desktop name.
   */
  it("builds the Linux package as a .deb without the Windows helper", () => {
    expect(CONFIG.linux.target).toEqual(["deb"]);
    expect(CONFIG.linux.extraResources[0].filter).toContain("!windows-ui.ps1");
    expect(CONFIG.win.extraResources[0].filter).not.toContain("!windows-ui.ps1");
    // The Windows service is a Windows package's only.
    expect(CONFIG.linux.extraResources[0].filter).toContain("!agentd.exe");
    expect(CONFIG.win.extraResources[0].filter).not.toContain("!agentd.exe");
    expect(CONFIG.extraMetadata.desktopName).toBe("synchord-desktop.desktop");
    // Electron needs ALSA's library to start at all; electron-builder's own
    // list leaves it out, and a system without sound would not start it.
    expect(CONFIG.deb.depends).toContain("libasound2t64 | libasound2");
  });
});
