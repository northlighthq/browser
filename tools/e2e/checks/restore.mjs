// Restoring tabs between runs (ADR 0048) and the safe mode after failed starts.
//
// Order: after the safe-mode checks, last; the windows check after those. Relies on the Passwords keyring that
// passwords.mjs created with `vaultPassword` (the session's key is written at its
// unlocks). Restarts the browser several times, kills it with SIGKILL on purpose, and
// leaves it running normally on the same profile.

import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { origin, vaultPassword } from "../lib/fixtures.mjs";
import { sleep, profile, child, exited, stderr, waitFor, check, relaunch, uiState, command, ui, surf } from "../lib/harness.mjs";
import { typeInPasswordCard, clickInPasswordCard, passwordCardGone } from "./passwords.mjs";
import { uiTargets, newWindowUi, stateOf, closeWindow } from "./windows.mjs";

/** Only ever in the addresses of normal tabs, which are kept sealed. */
const keptToken = `restorekept${Math.random().toString(16).slice(2, 12)}`;
const shownToken = `restoreshown${Math.random().toString(16).slice(2, 12)}`;
/** Only ever in a private tab's address, which is never kept. */
const privateToken = `restoreprivate${Math.random().toString(16).slice(2, 12)}`;

const sessionDir = () => join(profile, "session");
const current = () => join(sessionDir(), "current");
const waitingFiles = () => (existsSync(sessionDir()) ? readdirSync(sessionDir()).filter((f) => f.startsWith("waiting-")) : []);
const tabWith = (state, token) => state.tabs.find((t) => t.url.includes(token));

/** Ends the browser with SIGKILL, as a crash would, and waits for it to be gone. */
const kill = async () => {
  // Both DevTools connections open first: one still connecting when the browser dies
  // would fail with nobody waiting for it.
  await Promise.all([ui.open, surf.open]);
  await uiState();
  child.kill("SIGKILL");
  const { signal } = await Promise.race([exited, sleep(8000).then(() => ({ signal: "timeout" }))]);
  if (signal !== "SIGKILL") throw new Error(`the browser did not end by the kill: ${signal}`);
};

/** Closes the window and waits for a clean exit. */
export const closeCleanly = async () => {
  await command({ cmd: "close_window" }).catch((e) => {
    if (!e.message.includes("connection closed")) throw e;
  });
  const { code, signal } = await Promise.race([exited, sleep(15000).then(() => ({ code: "timeout" }))]);
  if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);
};

/** Waits until the session's thread has written a session newer than `after` (ms). */
const writtenAfter = (after) =>
  waitFor("the session written", () => existsSync(current()) && statSync(current()).mtimeMs > after, 15000);

/** Restores the offered tabs, unlocking the saved passwords on the way. */
export const restoreWithUnlock = async () => {
  const offer = (await uiState()).sessionRestore.offer;
  if (!offer?.locked) throw new Error(`the offer does not say it needs an unlock: ${JSON.stringify(offer)}`);
  await command({ cmd: "restore_session", answer: "restore" });
  await typeInPasswordCard(0, vaultPassword);
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
  await waitFor("the offer answered", async () => (await uiState()).sessionRestore.offer === null, 15000);
};

export const savedSealed = check("open tabs are saved sealed: no address or private tab in plain form", async () => {
  await command({ cmd: "open_tab", url: `${origin}/one.html?${keptToken}` });
  await command({ cmd: "new_private_tab" });
  await command({ cmd: "navigate", input: `${origin}/two.html?${privateToken}` });
  await waitFor("private tab loaded", async () => tabWith(await uiState(), privateToken));
  // Any write that holds the last tab is later than this.
  const before = Date.now();
  await command({ cmd: "open_tab", url: `${origin}/two.html?${shownToken}` });
  await waitFor("shown tab active", async () => {
    const s = await uiState();
    return tabWith(s, shownToken)?.id === s.active;
  });
  await writtenAfter(before);
  await waitFor("saved said in the state", async () => (await uiState()).sessionRestore.saved);
  const bytes = readFileSync(current());
  if (!bytes.subarray(0, 8).equals(Buffer.from("NLSESSF\0"))) throw new Error("the session file is not a sealed one");
  // Every file of the session and the run record, whatever their state.
  const files = [...readdirSync(sessionDir()).map((f) => join(sessionDir(), f)), join(profile, "run-state.json")];
  const needles = [keptToken, shownToken, privateToken, "127.0.0.1", "localhost"].flatMap((t) => [Buffer.from(t), Buffer.from(t, "utf16le")]);
  const hits = files.filter((f) => existsSync(f) && needles.some((n) => readFileSync(f).includes(n)));
  if (hits.length) throw new Error(`found in ${hits.map((f) => f.slice(profile.length + 1)).join(", ")}`);
});

export const restoredAfterCleanExit = check("after a clean restart the tabs are offered, restored after an unlock, asleep but the shown one, without private tabs", async () => {
  await closeCleanly();
  await relaunch(`${origin}/one.html`);
  const offer = await waitFor("the offer", async () => (await uiState()).sessionRestore.offer);
  if (offer.unclean || !offer.shown) throw new Error(`offer: ${JSON.stringify(offer)}`);
  if (tabWith(await uiState(), keptToken)) throw new Error("tabs came back before the user asked");
  await restoreWithUnlock();
  const s = await waitFor("restored tabs", async () => {
    const s = await uiState();
    return tabWith(s, keptToken) && tabWith(s, shownToken) ? s : null;
  });
  const shown = tabWith(s, shownToken);
  if (s.active !== shown.id) throw new Error("the tab shown when the browser closed is not shown");
  if (!tabWith(s, keptToken).sleeping) throw new Error("a background tab was loaded instead of left asleep");
  if (tabWith(s, privateToken)) throw new Error("a private tab came back");
  // Restored files go; the restored tabs are this run's session from now on.
  await waitFor("waiting sessions removed", () => waitingFiles().length === 0);
  if (!existsSync(current())) throw new Error("the restored tabs were not written as this run's session");
});

