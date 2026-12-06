// Sync (docs/sync.md): two throwaway profiles of their own, started one after the other
// (one browser runs at a time), sync through a folder and then through the WebDAV
// fixture (lib/webdav.mjs): turning on with a recovery code shown once, joining with
// it, a wrong code refused, the per-kind choices respected, a tampered file reported
// and not applied, the upload menu taking a file from the WebDAV storage, the open tabs
// of one device listed in History on the other and opened there, stopping with and
// without deleting the synced data, and no request to the storage while sync is off.
//
// Order: near the end, while the browser is stopped and started again around them.
// `start` needs the browser stopped and starts it on the first of the two profiles
// with --sync-allow-http-loopback, which only throwaway profiles accept; the checks run
// in their order, each starting the profile it needs; `end` needs the browser stopped,
// removes both profiles, the folder and the WebDAV server, and points the next start at
// the suite's profile again.

import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { startWebDav } from "../lib/webdav.mjs";
import { atRest, check, child, command, dismissNotices, exited, noticeMatching, profile, relaunch, sleep, step, surf, ui, uiState, useProfile, waitFor } from "../lib/harness.mjs";
import { leftClick, press } from "../lib/input.mjs";
import { UPLOAD_MENU, askFiles, clickUpload, openUpload, pageEvent, uploadMenuGone, uploadMenuSent } from "./files.mjs";
import { clickInPasswordCard, drawnPassword, inCard, passwordCardGone, typeInPasswordCard } from "./passwords.mjs";

const mark = Math.random().toString(16).slice(2, 12);
/** A page bookmarked on one profile; its address is unique, so finding it proves where it went. */
const page = (n) => `${origin}/one.html?sync${n}=${mark}`;
const syncPassword = `Sync-${Math.random().toString(16).slice(2, 12)}-device`;
const davUser = "e2e-sync";
const davPassword = `dav-${Math.random().toString(16).slice(2, 14)}`;
const names = { a: `Laptop ${mark.slice(0, 4)}`, b: `Desktop ${mark.slice(4, 8)}` };
/** The directory the browser keeps its files in, inside the folder or collection the user names. */
const DIR = "northlight-sync";

let suiteProfile = null;
let profiles = null;
let folder = null;
let dav = null;
let folderCode = null;
let davCode = null;
/** Files the second profile wrote in its last round, to tamper with. */
let written = [];

const stopped = () => {
  if (child.exitCode === null && child.signalCode === null) throw new Error("the browser is still running");
};

/** Starts the browser on profile `which` ("a" or "b"); the browser must be stopped. */
const startOn = async (which) => {
  stopped();
  useProfile(profiles[which]);
  await relaunch(`${origin}/one.html`, ["--sync-allow-http-loopback"]);
};

/** Closes the window and waits for a clean exit. */
const quit = async () => {
  await command({ cmd: "close_window" }).catch((e) => {
    if (!e.message.includes("connection closed")) throw e;
  });
  const { code, signal } = await Promise.race([exited, sleep(15000).then(() => ({ code: "timeout" }))]);
  if (code !== 0) throw new Error(`exit code ${code} signal ${signal}`);
};

/** Settings, Sync as the UI page gets it (sent only while the settings are open). */
const syncState = async () => {
  await command({ cmd: "set_settings_open", open: true });
  return waitFor("the sync state", async () => (await uiState()).sync);
};

const sync = async (action) => {
  const answer = await command({ cmd: "sync", action });
  if (typeof answer === "string" && answer.startsWith("ERR")) throw new Error(`sync ${action.do}: ${answer}`);
};

/** Waits until the sync state satisfies `fn`, and returns it. */
const syncWhen = (what, fn, timeout = 30000) => waitFor(what, async () => {
  const s = (await uiState()).sync ?? (await syncState());
  return fn(s) && s;
}, timeout);

const settingsFile = () => JSON.parse(readFileSync(join(profile, "settings.json"), "utf8"));
const bookmarked = (n) => settingsFile().bookmarks?.some((b) => b.url === page(n));

