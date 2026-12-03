// Shutdown: closing the last tab ends the browser cleanly, and what the profile holds
// afterwards.
//
// Order: last. "closing every tab exits the browser" ends the browser; the two checks
// after it read the profile it left and need the private token (sessions.mjs) and the
// saved login (passwords.mjs) to have been used.

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { origin, privateToken, loginPassword, loginUser, lockedPassword, lockedUser, vaultPassword, sealedToken, sealedPage } from "../lib/fixtures.mjs";
import { sleep, profile, child, exited, stderr, waitFor, check, step, relaunch, uiState, command } from "../lib/harness.mjs";

export const cleanExit = check("closing every tab exits the browser cleanly", async () => {
  // With DevTools open, which close with their tab.
  await command({ cmd: "toggle_dev_tools" });
  await waitFor("DevTools open", async () => (await uiState()).dockOpen);
  // Closing the last tab ends the browser, and with it the connection that would answer.
  for (const tab of (await uiState()).tabs) {
    await command({ cmd: "close_tab", id: tab.id }).catch((e) => {
      if (!e.message.includes("connection closed")) throw e;
    });
  }
  const { code, signal } = await Promise.race([exited, sleep(8000).then(() => ({ code: "timeout" }))]);
  if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);
});

export const noPrivateTraces = check("nothing a private tab saw was written to the profile", async () => {
  if (child.exitCode === null) throw new Error("the browser is still running");
  // The token was only ever in private tabs: in a URL, a cookie and page titles.
  const needles = [Buffer.from(privateToken), Buffer.from(privateToken, "utf16le")];
  const hits = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, e.name);
      if (e.isDirectory()) walk(path);
      else if (e.isFile() && needles.some((n) => readFileSync(path).includes(n))) hits.push(path.slice(profile.length + 1));
    }
  };
  walk(profile);
  if (hits.length) throw new Error(`found in ${hits.join(", ")}`);
});

export const noChromiumHistory = check("Chromium's history database is gone after exit", async () => {
  if (child.exitCode === null) throw new Error("the browser is still running");
  // With history.saving_disabled it keeps no visited address, but Chromium records every
  // download in it (the downloads check made one); the browser removes it after
  // shutdown (see privacy::CHROMIUM_HISTORY_FILES).
  for (const name of ["History", "History-journal"]) {
    if (existsSync(join(profile, "Default", name))) throw new Error(`Default/${name} is still there`);
  }
});

export const noPlainPasswords = check("the profile holds no saved password, no keyring password and no typed user name in plain form", async () => {
  if (child.exitCode === null) throw new Error("the browser is still running");
  // The user name too: Chromium's own form history ("Web Data") is turned off with
  // autofill.profile_enabled (see ADR 0014 and docs/privacy.md).
  // The login saved while locked too, which went through the queue (see passwords.mjs).
  const needles = [loginPassword, vaultPassword, loginUser, lockedPassword, lockedUser].flatMap((t) => [Buffer.from(t), Buffer.from(t, "utf16le")]);
  const hits = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, e.name);
      if (e.isDirectory()) walk(path);
      else if (e.isFile() && needles.some((n) => readFileSync(path).includes(n))) hits.push(path.slice(profile.length + 1));
    }
  };
  walk(profile);
  if (hits.length) throw new Error(`found in ${hits.join(", ")}`);
  if (!existsSync(join(profile, "passwords")) || !readdirSync(join(profile, "passwords")).some((f) => f.endsWith(".logins"))) {
    throw new Error("no saved-logins file was written, so the search proves nothing");
  }
});

export const windowCloseExits = check("closing the window with tabs open exits the browser cleanly", async () => {
  if (!(await uiState()).tabs.length) throw new Error("no tab is open, so this is not the case it checks");
  await command({ cmd: "close_window" }).catch((e) => {
    if (!e.message.includes("connection closed")) throw e;
  });
  const { code, signal } = await Promise.race([exited, sleep(15000).then(() => ({ code: "timeout" }))]);
  if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);
});

export const noSealedTraces = check("a protected container's cookies and tab addresses are only on disk sealed", async () => {
  if (child.exitCode === null) throw new Error("the browser is still running");
  // The cookie value and the page were only ever in the protected container, which was
  // unlocked with that page open when the browser closed.
  const needles = [sealedToken, sealedPage].flatMap((t) => [Buffer.from(t), Buffer.from(t, "utf16le")]);
  const hits = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, e.name);
      if (e.isDirectory()) walk(path);
      else if (e.isFile() && needles.some((n) => readFileSync(path).includes(n))) hits.push(path.slice(profile.length + 1));
    }
  };
  walk(profile);
  if (hits.length) throw new Error(`found in ${hits.join(", ")}`);
  const sealed = join(profile, "sealed");
  if (!existsSync(sealed) || !readdirSync(sealed).some((f) => f.endsWith(".state"))) {
    throw new Error("no sealed state was written, so the search proves nothing");
  }
});

// Not a check: starts the browser again on the profile the checks above searched, for
// the checks of what lasts across a restart.
export const restart = step(() => relaunch(`${origin}/one.html`));

// Not a check: starts the browser again on the same profile in safe mode, for the
// checks of safe mode. Its standard error so far, to tell this launch's lines apart.
export let beforeSafeMode = "";
export const restartInSafeMode = step(async () => {
  beforeSafeMode = stderr;
  await relaunch(`${origin}/one.html`, ["--safe-mode"]);
});
