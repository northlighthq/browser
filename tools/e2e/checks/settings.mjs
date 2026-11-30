// Settings: the settings view, the search engine and download folder, and the theme.
//
// Order: none. Both checks put back what they change (DuckDuckGo, the default download
// folder, the dark theme), which the search checks rely on.

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { profile, stderr, waitFor, check, ui, uiState, command } from "../lib/harness.mjs";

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