/** Opens page `n` in the active tab and bookmarks it. */
const bookmark = async (n) => {
  const s = await uiState();
  const tab = s.tabs.find((t) => t.id === s.active);
  await command({ cmd: "navigate", input: page(n) });
  await waitFor("the page", async () => (await uiState()).tabs.find((t) => t.id === tab.id)?.url === page(n));
  await command({ cmd: "toggle_bookmark", id: tab.id });
  await waitFor("the bookmark saved", () => bookmarked(n));
};

/** The sync keyring's own card: a password for this device, twice. */
const choosePassword = async () => {
  await waitFor("the sync keyring's card", async () => (await drawnPassword())?.text.includes("Choose how to unlock sync"), 20000);
  await clickInPasswordCard(".vault-method", "Password");
  await typeInPasswordCard(0, syncPassword);
  await typeInPasswordCard(1, syncPassword);
  await clickInPasswordCard("button", "Continue");
};

/** Turns sync on in the connected storage; returns the recovery code the card showed. */
const turnOn = async (name) => {
  await sync({ do: "turn_on", name });
  await choosePassword();
  const code = await waitFor("the recovery code", () => inCard(`document.querySelector(".password-card .vault-code-text")?.textContent ?? null`), 30000);
  if (!/^([0-9A-Z]{4}-){6}[0-9A-Z]{4}$/.test(code)) throw new Error(`code: ${code}`);
  if (JSON.stringify(await uiState()).includes(code)) throw new Error("the code is in the UI state");
  await waitFor("the code card at rest", async () => (await drawnPassword())?.text.includes("Write down your recovery code"));
  await waitFor("confirmable", () => inCard(`[...document.querySelectorAll(".password-card button")].some((b) => b.textContent.includes("I wrote it down") && !b.disabled)`), 5000);
  await clickInPasswordCard("button", "I wrote it down");
  await passwordCardGone();
  await syncWhen("sync on and a round done", (s) => s.phase === "on" && s.lastSync !== null && s.busy === null, 60000);
  return code;
};

/** Unlocks the sync keyring after a start; its unlock starts a round. Returns when that round is done. */
const unlockSync = async () => {
  const before = (await syncState()).lastSync ?? 0;
  await sync({ do: "unlock" });
  await waitFor("the password prompt", () => inCard(`document.querySelectorAll(".password-card input").length === 1`), 20000);
  await typeInPasswordCard(0, syncPassword);
  await clickInPasswordCard("button", "Unlock");
  await passwordCardGone();
  return syncWhen("a round after the unlock", (s) => !s.locked && s.busy === null && (s.lastSync ?? 0) > before, 60000);
};

/** Runs a round now and returns the state once it is done. */
const roundNow = async () => {
  const before = (await syncState()).lastSync ?? 0;
  await sleep(5); // lastSync has millisecond resolution
  await sync({ do: "sync_now" });
  return syncWhen("the round", (s) => s.busy === null && (s.lastSync ?? 0) > before, 60000);
};

const listDir = (dir) => (existsSync(dir) ? readdirSync(dir).sort() : []);

/** The names under `root` (recursively) of files that hold one of `texts`. */
const filesWith = (root, texts) => {
  const needles = texts.flatMap((t) => [Buffer.from(t), Buffer.from(t, "utf16le")]);
  const hits = [];
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const path = join(d, e.name);
      if (e.isDirectory()) walk(path);
      else if (needles.some((n) => readFileSync(path).includes(n))) hits.push(path.slice(root.length + 1));
    }
  };
  if (existsSync(root)) walk(root);
  return hits;
};

/** What a round must never send in plain form. */
const secrets = () => [mark, names.a, names.b, syncPassword, "builtin.moss", "builtin.fjord", davPassword];

// Not a check: makes the two profiles (the suite's filter lists, so nothing is
// downloaded; settings, so the first-run flow does not cover the window), the folder
// and the WebDAV server, and starts the first profile.
export const start = step(async () => {
  stopped();
  const fresh = (label) => {
    const dir = mkdtempSync(join(tmpdir(), `browser-e2e-sync-${label}-`));
    cpSync(join(profile, "filter-lists"), join(dir, "filter-lists"), { recursive: true });
    writeFileSync(join(dir, "settings.json"), "{}");
    return dir;
  };
  profiles = { a: fresh("a"), b: fresh("b") };
  folder = mkdtempSync(join(tmpdir(), "browser-e2e-sync-folder-"));
  dav = await startWebDav(davUser, davPassword);
  suiteProfile = useProfile(profiles.a);
  await startOn("a");
});

