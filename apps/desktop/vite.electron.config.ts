import { builtinModules } from "node:module";

import { defineConfig } from "vite";

/**
 * Build the Electron host.
 *
 * The renderer keeps its own Vite build untouched -- same React, same entries,
 * same output -- and this compiles the main process and the preloads beside it.
 * Both are emitted as CommonJS `.cjs`: `package.json` declares ESM for the
 * workbench, and a sandboxed preload has to be CommonJS regardless.
 *
 * **One entry per pass, on purpose.** A multi-entry build hoists what the
 * entries share into a chunk they `require` at runtime -- and a *sandboxed*
 * preload cannot require a relative file at all. Its `require` reaches
 * `electron` and a handful of polyfilled built-ins and nothing else, so a
 * preload split across two files would simply fail to load, taking the whole
 * window's bridge with it. Each entry is therefore built alone and is
 * self-contained.
 *
 * Node built-ins and `electron` stay external: they exist in the host runtime,
 * and bundling them would either fail or ship a second copy.
 */
const ENTRIES: Record<string, string> = {
  main: "electron/main.ts",
  "preload.workbench": "electron/preload.workbench.ts",
  "preload.companion": "electron/preload.companion.ts",
};

const external = ["electron", ...builtinModules, ...builtinModules.map((name) => `node:${name}`)];

export default defineConfig(({ mode }) => {
  const entry = ENTRIES[mode];
  if (!entry) {
    throw new Error(`Pass --mode with one of: ${Object.keys(ENTRIES).join(", ")}`);
  }
  return {
    build: {
      outDir: "dist-electron",
      // Only the first pass clears the directory; the others would erase it.
      emptyOutDir: mode === "main",
      target: "node22",
      minify: false,
      sourcemap: true,
      lib: { entry: { [mode]: entry }, formats: ["cjs"], fileName: () => `${mode}.cjs` },
      rollupOptions: { external },
    },
  };
});
