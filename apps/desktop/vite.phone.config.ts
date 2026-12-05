import { fileURLToPath } from "node:url";
import { defineConfig, normalizePath, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

/**
 * The phone page: a separate build into `dist/phone`, served
 * by the desktop's phone gateway at `/phone/`. Run after the workbench's own
 * build by `vite.config.ts`, so every packaging step that builds the desktop
 * builds the phone page too.
 */
const at = (path: string) => fileURLToPath(new URL(path, import.meta.url));
const desktopRpc = normalizePath(at("./src/rpc.ts"));
const phoneRpc = normalizePath(at("./src/phone/phoneRpc.ts"));

/**
 * The desktop's conversation components call agentd through the Electron
 * bridge (`src/rpc.ts`); on the phone the same calls go through the gateway.
 */
function phoneTransport(): Plugin {
  return {
    name: "synchord-phone-transport",
    enforce: "pre",
    async resolveId(source, importer, options) {
      if (!importer || normalizePath(importer) === phoneRpc) return null;
      const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });
      return resolved && normalizePath(resolved.id) === desktopRpc ? phoneRpc : null;
    },
  };
}

export default defineConfig({
  root: at("./phone"),
  base: "/phone/",
  publicDir: at("./phone/public"),
  plugins: [react(), phoneTransport()],
  clearScreen: false,
  build: {
    outDir: at("./dist/phone"),
    emptyOutDir: true,
    assetsDir: "assets",
  },
});
