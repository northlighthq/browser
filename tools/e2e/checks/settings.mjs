// Settings: the settings view, the search engine and download folder, the theme, and the
// keyboard focus when the settings open and close.
//
// Order: none. The checks put back what they change (DuckDuckGo, the default download
// folder, the dark theme, the built-in theme, the sidebar address bar, the settings
// closed), which the search checks rely on. The focus check needs the isolated display
// and xdotool (lib/keyboard.mjs); it leaves the active tab on Fixture One. The theme
// switch samples the screen with ImageMagick on the isolated display, and says so when
// it cannot.

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { display, findProgram, profile, sleep, stderr, waitFor, check, ui, surf, uiState, command, targets, Session } from "../lib/harness.mjs";
import { fixturePage } from "../lib/input.mjs";
import { keyReaches, nativeKeyboard } from "../lib/keyboard.mjs";

export const settingsOverWindow = check("settings open over the window, change the search engine and the download folder", async () => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", async () => (await uiState()).settingsOpen && (await ui.eval("!!document.querySelector('.settings')")));
  await command({ cmd: "set_search_engine", engine: "startpage" });
  await waitFor("engine", async () => (await uiState()).settings.search === "startpage");
  const dir = join(profile, "my-downloads");
  await command({ cmd: "set_download_dir", path: dir });
  await waitFor("folder", async () => { const st = (await uiState()).settings; return st.customDownloadDir && st.downloadDir === dir; });
  // A relative folder is refused (commands run asynchronously; the refusal is logged).
  await command({ cmd: "set_download_dir", path: "relative/dir" });
  await waitFor("refusal logged", () => stderr.includes("cannot save downloads in relative/dir"));
  if ((await uiState()).settings.downloadDir !== dir) throw new Error("folder changed after a refusal");
  const saved = await waitFor("saved", () => {
    try { const j = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")); return j.search === "startpage" && j.download_dir === dir && j; } catch { return null; }
  });
  if (!saved.ad_blocking) throw new Error("ad blocking saved as off");
  await command({ cmd: "set_settings_open", open: false });
  await waitFor("settings closed", async () => !(await uiState()).settingsOpen && (await ui.eval("!!document.querySelector('.tabs')")));
  await command({ cmd: "navigate", input: "settings test" });
  await waitFor("searched with the chosen engine", async () => (await uiState()).url.startsWith("https://www.startpage.com/do/search?q=settings+test"));
  await command({ cmd: "set_download_dir", path: null });
  await command({ cmd: "set_search_engine", engine: "duck_duck_go" });
  await waitFor("restored", async () => { const st = (await uiState()).settings; return st.search === "duck_duck_go" && !st.customDownloadDir; });
});

export const lightTheme = check("the light theme can be switched on and off and is saved", async () => {
  const file = join(profile, "settings.json");
  await command({ cmd: "set_theme", light: true });
  await waitFor("light", async () => (await uiState()).light === true);
  if (!(await ui.eval("document.body.classList.contains('light')"))) throw new Error("UI not light");
  await waitFor("settings saved", async () => existsSync(file) && JSON.parse(readFileSync(file, "utf8")).light === true);
  await command({ cmd: "set_theme", light: false });
  await waitFor("dark", async () => (await uiState()).light === false);
});

// The colour of a few screen points of the browser's own display, as "rrggbb"; null
// on the shared desktop or without ImageMagick's `import` and `magick`.
const screenColours = (points) => {
  if (!display?.env.DISPLAY || !findProgram("import") || !findProgram("magick")) return null;
  const file = join(profile, "screen.png");
  execFileSync("import", ["-display", display.env.DISPLAY, "-window", "root", file]);
  const format = points.map(([x, y]) => `%[hex:p{${x},${y}}]`).join(" ");
  const out = execFileSync("magick", [file, "-format", format, "info:"]).toString().trim().toLowerCase();
  return out.split(" ").map((hex) => hex.slice(0, 6));
};

