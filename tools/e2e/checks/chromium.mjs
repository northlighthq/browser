// Chromium's own switches: what the profile's files cannot add to them.
//
// Order: "plant chrome://flags choices" is a step run while the browser is stopped,
// before the first restart; "chrome://flags choices in the profile add no switch" runs
// after that restart and leaves the active tab on a fixture page.

import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { targets, waitFor, Session, check, step, command, profile } from "../lib/harness.mjs";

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
