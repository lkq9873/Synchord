import { fileURLToPath } from "node:url";
import { build, defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

/**
 * The phone page is built with the workbench, into `dist/phone`, by its own
 * configuration (`vite.phone.config.ts`): the packaging scripts run this one.
 */
function phonePage(): Plugin {
  return {
    name: "synchord-phone-page",
    apply: "build",
    async closeBundle() {
      await build({ configFile: fileURLToPath(new URL("./vite.phone.config.ts", import.meta.url)) });
    },
  };
}

export default defineConfig({
  plugins: [react(), phonePage()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
  },
  // Vitest stubs CSS to an empty string by default, which silently defeats any
  // assertion about a stylesheet -- including the scope guard that exists
  // because thirteen selectors once escaped and modified the shipped shell.
  test: {
    css: true,
  },
  build: {
    rollupOptions: {
      input: {
        main: "index.html",
        companion: "companion.html",
      },
    },
  },
});