export const offUntilTurnedOn = check("with sync off nothing is sent or written, also after synced settings change", async () => {
  const s = await syncState();
  if (s.phase !== "off" || s.lastSync !== null || s.devices.length) throw new Error(`sync state: ${JSON.stringify(s)}`);
  await bookmark(1);
  await command({ cmd: "set_compact", compact: true });
  await command({ cmd: "choose_theme", id: "builtin.moss" });
  await waitFor("the settings saved", () => settingsFile().compact === true && settingsFile().theme === "builtin.moss");
  // Longer than a change takes to settle before a round carries it.
  await sleep(4500);
  if (dav.log.length) throw new Error(`the WebDAV server got ${dav.log.length} requests`);
  if (listDir(folder).length) throw new Error(`the folder holds ${listDir(folder).join(", ")}`);
  if (existsSync(join(profile, "sync"))) throw new Error("the profile has a sync directory");
});

export const turnOnFolder = check("sync turned on through a folder shows its recovery code once, and the folder holds only sealed files", async () => {
  await syncState();
  // An address is taken only on throwaway profiles; the folder chooser is the way otherwise.
  await sync({ do: "choose_folder", path: folder });
  await syncWhen("storage without synced data", (s) => s.phase === "new");
  folderCode = await turnOn(names.a);
  const s = (await uiState()).sync;
  if (s.devices.length !== 1 || !s.devices[0].this || s.devices[0].name !== names.a) throw new Error(`devices: ${JSON.stringify(s.devices)}`);
  if (!(await uiState()).passwords.keyrings.some((k) => k.sync && k.unlocked)) throw new Error("the sync keyring is not listed as unlocked");
  const files = listDir(join(folder, DIR));
  if (!files.includes("keyring") || !files.some((f) => /^[0-9a-z]+\.nls$/.test(f))) throw new Error(`the folder holds ${files.join(", ")}`);
  if (files.some((f) => f !== "keyring" && !f.endsWith(".nls"))) throw new Error(`unexpected files: ${files.join(", ")}`);
  const plain = filesWith(folder, secrets());
  if (plain.length) throw new Error(`in plain form in ${plain.join(", ")}`);
  const local = filesWith(join(profile, "sync"), secrets());
  if (local.length) throw new Error(`in plain form in the profile's sync/${local.join(", sync/")}`);
  await quit();
  await startOn("b");
});

export const wrongCode = check("a wrong recovery code is refused and sets nothing up", async () => {
  await syncState();
  await sync({ do: "choose_folder", path: folder });
  await syncWhen("storage with synced data", (s) => s.phase === "join");
  // Well-formed, but not the group's.
  const wrong = folderCode.replace(/[0-9A-Z]/g, (c, i) => (i < 4 ? (c === "A" ? "B" : "A") : c));
  await sync({ do: "join", name: names.b, code: wrong });
  const error = (await syncWhen("the refusal", (s) => s.error !== null && s.phase === "join")).error;
  if (!/does not open/.test(error)) throw new Error(`the refusal says: ${error}`);
  // Malformed codes are refused too.
  await sync({ do: "join", name: names.b, code: "abcd" });
  await syncWhen("the second refusal", (s) => s.phase === "join" && s.error !== null);
  if ((await uiState()).passwords.keyrings.some((k) => k.sync)) throw new Error("a sync keyring was made");
  if (existsSync(join(profile, "sync", "keyring"))) throw new Error("the profile has a sync keyring file");
  if (bookmarked(1)) throw new Error("something was applied");
});

