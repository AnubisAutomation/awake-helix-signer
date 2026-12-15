// Static build of the screenshot page (store/shots.html) for store/shots.mjs:
//   npx vite build --config store/vite.config.ts   ->  store/dist/store/shots.html
import { resolve } from "node:path";
import { defineConfig } from "vite";

const here = import.meta.dirname;
export default defineConfig({
  root: resolve(here, ".."),
  base: "./",
  clearScreen: false,
  build: {
    target: "es2022",
    outDir: resolve(here, "dist"),
    emptyOutDir: true,
    rollupOptions: { input: resolve(here, "shots.html") },
  },
});
