// The first-run flow: shown over the window on a new profile, walked step by step (the
// keyboard, the keyring postponed, the import step, a theme and the startup choice
// saved, the read-only summary and the scriptlet choice), shown only once, and ended
// at once by "Skip".
//
// Order: near the end, while the browser is stopped and started again around them, on
// two new profiles of their own (the suite's is seeded as onboarded, lib/fixtures.mjs).
// `newProfile` needs the browser stopped and starts it on the first; the checks up to
// `summaryEnds` walk the flow in order there. `shownOnce` runs after a restart on the
// same profile; `secondProfile` needs the browser stopped and starts it on the second,
// where `shownAgainAfterQuit` runs after the window was closed on the first step and
// the browser started again, and then `skipEnds`; `backToProfile` needs the browser stopped, removes the second
// profile and points the next start at the suite's profile again. `importStep` (Linux)
// finds the other browsers' fixture profiles that checks/import.mjs wrote.

import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { centerOf, leftClick } from "../lib/input.mjs";
import { keyReaches, nativeClickUi, nativeKeyboard } from "../lib/keyboard.mjs";
import { Session, Skipped, check, child, command, display, profile, relaunch, sleep, step, targets, ui, uiState, useProfile, waitFor } from "../lib/harness.mjs";
import { clickInPasswordCard, drawnPassword, passwordCardGone } from "./passwords.mjs";

/** The suite's profile while these checks use their own. */
let suiteProfile = null;

const stopped = () => {
  if (child.exitCode === null && child.signalCode === null) throw new Error("the browser is still running");
};

/** Starts the browser on a new, empty throwaway profile, with the suite's filter lists so nothing is downloaded. */
const startOnNewProfile = async () => {
  stopped();
  const fresh = mkdtempSync(join(tmpdir(), "browser-e2e-onboarding-"));
  cpSync(join(suiteProfile ?? profile, "filter-lists"), join(fresh, "filter-lists"), { recursive: true });
  const before = useProfile(fresh);
  if (suiteProfile) rmSync(before, { recursive: true, force: true });
  else suiteProfile = before;
  await relaunch(`${origin}/one.html`);
};

/** The settings file of the profile in use, or null while there is none. */
const savedSettings = () => {
  const file = join(profile, "settings.json");
  return existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : null;
};

const shownStep = () => ui.eval(`document.querySelector(".onboarding-step")?.dataset.step ?? null`);

/** Clicks `selector` in the UI page with DevTools input, as a pointer would. */
const clickUi = async (selector) => leftClick(ui, await centerOf(ui, selector));

/** Moves on with the flow's forward button, to step `to`. */
const next = async (to) => {
  await clickUi("#onboarding-next");
  await waitFor(`the ${to} step`, async () => (await shownStep()) === to);
};

// Not a check: starts the browser on a new profile, which shows the flow.
export const newProfile = step(startOnNewProfile);

export const shownOverThePages = check("a new profile opens on the first-run flow over the pages, with Skip at hand", async () => {
  const s = await waitFor("the flow", async () => {
    const st = await uiState();
    return st.onboarding ? st : null;
  });
  if (!s.settingsOpen) throw new Error("the flow is not over the pages");
  if ((await shownStep()) !== "welcome") throw new Error(`it starts at ${await shownStep()}`);
  if (!(await ui.eval(`!!document.querySelector("#onboarding-skip")?.getClientRects().length`))) throw new Error("no Skip");
  if (await ui.eval(`!!document.querySelector(".tab, .settings")`)) throw new Error("the tab list or the settings show beside it");
  // Pending until it ends, on disk from the start: CEF's own profile, which tells a used
  // profile apart, exists from now on.
  const saved = savedSettings();
  if (saved?.onboarded !== false) throw new Error(`not recorded as pending: ${JSON.stringify(saved?.onboarded)}`);
});