export const joinFolder = check("a second profile joins with the recovery code and gets the bookmark, the setting and the theme", async () => {
  await sync({ do: "join", name: names.b, code: folderCode.toLowerCase() });
  await choosePassword();
  await passwordCardGone();
  await syncWhen("sync on and a round done", (s) => s.phase === "on" && s.lastSync !== null && s.busy === null, 60000);
  await waitFor("the bookmark applied and saved", () => bookmarked(1), 15000);
  const s = await uiState();
  if (s.compact !== true) throw new Error("the compact sidebar was not applied");
  if (s.theme.id !== "builtin.moss") throw new Error(`the theme is ${s.theme.id}`);
  const devices = s.sync.devices.map((d) => `${d.name}${d.this ? "*" : ""}`).sort();
  if (JSON.stringify(devices) !== JSON.stringify([`${names.b}*`, names.a].sort())) throw new Error(`devices: ${devices.join(", ")}`);
});

export const choicesWritten = check("a kind turned off is neither sent nor applied, the others still are", async () => {
  await sync({ do: "set_choices", choices: { bookmarks: true, settings: true, themes: false, shortcuts: true } });
  await waitFor("the choice saved", () => settingsFile().sync?.themes === false);
  await command({ cmd: "choose_theme", id: "builtin.ember" });
  await bookmark(2);
  await roundNow();
  await quit();
  await startOn("a");
  await unlockSync();
  await waitFor("the second bookmark applied", () => bookmarked(2), 15000);
  if ((await uiState()).theme.id !== "builtin.moss") throw new Error(`the theme turned off on the other device came: ${(await uiState()).theme.id}`);
  await quit();
});

export const tamperedReported = check("a tampered synced file is reported and not applied", async () => {
  await startOn("b");
  await unlockSync();
  const before = listDir(join(folder, DIR));
  await command({ cmd: "set_compact", compact: false });
  await bookmark(3);
  await roundNow();
  written = listDir(join(folder, DIR)).filter((f) => !before.includes(f) && f.endsWith(".nls"));
  if (!written.length) throw new Error("the round wrote nothing");
  await quit();
  for (const name of written) {
    const path = join(folder, DIR, name);
    const bytes = readFileSync(path);
    bytes[bytes.length >> 1] ^= 0x01;
    writeFileSync(path, bytes);
  }
  await startOn("a");
  const s = await unlockSync();
  if (!s.alerts.some((a) => /could not be opened or did not verify/.test(a))) throw new Error(`alerts: ${JSON.stringify(s.alerts)}`);
  if (!(await noticeMatching("Sync:"))) throw new Error("no notice in the window");
  if (bookmarked(3)) throw new Error("the tampered bookmark was applied");
  if ((await uiState()).compact !== true) throw new Error("the tampered setting was applied");
  await sync({ do: "dismiss_alerts" });
  await syncWhen("the alerts dismissed", (st) => !st.alerts.length);
  await dismissNotices("Sync:");
});

export const stopAndDelete = check("stopping with the synced data deleted removes only the browser's files and forgets the keyring", async () => {
  writeFileSync(join(folder, "notes.txt"), "kept");
  writeFileSync(join(folder, DIR, "notes.txt"), "kept");
  await sync({ do: "stop", delete_data: true });
  await syncWhen("sync off", (s) => s.phase === "off" && s.busy === null);
  const left = listDir(join(folder, DIR));
  if (JSON.stringify(left) !== JSON.stringify(["notes.txt"])) throw new Error(`left in the folder: ${left.join(", ")}`);
  if (!existsSync(join(folder, "notes.txt"))) throw new Error("a file of the user's was removed");
  if ((await uiState()).passwords.keyrings.some((k) => k.sync)) throw new Error("the sync keyring is still listed");
  if (existsSync(join(profile, "sync", "keyring"))) throw new Error("the profile still has the sync keyring file");
});

