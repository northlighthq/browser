// Chromium's own switches and Settings › Chromium: what the profile's files cannot add
// to the switches, and the options the user may change.
//
// Order: "a Chromium feature chosen in the settings waits for the next start" runs last
// before the first restart (it chooses overlay scrollbars, which change pages' widths);
// "plant chrome://flags choices" is a step run while the browser is stopped, before that
// restart; the two checks after the restart read chrome://version, leave the active tab
// on a fixture page and put the option back to its default (which takes effect at the
// second restart). "choose a Chromium feature while stopped" is a step before the start in
// safe mode, and "safe mode starts Chromium without ..." runs in that start and resets
// the choice.

import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { targets, waitFor, Session, check, step, command, profile, stderr, ui, uiState } from "../lib/harness.mjs";

/**
 * Choices chrome://flags would write into `Local State`, each of which Chromium turns
 * into a switch the startup guard refuses on the real profile.
 */
const PLANTED_FLAGS = {
  "site-isolation-trial-opt-out@1": "--disable-site-isolation-trials",
  "ignore-gpu-blocklist": "--ignore-gpu-blocklist",
  "unsafely-treat-insecure-origin-as-secure": "--unsafely-treat-insecure-origin-as-secure",
};

// Not a check: writes chrome://flags choices into the stopped browser's `Local State`,
// as another program of the user could.
export const plantLabFlags = step(() => {
  const file = join(profile, "Local State");
  const state = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : {};
  (state.browser ??= {}).enabled_labs_experiments = Object.keys(PLANTED_FLAGS);
  state.browser.unsafely_treat_insecure_origin_as_secure = "http://planted.test";
  writeFileSync(file, JSON.stringify(state));
});

/**
 * The text of chrome://version's command line, read in a tab of the running browser.
 * A page cannot navigate itself to chrome://, so DevTools navigates the tab.
 */
export async function commandLine() {
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  const page = await waitFor("a fixture tab", async () => (await targets()).find((t) => t.url === `${origin}/one.html`));
  const s = new Session(page.webSocketDebuggerUrl);
  try {
    await s.send("Page.navigate", { url: "chrome://version" });
    return await waitFor("chrome://version's command line", () =>
      s.eval(`document.title === "About Version" && document.getElementById("command_line")?.textContent`));
  } finally {
    await s.send("Page.navigate", { url: `${origin}/one.html` }).catch(() => {});
    s.close();
  }
}

export const labFlagsAddNoSwitch = check("chrome://flags choices in the profile add no switch", async () => {
  const line = await commandLine();
  if (!line.includes("--no-experiments")) throw new Error(`no --no-experiments in ${line}`);
  const added = ["--flag-switches-begin", ...Object.values(PLANTED_FLAGS)].filter((s) => line.includes(s));
  if (added.length) throw new Error(`the profile added ${added.join(", ")}`);
});

const OPTION = "overlay-scrollbars";

/** The width the classic scrollbar takes from a fixture page made taller than the window. */
async function scrollbarWidth() {
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  const page = await waitFor("a fixture tab", async () => (await targets()).find((t) => t.url === `${origin}/one.html`));
  const s = new Session(page.webSocketDebuggerUrl);
  try {
    await waitFor("page loaded", () => s.eval("document.readyState === 'complete'"));
    return await s.eval(`document.body.style.minHeight = "5000px";
      new Promise((r) => requestAnimationFrame(() => r(innerWidth - document.documentElement.clientWidth)))`);
  } finally {
    s.close();
  }
}

const option = async (id) => (await uiState()).chromium?.options.find((o) => o.id === id);
const savedChoices = () => {
  try { return JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).chromium ?? {}; } catch { return null; }
};

