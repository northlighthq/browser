// Settings: the settings view, the search engine and download folder, the theme, its
// editor and the migration of the look from before themes, the keyboard focus when the
// settings open and close, the sidebar's tree of sections and pages (folding, the
// keyboard, plugins' categories, links into it), the search, and the pages that gathered
// or split items (General, Ad blocking, Security, Import & backups), and the
// diagnostics report.
//
// Order: none, except that `oldAppearanceWritten` runs while the browser is stopped and
// `oldAppearanceMigrated` right after it starts again. The checks put back what they
// change (DuckDuckGo, the default download folder, the dark theme, the built-in theme
// without overrides, the sidebar address bar, the settings closed), which the search
// checks rely on. The focus checks need the isolated display and xdotool
// (lib/keyboard.mjs); they leave the active tab on Fixture One. The theme switch samples
// the screen with ImageMagick on the isolated display, and says so when it cannot. The
// page checks put back every switch they turn and confirm nothing that removes data. The
// tree's checks leave sections open or closed, which the others do not rely on: they open
// pages by clicking through the tree whatever is open (lib/settings.mjs).
// `defaultsOnNewProfile` runs on the first-run checks' second profile, right after
// "Skip" (checks/onboarding.mjs), where nothing was chosen yet.

import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { origin } from "../lib/fixtures.mjs";
import { atRest, child, display, findProgram, profile, sleep, stderr, waitFor, check, ui, surf, uiState, command, targets, Session, Skipped } from "../lib/harness.mjs";
import { capabilitiesPluginId, newTabPluginId, pluginId, requestsPluginId, widgetPluginId } from "../lib/harness.mjs";
import { answerWith, startFakePortal } from "../lib/portal.mjs";
import { centerOf, fixturePage, leftClick, rightClick } from "../lib/input.mjs";
import { chooseItem, openMenu } from "../lib/surface.mjs";
import { keyReaches, nativeKeyboard } from "../lib/keyboard.mjs";
import { openSettingsPage } from "../lib/settings.mjs";

export const settingsOverWindow = check("settings open over the window, change the search engine and the download folder", async () => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", async () => (await uiState()).settingsOpen && (await ui.eval("!!document.querySelector('.settings')")));
  await command({ cmd: "set_search_engine", engine: "startpage" });
  await waitFor("engine", async () => (await uiState()).settings.search === "startpage");
  // Outside the profile: a folder inside it is refused below.
  const outside = mkdtempSync(join(tmpdir(), "browser-e2e-folder-"));
  const dir = join(outside, "my-downloads");
  await command({ cmd: "set_download_dir", path: dir });
  await waitFor("folder", async () => { const st = (await uiState()).settings; return st.customDownloadDir && st.downloadDir === dir; });
  // A relative folder is refused (commands run asynchronously; the refusal is logged).
  await command({ cmd: "set_download_dir", path: "relative/dir" });
  await waitFor("refusal logged", () => stderr.includes("cannot save downloads in relative/dir"));
  // So is a folder inside the profile, and the settings say why.
  await command({ cmd: "set_download_dir", path: join(profile, "my-downloads") });
  const problem = await waitFor("refusal shown", async () => (await uiState()).settings.folderProblem);
  if (problem.container !== null || !problem.message.includes("profile")) throw new Error(`the refusal: ${JSON.stringify(problem)}`);
  await openPage("downloads");
  await waitFor("refusal on the page", () => ui.eval(`document.querySelector("[data-setting='downloads/download-dir'] .setting-error")?.textContent?.includes("profile") ?? false`));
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
  await waitFor("restored", async () => { const st = (await uiState()).settings; return st.search === "duck_duck_go" && !st.customDownloadDir && !st.folderProblem; });
  rmSync(outside, { recursive: true, force: true });
});

