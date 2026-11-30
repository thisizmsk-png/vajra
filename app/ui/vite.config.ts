import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  // lowlight's package entry also re-exports every highlight.js grammar (about 800 kB) and its exports map hides the core
  // module. The Files viewer registers its own grammars one chunk at a time, so it gets only createLowlight.
  resolve: { alias: [{ find: /^lowlight$/, replacement: fileURLToPath(new URL("./node_modules/lowlight/lib/index.js", import.meta.url)) }] },
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  // assetsInlineLimit 0: the app's CSP (default-src 'self') blocks data: images, so a small asset must ship as a same-origin file, never as a data: URI.
  build: { outDir: "dist", emptyOutDir: true, modulePreload: { polyfill: false }, assetsInlineLimit: 0 },
  test: { environment: "jsdom", include: ["tests/**/*.test.{ts,tsx}"], setupFiles: ["tests/setup.ts"], css: false },
});