export const themeSwitch = check("a theme switch changes every surface at once and leaves the page's CSP as it was", async () => {
  const policy = "document.querySelector('meta[http-equiv=\"Content-Security-Policy\"]')?.content";
  const built = readFileSync("crates/app/ui/dist/index.html", "utf8").match(/http-equiv="Content-Security-Policy" content="([^"]*)"/)?.[1];
  if (!built || (await ui.eval(policy)) !== built) throw new Error("the UI page's policy is not the built one");
  await ui.eval("window.cspViolations = 0; document.addEventListener('securitypolicyviolation', () => cspViolations++), true");
  const ground = "getComputedStyle(document.body).getPropertyValue('--ground')";
  const light = (await uiState()).light;
  // Ember's ground (crates/theme/themes/ember.json) and the built-in one (tokens.css).
  const ember = light ? ["f4ede4", "rgb(244, 237, 228)"] : ["1a1613", "rgb(26, 22, 19)"];
  const builtIn = light ? "f2f0ec" : "1c1c1e";
  // A point of the sidebar (the UI page) and one of the native margin right of the page.
  const [x, y, w, h] = JSON.parse(await ui.eval("JSON.stringify([screenX, screenY, outerWidth, outerHeight])"));
  const points = [[x + 200, y + 20], [x + w - 4, y + Math.round(h / 2)]];
  const frame = () => ui.eval("new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(true))))");
  // With reduced motion nothing fades: the frame after the switch shows the new ground
  // in the page and in the window around it.
  await ui.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await sleep(300);
  try {
    await command({ cmd: "choose_theme", id: "builtin.ember" });
    await waitFor("Ember chosen", async () => (await uiState()).theme.id === "builtin.ember");
    await frame();
    const shown = screenColours(points);
    if (shown === null) console.log("note: no own display or no ImageMagick; the screen was not sampled");
    else if (shown.some((c) => c !== ember[0])) throw new Error(`the frame after the switch shows ${shown.join(", ")}, not ${ember[0]}`);
    // Every document of the UI page has it: the window's, the surface's and the top bar's.
    await waitFor("the UI page in Ember", async () => (await ui.eval(ground)) === ember[1]);
    await waitFor("the surface in Ember", async () => (await surf.eval(ground)) === ember[1]);
    await command({ cmd: "set_address_bar", position: "top" });
    const bar = new Session((await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"))).webSocketDebuggerUrl);
    try {
      await waitFor("the top bar in Ember", async () => (await bar.eval(ground)) === ember[1]);
    } finally {
      bar.close();
      await command({ cmd: "set_address_bar", position: "sidebar" });
    }
    // The browser's own pages are drawn in it too.
    await command({ cmd: "new_tab" });
    const page = new Session((await waitFor("new tab page", async () => (await targets()).find((t) => t.title === "New tab"))).webSocketDebuggerUrl);
    try {
      const pageGround = "getComputedStyle(document.documentElement).getPropertyValue('--ground').trim()";
      await waitFor("the new tab page in Ember", async () => (await page.eval(pageGround)) === `#${ember[0]}`);
    } finally {
      page.close();
      await command({ cmd: "close_tab", id: null });
    }
  } finally {
    await ui.send("Emulation.setEmulatedMedia", { features: [] });
    await sleep(300);
    await command({ cmd: "choose_theme", id: "builtin.default" });
  }
  // With motion, the switch back fades and settles on the built-in ground everywhere.
  await waitFor("the built-in theme back", async () => (await uiState()).theme.id === "builtin.default");
  await sleep(600);
  const back = screenColours(points);
  if (back !== null && back.some((c) => c !== builtIn)) throw new Error(`after the fade the screen shows ${back.join(", ")}, not ${builtIn}`);
  if ((await ui.eval(policy)) !== built) throw new Error("the UI page's policy changed");
  if ((await ui.eval("cspViolations")) !== 0) throw new Error("the theme switch broke the UI page's policy");
});

export const settingsTakeFocus = check("the settings take the keyboard focus from a page and give it back", async () => {
  const keyboard = nativeKeyboard();
  const page = await fixturePage();
  try {
    // The page has the focus, as after a click in it.
    await command({ cmd: "activate", id: (await uiState()).active, focus: true });
    await waitFor("the page focused", () => page.eval("document.hasFocus()"));
    await sleep(300);
    const reached = async (expected, when) => {
      const got = await keyReaches(keyboard, { ui, page });
      if (got !== expected) throw new Error(`${when}: a key reached ${got ?? "no document"}, not the ${expected}`);
    };
    await reached("page", "before");
    // As a hotkey or a menu opens them, while the page has the focus.
    await command({ cmd: "set_settings_open", open: true });
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await reached("ui", "with the settings open");
    // Escape in the settings closes them.
    await ui.eval("document.querySelector('.settings')?.querySelector('button')?.focus(), true");
    keyboard.press("Escape");
    await waitFor("settings closed", async () => !(await uiState()).settingsOpen);
    await reached("page", "after the settings closed");
  } finally {
    page.close();
    await command({ cmd: "set_settings_open", open: false });
  }
});