export const turnOnWebDav = check("sync turned on through WebDAV sends only sealed files, with the app password and never a cookie", async () => {
  await syncState();
  await sync({ do: "connect_web_dav", url: dav.url, user: davUser, password: `${davPassword}x` });
  const error = (await syncWhen("the refusal", (s) => s.error !== null)).error;
  if (!/refused the user name or app password/.test(error)) throw new Error(`the refusal says: ${error}`);
  // Plain http is taken only for a loopback address, with the switch of throwaway profiles.
  await sync({ do: "connect_web_dav", url: dav.url.replace("127.0.0.1", "example.org"), user: davUser, password: davPassword });
  const plain = (await syncWhen("the second refusal", (s) => s.error !== null && s.error !== error)).error;
  if (!/https/.test(plain)) throw new Error(`plain http elsewhere: ${plain}`);
  await command({ cmd: "choose_theme", id: "builtin.fjord" });
  await bookmark(4);
  await sync({ do: "connect_web_dav", url: dav.url, user: davUser, password: davPassword });
  await syncWhen("storage without synced data", (s) => s.phase === "new");
  davCode = await turnOn(names.a);
  if (davCode === folderCode) throw new Error("the new group has the old group's code");
  const stored = [...dav.files.keys()].filter((p) => p.startsWith(`/dav/${DIR}/`)).map((p) => p.slice(`/dav/${DIR}/`.length));
  if (!stored.includes("keyring") || !stored.some((f) => f.endsWith(".nls"))) throw new Error(`stored: ${stored.join(", ")}`);
  const hits = [...dav.files].filter(([, b]) => secrets().some((t) => b.includes(Buffer.from(t)))).map(([p]) => p);
  if (hits.length) throw new Error(`in plain form in ${hits.join(", ")}`);
  if (dav.log.some((r) => r.cookie)) throw new Error("the browser sent a cookie");
  const refused = dav.log.filter((r) => !r.authorized);
  if (refused.length !== 1) throw new Error(`${refused.length} requests without the right password`);
  await quit();
});

export const joinWebDav = check("a device leaves the deleted group and joins the WebDAV one with its recovery code", async () => {
  await startOn("b");
  // The folder's data was deleted: the next round finds the group gone, or the
  // keyring is still locked; either way stopping here needs no unlock.
  await sync({ do: "stop", delete_data: false });
  await syncWhen("sync off", (s) => s.phase === "off" && s.busy === null);
  await sync({ do: "set_choices", choices: { bookmarks: true, settings: true, themes: true, shortcuts: true } });
  await sync({ do: "connect_web_dav", url: dav.url, user: davUser, password: davPassword });
  await syncWhen("storage with synced data", (s) => s.phase === "join");
  await sync({ do: "join", name: names.b, code: davCode });
  await choosePassword();
  await passwordCardGone();
  await syncWhen("sync on and a round done", (s) => s.phase === "on" && s.lastSync !== null && s.busy === null, 60000);
  await waitFor("the fourth bookmark applied", () => bookmarked(4), 15000);
  const s = await uiState();
  if (s.theme.id !== "builtin.fjord") throw new Error(`the theme is ${s.theme.id}`);
  if (s.compact !== true) throw new Error("the group's compact sidebar was not applied");
});

/** The files of the upload fixture's directories under `root` (recursively), by name. */
const uploadedUnder = (root) => {
  const found = [];
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      if (e.isDirectory()) walk(join(d, e.name));
      else found.push(join(d, e.name));
    }
  };
  if (existsSync(root)) walk(root);
  return found;
};

/** The upload menu's remote folder once it is listed at `path`. */
const listedAt = (path) => waitFor(`the folder /${path.join("/")} listed`, async () => {
  const browse = (await uploadMenuSent())?.body.browse;
  return browse && JSON.stringify(browse.path) === JSON.stringify(path) && browse.rows ? browse : null;
});

/** The names the menu draws for the folder shown. */
const drawnRows = () => surf.eval(`[...document.querySelectorAll('${UPLOAD_MENU} [data-upload="remote-row"] .menu-text')].map((e) => e.textContent)`);

