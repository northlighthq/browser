// Shutdown: closing the last tab ends the browser cleanly, and what the profile holds
// afterwards.
//
// Order: last. "closing every tab exits the browser" ends the browser; the two checks
// after it read the profile it left and need the private token (sessions.mjs) and the
// saved login (passwords.mjs) to have been used. The second-start checks need the
// browser running, with Chromium's history database open, and no other second start in
// the minute before them (the rate of links from other programs). The first-start check
// needs the browser stopped, starts it on a profile of its own and leaves it stopped.

import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { origin, privateToken, loginPassword, loginUser, lockedPassword, lockedUser, vaultPassword, sealedToken, sealedPage } from "../lib/fixtures.mjs";
import { allTargets, atRest, binary, display, sleep, profile, child, exited, stderr, waitFor, check, step, relaunch, uiState, command, noticeMatching, ui, useProfile } from "../lib/harness.mjs";

// Links from other programs: a second start on the profile in use is handed to the running
// browser, which checks its command line as hostile input (`security::relaunch`). The
// "Open" check runs first, while no other second start has used up the rate of links a
// minute; each check puts the setting and the rate back.

export const secondBrowserOpens = check("with \"Open\", links from a second start open marked in the collapsed group, and past the rate they are refused", async () => {
  await command({ cmd: "set_program_links", mode: "open" });
  await command({ cmd: "set_program_links_per_minute", limit: 2 });
  const opened = [];
  try {
    const before = (await uiState()).tabs.map((t) => t.id);
    await secondStart([`${origin}/one.html`, `${origin}/two.html`, `${origin}/one.html?3`, `${origin}/one.html?4`]);
    const fresh = await waitFor("two tabs opened for the other program", async () => {
      const tabs = (await uiState()).tabs.filter((t) => !before.includes(t.id));
      return tabs.length === 2 ? tabs : null;
    });
    opened.push(...fresh.map((t) => t.id));
    await sleep(1000);
    const state = await uiState();
    if (state.tabs.filter((t) => !before.includes(t.id)).length !== 2) throw new Error("more than two links opened at a limit of two a minute");
    await checkMarkedInGroup(state, fresh.map((t) => t.id));
    const notice = await waitFor("the notice of the refused links", () => noticeMatching("2 links from other programs were refused"));
    await command({ cmd: "dismiss_notice", id: notice.id });
    if (!notice.text.includes("limit of 2 a minute")) throw new Error(`the notice does not give the rate: ${notice.text}`);
    // Once the notice is gone: a notice shows the compact sidebar wide over the pages.
    await checkMarkPlacement(fresh.map((t) => t.id));
  } finally {
    for (const id of opened) await command({ cmd: "close_tab", id });
    await command({ cmd: "set_program_links_per_minute", limit: 10 });
    await command({ cmd: "set_program_links", mode: "ask" });
  }
});