export const optionWaitsForRestart = check("a Chromium feature chosen in the settings waits for the next start; refused ones cannot be chosen", async () => {
  const classic = await scrollbarWidth();
  if (!(classic > 0)) throw new Error(`the page's scrollbar takes ${classic} px before the option is chosen`);
  await command({ cmd: "set_settings_open", open: true });
  try {
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.innerText.includes("Chromium")).click()`);
    const row = `[data-setting='chromium/${OPTION}']`;
    await waitFor("the option's row", () => ui.eval(`!!document.querySelector(${JSON.stringify(row)})`));
    await ui.eval(`[...document.querySelectorAll(${JSON.stringify(row + " .segment")})].find((b) => b.innerText === "On").click()`);
    await waitFor("the option on and waiting for a restart", async () => {
      const o = await option(OPTION);
      return o?.choice === true && o.pending;
    });
    await waitFor("the choice saved", () => savedChoices()?.[OPTION] === true);
    // The list of what cannot be changed is shown, with the sandbox switches in it.
    const refused = await ui.eval(`document.querySelector("[data-setting='chromium/refused']")?.innerText ?? ""`);
    if (!refused.includes("no-sandbox") || !refused.includes("disable-site-isolation-trials")) {
      throw new Error(`the refused list shows ${JSON.stringify(refused.slice(0, 200))}`);
    }
    // Neither a refused name nor an unknown one is taken, however the command names it.
    for (const id of ["no-sandbox", "--disable-site-isolation-trials", "SitePerProcess", "site-isolation-trial-opt-out@1", "enable-features", "made-up"]) {
      const answer = await command({ cmd: "set_chromium_option", id, on: true });
      if (!String(answer).startsWith("ERR")) throw new Error(`${id} was accepted: ${answer}`);
    }
    const saved = savedChoices();
    if (JSON.stringify(saved) !== JSON.stringify({ [OPTION]: true })) throw new Error(`settings.json holds ${JSON.stringify(saved)}`);
    // A preference applies at once, in every session, without a warning from CEF.
    await command({ cmd: "set_chromium_option", id: "javascript-optimizers", on: false });
    await waitFor("the preference off", async () => (await option("javascript-optimizers"))?.choice === false);
    await command({ cmd: "set_chromium_option", id: "javascript-optimizers", on: null });
    if (stderr.includes("javascript_optimizer")) throw new Error("CEF refused the JavaScript optimizer preference");
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
  // Nothing changes before the restart.
  const now = await scrollbarWidth();
  if (now !== classic) throw new Error(`the scrollbar takes ${now} px instead of ${classic} px before the restart`);
});

export const optionAppliedAfterRestart = check("a Chromium feature chosen before a restart applies after it", async () => {
  const line = await commandLine();
  const enabled = line.match(/--enable-features=(\S+)/g)?.at(-1) ?? "";
  if (!enabled.split(/[=,]/).includes("OverlayScrollbar")) throw new Error(`OverlayScrollbar is not enabled: ${enabled}`);
  const width = await scrollbarWidth();
  if (width !== 0) throw new Error(`the scrollbar still takes ${width} px`);
  await command({ cmd: "set_settings_open", open: true });
  try {
    const o = await waitFor("the option's state", () => option(OPTION));
    if (o.choice !== true || o.pending) throw new Error(`the option shows ${JSON.stringify(o)}`);
    // Back to its default, from the next start on.
    await command({ cmd: "set_chromium_option", id: OPTION, on: null });
    await waitFor("the option back to its default, waiting for a restart", async () => {
      const o = await option(OPTION);
      return o?.choice === null && o.pending;
    });
    await waitFor("the choice removed from settings.json", () => savedChoices() && !(OPTION in savedChoices()));
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

// Not a check: chooses overlay scrollbars in the stopped browser's settings.json, as the
// settings would, before the start in safe mode.
export const chooseWhileStopped = step(() => {
  const file = join(profile, "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.chromium = { [OPTION]: true };
  writeFileSync(file, JSON.stringify(settings));
});

export const safeModeSkipsFeatures = check("safe mode starts Chromium without the Chromium features chosen in the settings", async () => {
  const line = await commandLine();
  if (line.includes("OverlayScrollbar")) throw new Error(`OverlayScrollbar is on the command line in safe mode: ${line}`);
  const width = await scrollbarWidth();
  if (!(width > 0)) throw new Error(`the scrollbar takes ${width} px in safe mode`);
  await command({ cmd: "set_settings_open", open: true });
  try {
    const state = await waitFor("the category's state", async () => (await uiState()).chromium);
    const o = state.options.find((x) => x.id === OPTION);
    // The choice is kept, and shown as waiting for a start out of safe mode.
    if (!state.safeMode || o?.choice !== true || !o.pending) throw new Error(`the category shows ${JSON.stringify({ safeMode: state.safeMode, o })}`);
    await command({ cmd: "reset_chromium_options" });
    await waitFor("the choice removed from settings.json", () => savedChoices() && !(OPTION in savedChoices()));
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});