export const remoteUpload = check("the upload menu takes a file from the WebDAV storage: only the user's files the page accepts, nothing asked before the item is chosen, never the sync folder; private tabs too, in memory", async () => {
  dav.seed("/dav/Documents/report.txt", "remote report");
  dav.seed("/dav/Documents/Sub/deep.png", "png");
  dav.seed("/dav/archive.zip", "zip");
  dav.seed("/dav/.hidden.txt", "hidden");
  dav.seed("/dav/a b é.txt", "spaced");
  await command({ cmd: "set_settings_open", open: false });
  const uploads = join(profile, "uploads");
  const runtime = join(process.env.XDG_RUNTIME_DIR ?? "/nonexistent", "northlight-browser-uploads", String(child.pid));
  const { s, close } = await openUpload();
  let priv = null;
  try {
    const asked = dav.log.length;
    const { before } = await askFiles(s, "top");
    const remote = await waitFor("the remote item", async () => (await uploadMenuSent())?.body.remote ?? null);
    if (remote.name !== "127.0.0.1" || remote.web !== true) throw new Error(`the item names ${JSON.stringify(remote)}`);
    const label = await surf.eval(`document.querySelector('${UPLOAD_MENU} [data-upload="remote"]')?.textContent ?? ""`);
    if (label !== "From 127.0.0.1…") throw new Error(`the item reads ${label}`);
    await sleep(300);
    // Sync's own rounds may run meanwhile; the menu asks nothing outside them.
    const early = dav.log.slice(asked).filter((r) => !r.path.startsWith(`/dav/${DIR}`));
    if (early.length) throw new Error(`opening the menu asked the storage: ${JSON.stringify(early)}`);

    // The root: folders first, then the files the page accepts; not the sync folder,
    // not hidden files, not a type the page does not take.
    await clickUpload('[data-upload="remote"]');
    let browse = await listedAt([]);
    const names = browse.rows.map((r) => r.name);
    if (JSON.stringify(names) !== JSON.stringify(["Documents", "a b é.txt"])) throw new Error(`the root lists ${JSON.stringify(names)}`);
    await waitFor("the rows drawn", async () => JSON.stringify(await drawnRows()) === JSON.stringify(names));

    // In and out with the keyboard: the folder left takes the focus again.
    await clickUpload('[data-upload="remote-row"][data-row="0"]');
    browse = await listedAt(["Documents"]);
    if (JSON.stringify(browse.rows.map((r) => r.name)) !== JSON.stringify(["Sub", "report.txt"])) throw new Error(`Documents lists ${JSON.stringify(browse.rows)}`);
    await waitFor("the first row focused", () => surf.eval(`document.activeElement?.dataset?.upload === "remote-row" && document.activeElement.textContent.includes("Sub")`));
    await press(surf, "ArrowLeft");
    await listedAt([]);
    await waitFor("the folder left focused", () => surf.eval(`document.activeElement?.textContent?.includes("Documents") ?? false`));
    // Enter as a keyboard types it, with its character, which activates the row.
    for (const type of ["keyDown", "keyUp"]) {
      await surf.send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: type === "keyDown" ? "\r" : undefined });
    }
    await listedAt(["Documents"]);
    await waitFor("the rows drawn", async () => (await drawnRows()).includes("report.txt"));
    await clickUpload('[data-upload="remote-row"][data-row="1"]');
    const event = await pageEvent(s, before);
    if (event !== "top:change:report.txt(text/plain)=remote report") throw new Error(`the page got ${JSON.stringify(event)}`);
    await uploadMenuGone();
    if (!uploadedUnder(uploads).some((f) => f.endsWith("/report.txt"))) throw new Error("the file is not kept under the profile for the tab");
    const mine = dav.log.slice(asked).filter((r) => !r.path.startsWith(`/dav/${DIR}`));
    const methods = [...new Set(mine.map((r) => r.method))].sort();
    if (JSON.stringify(methods) !== JSON.stringify(["GET", "PROPFIND"])) throw new Error(`the menu sent ${methods.join(", ")}`);
    if (mine.some((r) => r.cookie || !r.authorized)) throw new Error("a request of the menu carried a cookie or no password");
    if (mine.filter((r) => r.method === "GET").map((r) => r.path).join() !== "/dav/Documents/report.txt") throw new Error(`the menu read ${JSON.stringify(mine)}`);
    await close();
    await waitFor("the file removed with its tab", () => !uploadedUnder(uploads).some((f) => f.endsWith("/report.txt")));

    // A private tab may take a file from the user's own storage; it is kept in memory.
    priv = await openUpload(true);
    // The private tab lays the window out again as it opens, which closes any menu:
    // the menu is asked for once that is over.
    await sleep(800);
    const menu = await askFiles(priv.s, "low");
    await waitFor("the remote item in a private tab", async () => (await uploadMenuSent())?.body.remote ?? null);
    await clickUpload('[data-upload="remote"]');
    browse = await listedAt([]);
    // No accept list: every file but hidden ones.
    if (JSON.stringify(browse.rows.map((r) => r.name)) !== JSON.stringify(["Documents", "a b é.txt", "archive.zip"])) throw new Error(`the private tab lists ${JSON.stringify(browse.rows)}`);
    await waitFor("the rows drawn", async () => (await drawnRows()).includes("a b é.txt"));
    await clickUpload('[data-upload="remote-row"][data-row="1"]');
    const privateEvent = await pageEvent(priv.s, menu.before);
    if (privateEvent !== "low:change:a b é.txt(text/plain)=spaced") throw new Error(`the private page got ${JSON.stringify(privateEvent)}`);
    await uploadMenuGone();
    if (uploadedUnder(uploads).length) throw new Error("a private tab's file is under the profile");
    if (!uploadedUnder(runtime).some((f) => f.endsWith("/a b é.txt"))) throw new Error("a private tab's file is not under XDG_RUNTIME_DIR");
    await priv.close();
    priv = null;
    await waitFor("the private file removed with its tab", () => !uploadedUnder(runtime).length);
  } finally {
    if (priv) await priv.close();
  }

  // Locked, the menu offers the storage no more.
  await command({ cmd: "passwords", action: { do: "lock" } });
  const again = await openUpload();
  try {
    const m = await askFiles(again.s, "top");
    await waitFor("the menu sent", async () => (await uploadMenuSent())?.body ?? null);
    if ((await uploadMenuSent()).body.remote !== null) throw new Error("a locked sync keyring still offers its storage");
    await press(surf, "Escape");
    await pageEvent(again.s, m.before);
    await uploadMenuGone();
  } finally {
    await again.close();
  }
});

