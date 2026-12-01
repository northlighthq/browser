// Settings: the settings view, the search engine and download folder, the theme, and the
// keyboard focus when the settings open and close.
//
// Order: none. The checks put back what they change (DuckDuckGo, the default download
// folder, the dark theme, the settings closed), which the search checks rely on. The
// focus check needs the isolated display and xdotool (lib/keyboard.mjs); it leaves the
// active tab on Fixture One.

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { profile, sleep, stderr, waitFor, check, ui, uiState, command } from "../lib/harness.mjs";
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