export const keyboard = check("the first-run flow keeps the keyboard and answers it, and Escape does not end it", async () => {
  if (!display) throw new Skipped("needs the isolated display for the real keyboard");
  const keys = nativeKeyboard();
  // On the bare display no window manager hands the window the keyboard when it opens,
  // so a click does, as it would for a user whose window opened without it.
  await nativeClickUi(await centerOf(ui, "#onboarding-next"));
  await waitFor("the keyring step", async () => (await shownStep()) === "passwords");
  await waitFor("its title focused", () => ui.eval(`document.activeElement?.id === "onboarding-title"`));
  // A page loading in the hidden tab does not take the keyboard from the flow.
  await command({ cmd: "navigate", input: `${origin}/two.html` });
  await waitFor("the page loaded", async () => (await uiState()).tabs.some((t) => t.url.endsWith("/two.html") && !t.loading));
  const page = await waitFor("its target", async () => (await targets()).find((t) => t.url.endsWith("/two.html")));
  const session = new Session(page.webSocketDebuggerUrl);
  try {
    const reached = await keyReaches(keys, { ui, page: session });
    if (reached !== "ui") throw new Error(`a key reached ${reached ?? "no document"}, not the flow`);
  } finally {
    session.close();
  }
  keys.press("Escape");
  await sleep(600);
  if (!(await uiState()).onboarding || (await shownStep()) !== "passwords") throw new Error("Escape ended or moved the flow");
  // Tab walks into the step, then to its buttons.
  keys.press("Tab");
  await waitFor("the step's first control focused", () => ui.eval(`document.activeElement?.classList.contains("passwords-create") === true`));
  // The bar under the step comes next, in its order: Skip, the steps, Back, Next.
  const walked = [];
  for (let n = 0; n < 9; n++) {
    keys.press("Tab");
    await sleep(80);
    walked.push(await ui.eval(`document.activeElement?.id || document.activeElement?.dataset.step || ""`));
  }
  const expected = ["onboarding-skip", "welcome", "passwords", "import", "look", "session", "protections", "onboarding-back", "onboarding-next"];
  if (walked.join() !== expected.join()) throw new Error(`Tab walked ${walked.join(", ")}`);
  keys.press("shift+Tab");
  keys.press("Return");
  await waitFor("back at the welcome", async () => (await shownStep()) === "welcome");
  // Back, which had the keyboard, is not shown on the welcome: its button takes it.
  await waitFor("the forward button focused", () => ui.eval(`document.activeElement?.id === "onboarding-next"`));
  keys.press("Return");
  await waitFor("the keyring step again", async () => (await shownStep()) === "passwords");
});

export const importStep = check("the import step lists other browsers' profiles only when asked", async () => {
  if ((await shownStep()) !== "import") throw new Error(`at ${await shownStep()}`);
  // Nothing was looked for before the user asked.
  if (await ui.eval(`globalThis.importState?.scanned === true`)) throw new Error("the browsers were looked for on their own");
  await clickUi("#import-scan");
  const found = await waitFor("the profiles found", () => ui.eval(`globalThis.importState?.scanned ? importState.profiles.length : null`), 20000);
  if (found < 1) throw new Error("no fixture profile was found");
  if (!(await ui.eval(`document.querySelectorAll(".onboarding .import-profile").length`))) throw new Error("the profiles are not listed");
});

export const keyringPostponed = check("the keyring step opens the vault's own card and can be postponed", async () => {
  if ((await shownStep()) === "welcome") await next("passwords");
  if ((await shownStep()) !== "passwords") throw new Error(`at ${await shownStep()}`);
  if ((await uiState()).passwords.created) throw new Error("a new profile has a Passwords keyring");
  if ((await ui.eval(`document.querySelector("#onboarding-next").textContent`)) !== "Not now") throw new Error("no way to postpone");
  await clickUi(".onboarding .passwords-create");
  await waitFor("the vault card", async () => (await drawnPassword())?.text.includes("Type it again"));
  await clickInPasswordCard("button", "Cancel");
  await passwordCardGone();
  await next("import");
  if ((await uiState()).passwords.created) throw new Error("postponing made a keyring");
});

export const themeApplies = check("a theme chosen in the first-run flow applies at once and is saved", async () => {
  // The import step is left where the check before it ended (or skipped on Windows).
  if ((await shownStep()) === "import") await next("look");
  if ((await shownStep()) !== "look") throw new Error(`at ${await shownStep()}`);
  const ground = () => ui.eval(`document.body.style.getPropertyValue("--ground")`);
  const before = await ground();
  await clickUi(`.onboarding [data-theme="builtin.fjord"]`);
  await waitFor("the theme in use", async () => (await uiState()).theme.id === "builtin.fjord");
  // The flow itself is drawn in it at once: the step is its preview.
  await waitFor("the flow drawn in it", async () => (await ground()) !== before);
  const saved = await waitFor("saved", () => savedSettings()?.theme === "builtin.fjord" && savedSettings());
  if (saved.onboarded !== false) throw new Error(`saved mid-flow as onboarded: ${saved.onboarded}`);
});

export const sessionModeSaved = check("the startup choice made in the first-run flow is saved", async () => {
  await next("session");
  const choice = `[data-setting="startup/restore-session"] .choice:nth-child(2)`;
  if (!(await ui.eval(`document.querySelector(${JSON.stringify(choice)})?.textContent.includes("After a crash only")`))) {
    throw new Error("no startup choice in the step");
  }
  await clickUi(choice);
  await waitFor("the mode in use", async () => (await uiState()).sessionRestore.mode === "after_crash");
  await waitFor("saved", () => savedSettings()?.restore_session === "after_crash");
});

