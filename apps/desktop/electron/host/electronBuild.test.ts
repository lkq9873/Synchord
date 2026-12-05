import { describe, expect, it } from "vitest";

import config from "../../vite.electron.config";

type BuiltConfig = { build: { lib: { entry: Record<string, string> }; emptyOutDir: boolean; outDir: string; rollupOptions: { external: string[] } } };

function resolved(mode: string): BuiltConfig {
  const factory = config as unknown as (env: { command: string; mode: string }) => BuiltConfig;
  return factory({ command: "build", mode });
}

/**
 * Why the host is built one entry at a time.
 *
 * A *sandboxed* preload cannot `require` a relative file: its `require` reaches
 * `electron` and a few polyfilled built-ins and nothing else. A multi-entry
 * build hoists what the entries share into exactly such a file, so the preload
 * would fail to load and the window would come up with no bridge at all -- no
 * sessions, no approvals, and no obvious reason why.
 *
 * This is cheap to undo by accident when a second preload is added in E3, which
 * is the point of asserting it here rather than in a comment.
 */
describe("the Electron host build", () => {
  it("builds exactly one self-contained entry per pass", () => {
    for (const mode of ["main", "preload.workbench", "preload.companion"]) {
      const entries = Object.entries(resolved(mode).build.lib.entry);
      expect(entries, `${mode} builds more than one entry and would emit a shared chunk`).toHaveLength(1);
      expect(entries[0][0]).toBe(mode);
    }
  });

  it("clears the output directory once, on the first pass only", () => {
    expect(resolved("main").build.emptyOutDir).toBe(true);
    expect(resolved("preload.workbench").build.emptyOutDir).toBe(false);
  });

  it("leaves electron and the Node built-ins to the host runtime", () => {
    const external = resolved("main").build.rollupOptions.external;
    for (const name of ["electron", "node:child_process", "node:fs", "node:path", "child_process"]) {
      expect(external).toContain(name);
    }
  });

  it("refuses a pass that does not name an entry, instead of building nothing", () => {
    expect(() => resolved("production")).toThrow(/Pass --mode/);
  });
});