export const secondBrowser = check("a second browser started on the profile asks before its links open, opens nothing else and leaves the profile's files alone", async () => {
  if (child.exitCode !== null) throw new Error("the browser is not running");
  // Its fate is told by the inode: a removed and recreated file has another.
  const history = join(profile, "Default", "History");
  const historyBefore = statSync(history).ino;
  // A legacy container directory, which a start holding the profile's lock would move
  // or remove before CEF starts (session::migrate_legacy).
  const legacy = join(profile, "containers", "77");
  mkdirSync(legacy, { recursive: true });
  const opened = [];
  try {
    const before = await pages();
    const tabs = (await uiState()).tabs.map((t) => t.id);
    await secondStart([`${origin}/one.html?asked`, `${origin}/two.html?declined`]);
    // Asked first: nothing opened yet, and the question names the site.
    const first = await waitFor("the question about the first link", async () => (await uiState()).programLink);
    if (first.site !== "127.0.0.1" || first.url !== `${origin}/one.html?asked` || first.more !== 1) throw new Error(`the question is ${JSON.stringify(first)}`);
    await nothingOpened(before, tabs);
    // In front of the tray, ahead of the standing message about the browser's protection.
    const slot = (await uiState()).noticeOrder.find((s) => s.placement === "tray");
    if (slot?.kind !== "program_link") throw new Error(`the tray shows ${JSON.stringify(slot)} in front of the question`);
    await command({ cmd: "answer_program_link", id: first.id, open: true });
    const second = await waitFor("the question about the second link", async () => {
      const link = (await uiState()).programLink;
      return link && link.id !== first.id ? link : null;
    });
    await command({ cmd: "answer_program_link", id: second.id, open: false });
    await waitFor("no question left", async () => (await uiState()).programLink === null);
    const fresh = await waitFor("the accepted link's tab", async () => {
      const list = (await uiState()).tabs.filter((t) => !tabs.includes(t.id));
      return list.length ? list : null;
    });
    opened.push(...fresh.map((t) => t.id));
    await sleep(800);
    const state = await uiState();
    const added = state.tabs.filter((t) => !tabs.includes(t.id));
    if (added.length !== 1 || added[0].url !== `${origin}/one.html?asked`) throw new Error(`the tabs opened: ${JSON.stringify(added.map((t) => t.url))}`);
    if (state.active !== added[0].id) throw new Error("the accepted link's tab is not shown");
    await checkMarkedInGroup(state, [added[0].id]);
    if (!existsSync(history) || statSync(history).ino !== historyBefore) throw new Error("the running browser's history database was removed");
    if (!existsSync(legacy)) throw new Error("the legacy container directory was moved or removed");
  } finally {
    for (const id of opened) await command({ cmd: "close_tab", id });
    rmSync(join(profile, "containers"), { recursive: true, force: true });
  }
});

export const secondBrowserRefused = check("with \"Refuse\", a second start's link opens nothing and a notice says it was refused", async () => {
  await command({ cmd: "set_program_links", mode: "refuse" });
  try {
    const before = await pages();
    const tabs = (await uiState()).tabs.map((t) => t.id);
    await secondStart([`${origin}/one.html?refused`]);
    const notice = await waitFor("the refusal notice", () => noticeMatching("A link from another program was refused"));
    await command({ cmd: "dismiss_notice", id: notice.id });
    if (notice.topic !== "other_programs" || !notice.text.includes("set to refuse")) throw new Error(`the notice is ${JSON.stringify(notice)}`);
    if ((await uiState()).programLink !== null) throw new Error("a question was asked");
    await nothingOpened(before, tabs);
  } finally {
    await command({ cmd: "set_program_links", mode: "ask" });
  }
});

export const secondBrowserHostile = check("a second start's switches change nothing and its non-web addresses are refused", async () => {
  const before = await pages();
  const tabs = (await uiState()).tabs.map((t) => t.id);
  const logged = stderr.length;
  await secondStart([
    "--incognito",
    "--proxy-server=127.0.0.1:9",
    "--log-events",
    "javascript:alert(1)",
    "file:///etc/passwd",
    `http://user:password@${new URL(origin).host}/one.html`,
    "data:text/html,<p>x",
    "--",
    "--remote-debugging-port=9",
  ]);
  // Named after the harness's own (`--ozone-platform` on Xvfb).
  await waitFor("the ignored switches named", () => /switches of the start handed over are ignored: .*--incognito, --proxy-server, --log-events$/m.test(stderr.slice(logged)));
  const notice = await waitFor("the refusal notice", () => noticeMatching("5 links from other programs were refused"));
  await command({ cmd: "dismiss_notice", id: notice.id });
  if (!notice.text.includes("only http and https addresses")) throw new Error(`the notice is ${notice.text}`);
  if ((await uiState()).programLink !== null) throw new Error("a question was asked");
  await nothingOpened(before, tabs);
  // No address reached the log.
  if (stderr.slice(logged).includes("password@") || stderr.slice(logged).includes("/etc/passwd")) throw new Error("an address was logged");
});