export const summaryEnds = check("the summary only shows what is blocked, suggestions and scriptlets are choices there, both off, and the last step ends the flow for good", async () => {
  await next("protections");
  const shown = await ui.eval(`(() => {
    const body = document.querySelector(".onboarding-body");
    const summary = body.querySelector(".onboarding-protections");
    return { rows: summary.querySelectorAll("li").length, controls: summary.querySelectorAll("input, select, [role=switch], button").length,
      choices: [...body.querySelectorAll("input, select, [role=switch], button")].map((c) => c.closest("[data-setting]")?.dataset.setting ?? "?"),
      text: body.innerText };
  })()`);
  if (shown.rows < 5 || shown.controls !== 0 || JSON.stringify(shown.choices) !== JSON.stringify(["search/remote-suggestions", "privacy/scriptlets"])) {
    throw new Error(`summary: ${JSON.stringify(shown)}`);
  }
  for (const what of ["Ads and trackers", "Global Privacy Control", "Third-party cookies", "uBlock Origin", "GitHub", "GPL"]) {
    if (!shown.text.includes(what)) throw new Error(`the step leaves out ${what}`);
  }
  // Scriptlets are off on a new profile; the choice turns them on (from the fixture
  // server) and off again, as the settings do.
  if (await ui.eval(`document.querySelector("[data-setting='search/remote-suggestions'] input").checked`)) throw new Error("suggestions are on by default");
  const toggle = "[data-setting='privacy/scriptlets'] input";
  if (await ui.eval(`document.querySelector(${JSON.stringify(toggle)}).checked`)) throw new Error("scriptlets are on by default");
  await clickUi(toggle);
  await waitFor("scriptlets in use", async () => {
    const st = (await uiState()).settings.filters.scriptlets;
    return st.enabled && st.version === "test";
  });
  await waitFor("the status shown", () => ui.eval(`(document.querySelector("[data-setting='privacy/scriptlets-status']")?.innerText ?? "").includes("In use")`));
  await waitFor("saved on", () => savedSettings()?.scriptlets === true);
  await clickUi(toggle);
  await waitFor("scriptlets off", async () => {
    const st = (await uiState()).settings.filters.scriptlets;
    return !st.enabled && st.version === null;
  });
  await waitFor("saved off", () => savedSettings()?.scriptlets === false);
  if ((await ui.eval(`document.querySelector("#onboarding-next").textContent`)) !== "Start browsing") throw new Error("no way to finish");
  await clickUi("#onboarding-next");
  await waitFor("the pages", async () => {
    const s = await uiState();
    return !s.onboarding && !s.settingsOpen;
  });
  await waitFor("the tab list", () => ui.eval(`!!document.querySelector(".tab") && !document.querySelector(".onboarding")`));
  await waitFor("recorded as done", () => savedSettings()?.onboarded === true);
  const saved = savedSettings();
  if (saved.theme !== "builtin.fjord" || saved.restore_session !== "after_crash") throw new Error(`choices lost: ${JSON.stringify(saved)}`);
});

export const shownOnce = check("the first-run flow is not shown again after a restart", async () => {
  await waitFor("the window", async () => (await uiState()).tabs.length > 0);
  // Long enough for the window to have opened it.
  await sleep(1500);
  const s = await uiState();
  if (s.onboarding || s.settingsOpen) throw new Error(`shown again: ${JSON.stringify({ onboarding: s.onboarding, settingsOpen: s.settingsOpen })}`);
  if (s.theme.id !== "builtin.fjord") throw new Error(`the theme came back as ${s.theme.id}`);
});

// Not a check: starts the browser on a second new profile, for Skip.
export const secondProfile = step(startOnNewProfile);

export const shownAgainAfterQuit = check("a first-run flow left by quitting on its first step is shown again at the next start", async () => {
  const s = await waitFor("the flow", async () => {
    const st = await uiState();
    return st.onboarding ? st : null;
  });
  if ((await shownStep()) !== "welcome") throw new Error(`it starts at ${await shownStep()}`);
  if (savedSettings()?.onboarded !== false) throw new Error("recorded as done by quitting");
  if (!s.settingsOpen) throw new Error("the flow is not over the pages");
});

export const skipEnds = check("Skip ends the first-run flow at once and records it, changing nothing else", async () => {
  await waitFor("the flow", async () => (await uiState()).onboarding);
  await clickUi("#onboarding-skip");
  await waitFor("the pages", async () => {
    const s = await uiState();
    return !s.onboarding && !s.settingsOpen;
  });
  const saved = await waitFor("recorded as done", () => savedSettings()?.onboarded === true && savedSettings());
  if (saved.theme !== "builtin.default" || saved.restore_session !== "every_start") throw new Error(`skipping changed settings: ${JSON.stringify(saved)}`);
});

// Not a check: removes the second profile and points the next start at the suite's.
export const backToProfile = step(() => {
  stopped();
  if (!suiteProfile) throw new Error("no new profile was started");
  rmSync(useProfile(suiteProfile), { recursive: true, force: true });
  suiteProfile = null;
});