/** Every choice on, and open tabs as `tabs` says. */
const allChoices = (tabs) => ({ bookmarks: true, settings: true, themes: true, shortcuts: true, tabs });

/** The other devices' rows the history sheet draws: device name, then its tabs' addresses. */
const drawnRemote = () => ui.eval(`[...document.querySelectorAll(".history .remote-device")].map((d) => [
  d.querySelector(".remote-device-name").textContent,
  ...[...d.querySelectorAll("[data-remote-tab]")].map((b) => b.dataset.remoteTab),
])`);

/** Opens the history sheet, which asks for the other devices' tabs as it opens. */
const showHistory = async () => {
  await command({ cmd: "run_action", action: "show_history" });
  await waitFor("the history sheet", () => ui.eval(`!!document.querySelector(".history") && !document.querySelector(".history").classList.contains("closing")`));
};

const hideHistory = async () => {
  await press(ui, "Escape");
  await waitFor("the history sheet closed", () => ui.eval(`document.querySelector(".history") === null || document.querySelector(".history").classList.contains("closing")`));
};

export const remoteTabs = check("a device's open tabs of the default session are listed in History on another device that syncs tabs, and open there on a click; private tabs never leave", async () => {
  // B, its sync keyring locked by the check before.
  await unlockSync();
  const shared = page(6);
  const secret = page(7);
  await command({ cmd: "open_tab", url: shared });
  await waitFor("the shared page", async () => (await uiState()).tabs.some((t) => t.url === shared && !t.loading));
  await command({ cmd: "new_private_tab" });
  await waitFor("a private tab", async () => { const st = await uiState(); return st.tabs.find((t) => t.id === st.active)?.session.kind === "private"; });
  await command({ cmd: "navigate", input: secret });
  await waitFor("the private page", async () => (await uiState()).tabs.some((t) => t.url === secret && !t.loading));
  await sync({ do: "set_choices", choices: allChoices(true) });
  await waitFor("the choice saved", () => settingsFile().sync?.tabs === true);
  await roundNow();
  const hits = [...dav.files].filter(([, b]) => secrets().some((t) => b.includes(Buffer.from(t)))).map(([p]) => p);
  if (hits.length) throw new Error(`in plain form in ${hits.join(", ")}`);
  await quit();

  await startOn("a");
  await unlockSync();
  // A does not sync open tabs: B's are not listed, though the storage holds them.
  if ((await syncState()).choices.tabs !== false) throw new Error("open tabs sync without being turned on");
  await command({ cmd: "set_settings_open", open: false });
  await showHistory();
  await sleep(500);
  if (await ui.eval(`!!document.querySelector(".history .remote-tabs")`)) throw new Error("the other device's tabs are listed with tabs off");
  await hideHistory();

  await sync({ do: "set_choices", choices: allChoices(true) });
  await roundNow();
  await command({ cmd: "set_settings_open", open: false });
  await showHistory();
  const drawn = await waitFor("B's tabs listed", async () => {
    const devices = await drawnRemote();
    return devices.length && devices[0].includes(shared) ? devices : null;
  }, 15000);
  if (drawn.length !== 1 || drawn[0][0] !== names.b) throw new Error(`devices listed: ${JSON.stringify(drawn)}`);
  if (drawn[0].includes(secret)) throw new Error("a private tab of the other device is listed");
  // Listed, never merged: none of B's tabs joined this window.
  const own = await uiState();
  if (own.tabs.some((t) => t.url === shared || t.url === secret)) throw new Error("the other device's tabs were opened here");
  const before = own.tabs.length;
  // The sheet rises into place: its rows move until it is at rest.
  await atRest(ui);
  const at = await ui.call((url) => {
    const r = document.querySelector(`.history [data-remote-tab="${url}"]`).getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  }, shared);
  await leftClick(ui, at);
  const opened = await waitFor("the tab opened here", async () => {
    const st = await uiState();
    const tab = st.tabs.find((t) => t.id === st.active);
    return st.tabs.length === before + 1 && tab?.url === shared && tab;
  });
  if (opened.session.kind !== "default") throw new Error(`opened in ${JSON.stringify(opened.session)}`);
  await waitFor("the sheet closed", () => ui.eval(`document.querySelector(".history") === null || document.querySelector(".history").classList.contains("closing")`));

  // Turned off again, nothing of B's is listed.
  await sync({ do: "set_choices", choices: allChoices(false) });
  await command({ cmd: "set_settings_open", open: false });
  await showHistory();
  await sleep(500);
  if (await ui.eval(`!!document.querySelector(".history .remote-tabs")`)) throw new Error("the other device's tabs are listed after tabs were turned off");
  await hideHistory();
  await quit();
  await startOn("b");
}, 240000);

