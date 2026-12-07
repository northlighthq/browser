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
  const top = ["devtools-theme.css", "divider.html", "index.html", "package-lock.json", "tsconfig.json", "vite.config.ts", "vite.landing.config.ts"];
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
    writeBundle() {
      writeFileSync(join(root, "dist", "inputs.hash"), `${fingerprint()}\n`);
    },
  };
}

/** The style files that may write colours: every other one uses their tokens. */
const COLOUR_FILES = ["tokens.css", "appearance.css", "landing-tokens.css"];

// CSS named colours (CSS Color 4) and system colours. `transparent` and `currentColor`
// are not listed: they name no colour a theme could set.
const NAMED_COLOURS = new Set(
  `aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue
  blueviolet brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk
  crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey darkkhaki
  darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen
  darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue
  dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite
  gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki
  lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan
  lightgoldenrodyellow lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen
  lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen
  magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen
  mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream
  mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid
  palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum
  powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown
  seagreen sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue
  tan teal thistle tomato turquoise violet wheat white whitesmoke yellow yellowgreen
  accentcolor accentcolortext activetext buttonborder buttonface buttontext canvas
  canvastext field fieldtext graytext highlight highlighttext linktext mark marktext
  selecteditem selecteditemtext visitedtext`.split(/\s+/),
);

/**
 * The colours written in `css`'s declarations, with their line numbers: hex colours,
 * colour functions and named colours. Selectors (`#id`, `.white`) and property names
 * (`white-space`) are not values, so they never count.
 */
export function colourLiterals(css: string): { line: number; text: string }[] {
  const found: { line: number; text: string }[] = [];
  // Comments are blanked, keeping their line breaks, so that line numbers stay right.
  const text = css.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "));
  const colour = /#[0-9a-f]{3,8}\b|\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(|(?<![\w-])[a-z]+(?![\w-]|\()/gi;
  // A declaration is the text after a property name's colon, up to `;`, `{` or `}`.
  const declaration = /(?:^|[{;])\s*(--[\w-]+|[a-z-]+)\s*:([^;{}]*)/gi;
  for (const d of text.matchAll(declaration)) {
    const value = d[2] ?? "";
    // `a:hover {` is a selector, not a declaration: what follows it opens a block.
    if (text[d.index + d[0].length] === "{") continue;
    const start = d.index + d[0].length - value.length;
    for (const c of value.matchAll(colour)) {
      if (/^[a-z]+$/i.test(c[0]) && !NAMED_COLOURS.has(c[0].toLowerCase())) continue;
      found.push({ line: text.slice(0, start + c.index).split("\n").length, text: c[0] });
    }
  }
  return found;
}

/**
 * Fails the build when a style file other than `COLOUR_FILES` writes a colour, so that
 * every colour of the interface stays a token (ADR 0029).
 */
function colourTokensOnly(): Plugin {
  return {
    name: "colour-tokens-only",
    buildStart() {
      // The check itself must keep finding what it is for.
      const planted = ".a:hover { color: #fff; background: rgb(0 0 0 / 0.5); border-color: Red; }";
      if (colourLiterals(planted).length !== 3) throw new Error("the colour literal check is broken");
      const clean = ".white { white-space: nowrap; color: var(--text); background: transparent; }";
      if (colourLiterals(clean).length !== 0) throw new Error("the colour literal check is broken");

      const dir = join(root, "src", "styles");
      const problems = readdirSync(dir)
        .filter((f) => f.endsWith(".css") && !COLOUR_FILES.includes(f))
        .flatMap((f) =>
          colourLiterals(readFileSync(join(dir, f), "utf8")).map((c) => `src/styles/${f}:${c.line}: ${c.text}`),
        );
      if (problems.length) {
        throw new Error(
          `colours belong in ${COLOUR_FILES.join(" or ")} as tokens; use var(--token) instead:\n  ${problems.join("\n  ")}`,
        );
      }
    },
  };
}

export default defineConfig({
  root,
  base: "./",
  plugins: [colourTokensOnly(), solid(), singleFile()],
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
