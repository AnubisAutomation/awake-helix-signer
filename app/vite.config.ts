import { defineConfig } from "vitest/config";

// Tauri serves the built files; `tauri dev` uses this dev server.
export default defineConfig({
  clearScreen: false,
  server: { port: 1420, strictPort: true, host: process.env.TAURI_DEV_HOST || "127.0.0.1" },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    target: "es2021",
    outDir: "dist",
    emptyOutDir: true,
    sourcemap: false,
  },
  test: {
    environment: "jsdom",
    // The build hosts are shared and often busy: a test that takes well under
    // a second alone can take over 5 s there (the default), with nothing wrong.
    testTimeout: 30_000,
    globals: true,
    include: ["tests/**/*.test.ts"],
  },
});