export const restoredAfterKill = check("after the browser is killed the offer says it did not close properly, and restores", async () => {
  await kill();
  await relaunch(`${origin}/one.html`);
  const offer = await waitFor("the offer", async () => (await uiState()).sessionRestore.offer);
  if (!offer.unclean) throw new Error(`the offer does not say the browser did not close properly: ${JSON.stringify(offer)}`);
  if (!stderr.includes("did not close properly")) throw new Error("stderr does not say it");
  await restoreWithUnlock();
  await waitFor("restored tabs", async () => tabWith(await uiState(), shownToken));
});

export const crashLoopSafeMode = check("three failed starts in a row start the browser in safe mode, with a way back", async () => {
  // The run of the check before was killed: two more failed starts.
  await kill();
  for (let i = 0; i < 2; i++) {
    await relaunch(`${origin}/one.html`);
    await kill();
  }
  const before = stderr.length;
  await relaunch(`${origin}/one.html`);
  const s = await waitFor("the crash-loop notice", async () => {
    const s = await uiState();
    return s.sessionRestore.crashLoop !== null ? s : null;
  });
  if (!s.safeMode) throw new Error("not in safe mode");
  if (s.sessionRestore.crashLoop < 3) throw new Error(`failed starts: ${s.sessionRestore.crashLoop}`);
  if (!stderr.slice(before).includes("failed to start")) throw new Error("stderr does not say why safe mode is on");
  // "Start normally next time" forgets the failed starts: even if this run fails too,
  // the next start is a normal one.
  await command({ cmd: "dismiss_crash_loop", start_normally: true });
  await waitFor("notice hidden", async () => (await uiState()).sessionRestore.crashLoop === null);
  await waitFor("failed starts forgotten", () => JSON.parse(readFileSync(join(profile, "run-state.json"), "utf8")).failed.length === 0);
  await kill();
  await relaunch(`${origin}/one.html`);
  const after = await uiState();
  if (after.safeMode || after.sessionRestore.crashLoop !== null) throw new Error("still in safe mode after asking for a normal start");
  // Left running normally, with nothing waiting to be answered.
  await command({ cmd: "restore_session", answer: "discard" });
  await waitFor("offer gone", async () => (await uiState()).sessionRestore.offer === null);
});

/** Only ever in the address of a tab in a second window, kept sealed. */
const windowToken = `restorewindow${Math.random().toString(16).slice(2, 12)}`;

/** Only ever in the address of a tab in the first window, kept sealed. */
const firstWindowToken = `restorefirst${Math.random().toString(16).slice(2, 12)}`;

export const restoredWindows = check("Quit keeps every window; restoring brings back the second where it was, with its tab; closing the last window quits", async () => {
  await command({ cmd: "open_tab", url: `${origin}/two.html?${firstWindowToken}` });
  await waitFor("the first window's tab listed", async () => tabWith(await uiState(), firstWindowToken));
  const before = await uiTargets();
  await command({ cmd: "open_tab", url: `${origin}/one.html?${windowToken}` });
  const tab = await waitFor("the tab listed", async () => tabWith(await uiState(), windowToken));
  // Grab offset 60, 60: the window goes to 100, 50, inside the 1400 x 900 display.
  await command({ cmd: "move_tabs_to_new_window", ids: [tab.id], screen: [160, 110] });
  const second = await newWindowUi(before);
  await waitFor("the tab in the second window", async () => (await stateOf(second.session)).active === tab.id);
  const placed = await second.session.eval("[screenX, screenY, outerWidth, outerHeight]");
  if (placed[0] !== 100 || placed[1] !== 50) throw new Error(`the second window is at ${placed}, not 100,50`);
  second.session.close();
  // The first window activated last: its tabs come back into the window a start opens.
  await command({ cmd: "focus_address_bar" });
  await waitFor("the first window focused", () => ui.eval("document.hasFocus()"));
  // Quit from the first window ends the browser with both windows open.
  await command({ cmd: "quit" }).catch((e) => {
    if (!e.message.includes("connection closed")) throw e;
  });
  const { code, signal } = await Promise.race([exited, sleep(15000).then(() => ({ code: "timeout" }))]);
  if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);

  await relaunch(`${origin}/one.html`);
  await waitFor("the offer", async () => (await uiState()).sessionRestore.offer);
  const relaunched = await uiTargets();
  await restoreWithUnlock();
  const restored = await newWindowUi(relaunched);
  try {
    const s = await waitFor("the second window's tab back", async () => {
      const s = await stateOf(restored.session);
      return tabWith(s, windowToken)?.id === s.active ? s : null;
    }, 15000);
    if (s.tabs.length !== 1) throw new Error(`the second window has ${s.tabs.length} tabs`);
    if (tabWith(await uiState(), windowToken)) throw new Error("the second window's tab came back in the first window");
    if (!tabWith(await uiState(), firstWindowToken)) throw new Error("the first window's tabs did not come back");
    const bounds = await restored.session.eval("[screenX, screenY, outerWidth, outerHeight]");
    if (bounds.join() !== placed.join()) throw new Error(`the second window came back at ${bounds}, not ${placed}`);
  } finally {
    await closeWindow(restored);
  }
  // The last window closing ends the browser cleanly.
  await closeCleanly();
  // Left running normally, with nothing waiting to be answered.
  await relaunch(`${origin}/one.html`);
  await command({ cmd: "restore_session", answer: "discard" });
  await waitFor("offer gone", async () => (await uiState()).sessionRestore.offer === null);
});