export const firstStartLinks = check("a first start's addresses are links from another program: with \"Open\" its web address opens marked in place of the blank first tab, its local page is asked about, one in the profile or a non-web one is refused, and a declined link leaves the blank tab", async () => {
  if (child.exitCode === null) throw new Error("the browser is still running");
  const suite = profile;
  const profiles = [];
  // A profile of its own, which no other check's state reaches: the suite's filter
  // lists, so nothing is downloaded, and `settings` (a settings file also keeps the
  // first-run flow from covering the window).
  const fresh = (settings) => {
    const own = mkdtempSync(join(tmpdir(), "browser-e2e-first-start-"));
    cpSync(join(suite, "filter-lists"), join(own, "filter-lists"), { recursive: true });
    writeFileSync(join(own, "settings.json"), JSON.stringify(settings));
    profiles.push(own);
    useProfile(own);
    return own;
  };
  // A link to a page planted in profile `own`.
  const plantedIn = (own, name) => {
    const planted = join(own, "planted.html");
    writeFileSync(planted, "<title>Planted</title>");
    const link = join(dir, name);
    symlinkSync(planted, link);
    return link;
  };
  const stop = async () => {
    if (child.exitCode !== null || child.signalCode !== null) return;
    await command({ cmd: "close_window" }).catch((e) => {
      if (!e.message.includes("connection closed")) throw e;
    });
    await Promise.race([exited, sleep(15000)]);
    if (child.exitCode !== 0) throw new Error(`the browser on the check's own profile exited with ${child.exitCode} (signal ${child.signalCode})`);
  };
  // A page outside the profile, with a space its URL encodes.
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-pages-"));
  const page = join(dir, "Local page.html");
  writeFileSync(page, "<title>Local page</title><p>A page from another program</p>");
  const real = realpathSync(page);
  try {
    // "Open". The local page first: only an http or https first address opens directly.
    const inside = plantedIn(fresh({ program_links: "open" }), "inside.html");
    const logged = stderr.length;
    await relaunch(pathToFileURL(page).href, [], [`${origin}/two.html?first-start`, pathToFileURL(inside).href, "javascript:alert(1)"]);
    const web = await waitFor("the web address's tab", async () => (await uiState()).tabs.find((t) => t.url === `${origin}/two.html?first-start`) ?? null);
    // The blank tab the window opened with gave way to it.
    await waitFor("the blank first tab closed and the link's tab shown", async () => {
      const state = await uiState();
      return state.tabs.length === 1 && state.active === web.id;
    });
    const asked = await waitFor("the question about the local page", async () => (await uiState()).programLink);
    if (asked.file !== real || asked.site !== "Local page.html" || decodeURIComponent(new URL(asked.url).pathname) !== real) throw new Error(`the question is ${JSON.stringify(asked)}`);
    // The card shows the whole path.
    await waitFor("the path on the card", () => ui.eval(`[...document.querySelectorAll('.program-link-file')].some((p) => p.textContent === ${JSON.stringify(real)})`));
    const notice = await waitFor("the refusal notice", () => noticeMatching("2 links from other programs were refused"));
    await command({ cmd: "dismiss_notice", id: notice.id });
    if ((await uiState()).tabs.some((t) => t.url.startsWith("file:"))) throw new Error("a local page opened before it was asked about");
    await command({ cmd: "answer_program_link", id: asked.id, open: true });
    const local = await waitFor("the local page's tab", async () => (await uiState()).tabs.find((t) => t.url.startsWith("file:")) ?? null);
    await sleep(800);
    const state = await uiState();
    if (decodeURIComponent(new URL(local.url).pathname) !== real) throw new Error(`the tab shows ${local.url}`);
    if (state.tabs.length !== 2) throw new Error(`the tabs are ${JSON.stringify(state.tabs.map((t) => t.url))}`);
    await checkMarkedInGroup(state, [web.id, local.id]);
    // No refused address or path reached the log (`--log-events` logs the tabs that opened).
    const log = stderr.slice(logged);
    if (log.includes("inside.html") || log.includes("planted") || log.includes("alert(1)")) throw new Error("a refused address or path was logged");
    if (!/addresses this start named are links from another program: 3 to consider, 1 refused/.test(log)) throw new Error("the start's links were not counted in the log");
    await stop();

    // "Ask before opening": the local page declined and a page in the profile refused
    // leave the blank tab, the window's only one.
    const declinedInside = plantedIn(fresh({}), "inside-declined.html");
    await relaunch(pathToFileURL(page).href, [], [pathToFileURL(declinedInside).href]);
    const question = await waitFor("the question about the local page", async () => (await uiState()).programLink);
    await command({ cmd: "answer_program_link", id: question.id, open: false });
    await waitFor("the refusal notice", () => noticeMatching("A link from another program was refused"));
    await waitFor("no question left", async () => (await uiState()).programLink === null);
    await sleep(800);
    const left = (await uiState()).tabs;
    if (left.length !== 1 || left[0].url !== "about:blank") throw new Error(`the tabs are ${JSON.stringify(left.map((t) => t.url))}`);
  } finally {
    // Stopped again, back on the suite's profile.
    await stop();
    useProfile(suite);
    for (const own of profiles) rmSync(own, { recursive: true, force: true });
    rmSync(dir, { recursive: true, force: true });
  }
});

