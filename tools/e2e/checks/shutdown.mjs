// Shutdown: closing the last tab ends the browser cleanly, and what the profile holds
// afterwards.
//
// Order: last. "closing every tab exits the browser" ends the browser; the two checks
// after it read the profile it left and need the private token (sessions.mjs) and the
// saved login (passwords.mjs) to have been used. "a second browser started on the
// profile" needs the browser running, with Chromium's history database open.

import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { origin, privateToken, loginPassword, loginUser, lockedPassword, lockedUser, vaultPassword, sealedToken, sealedPage } from "../lib/fixtures.mjs";
import { allTargets, binary, display, sleep, profile, child, exited, stderr, waitFor, check, step, relaunch, uiState, command } from "../lib/harness.mjs";

export const secondBrowser = check("a second browser started on the profile refuses to run, opens nothing in the running one and leaves its files alone", async () => {
  if (child.exitCode !== null) throw new Error("the browser is not running");
  // Its fate is told by the inode: a removed and recreated file has another.
  const history = join(profile, "Default", "History");
  const historyBefore = statSync(history).ino;
  // A legacy container directory, which a start holding the profile's lock would move
  // or remove before CEF starts (session::migrate_legacy).
  const legacy = join(profile, "containers", "77");
  mkdirSync(legacy, { recursive: true });
  try {
    await secondStart();
    if (!existsSync(history) || statSync(history).ino !== historyBefore) throw new Error("the running browser's history database was removed");
    if (!existsSync(legacy)) throw new Error("the legacy container directory was moved or removed");
  } finally {
    rmSync(join(profile, "containers"), { recursive: true, force: true });
  }
});

/** Starts a second browser on the profile and checks it changed nothing the running one shows. */
async function secondStart() {
  // Pages and browser interface targets only: workers come and go by themselves.
  const pages = async () => (await allTargets()).filter((t) => t.type === "page" || t.type === "browser_ui")
    .map((t) => `${t.type} ${t.url}`).sort();
  const before = await pages();
  const tabs = (await uiState()).tabs.length;
  const logged = stderr.length;
  const env = { ...process.env, LD_LIBRARY_PATH: dirname(binary), ...display?.env };
  for (const [k, v] of Object.entries(env)) if (v === undefined) delete env[k];
  const second = spawn(binary, [`--user-data-dir=${profile}`, ...(display?.args ?? [])], { env, stdio: ["ignore", "ignore", "pipe"] });
  let err = "";
  second.stderr.on("data", (d) => { err += d; });
  const result = await Promise.race([
    new Promise((r) => second.on("exit", (code, signal) => r({ code, signal }))),
    sleep(30000).then(() => null),
  ]);
  if (!result) {
    second.kill("SIGKILL");
    throw new Error("the second browser was still running after 30 s");
  }
  if (result.code === 0) throw new Error(`the second browser exited with 0:\n${err}`);
  if (!err.includes("does not hold the run lock")) throw new Error(`the second browser did not say it lacks the run lock:\n${err}`);
  // Chromium hands the start to the running browser, which says it opens nothing.
  await waitFor("the running browser told of the second start", () => stderr.slice(logged).includes("the browser was started again on this profile"));
  await sleep(1000);
  const after = await pages();
  const chrome = (await allTargets()).map((t) => t.url).filter((u) => /^chrome(-untrusted)?:/.test(u));
  if (chrome.length) throw new Error(`Chrome pages appeared: ${chrome.join(", ")}`);
  if (JSON.stringify(after) !== JSON.stringify(before)) throw new Error(`the targets changed: ${JSON.stringify(after.filter((t) => !before.includes(t)))}`);
  if (child.exitCode !== null) throw new Error("the running browser exited");
  if ((await uiState()).tabs.length !== tabs) throw new Error("the running browser's tabs changed");
}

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

/** Chromium's per-site answers the browser keeps in step with site-permissions.json
 * (`site_permissions::CHROMIUM_EXCEPTIONS`). */
const KEPT_ANSWERS = ["geolocation", "notifications", "clipboard", "automatic_downloads", "pointer_lock", "media_stream_camera", "media_stream_mic", "popups", "ar", "camera_pan_tilt_zoom"];

export const noSitesInPreferences = check("Chromium's preferences name no visited site after exit, except answers the user remembered", async () => {
  if (child.exitCode === null) throw new Error("the browser is still running");
  // Every fixture site is 127.0.0.1, localhost or a subdomain of it (private and
  // container tabs too), with or without its port, or a pattern such as [*.]localhost.
  const visited = /127\.0\.0\.1|localhost/;
  // Answers remembered for a site stay with Chromium, which answers from them
  // (docs/adr/0038-remembered-site-permissions.md); nothing else may name a site.
  const permissionsFile = join(profile, "site-permissions.json");
  const remembered = new Set(existsSync(permissionsFile)
    ? JSON.parse(readFileSync(permissionsFile, "utf8")).decisions.map((d) => d.origin)
    : []);
  const kept = (path) => path.length === 5 && path[0] === "profile" && path[1] === "content_settings"
    && path[2] === "exceptions" && KEPT_ANSWERS.includes(path[3]) && remembered.has(path[4].split(",")[0]);
  const hits = [];
  const search = (file, node, path) => {
    if (typeof node === "string") {
      if (visited.test(node)) hits.push(`${file}: ${path.join(".")} = ${node}`);
    } else if (node && typeof node === "object") {
      for (const [key, value] of Object.entries(node)) {
        const at = [...path, key];
        if (visited.test(key) && !kept(at)) hits.push(`${file}: ${at.join(".")}`);
        else if (!kept(at)) search(file, value, at);
      }
    }
  };
  // A deleted container's directory, with all its site data, stays until the next start
  // removes it (`session::remove_leftovers`).
  const deleted = new Set(JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")).deleted_containers.map((id) => `container-${id}`));
  const files = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, e.name);
      if (e.isDirectory() && !(dir === profile && deleted.has(e.name))) walk(path);
      else if (e.isFile() && e.name === "Preferences") files.push(path);
    }
  };
  walk(profile);
  if (!files.some((f) => f === join(profile, "Default", "Preferences"))) throw new Error("no Default/Preferences, so the search proves nothing");
  for (const file of files) search(file.slice(profile.length + 1), JSON.parse(readFileSync(file, "utf8")), []);
  if (hits.length) throw new Error(`visited sites named in:\n        ${hits.join("\n        ")}`);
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
