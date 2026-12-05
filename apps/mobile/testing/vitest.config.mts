import { fileURLToPath } from "node:url";
const local = (path: string) => fileURLToPath(new URL(path, import.meta.url));
// Reuse the desktop's existing Windows test dependencies. No WSL installation.
export default {
  esbuild: { jsx: "automatic" },
  resolve: { alias: [
    { find: /^react$/, replacement: local("../../desktop/node_modules/react/index.js") },
    { find: /^react\/jsx-runtime$/, replacement: local("../../desktop/node_modules/react/jsx-runtime.js") },
    { find: /^react-dom\/client$/, replacement: local("../../desktop/node_modules/react-dom/client.js") },
    { find: /^react-native$/, replacement: local("./nativeFixture.tsx") },
    { find: /^react-native-safe-area-context$/, replacement: local("./nativeFixture.tsx") },
    { find: /^react-native-svg$/, replacement: local("./svgFixture.tsx") },
    { find: /^expo-clipboard$/, replacement: local("./clipboardFixture.ts") },
  ] },
  test: { environment: "jsdom", include: ["testing/*.test.tsx"], setupFiles: ["testing/hermes.ts"], maxWorkers: 2 },
};