export const offAfterStop = check("after sync is stopped nothing is sent, also after synced settings change and a restart", async () => {
  await sync({ do: "stop", delete_data: false });
  await syncWhen("sync off", (s) => s.phase === "off" && s.busy === null);
  if (existsSync(join(profile, "sync", "keyring"))) throw new Error("the profile still has the sync keyring file");
  const sent = dav.log.length;
  await command({ cmd: "set_compact", compact: false });
  await bookmark(5);
  await sleep(4500);
  await quit();
  await startOn("b");
  await sleep(4000);
  if (dav.log.length !== sent) throw new Error(`${dav.log.length - sent} requests after sync was stopped: ${JSON.stringify(dav.log.slice(sent))}`);
  if ((await syncState()).phase !== "off") throw new Error("sync is not off after the restart");
  await command({ cmd: "set_settings_open", open: false });
});

// Not a check: with the browser stopped, removes both profiles, the folder and the
// WebDAV server, and points the next start at the suite's profile again.
export const end = step(async () => {
  stopped();
  if (!suiteProfile) throw new Error("the sync profiles were not started");
  useProfile(suiteProfile);
  suiteProfile = null;
  for (const dir of [profiles.a, profiles.b, folder]) rmSync(dir, { recursive: true, force: true });
  await dav.stop();
});
