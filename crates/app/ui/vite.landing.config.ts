// Builds the new tab page (ADR 0071) into `dist/landing/landing.js` and
// `dist/landing/landing.css`, which the browser embeds and serves to its own new tab
// pages from https://new-tab.invalid/. One classic script and one style sheet, with
// the font inlined, so that the page's policy names exactly two files of code and
// style. Runs after `vite.config.ts`, which empties `dist/` and checks the colours of
// every style file, these included.

import { defineConfig } from "vite";
import solid from "vite-plugin-solid";

const root = import.meta.dirname;

export default defineConfig({
  root,
  plugins: [solid()],
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  build: {
    outDir: "dist/landing",
    emptyOutDir: true,
    target: "esnext",
    modulePreload: false,
    cssCodeSplit: false,
    assetsInlineLimit: Number.MAX_SAFE_INTEGER,
    reportCompressedSize: true,
    lib: {
      entry: "src/landing/main.tsx",
      formats: ["iife"],
      name: "landing",
      fileName: () => "landing.js",
      cssFileName: "landing",
    },
  },
});