/** Pages and browser interface targets only: workers come and go by themselves. */
const pages = async () => (await allTargets()).filter((t) => t.type === "page" || t.type === "browser_ui").map((t) => `${t.type} ${t.url}`).sort();

/** Nothing new in the running browser: no page, no Chrome page, no tab. */
async function nothingOpened(before, tabs) {
  await sleep(1000);
  const chrome = (await allTargets()).map((t) => t.url).filter((u) => /^chrome(-untrusted)?:/.test(u));
  if (chrome.length) throw new Error(`Chrome pages appeared: ${chrome.join(", ")}`);
  const after = await pages();
  if (JSON.stringify(after) !== JSON.stringify(before)) throw new Error(`the targets changed: ${JSON.stringify(after.filter((t) => !before.includes(t)))}`);
  if (child.exitCode !== null) throw new Error("the running browser exited");
  const now = (await uiState()).tabs.map((t) => t.id);
  if (JSON.stringify(now) !== JSON.stringify(tabs)) throw new Error("the running browser's tabs changed");
}

/** Tabs `ids` are marked as opened by another program and in the collapsed group "From other apps". */
async function checkMarkedInGroup(state, ids) {
  for (const id of ids) {
    const tab = state.tabs.find((t) => t.id === id);
    if (!tab?.from_program) throw new Error(`tab ${id} is not marked as opened by another program`);
    const group = state.groups.find((g) => g.id === tab.group);
    if (group?.name !== "From other apps" || !group.collapsed) throw new Error(`tab ${id} is in ${JSON.stringify(group)}`);
    if (tab.session.kind !== "default") throw new Error(`tab ${id} is in session ${JSON.stringify(tab.session)}`);
  }
  // The row says so, and so does its tooltip (the active one is shown in its collapsed group).
  const row = await ui.eval(`(() => { const r = document.querySelector('.row.tab[data-id="${state.active}"]'); return r ? { mark: !!r.querySelector('.program-mark'), title: r.title } : null; })()`);
  if (ids.includes(state.active) && (!row?.mark || !row.title.includes("Opened by another program"))) throw new Error(`the row is ${JSON.stringify(row)}`);
}

/**
 * The mark of tabs `ids` (two, opened by another program) sits on their icon, inside the
 * row or tile, clear of the title and the bookmark ribbon, wide and compact; in the
 * compact sidebar a marked row's icon stays in the column of the others (wide, rows in a
 * group are indented). One of them is
 * bookmarked and the other pinned for the while; their group is opened, and everything
 * is put back. The pointer is not moved: hovering the compact sidebar widens it.
 */