export const downloadFolderChooser = check("the download folder is chosen in the system's folder chooser and used; links into the profile, system and read-only folders are refused and the settings say why", async () => {
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-folder-"));
  const answers = join(dir, "answer.json");
  let fake;
  try {
    fake = await startFakePortal(answers);
  } catch (e) {
    rmSync(dir, { recursive: true, force: true });
    if (process.env.BROWSER_E2E_PORTAL) throw new Error(`BROWSER_E2E_PORTAL asks for the fake portal: ${e.message}`);
    throw new Skipped(`${e.message}; BROWSER_E2E_PORTAL=1 makes this a failure`);
  }
  const uri = (path) => `file://${path.split("/").map(encodeURIComponent).join("/")}`;
  const item = "[data-setting='downloads/download-dir']";
  /** Answers the next chooser with `folder`, clicks Choose and returns the request. */
  const choose = async (folder) => {
    answerWith(answers, folder === null ? null : { response: 0, uris: [uri(folder)] });
    const asked = fake.requests.length;
    await ui.eval(`document.querySelector("${item} .folder-choose").click(), true`);
    return waitFor("the chooser asked", () => fake.requests.length > asked && fake.requests[fake.requests.length - 1]);
  };
  const refused = async (folder, words) => {
    await choose(folder);
    const problem = await waitFor(`the refusal of ${folder}`, async () => (await uiState()).settings.folderProblem);
    if (!problem.message.includes(words)) throw new Error(`${folder}: "${problem.message}" lacks "${words}"`);
    const shown = await waitFor("the refusal shown", () => ui.eval(`document.querySelector("${item} .setting-error")?.textContent ?? null`));
    if (shown !== problem.message) throw new Error(`the settings show "${shown}" for "${problem.message}"`);
    if ((await uiState()).settings.customDownloadDir) throw new Error(`${folder} was set`);
  };
  try {
    await openPage("downloads");
    const before = (await uiState()).settings.downloadDir;
    // Cancelled: nothing changes.
    const cancelled = await choose(null);
    if (cancelled.method !== "OpenFile" || cancelled.options.directory !== true || cancelled.title !== "Choose where downloads are saved") {
      throw new Error(`the folder was asked as ${JSON.stringify(cancelled)}`);
    }
    if (cancelled.options.current_folder !== before) throw new Error(`the chooser starts in ${cancelled.options.current_folder}, not ${before}`);
    await sleep(500);
    if ((await uiState()).settings.customDownloadDir) throw new Error("a cancelled chooser set a folder");

    // Refused: the profile through a link, a system folder, a folder the browser cannot write to.
    const link = join(dir, "link");
    symlinkSync(profile, link);
    await refused(link, "profile");
    await refused("/usr", "system folder");
    const readOnly = join(dir, "read-only");
    mkdirSync(readOnly);
    chmodSync(readOnly, 0o555);
    await refused(readOnly, "cannot write");

    // Chosen: set, shown, and used by the next download.
    const chosen = join(dir, "chosen folder");
    mkdirSync(chosen);
    await choose(chosen);
    await waitFor("the folder set", async () => { const st = (await uiState()).settings; return st.customDownloadDir && st.downloadDir === chosen && !st.folderProblem; });
    await waitFor("the folder shown", () => ui.eval(`document.querySelector("${item} .path")?.textContent === ${JSON.stringify(chosen)}`));
    await command({ cmd: "set_settings_open", open: false });
    await command({ cmd: "open_tab", url: `${origin}/attachment?name=chosen-folder.txt` });
    await waitFor("downloaded", async () => (await uiState()).downloads.some((d) => d.name === "chosen-folder.txt" && d.state === "done"));
    if (!existsSync(join(chosen, "chosen-folder.txt"))) throw new Error("the download is not in the chosen folder");
    await command({ cmd: "close_tab", id: (await uiState()).active });
  } finally {
    fake.stop();
    await command({ cmd: "set_download_dir", path: null });
    await waitFor("the default folder back", async () => !(await uiState()).settings.customDownloadDir);
    await command({ cmd: "set_settings_open", open: false });
    if (existsSync(join(dir, "read-only"))) chmodSync(join(dir, "read-only"), 0o755);
    rmSync(dir, { recursive: true, force: true });
  }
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
export const screenColours = (points) => {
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
  // Ember's ground (uqlock/commons, crates/theme/themes/ember.json) and the built-in one
  // (tokens.css).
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
    // The page of the tab opened here: a new tab page an earlier check left open was
    // drawn before the switch.
    const earlier = new Set((await targets()).filter((t) => t.title === "New tab").map((t) => t.id));
    await command({ cmd: "new_tab" });
    const page = new Session((await waitFor("new tab page", async () => (await targets()).find((t) => t.title === "New tab" && !earlier.has(t.id)))).webSocketDebuggerUrl);
    try {
      // The page registers its colour tokens (tokens.css), which then serialise as rgb().
      await waitFor("the new tab page in Ember", async () => (await page.eval(ground)).trim() === ember[1]);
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

// Opens Settings, Appearance › Themes and waits for the theme gallery.
const openAppearance = async () => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await openSettingsPage("themes");
  await waitFor("the gallery", () => ui.eval("document.querySelectorAll('.theme-card').length > 0"));
};

// Types `text` over the value of the theme editor's field for `token`, as a user does.
const typeToken = async (token, text) => {
  await ui.eval(`(() => { const i = document.querySelector('[data-token="${token}"] input'); i.focus(); i.select(); return true; })()`);
  await ui.send("Input.insertText", { text });
};

export const themeEditor = check("the gallery draws each theme in its colours; the editor refuses a value that breaks a rule, naming it, and exports the look", async () => {
  await ui.eval("window.cspViolations = 0; document.addEventListener('securitypolicyviolation', () => cspViolations++), true");
  const file = join(profile, "settings.json");
  const variant = (await uiState()).light ? "light" : "dark";
  const body = (name) => ui.eval(`getComputedStyle(document.body).getPropertyValue('${name}').trim()`);
  const token = async (name) => (await uiState()).themes.tokens.find((t) => t.name === name);
  await openAppearance();
  try {
    // Every installed theme has a card drawn in its own colours: Ember's ground
    // (uqlock/commons, crates/theme/themes/ember.json) whichever theme the window shows.
    const cards = await ui.eval("document.querySelectorAll('.theme-card').length");
    if (cards !== (await uiState()).themes.installed.length || cards < 4) throw new Error(`${cards} theme cards`);
    const emberGround = await ui.eval(`getComputedStyle(document.querySelector('[data-theme="builtin.ember"] .theme-preview')).backgroundColor`);
    const expected = variant === "light" ? "rgb(244, 237, 228)" : "rgb(26, 22, 19)";
    if (emberGround !== expected) throw new Error(`Ember's card is drawn on ${emberGround}, not ${expected}`);
    await ui.eval(`[...document.querySelectorAll(".theme-editor button")].find((b) => b.textContent === "Customize").click(); true`);
    await waitFor("the editor", () => ui.eval("!!document.querySelector('[data-token=\"text-2\"] input')"));

    // text-2 in the ground's own colour cannot be read: refused, named, not applied.
    const ground = await ui.eval(`document.querySelector('[data-token="ground"] input').value`);
    const text2 = await body("--text-2");
    await typeToken("text-2", ground);
    const message = await waitFor("the refusal", () => ui.eval(`document.querySelector('[data-token="text-2"] [role="alert"]')?.textContent`));
    const named = new RegExp(`^${variant}: text-2 has a contrast of [0-9.]+:1 against ground, below the 4\\.5:1 required`, "i");
    if (!named.test(message)) throw new Error(`the refusal says: ${message}`);
    if ((await token("text-2")).overridden) throw new Error("the refused value was kept as an override");
    if ((await body("--text-2")) !== text2) throw new Error("the refused value was applied");
    if (existsSync(file) && JSON.parse(readFileSync(file, "utf8")).theme_overrides?.[variant]?.["text-2"] !== undefined) {
      throw new Error("the refused value was saved");
    }
    await ui.eval(`document.querySelector('[data-token="text-2"] input').dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })), true`);

    // A value within the rules applies as it is typed, and is saved.
    await typeToken("accent", "#c04090");
    // Colour tokens are registered colours (tokens.css), computed as rgb().
    await waitFor("the accent applied", async () => (await body("--ui-accent")) === "rgb(192, 64, 144)");
    if ((await uiState()).settings.accent !== null) throw new Error("a typed accent shows as a swatch");
    await waitFor("the accent saved", () => JSON.parse(readFileSync(file, "utf8")).theme_overrides?.[variant]?.accent === "#c04090");

    // Exported, it reads back as a theme with that value.
    // Outside the profile, where no download folder may be.
    const dir = join(mkdtempSync(join(tmpdir(), "browser-e2e-folder-")), "theme-export");
    await command({ cmd: "set_download_dir", path: dir });
    await waitFor("the folder", async () => (await uiState()).settings.downloadDir === dir);
    try {
      await ui.eval(`(() => { const i = document.querySelector('.export-name'); i.focus(); return true; })()`);
      await ui.send("Input.insertText", { text: "E2E Theme" });
      await ui.eval(`[...document.querySelectorAll(".theme-export button")].find((b) => b.textContent === "Export").click(); true`);
      const path = await waitFor("exported", async () => (await uiState()).themes?.exported?.path);
      if (path !== join(dir, "e2e-theme.theme.json")) throw new Error(`exported to ${path}`);
      const theme = JSON.parse(readFileSync(path, "utf8"));
      if (theme.schema !== 1 || theme.id !== "local.e2e-theme" || theme.name !== "E2E Theme" || theme[variant]?.accent !== "#c04090") {
        throw new Error(`the exported theme is ${JSON.stringify(theme).slice(0, 200)}`);
      }
    } finally {
      await command({ cmd: "set_download_dir", path: null });
      rmSync(join(dir, ".."), { recursive: true, force: true });
    }
  } finally {
    await command({ cmd: "reset_theme_overrides" });
    await command({ cmd: "set_settings_open", open: false });
  }
  await waitFor("the theme's own accent back", async () => (await uiState()).settings.accent === "theme");
  if ((await ui.eval("cspViolations")) !== 0) throw new Error("the settings broke the UI page's policy");
});

// Not a check of its own: while the browser is stopped, rewrites its settings as a
// browser before themes wrote them (the look as four fields, no theme or overrides),
// for `oldAppearanceMigrated` after the restart.
export const oldAppearanceWritten = check("settings written before themes are left for the next start", async () => {
  if (child.exitCode === null && child.signalCode === null) throw new Error("the browser is still running");
  const file = join(profile, "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  delete settings.theme;
  delete settings.theme_overrides;
  Object.assign(settings, { accent: "pink", density: "compact", corners: "square", glass: false });
  writeFileSync(file, JSON.stringify(settings));
});

export const oldAppearanceMigrated = check("the look of settings written before themes comes back as overrides, saved without the old fields", async () => {
  const file = join(profile, "settings.json");
  try {
    const st = await waitFor("state", async () => { const s = await uiState(); return s.theme.properties.length > 0 && s; });
    const { accent, density, corners, glass } = st.settings;
    if (accent !== "pink" || density !== "compact" || corners !== "square" || glass !== false) {
      throw new Error(`the look came back as ${JSON.stringify({ accent, density, corners, glass })}`);
    }
    if (st.theme.id !== "builtin.default") throw new Error(`the theme is ${st.theme.id}`);
    // Golden: the pink swatch and square corners as appearance.css drew them before themes.
    const body = (name) => ui.eval(`getComputedStyle(document.body).getPropertyValue('${name}').trim()`);
    await waitFor("pink", async () => (await body("--ui-accent")) === "rgb(210, 91, 138)");
    if ((await body("--radius-m")) !== "4px") throw new Error(`radius-m is ${await body("--radius-m")}`);
    if ((await ui.eval("document.body.dataset.density + document.body.dataset.glass")) !== "compactoff") throw new Error("not compact without glass");
  } finally {
    await command({ cmd: "set_appearance", accent: "theme", density: "normal", corners: "normal", glass: true });
  }
  // The next save writes the overrides only.
  const saved = await waitFor("saved", () => {
    const j = JSON.parse(readFileSync(file, "utf8"));
    return j.theme_overrides && Object.keys(j.theme_overrides.dark ?? {}).length === 0 && j;
  });
  for (const field of ["accent", "density", "corners", "glass"]) if (field in saved) throw new Error(`${field} saved again`);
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

export const hiddenPageGivesFocus = check("a page with the keyboard focus that another tab replaces gives it to that tab, never to the top bar's buttons", async () => {
  const keyboard = nativeKeyboard();
  // A URL of its own, so the session is this tab's even when earlier checks left other
  // fixture pages open.
  await command({ cmd: "navigate", input: `${origin}/echo?shown-page-focus` });
  const page = new Session((await waitFor("its target", async () => (await targets()).find((t) => t.url.includes("shown-page-focus")))).webSocketDebuggerUrl);
  const first = (await uiState()).active;
  const bar = new Session((await waitFor("the top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"))).webSocketDebuggerUrl);
  // What the top bar's document has focused, and which of its elements show a ring.
  const barFocus = async () => JSON.parse(await bar.eval(`JSON.stringify({ focused: document.hasFocus(), active: document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.tagName,
    rings: [...document.querySelectorAll(":focus-visible")].map((e) => e.getAttribute("aria-label") ?? e.tagName) })`));
  let second = null;
  let other = null;
  try {
    await bar.eval("document.activeElement?.blur(), 1");
    await command({ cmd: "activate", id: first, focus: true });
    await waitFor("the page focused", () => page.eval("document.hasFocus()"));
    // A new tab from the focused page: the focus goes to it, and no button of the top
    // bar is focused on the way.
    const before = new Set((await uiState()).tabs.map((t) => t.id));
    await command({ cmd: "open_tab", url: `${origin}/echo?hidden-page-focus` });
    second = (await waitFor("the new tab", async () => (await uiState()).tabs.find((t) => !before.has(t.id)))).id;
    other = new Session((await waitFor("its target", async () => (await targets()).find((t) => t.url.includes("hidden-page-focus")))).webSocketDebuggerUrl);
    await waitFor("the new tab focused", () => other.eval("document.hasFocus()"));
    const opened = await barFocus();
    if (opened.focused || opened.active !== "BODY") throw new Error(`opening a tab focused the top bar: ${JSON.stringify(opened)}`);
    // The first tab shown without asking for the focus while the new one has it, as
    // when a plugin opens a tab in the background: the page shown takes it. (Its view
    // comes before the new tab's, so Chromium's own search for the next view to focus
    // does not find it.)
    await command({ cmd: "activate", id: first, focus: false });
    await waitFor("the first tab shown", async () => (await uiState()).active === first);
    await sleep(300);
    const switched = await barFocus();
    if (switched.focused || switched.rings.length) throw new Error(`the top bar took the focus: ${JSON.stringify(switched)}`);
    const got = await keyReaches(keyboard, { ui, bar, page });
    if (got !== "page") throw new Error(`a key reached ${got ?? "no document"}, not the page shown`);
  } finally {
    bar.close();
    other?.close();
    page.close();
    if (second !== null) await command({ cmd: "close_tab", id: second });
    await command({ cmd: "activate", id: first, focus: true });
  }
});

// Opens the settings on page `id`, clicking through the sidebar's tree as a user does.
const openPage = async (id) => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await openSettingsPage(id);
};

// The keys of the items the settings page shows now.
const shownKeys = async () => JSON.parse(await ui.eval(`JSON.stringify([...document.querySelectorAll(".settings-page .setting-slot")].map((s) => s.dataset.setting))`));

// Types `text` into the settings' search field, as a user does, replacing what was there.
const search = (text) =>
  ui.eval(`(() => { const i = document.querySelector(".settings-search input"); i.value = ${JSON.stringify(text)}; i.dispatchEvent(new InputEvent("input", { bubbles: true })); return true; })()`);

// The rows of the sidebar's tree as drawn (rows folding away are left out): what each
// is, its section, page and title, whether it is open, and its count while searching.
const treeRows = async () =>
  JSON.parse(await ui.eval(`JSON.stringify([...document.querySelectorAll(".settings-tree > [data-key]:not(.row-ghost)")].map((r) => ({
    kind: r.classList.contains("settings-divider") ? "divider" : r.classList.contains("settings-tree-category") ? "category"
      : r.classList.contains("settings-section-row") ? "section" : "page",
    section: r.dataset.section ?? null, page: r.dataset.page ?? null,
    title: (r.querySelector(".title") ?? r).textContent.trim(),
    expanded: r.getAttribute("aria-expanded"), count: r.querySelector(".group-count")?.textContent ?? null,
    deep: r.classList.contains("deep") })))`));

// The pages the tree lists now: page rows and the rows of sections that are one page.
const listedPages = async () => (await treeRows()).filter((r) => r.page && (r.kind === "page" || r.expanded === null)).map((r) => r.page);

// The page shown, and the row that stands for it.
const shownPage = () => ui.eval(`globalThis.settingsTree.shown() ?? null`);
const activeRow = () => ui.eval(`document.querySelector(".settings-tree .settings-row.active")?.dataset.key ?? null`);

// Once the tree is at rest: the row the highlight covers, and for the pages of a
// section, the guide's piece and the mark beside each (their horizontal centres, widths
// and opacities, read from the rows' ::before and ::after).
const treeLook = async (section) => {
  await atRest(ui);
  return ui.call((section) => {
    const h = document.querySelector(".settings-tree > .highlight").getBoundingClientRect();
    const under = [...document.querySelectorAll(".settings-tree > .settings-row:not(.row-ghost)")].find((r) => {
      const b = r.getBoundingClientRect();
      return Math.abs(b.top - h.top) < 1 && Math.abs(b.height - h.height) < 1;
    });
    const line = (r, pseudo) => {
      const c = getComputedStyle(r, pseudo);
      return { centre: parseFloat(c.left) + parseFloat(c.width) / 2, width: parseFloat(c.width), opacity: c.opacity };
    };
    const pages = [...document.querySelectorAll(`.settings-tree > .settings-page-row[data-section="${section}"]:not(.row-ghost)`)];
    return { highlighted: under?.dataset.key ?? null, pages: pages.map((r) => ({ key: r.dataset.key, guide: line(r, "::before"), mark: line(r, "::after"), colour: getComputedStyle(r).color })) };
  }, section);
};

// A key pressed on the element that has the focus in the UI page.
const KEYS = { Enter: 13, " ": 32, End: 35, Home: 36, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40 };
const key = async (name, modifiers = 0) => {
  for (const type of ["keyDown", "keyUp"]) {
    await ui.send("Input.dispatchKeyEvent", { type, key: name, code: name === " " ? "Space" : name, windowsVirtualKeyCode: KEYS[name], modifiers });
  }
};
const focusedRow = () => ui.eval(`document.activeElement?.closest(".settings-tree [data-key]")?.dataset.key ?? null`);
const expandedOf = (section) => ui.eval(`document.querySelector('.settings-section-row[data-section="${section}"]')?.getAttribute("aria-expanded") ?? null`);

/** The browser's sections, in the order the sidebar lists them (settings/tree.ts). */
const SECTIONS = ["General", "Appearance", "Search & address bar", "Privacy & security", "Keyboard", "Sync", "Import & backups", "Advanced", "Plugins"];

export const settingsTree = check("the settings' sidebar lists the browser's sections, a divider and one entry per plugin; sections fold with the mouse and the keyboard", async () => {
  await openPage("privacy");
  try {
    const rows = await treeRows();
    const browser = rows.filter((r) => r.kind === "section" && !r.section.startsWith("plugin:"));
    if (browser.map((r) => r.title).join("|") !== SECTIONS.join("|")) throw new Error(`the sections: ${browser.map((r) => r.title).join(", ")}`);
    // Search and Sync are one page each: their rows open them and do not fold.
    for (const leaf of ["search", "sync"]) {
      const row = browser.find((r) => r.section === leaf);
      if (row.expanded !== null || row.page !== leaf) throw new Error(`${leaf}'s row: ${JSON.stringify(row)}`);
    }
    // The divider follows the last of the browser's rows; below it, only the plugins.
    const divider = rows.findIndex((r) => r.kind === "divider");
    if (divider < 0 || rows.slice(0, divider).some((r) => r.section?.startsWith("plugin:"))) throw new Error(`the divider at ${divider}: ${JSON.stringify(rows)}`);
    const below = rows.slice(divider + 1);
    if (below.some((r) => !r.section?.startsWith("plugin:"))) throw new Error(`below the divider: ${JSON.stringify(below)}`);
    for (const id of [pluginId, widgetPluginId, requestsPluginId, capabilitiesPluginId, newTabPluginId]) {
      if (!below.some((r) => r.kind === "section" && r.section === `plugin:${id}`)) throw new Error(`no entry for ${id}: ${JSON.stringify(below)}`);
    }

    // The mouse: Appearance's row opens it on its first page, and closes it again.
    if ((await expandedOf("appearance")) === "true") {
      await leftClick(ui, await centerOf(ui, '.settings-section-row[data-section="appearance"]'));
      await waitFor("Appearance closed first", async () => (await expandedOf("appearance")) === "false");
    }
    await leftClick(ui, await centerOf(ui, '.settings-section-row[data-section="appearance"]'));
    await waitFor("Appearance open", async () => (await expandedOf("appearance")) === "true");
    const pages = await waitFor("its pages listed", async () => {
      const p = (await treeRows()).filter((r) => r.kind === "page" && r.section === "appearance").map((r) => r.page);
      return p.length ? p : null;
    });
    if (pages.join() !== "themes,layout,new-tab-page,accessibility") throw new Error(`Appearance's pages: ${pages.join(", ")}`);
    if ((await shownPage()) !== "themes") throw new Error(`opening Appearance shows ${await shownPage()}`);
    await leftClick(ui, await centerOf(ui, '.settings-page-row[data-page="layout"]'));
    await waitFor("Layout shown", async () => (await shownPage()) === "layout" && (await activeRow()) === "p:layout");
    // The highlight stays on the section; its pages hang from a guide that swells,
    // around the same centre, beside the page shown, whose title alone is in full colour.
    const look = await treeLook("appearance");
    if (look.highlighted !== "s:appearance") throw new Error(`the highlight covers ${look.highlighted}, not Appearance's row`);
    for (const p of look.pages) {
      const shown = p.key === "p:layout";
      if (p.guide.width !== 1 || (shown ? p.mark.opacity !== "1" || p.mark.width !== 3 : p.mark.opacity !== "0")) throw new Error(`${p.key}'s guide: ${JSON.stringify(p)}`);
      if (Math.abs(p.mark.centre - p.guide.centre) > 0.01) throw new Error(`${p.key}'s mark is off the guide's centre: ${JSON.stringify(p)}`);
    }
    const colours = new Set(look.pages.filter((p) => p.key !== "p:layout").map((p) => p.colour));
    if (colours.size !== 1 || colours.has(look.pages.find((p) => p.key === "p:layout").colour)) throw new Error(`the pages' titles: ${JSON.stringify(look.pages)}`);
    await leftClick(ui, await centerOf(ui, '.settings-section-row[data-section="appearance"]'));
    await waitFor("Appearance closed", async () => (await expandedOf("appearance")) === "false");
    await waitFor("its pages folded away", async () => !(await treeRows()).some((r) => r.kind === "page" && r.section === "appearance"));
    // Closed, its row stands for the page still shown.
    if ((await shownPage()) !== "layout" || (await activeRow()) !== "s:appearance") throw new Error(`closed: ${await shownPage()} on ${await activeRow()}`);

    // The keyboard, as in the tab list: one stop in the Tab order, the active row.
    const stops = await ui.eval(`document.querySelectorAll(".settings-tree [tabindex='0']").length`);
    if (stops !== 1) throw new Error(`${stops} rows in the Tab order`);
    if ((await expandedOf("privacy-security")) === "true") {
      await leftClick(ui, await centerOf(ui, '.settings-section-row[data-section="privacy-security"]'));
      await waitFor("Privacy & security closed first", async () => (await expandedOf("privacy-security")) === "false");
    }
    await ui.eval(`document.querySelector('.settings-section-row[data-section="privacy-security"]').focus(), 1`);
    await key("ArrowRight");
    await waitFor("Right opens it", async () => (await expandedOf("privacy-security")) === "true");
    await key("ArrowRight");
    await waitFor("Right again goes to its first page", async () => (await focusedRow()) === "p:privacy");
    await key("ArrowDown");
    await waitFor("Down goes to the next page", async () => (await focusedRow()) === "p:security");
    await key(" ");
    await waitFor("Space shows it", async () => (await shownPage()) === "security");
    if ((await focusedRow()) !== "p:security") throw new Error("Space took the focus out of the tree");
    await key("ArrowLeft");
    await waitFor("Left goes back to the section", async () => (await focusedRow()) === "s:privacy-security");
    await key("ArrowLeft");
    await waitFor("Left closes it", async () => (await expandedOf("privacy-security")) === "false");
    await key("Enter");
    await waitFor("Enter opens it", async () => (await expandedOf("privacy-security")) === "true");
    await key(" ");
    await waitFor("Space closes it", async () => (await expandedOf("privacy-security")) === "false");
    await key("Home");
    await waitFor("Home goes to the first row", async () => (await focusedRow()) === "s:general");
    await key("End");
    await waitFor("End goes to the last row", async () => /^[sp]:plugin:/.test((await focusedRow()) ?? ""));
    // Enter on a page moves the focus into it.
    await ui.eval(`document.querySelector('.settings-section-row[data-section="sync"]').focus(), 1`);
    await key("Enter");
    await waitFor("Enter shows Sync and moves into it", async () =>
      (await shownPage()) === "sync" && (await ui.eval(`!!document.activeElement?.closest(".settings-page")`)));
    // Alt+Down and Alt+Up step through the pages from anywhere, closed sections too
    // (from the search field here, which leaves Alt with the arrows to the settings).
    await ui.eval(`document.querySelector(".settings-search input").focus(), 1`);
    await key("ArrowDown", 1);
    await waitFor("Alt+Down", async () => (await shownPage()) === "import");
    await key("ArrowUp", 1);
    await waitFor("Alt+Up", async () => (await shownPage()) === "sync");
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

export const pluginCategories = check("a plugin's categories are headings over its pages; a plugin without them is one page", async () => {
  const section = `plugin:${newTabPluginId}`;
  await openPage(section);
  try {
    const rows = await waitFor("its categories", async () => {
      const r = (await treeRows()).filter((x) => x.section === section);
      return r.some((x) => x.kind === "category") ? r : null;
    });
    const drawn = rows.map((r) => `${r.kind}:${r.kind === "page" ? r.page : r.title}${r.deep ? "+" : ""}`);
    const expected = [
      "section:New tab fixture",
      `page:${section}`,
      "category:The page",
      `page:${section}:greeting+`,
      `page:${section}:tiles+`,
      "category:Opening",
      `page:${section}:focus+`,
    ];
    if (drawn.join("|") !== expected.join("|")) throw new Error(`its rows: ${drawn.join(", ")}`);
    // The first page is its overview: the browser's area, none of its own settings.
    if ((await ui.eval(`document.querySelector(".settings-title h1")?.textContent`)) !== "Overview") throw new Error("the first page is not its overview");
    if (!(await ui.eval(`!!document.querySelector('.plugin-area[data-plugin="${newTabPluginId}"]')`))) throw new Error("no browser area on the overview");
    const overview = await shownKeys();
    if (overview.some((k) => /\/(greeting|tiles|focus_search)$/.test(k))) throw new Error(`the overview shows ${overview.join(", ")}`);
    await leftClick(ui, await centerOf(ui, `.settings-page-row[data-page="${section}:tiles"]`));
    await waitFor("Tiles shown", async () => (await shownPage()) === `${section}:tiles`);
    const title = await ui.eval(`[document.querySelector(".settings-crumb")?.textContent, document.querySelector(".settings-title h1")?.textContent].join(" / ")`);
    if (title !== "New tab fixture › The page / Tiles") throw new Error(`the page's title: ${title}`);
    const keys = await shownKeys();
    if (keys.length !== 1 || !keys[0].endsWith("/tiles")) throw new Error(`Tiles shows ${keys.join(", ")}`);
    // A plugin without categories: its row is its one page, with every setting on it.
    const flat = `plugin:${requestsPluginId}`;
    if ((await ui.eval(`document.querySelector('.settings-section-row[data-section="${flat}"]')?.getAttribute("aria-expanded")`)) !== null) {
      throw new Error("the request fixture's row folds");
    }
    await leftClick(ui, await centerOf(ui, `.settings-section-row[data-section="${flat}"]`));
    await waitFor("the request fixture's page", async () => (await shownPage()) === flat);
    const own = await shownKeys();
    for (const k of ["greeting", "loud"]) if (!own.some((x) => x.endsWith(`/${k}`))) throw new Error(`its page lacks ${k}: ${own.join(", ")}`);
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

export const settingsSearch = check("the settings search finds items by every word typed, in their notes, options, keywords and small print, and opens their page", async () => {
  await openPage("themes");
  try {
    // Words of a custom item's own text and keywords, typed in another order.
    await search("browsing safe");
    await waitFor("Security listed", async () => (await listedPages()).includes("security"));
    await leftClick(ui, await centerOf(ui, '.settings-page-row[data-page="security"]'));
    await waitFor("Safe Browsing shown", async () => (await shownKeys()).includes("security/safe-browsing"));
    // Words found in no item list no page, and sections without results are not listed.
    const rows = await treeRows();
    if (rows.some((r) => ["appearance", "general"].includes(r.section))) throw new Error(`"browsing safe" lists ${JSON.stringify(rows)}`);
    // A word only an option's note has; the page with the result is shown.
    await search("VPN");
    await waitFor("the WebRTC choice found", async () => (await shownKeys()).join() === "privacy/webrtc");
    // A word only a section's small print has: the items of that section are shown.
    await search("SHA-256");
    await waitFor("the scriptlet items found", async () => (await shownKeys()).includes("blocking/scriptlets"));
    if (!(await ui.eval(`document.querySelector(".settings-footer")?.textContent.includes("SHA-256")`))) throw new Error("the small print is not shown");
    // Results on a page of a closed section, and on a plugin's category page.
    await search("opened links");
    await waitFor("Tabs & memory listed", async () => (await listedPages()).includes("tabs"));
    await leftClick(ui, await centerOf(ui, '.settings-page-row[data-page="tabs"]'));
    await waitFor("where links open, on Tabs & memory", async () => (await shownKeys()).includes("tabs/link-tabs"));
    await search("tiles in a row");
    const tiles = `plugin:${newTabPluginId}:tiles`;
    await waitFor("the plugin's setting on its page", async () => (await shownPage()) === tiles && (await listedPages()).includes(tiles));
    const count = (await treeRows()).find((r) => r.page === tiles)?.count;
    if (count !== "1") throw new Error(`"tiles in a row" counts ${count} on its page`);
    // Enter in the field moves into the page found.
    await ui.eval(`document.querySelector(".settings-search input").focus(), 1`);
    await key("Enter");
    await waitFor("the focus in the page", () => ui.eval(`!!document.activeElement?.closest(".settings-page")`));
    await search("qqqzzz");
    await waitFor("nothing found", () => ui.eval(`document.querySelector(".settings-tree .empty")?.textContent.includes("qqqzzz") ?? false`));
    // Cleared, the search leaves the page it showed last and lists every section again.
    await search("tiles in a row");
    await waitFor("found again", async () => (await shownPage()) === `plugin:${newTabPluginId}:tiles`);
    await search("");
    const back = await waitFor("every section back", async () => {
      const titles = (await treeRows()).filter((r) => r.kind === "section").map((r) => r.title);
      return SECTIONS.every((t) => titles.includes(t)) && titles;
    });
    if ((await shownPage()) !== `plugin:${newTabPluginId}:tiles`) throw new Error(`cleared, the search shows ${await shownPage()}`);
    for (const gone of ["Startup", "Downloads", "Memory", "Ad blocking", "Chromium"]) {
      if (back.includes(gone)) throw new Error(`${gone} is a section: ${back.join(", ")}`);
    }
  } finally {
    await search("");
    await command({ cmd: "set_settings_open", open: false });
  }
});

/** The pages that were categories before the sections, and the page each opens now. */
const OLD_CATEGORIES = {
  appearance: "themes", general: "startup", search: "search", privacy: "privacy", sites: "sites", blocking: "blocking",
  sponsorblock: "sponsorblock", security: "security", passwords: "passwords", containers: "containers",
  shortcuts: "shortcuts", sync: "sync", backups: "backups", plugins: "plugins", chromium: "chromium",
  startup: "startup", downloads: "downloads", memory: "tabs", import: "import",
};

export const deepLinks = check("links into the settings land on their page: old categories, sections, plugins, and Manage sites", async () => {
  await openPage("startup");
  try {
    // Every page the browser registers is in the tree, and every item has a key on it.
    const pages = JSON.parse(await ui.eval(`JSON.stringify(globalThis.settingsTree.pages())`));
    if (pages.length < 25) throw new Error(`only ${pages.length} pages`);
    for (const p of pages) if (!p.items.length) throw new Error(`${p.id} has no item`);
    for (const [old, page] of [...Object.entries(OLD_CATEGORIES), ["privacy-security", "privacy"], ["import-backups", "import"], [`plugin:${requestsPluginId}`, `plugin:${requestsPluginId}`]]) {
      if (!(await ui.eval(`globalThis.settingsTree.open(${JSON.stringify(old)})`))) throw new Error(`${old} opens nothing`);
      await waitFor(`${old} on ${page}`, async () => (await shownPage()) === page);
      // Its section is open, and its row marked.
      const row = await activeRow();
      if (row !== `p:${page}` && row !== `s:${page}`) throw new Error(`${old}: the active row is ${row}`);
    }
    // Privacy's "Manage sites" opens Sites.
    await openSettingsPage("privacy");
    await leftClick(ui, await centerOf(ui, "#privacy-manage-sites"));
    await waitFor("Sites shown", async () => (await shownPage()) === "sites");
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

export const generalCategory = check("Settings › General splits into Startup, Tabs & memory and Downloads & files; Never asks before the kept tabs go", async () => {
  await openPage("startup");
  try {
    const startup = await shownKeys();
    for (const k of ["startup/restore-session", "startup/session-status"]) if (!startup.includes(k)) throw new Error(`Startup shows ${startup.join(", ")}`);
    // A list of choices says what it chooses.
    const label = await ui.eval(`document.querySelector("[data-setting='startup/restore-session'] .setting-label")?.textContent`);
    if (label !== "Restore tabs") throw new Error(`the choice is labelled ${label}`);
    // Never removes the kept tabs: it asks, and Cancel keeps the mode.
    const mode = (await uiState()).sessionRestore.mode;
    if (mode === "never") throw new Error("the suite's profile does not keep tabs");
    await ui.eval(`[...document.querySelectorAll("[data-setting='startup/restore-session'] .choice")].find((c) => c.innerText.startsWith("Never")).click(); true`);
    const question = await waitFor("the question", () => ui.eval(`document.querySelector("[data-setting='startup/restore-session'] .confirm-row")?.innerText ?? null`));
    if (!question.includes("removed")) throw new Error(`the question reads ${question}`);
    if ((await uiState()).sessionRestore.mode !== mode) throw new Error("the mode changed before the answer");
    if (!(await ui.eval(`document.activeElement?.textContent === "Cancel"`))) throw new Error("the question does not start on Cancel");
    await ui.eval(`document.activeElement.click(); true`);
    await waitFor("the question gone", () => ui.eval(`!document.querySelector(".confirm-row")`));
    if ((await uiState()).sessionRestore.mode !== mode) throw new Error("Cancel changed the mode");

    await openSettingsPage("tabs");
    const tabs = await shownKeys();
    const expected = ["tabs/link-tabs"];
    if ((await uiState()).settings.memoryBudgetMb !== null) expected.push("tabs/memory-budget");
    if (expected.some((k) => !tabs.includes(k))) throw new Error(`Tabs & memory shows ${tabs.join(", ")}`);

    await openSettingsPage("downloads");
    const downloads = await shownKeys();
    for (const k of ["downloads/download-dir", "downloads/scam-disguised-downloads"]) if (!downloads.includes(k)) throw new Error(`Downloads & files shows ${downloads.join(", ")}`);
    // A switch works from its row.
    const before = (await uiState()).settings.scam.disguised_downloads;
    const flip = () => ui.eval(`document.querySelector("[data-setting='downloads/scam-disguised-downloads'] input").click(); true`);
    await flip();
    await waitFor("switched", async () => (await uiState()).settings.scam.disguised_downloads === !before);
    await flip();
    await waitFor("switched back", async () => (await uiState()).settings.scam.disguised_downloads === before);
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

export const blockingAndSecurity = check("Settings › Ad blocking and Settings › Security hold the lists and protections that were under Privacy, and their switches work", async () => {
  const lists = (await uiState()).settings.filters.lists;
  try {
    await openPage("blocking");
    const blocking = await shownKeys();
    for (const key of ["blocking/ad-blocking", "blocking/scriptlets", "blocking/scriptlets-status", "blocking/lists-update", ...lists.filter((l) => !l.threat).map((l) => `blocking/list-${l.list}`)]) {
      if (!blocking.includes(key)) throw new Error(`Ad blocking lacks ${key}: ${blocking.join(", ")}`);
    }
    if (blocking.some((k) => lists.some((l) => l.threat && k.endsWith(`list-${l.list}`)))) throw new Error("a threat list is under Ad blocking");
    await ui.eval(`document.querySelector("[data-setting='blocking/ad-blocking'] input").click(); true`);
    await waitFor("ad blocking off", async () => (await uiState()).settings.adBlocking === false);
    await ui.eval(`document.querySelector("[data-setting='blocking/ad-blocking'] input").click(); true`);
    await waitFor("ad blocking on", async () => (await uiState()).settings.adBlocking === true);

    await openSettingsPage("security");
    const security = await shownKeys();
    for (const key of ["security/safe-browsing", "security/scam-clipboard-commands", "security/scam-lookalikes", "security/scam-dialog-floods", ...lists.filter((l) => l.threat).map((l) => `security/list-${l.list}`)]) {
      if (!security.includes(key)) throw new Error(`Security lacks ${key}: ${security.join(", ")}`);
    }
    // The threat lists' terms, which their licences ask to name, are in the small print.
    const print = await ui.eval(`[...document.querySelectorAll(".settings-footer")].map((f) => f.textContent).join(" ")`);
    for (const l of lists.filter((l) => l.threat)) if (!print.includes(l.terms)) throw new Error(`the terms of ${l.name} are not shown`);
    const before = (await uiState()).settings.scam.dialog_floods;
    await ui.eval(`document.querySelector("[data-setting='security/scam-dialog-floods'] input").click(); true`);
    await waitFor("switched", async () => (await uiState()).settings.scam.dialog_floods === !before);
    await ui.eval(`document.querySelector("[data-setting='security/scam-dialog-floods'] input").click(); true`);
    await waitFor("switched back", async () => (await uiState()).settings.scam.dialog_floods === before);

    await openSettingsPage("privacy");
    const privacy = await shownKeys();
    const moved = privacy.filter((k) => /\/(ad-blocking|scriptlets|list-|scam-|safe-browsing)/.test(k));
    if (moved.length) throw new Error(`Privacy still shows ${moved.join(", ")}`);
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

export const importAndBackups = check("Settings › Import & backups has the importer, backups and snapshots in steps; an export's protection is a choice of two", async () => {
  await openPage("import");
  try {
    // The importer, then bookmark files (import and export, ADR 0069).
    if ((await shownKeys()).join() !== "import/import,import/bookmark-file") throw new Error(`Import shows ${(await shownKeys()).join(", ")}`);
    if (!(await ui.eval(`!!document.querySelector("[data-setting='import/bookmark-file'] #bookmark-file-import") && !!document.querySelector("[data-setting='import/bookmark-file'] #bookmark-file-export")`))) {
      throw new Error("no way to import or export a bookmark file");
    }
    const steps = await ui.eval(`[...document.querySelectorAll(".import-category .flow-step")].map((s) => s.textContent + (s.classList.contains("current") ? "*" : "")).join("|")`);
    if (steps !== "1Choose a browser*|2Review|3Import") throw new Error(`the import's steps: ${steps}`);
    if (!(await ui.eval(`[...document.querySelectorAll("[data-setting='import/import'] button")].some((b) => b.textContent.includes("Look for browsers"))`))) {
      throw new Error("no way to look for browsers");
    }
    await openSettingsPage("backups");
    if ((await shownKeys()).join() !== "backups/export,backups/restore") throw new Error(`Back up & restore shows ${(await shownKeys()).join(", ")}`);
    const radios = JSON.parse(await ui.eval(`JSON.stringify([...document.querySelectorAll(".backups-export [role=radio]")].map((r) => ({ text: r.innerText, checked: r.getAttribute("aria-checked"), dot: r.querySelector(".choice-dot").getBoundingClientRect().width })))`));
    if (radios.length !== 2 || radios[0].checked !== "true" || radios.some((r) => r.dot > 20)) throw new Error(`the protection choice: ${JSON.stringify(radios)}`);
    await ui.eval(`document.querySelectorAll(".backups-export [role=radio]")[1].click(); true`);
    await waitFor("the passphrase fields", () => ui.eval(`!!document.querySelector(".backups-export input[name=backup_passphrase]")`));
    await ui.eval(`document.querySelectorAll(".backups-export [role=radio]")[0].click(); true`);
    await waitFor("the passphrase fields gone", () => ui.eval(`!document.querySelector(".backups-export input[name=backup_passphrase]")`));
    const restore = await ui.eval(`[...document.querySelectorAll(".backups-import .flow-step")].map((s) => s.textContent).join("|")`);
    if (restore !== "1Choose a file|2Unlock it|3Confirm") throw new Error(`the restore's steps: ${restore}`);
    await openSettingsPage("snapshots");
    if ((await shownKeys()).join() !== "snapshots/snapshots") throw new Error(`Snapshots shows ${(await shownKeys()).join(", ")}`);
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

export const diagnosticsReport = check("Settings › Diagnostics shows a report without the profile's path, the user's name or any address, lists plugin ids only when asked, and copies what it shows", async () => {
  await openPage("diagnostics");
  try {
    if ((await shownKeys()).join() !== "diagnostics/report") throw new Error(`Diagnostics shows ${(await shownKeys()).join(", ")}`);
    const shown = () => ui.eval(`document.querySelector(".diagnostics-report")?.textContent ?? null`);
    if ((await shown()) !== null) throw new Error("a report is shown before it was asked for");
    if (!(await ui.eval(`document.querySelector(".diagnostics-copy").disabled`))) throw new Error("Copy works before a report is shown");
    await ui.eval(`document.querySelector(".diagnostics-show").click(); true`);
    const report = await waitFor("the report", shown);
    for (const line of ["Browser: ", "Channel: stable", "CEF: ", "Installed as: developer build", "Sandbox: on", "Plugin ids: not included"]) {
      if (!report.includes(line)) throw new Error(`the report lacks ${JSON.stringify(line)}:\n${report}`);
    }
    const user = userInfo().username;
    const forbidden = [profile, homedir(), origin, "http://", "https://", ...(user.length >= 3 ? [user] : [])];
    for (const text of forbidden) {
      if (report.includes(text)) throw new Error(`the report holds ${JSON.stringify(text)}:\n${report}`);
    }
    if (report.includes(pluginId)) throw new Error(`the report names ${pluginId} without being asked`);
    // Ticked, the report on screen is gathered again with the ids; unticked, without.
    await ui.eval(`document.querySelector(".diagnostics-plugin-ids").click(); true`);
    await waitFor("the plugin ids", async () => (await shown())?.includes(pluginId));
    await ui.eval(`document.querySelector(".diagnostics-plugin-ids").click(); true`);
    await waitFor("the plugin ids gone", async () => (await shown())?.includes("Plugin ids: not included"));
    // Copy puts exactly the text shown on the clipboard.
    await ui.eval(`(() => { window.__diagnosticsCopied = null; window.addEventListener("copy", (e) => { window.__diagnosticsCopied = e.clipboardData.getData("text/plain"); }, { once: true }); document.querySelector(".diagnostics-copy").click(); return true; })()`);
    const copied = await waitFor("the copy", () => ui.eval("window.__diagnosticsCopied"));
    if (copied !== (await shown())) throw new Error(`copied something else than the preview:\n${copied}`);
    await waitFor("Copied", () => ui.eval(`!!document.querySelector(".diagnostics-copied")`));
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

// Runs on the first-run checks' second profile, new and past "Skip": nothing was chosen,
// so every item holds the default the browser sends. Leaves the settings closed and what
// it changes at its default.
export const defaultsOnNewProfile = check("on a new profile every setting shows its default; one changed says so and its menu resets it", async () => {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
  await waitFor("the defaults", async () => (await uiState()).defaults !== null);
  try {
    // Every item of every page, and whether it holds its default (none for custom
    // items, which have no single value).
    const items = [];
    for (const page of JSON.parse(await ui.eval(`JSON.stringify(globalThis.settingsTree.pages().map((p) => p.id))`))) {
      await openSettingsPage(page);
      items.push(...JSON.parse(await ui.eval(`JSON.stringify([...document.querySelectorAll(".settings-page .setting-slot")].map((s) => [s.dataset.setting, s.dataset.default ?? null]))`)));
    }
    if (items.length < 40) throw new Error(`only ${items.length} items: ${items.map(([key]) => key).join(", ")}`);
    const changed = items.filter(([, atDefault]) => atDefault === "false").map(([key]) => key);
    if (changed.length) throw new Error(`not at their default on a new profile: ${changed.join(", ")}`);
    // A few of each kind, from each source of defaults, know theirs.
    const known = ["tabs/link-tabs", "tabs/memory-budget", "blocking/ad-blocking", "privacy/webrtc", "accessibility/density", "themes/glass", "chromium/", "gesture-", "sites/default-"];
    for (const key of known) {
      const found = items.filter(([k]) => k.includes(key));
      if (key === "tabs/memory-budget" && (await uiState()).settings.memoryBudgetMb === null) continue;
      if (!found.some(([, atDefault]) => atDefault === "true")) throw new Error(`${key}: ${JSON.stringify(found)}`);
    }
    // A list of choices marks its default option.
    await openSettingsPage("tabs");
    const slot = `[data-setting='tabs/link-tabs']`;
    const tagged = await ui.eval(`[...document.querySelectorAll("${slot} .choice")].filter((c) => c.querySelector(".setting-default")).map((c) => c.querySelector(".setting-label").firstChild.textContent).join("|")`);
    if (tagged !== "In a group with it") throw new Error(`the default option is marked on ${tagged || "none"}`);
    // Changed, the item is no longer at its default, and its menu puts it back.
    await command({ cmd: "set_link_tabs", links: "at_end" });
    await waitFor("changed", () => ui.eval(`document.querySelector("${slot}")?.dataset.default === "false"`));
    await rightClick(ui, await centerOf(ui, `${slot} .setting-text`));
    const menu = await openMenu("setting");
    await chooseItem(menu, "Reset to default");
    await waitFor("back to the default", async () => (await uiState()).settings.linkTabs === "in_group");
    await waitFor("shown as the default", () => ui.eval(`document.querySelector("${slot}")?.dataset.default === "true"`));
    // A switch changed names its default.
    await openSettingsPage("privacy");
    const toggle = `[data-setting='privacy/do-not-track']`;
    await ui.eval(`document.querySelector("${toggle} input").click(); true`);
    const hint = await waitFor("the default named", () => ui.eval(`document.querySelector("${toggle} .setting-default-hint")?.textContent ?? null`));
    if (hint !== "Default: Off") throw new Error(`the switch says ${hint}`);
    await ui.eval(`document.querySelector("${toggle} input").click(); true`);
    await waitFor("the switch back", () => ui.eval(`document.querySelector("${toggle}")?.dataset.default === "true"`));
  } finally {
    await command({ cmd: "set_link_tabs", links: "in_group" });
    await command({ cmd: "set_settings_open", open: false });
  }
});
