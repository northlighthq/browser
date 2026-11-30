// Builds the UI page into one self-contained HTML file (`dist/index.html`), which the
// browser embeds at compile time. Scripts and styles are inlined and allowed by their
// SHA-256 hashes in the page's Content-Security-Policy, so no inline code other than
// this build's can run. `dist/inputs.hash` fingerprints the sources, so that the Rust
// build can refuse a stale page (see `crates/app/build.rs`).

import { createHash } from "node:crypto";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import { defineConfig, type Plugin } from "vite";
import solid from "vite-plugin-solid";

const root = import.meta.dirname;

/** Files whose content determines the page; kept in sync with `build.rs`. */
function inputFiles(): string[] {
  const walk = (dir: string): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
      e.isDirectory() ? walk(join(dir, e.name)) : [join(dir, e.name)],
    );
  const top = ["devtools-theme.css", "divider.html", "index.html", "package-lock.json", "tsconfig.json", "vite.config.ts"];
  return [...top.map((f) => join(root, f)), ...walk(join(root, "src"))]
    .map((f) => relative(root, f).split("\\").join("/"))
    .sort();
}

/** FNV-1a (64 bit) over each file's path and content; mirrored in `build.rs`. */
function fingerprint(): string {
  let hash = 0xcbf29ce484222325n;
  const feed = (bytes: Uint8Array) => {
    for (const b of bytes) hash = BigInt.asUintN(64, (hash ^ BigInt(b)) * 0x100000001b3n);
  };
  for (const file of inputFiles()) {
    feed(new TextEncoder().encode(file));
    feed(new Uint8Array([0]));
    feed(readFileSync(join(root, file)));
    feed(new Uint8Array([0]));
  }
  return hash.toString(16).padStart(16, "0");
}

const sha256 = (text: string) => `'sha256-${createHash("sha256").update(text).digest("base64")}'`;

function singleFile(): Plugin {
  return {
    name: "single-file",
    enforce: "post",
    generateBundle(_, bundle) {
      const page = bundle["index.html"];
      if (page?.type !== "asset") throw new Error("index.html is missing from the bundle");
      let html = String(page.source);
      const scripts: string[] = [];
      const styles: string[] = [];
      for (const [name, output] of Object.entries(bundle)) {
        if (output.type === "chunk") {
          const tag = new RegExp(`<script[^>]*src="[^"]*${name}"[^>]*></script>`);
          if (!tag.test(html)) throw new Error(`no script tag for ${name}`);
          // A closing tag inside the code would end the inline script early.
          const code = output.code.replaceAll("</script", "<\\/script");
          scripts.push(code);
          html = html.replace(tag, () => `<script type="module">${code}</script>`);
          delete bundle[name];
        } else if (name.endsWith(".css")) {
          const tag = new RegExp(`<link[^>]*href="[^"]*${name}"[^>]*>`);
          if (!tag.test(html)) throw new Error(`no stylesheet link for ${name}`);
          const css = String(output.source);
          styles.push(css);
          html = html.replace(tag, () => `<style>${css}</style>`);
          delete bundle[name];
        }
      }
      const policy = [
        "default-src 'none'",
        `script-src ${scripts.map(sha256).join(" ")}`,
        `style-src ${styles.map(sha256).join(" ")}`,
        // Favicons (PNGs re-encoded by the browser process) and the inlined font.
        "img-src data:",
        "font-src data:",
      ].join("; ");
      html = html.replace(
        "<head>",
        () => `<head><meta http-equiv="Content-Security-Policy" content="${policy}">`,
      );
      page.source = html;

      // The split view divider (`divider.html`): a static page with one inline script and
      // one inline style, allowed by their hashes like the UI page's.
      let divider = readFileSync(join(root, "divider.html"), "utf8");
      const script = divider.match(/<script>([\s\S]*?)<\/script>/)?.[1];
      const style = divider.match(/<style>([\s\S]*?)<\/style>/)?.[1];
      if (script === undefined || style === undefined) throw new Error("divider.html needs one <script> and one <style>");
      const dividerPolicy = ["default-src 'none'", `script-src ${sha256(script)}`, `style-src ${sha256(style)}`].join("; ");
      divider = divider.replace("<head>", () => `<head><meta http-equiv="Content-Security-Policy" content="${dividerPolicy}">`);
      this.emitFile({ type: "asset", fileName: "divider.html", source: divider });

      // DevTools' appearance (`devtools-theme.css`), applied by the browser to their
      // frontend: its fonts become data: URLs, so that it loads nothing.
      const theme = readFileSync(join(root, "devtools-theme.css"), "utf8").replace(
        /url\("\.\/(node_modules\/[^"]+\.woff2)"\)/g,
        (_, file: string) => `url("data:font/woff2;base64,${readFileSync(join(root, file)).toString("base64")}")`,
      );
      if (theme.includes("node_modules")) throw new Error("devtools-theme.css refers to a file that was not inlined");
      this.emitFile({ type: "asset", fileName: "devtools-theme.css", source: theme });
    },
    closeBundle() {
      writeFileSync(join(root, "dist", "inputs.hash"), `${fingerprint()}\n`);
    },
  };
}

export default defineConfig({
  root,
  base: "./",
  plugins: [solid(), singleFile()],
  build: {
    outDir: "dist",
    emptyOutDir: true,
    // Only Chromium runs this page, at the engine version CEF ships.
    target: "esnext",
    modulePreload: false,
    cssCodeSplit: false,
    assetsInlineLimit: Number.MAX_SAFE_INTEGER,
    reportCompressedSize: true,
  },
});