async function checkMarkPlacement(ids) {
  const [rowId, tileId] = ids;
  const before = await uiState();
  const tab = before.tabs.find((t) => t.id === rowId);
  const bookmarked = tab.bookmarked;
  if (!bookmarked) await command({ cmd: "toggle_bookmark", id: rowId });
  await command({ cmd: "set_group_collapsed", id: tab.group, collapsed: false });
  await command({ cmd: "set_pinned", id: tileId, pinned: true });
  const boxes = () => ui.eval(`(() => {
    const box = (e) => { if (!e) return null; const b = e.getBoundingClientRect(); return { l: b.left, t: b.top, r: b.right, b: b.bottom }; };
    const row = document.querySelector('.row.tab[data-id="${rowId}"]');
    const tile = document.querySelector('.tile[data-id="${tileId}"]');
    const plain = [...document.querySelectorAll('.row.tab')].find((r) => !r.querySelector('.program-mark'));
    return JSON.stringify({
      row: box(row), rowMark: box(row?.querySelector('.program-mark')), rowIcon: box(row?.querySelector('.tab-icon')),
      title: box(row?.querySelector('.title')), ribbon: box(row?.querySelector('.ribbon')),
      tile: box(tile), tileMark: box(tile?.querySelector('.program-mark')),
      plainIcon: box(plain?.querySelector('.tab-icon')),
    });
  })()`).then(JSON.parse);
  const inside = (a, b) => a.l >= b.l && a.r <= b.r && a.t >= b.t && a.b <= b.b;
  const overlap = (a, b) => a && b && b.r - b.l > 0 && a.l < b.r && b.l < a.r && a.t < b.b && b.t < a.b;
  const centre = (a) => (a.l + a.r) / 2;
  const measure = async (mode) => {
    // Rows and tiles land with a short animation; measure once they are at rest.
    await atRest(ui);
    const m = await boxes();
    for (const k of ["row", "rowMark", "rowIcon", "tile", "tileMark", "plainIcon"]) if (!m[k]) throw new Error(`${mode}: no ${k}: ${JSON.stringify(m)}`);
    if (!inside(m.rowMark, m.row)) throw new Error(`${mode}: the mark leaves its row: ${JSON.stringify(m)}`);
    if (!inside(m.tileMark, m.tile)) throw new Error(`${mode}: the mark leaves its pinned tile: ${JSON.stringify(m)}`);
    if (overlap(m.rowMark, m.title) || overlap(m.rowMark, m.ribbon)) throw new Error(`${mode}: the mark covers the title or the bookmark ribbon: ${JSON.stringify(m)}`);
    if (mode === "compact" && Math.abs(centre(m.rowIcon) - centre(m.plainIcon)) > 0.5) throw new Error(`${mode}: the marked row's icon is out of the column of the others: ${JSON.stringify(m)}`);
  };
  const compact = before.compact;
  try {
    await command({ cmd: "set_compact", compact: false });
    await waitFor("wide", async () => (await uiState()).compact === false && !(await ui.eval("document.body.classList.contains('compact')")));
    await measure("wide");
    await command({ cmd: "set_compact", compact: true });
    await waitFor("compact", async () => (await uiState()).compact === true && (await ui.eval("document.body.classList.contains('compact')")));
    await measure("compact");
  } finally {
    await command({ cmd: "set_compact", compact });
    await command({ cmd: "set_pinned", id: tileId, pinned: false });
    await command({ cmd: "set_group_collapsed", id: tab.group, collapsed: true });
    if (!bookmarked) await command({ cmd: "toggle_bookmark", id: rowId });
  }
}

/** Starts a second browser on the profile with `args` and waits for it to hand them over. */
async function secondStart(args) {
  const logged = stderr.length;
  const env = { ...process.env, LD_LIBRARY_PATH: dirname(binary), ...display?.env };
  for (const [k, v] of Object.entries(env)) if (v === undefined) delete env[k];
  const second = spawn(binary, [`--user-data-dir=${profile}`, ...(display?.args ?? []), ...args], { env, stdio: ["ignore", "ignore", "pipe"] });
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
  if (!err.includes("this start was handed to it")) throw new Error(`the second browser did not say it handed its start over:\n${err}`);
  await waitFor("the running browser told of the second start", () => stderr.slice(logged).includes("the browser was started again on this profile"));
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
