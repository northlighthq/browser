// Navigation: the address bar, history, popups, error, crash and PDF pages, find, zoom, and
// the page dialogs and permission prompts asked in the browser UI.
//
// Order: "address bar input navigates" runs on the start tab, and "back and forward"
// walks the history it leaves. "window.open from a page opens a tab" needs the tab that
// shows Fixture Two and expects it to be the only tab. "zoom steps through presets"
// expects the fixture origin at 100 %; "zoom is kept per site" then needs the active tab
// on it and leaves it at 100 %. "permission requests are asked" asks from the page that
// "page dialogs are asked" leaves open. "a tab whose renderer ended" (Linux only) kills
// the renderers of hosts of its own, which no other open tab shares. The PDF checks share
// the viewer that "PDFs open in the built-in viewer" opens, until "the PDF viewer draws
// annotations" leaves it; "the PDF viewer saves a document" expects no other viewer open.

import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { inflateSync } from "node:zlib";
import { cardOrigin, origin, server, flakyDown, fetchMetaHost, fetchMetaLog } from "../lib/fixtures.mjs";
import { allTargets, targets, waitFor, Session, Skipped, check, uiState, command, activeTitle, ui, surf, stderr, sleep, profile } from "../lib/harness.mjs";
import { answerWith, startFakePortal } from "../lib/portal.mjs";
import { press } from "../lib/input.mjs";

export const addressBarNavigates = check("address bar input navigates and enables back", async () => {
  await command({ cmd: "navigate", input: `127.0.0.1:${server.address().port}/two.html` });
  await waitFor("title Two", async () => (await activeTitle()) === "Fixture Two");
  await waitFor("canGoBack", async () => (await uiState()).canGoBack === true);
});

export const backAndForward = check("back and forward", async () => {
  await command({ cmd: "back" });
  await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
  await command({ cmd: "forward" });
  await waitFor("title Two", async () => (await activeTitle()) === "Fixture Two");
});

export const addressDrawnWhole = check("the address field shows the whole address, the host plain, the rest dimmed and random pieces shortened, all tinted under the pointer", async () => {
  const token = "a8f5f167f44f4964e6c998dee827110c";
  const url = `${origin}/two.html?ref=docs&token=${token}#top`;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("its tab", async () => (await uiState()).tabs.find((t) => t.url === url && !t.loading));
  const host = new URL(origin).host;
  const drawn = () => ui.eval(`document.querySelector(".address-parts")?.textContent ?? ""`);
  await waitFor("the address drawn", async () => (await drawn()) === `${host}/two.html?ref=docs&token=…#top`);
  const look = () =>
    ui.eval(`[...document.querySelectorAll(".address-part")].map((e) => ({ kind: e.className.split(" ")[1].slice(5), text: e.textContent, title: e.title, color: getComputedStyle(e).color }))`);
  const parts = await look();
  const of = (text) => parts.find((p) => p.text === text);
  if (of(host)?.kind !== "host" || of("two.html")?.kind !== "path") throw new Error(`parts ${JSON.stringify(parts)}`);
  if (of("…")?.title !== token) throw new Error(`the shortened piece keeps ${JSON.stringify(of("…"))}`);
  if (of(host).color === of("two.html").color || of("two.html").color === of("docs").color)
    throw new Error(`host, path and query look alike: ${of(host).color} ${of("two.html").color} ${of("docs").color}`);
  const at = (text) =>
    ui.eval(`(() => { const e = [...document.querySelectorAll(".address-part")].find((e) => e.textContent === ${JSON.stringify(text)});
      const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  const [px, py] = await at("two.html");
  await ui.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: px, y: py });
  // Over the bar, every piece takes its tint, not only the one under the pointer.
  await waitFor("the whole address tinted", async () => {
    const now = await look();
    return ["two.html", host, "docs"].every((t) => now.find((p) => p.text === t)?.color !== of(t).color);
  });
  // With the address colours turned off in the settings, the pieces keep their colours
  // under the pointer; the setting is put back for later checks.
  await command({ cmd: "set_address_colours", on: false });
  try {
    await waitFor("the tint gone with the setting off", async () => {
      const now = await look();
      return ["two.html", host, "docs"].every((t) => now.find((p) => p.text === t)?.color === of(t).color);
    });
  } finally {
    await command({ cmd: "set_address_colours", on: true });
  }
  // A press on the drawn address edits the whole address, as one on the field.
  await ui.send("Input.dispatchMouseEvent", { type: "mousePressed", x: px, y: py, button: "left", clickCount: 1 });
  await ui.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: px, y: py, button: "left", clickCount: 1 });
  await waitFor("the field edits the whole address", () =>
    ui.eval(`(() => { const f = document.querySelector(".omnibox input"); return document.activeElement === f && f.value === ${JSON.stringify(url)}
      && !document.querySelector(".address-parts"); })()`));
  await ui.eval(`document.activeElement.blur()`);
  await ui.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1, y: 1 });
  await command({ cmd: "close_tab", id: tab.id });
  await waitFor("its tab closed", async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
});

export const hoverShowsLinkTarget = check("the link under the pointer is shown in the sidebar", async () => {
  const url = `${origin}/menu.html#hover`;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("hover tab", async () => (await uiState()).tabs.find((t) => t.url === url && !t.loading));
  const page = new Session((await waitFor("its target", async () => (await targets()).find((t) => t.url === url))).webSocketDebuggerUrl);
  const [x, y] = await waitFor("the link", () => page.eval(`(() => { const r = document.getElementById("l")?.getBoundingClientRect();
    return r && [r.x + 5, r.y + r.height / 2]; })()`));
  const shown = () => ui.eval(`document.querySelector(".status")?.textContent ?? ""`);
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  await waitFor("link target shown", async () => (await shown()).endsWith("/two.html"));
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: x + 400, y: y + 300 });
  await waitFor("link target gone", async () => (await shown()) === "");
  page.close();
  await command({ cmd: "close_tab", id: tab.id });
  await waitFor("hover tab closed", async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
});

export const windowOpenOpensTab = check("window.open from a page opens a tab", async () => {
  const page = (await targets()).find((t) => t.url.startsWith(`${origin}/two.html`));
  const s = new Session(page.webSocketDebuggerUrl);
  await s.eval(`window.open("${origin}/one.html"); true`, true);
  s.close();
  await waitFor("2 tabs", async () => (await uiState()).tabs.length === 2);
  await waitFor("popup title", async () => (await activeTitle()) === "Fixture One");
  // By default the opener and its link form a group (groups.mjs checks where links
  // go); the checks after this one expect tabs in no group.
  const st = await uiState();
  const group = st.tabs.find((t) => t.id === st.active)?.group;
  if (group === null || st.tabs.some((t) => t.group !== group)) throw new Error("the tab and its opener are not in one group");
  await command({ cmd: "ungroup", id: group });
  await waitFor("no group", async () => (await uiState()).groups.length === 0);
});

export const popupWindows = check("window.open with a size opens a pop-up window, not a tab, that answers its opener", async () => {
  const opener = (await targets()).find((t) => t.url.startsWith(`${origin}/two.html`));
  const s = new Session(opener.webSocketDebuggerUrl);
  const tabs = (await uiState()).tabs.length;
  const signIn = `${origin}/one.html?popup`;
  await s.eval(`window.got = null; addEventListener("message", (e) => { window.got = e.data; });
    window.pop = window.open(${JSON.stringify(signIn)}, "signin", "width=480,height=560"); true`, true);
  const popup = await waitFor("the pop-up's page", async () => (await targets()).find((t) => t.url === signIn));
  if ((await uiState()).tabs.length !== tabs) throw new Error("the pop-up opened as a tab");
  const p = new Session(popup.webSocketDebuggerUrl);
  await p.eval(`window.opener.postMessage("signed-in", "*"); true`);
  await waitFor("the opener got the answer", async () => (await s.eval("window.got")) === "signed-in");
  p.close();
  await s.eval("window.pop.close(); true");
  await waitFor("the pop-up closed", async () => !(await targets()).some((t) => t.url === signIn));
  // Without a click Blink opens nothing, window or tab.
  const unasked = `${origin}/one.html?unasked`;
  await s.eval(`window.open(${JSON.stringify(unasked)}, "w", "width=300,height=300"); window.open(${JSON.stringify(unasked)}); true`);
  await new Promise((r) => setTimeout(r, 1000));
  if ((await targets()).some((t) => t.url === unasked) || (await uiState()).tabs.length !== tabs) throw new Error("a page opened a window without a click");
  // With the pop-up patch the opener's tab says so (permissions.mjs checks the notice).
  // The opener is not the active tab, so the notice waits there: keep the pop-ups
  // blocked in it, so that no later check meets the question when the tab comes back.
  if (!stderr.includes("cannot report blocked pop-ups")) {
    const before = (await uiState()).active;
    const openerTab = (await uiState()).tabs.find((t) => t.url.startsWith(`${origin}/two.html`));
    await command({ cmd: "activate", id: openerTab.id, focus: true });
    const notice = await waitFor("the blocked pop-ups' notice", async () => {
      const p = (await uiState()).prompt;
      return p?.kind === "popup" ? p : null;
    });
    await command({ cmd: "answer_prompt", id: notice.id, accept: false, text: "" });
    await command({ cmd: "activate", id: before, focus: true });
    await waitFor("the tab before back", async () => (await uiState()).active === before && !(await uiState()).prompt);
  }
  s.close();
});

/** Presses `key` in the page of `session` as the browser sees a key press (`rawKeyDown`). */
const rawKey = async (session, key, code, keyCode, modifiers = 0) => {
  for (const type of ["rawKeyDown", "keyUp"]) {
    await session.send("Input.dispatchKeyEvent", { type, key, code, windowsVirtualKeyCode: keyCode, nativeVirtualKeyCode: keyCode, modifiers });
  }
};

// A pop-up window's keys (`shell::popup_windows`): Escape takes fullscreen back from its
// page, inside the pop-up, whose window stays its size; the escape chord brings the
// browser's window forward under its own lock card. The page sees neither key, and
// Escape is the page's again once it left fullscreen. Relies on the opener tab of
// `popupWindows`; opens a pop-up and closes it.
export const popupKeys = check("a pop-up window's page keeps neither the Escape that leaves its fullscreen nor the escape chord from the browser", async () => {
  const opener = (await targets()).find((t) => t.url.startsWith(`${origin}/two.html`));
  const s = new Session(opener.webSocketDebuggerUrl);
  const url = `${origin}/one.html?popup-keys`;
  await s.eval(`window.keysPop = window.open(${JSON.stringify(url)}, "keys", "width=480,height=560"); true`, true);
  const popup = await waitFor("the pop-up's page", async () => (await targets()).find((t) => t.url === url));
  const p = new Session(popup.webSocketDebuggerUrl);
  const seen = () => p.eval("JSON.stringify(window.keysSeen)");
  try {
    await p.eval(`window.keysSeen = []; addEventListener("keydown", (e) => keysSeen.push((e.ctrlKey ? "Ctrl+" : "") + e.key), true); true`);
    const size = await p.eval("JSON.stringify([outerWidth, outerHeight])");
    // Chromium grants fullscreen only to a focused page, and Xvfb has no window manager
    // to focus the new window as a user's click would.
    await p.send("Page.bringToFront");
    await waitFor("the pop-up's page focused", () => p.eval("document.hasFocus()"));
    const entered = await p.eval(`document.documentElement.requestFullscreen().then(() => true, (e) => String(e))`, true);
    if (entered !== true) throw new Error(`fullscreen refused: ${entered}`);
    await waitFor("the pop-up's page in fullscreen", () => p.eval("!!document.fullscreenElement"));
    if ((await p.eval("JSON.stringify([outerWidth, outerHeight])")) !== size) throw new Error("the pop-up's window changed its size for its page's fullscreen");

    await rawKey(p, "Escape", "Escape", 27);
    await waitFor("fullscreen left", async () => !(await p.eval("!!document.fullscreenElement")));
    if ((await seen()) !== "[]") throw new Error(`the page saw ${await seen()}`);
    await rawKey(p, "Escape", "Escape", 27);
    await waitFor("Escape reaches the page outside fullscreen", async () => (await seen()) === '["Escape"]');

    // Ctrl (2) and Shift (8) with L.
    await rawKey(p, "L", "KeyL", 76, 2 | 8);
    await waitFor("the lock card for the escape chord", async () => (await uiState()).card?.card === "lock");
    if ((await seen()) !== '["Escape"]') throw new Error(`the page saw ${await seen()}`);
    await press(surf, "Escape");
    await waitFor("lock card closed", async () => (await uiState()).card === null);
  } finally {
    p.close();
    await s.eval("window.keysPop.close(); true");
    s.close();
    await waitFor("the pop-up closed", async () => !(await targets()).some((t) => t.url === url));
  }
});

// A page's pop-ups and its target=_blank links and forms are the page's own requests,
// as Chromium makes them: another site gets `Sec-Fetch-Site: cross-site`, the referrer,
// a form's method and body, and no SameSite=Strict cookie, so its defences against
// cross-site requests hold. A data: pop-up opens nothing, and a target=_blank link to
// another program asks in the page's tab instead of opening a tab. Opens its own opener
// tab and closes everything it opened.
export const popupsAreThePagesRequests = check("a page's pop-ups and new-tab links are its own cross-site requests, without Strict cookies", async () => {
  const site = `http://${fetchMetaHost}:${server.address().port}`;
  const before = await uiState();
  const known = new Set(before.tabs.map((t) => t.id));
  const groups = new Set(before.groups.map((g) => g.id));
  const notices = new Set(before.notices.map((n) => n.id));
  const openerUrl = `${origin}/two.html?fetch-meta-opener`;
  const pop = `${site}/fetch-meta?tag=window`;
  let s = null;
  try {
    // The other site's cookies, set by a tab the browser opened.
    await command({ cmd: "open_tab", url: `${site}/fetch-meta-cookies` });
    const cookies = await waitFor("the cookie page", async () => (await uiState()).tabs.find((t) => t.title === "Fetch meta cookies" && !t.loading));
    await command({ cmd: "close_tab", id: cookies.id });
    await command({ cmd: "open_tab", url: openerUrl });
    const openerTab = await waitFor("the opener tab", async () => (await uiState()).tabs.find((t) => t.url === openerUrl && !t.loading));
    s = new Session((await waitFor("the opener's page", async () => (await targets()).find((t) => t.url === openerUrl))).webSocketDebuggerUrl);

    // A link to another program asks in the page's own tab.
    await s.eval(`const m = document.createElement("a"); m.href = "mailto:fetch-meta@example.org"; m.target = "_blank";
      document.body.append(m); m.click(); true`, true);
    const ask = await waitFor("the question about the mail link", async () => {
      const p = (await uiState()).prompt;
      return p?.kind === "external" ? p : null;
    });
    if (!ask.origin.startsWith(origin)) throw new Error(`the question names ${ask.origin}`);
    await command({ cmd: "answer_prompt", id: ask.id, accept: false, text: "" });
    if ((await uiState()).tabs.some((t) => t.url.startsWith("mailto:"))) throw new Error("the mail link opened a tab");

    fetchMetaLog.length = 0;
    await s.eval(`const a = document.createElement("a"); a.href = ${JSON.stringify(`${site}/fetch-meta?tag=link`)}; a.target = "_blank";
      document.body.append(a); a.click(); true`, true);
    await s.eval(`window.open(${JSON.stringify(`${site}/fetch-meta?tag=open`)}); true`, true);
    await s.eval(`const f = document.createElement("form"); f.method = "post"; f.target = "_blank";
      f.action = ${JSON.stringify(`${site}/fetch-meta?tag=form`)};
      const i = document.createElement("input"); i.name = "v"; i.value = "posted"; f.append(i);
      document.body.append(f); f.submit(); true`, true);
    // A pop-up window and a tab asked for one after the other each land where they
    // belong. (Each needs a click of its own: Chromium takes the click with a pop-up.)
    await s.eval(`window.metaPop = window.open(${JSON.stringify(pop)}, "metapop", "width=400,height=400"); true`, true);
    await s.eval(`window.open(${JSON.stringify(`${site}/fetch-meta?tag=mixed`)}); true`, true);
    const seen = await waitFor("every request at the other site", async () => {
      const tags = ["link", "open", "form", "window", "mixed"];
      return tags.every((t) => fetchMetaLog.some((r) => r.tag === t)) ? tags.map((t) => fetchMetaLog.find((r) => r.tag === t)) : null;
    });
    const problems = [];
    for (const r of seen) {
      if (r.site !== "cross-site") problems.push(`${r.tag}: Sec-Fetch-Site ${r.site}`);
      if (/(^|; )fmstrict=1/.test(r.cookie)) problems.push(`${r.tag}: sent the Strict cookie`);
      if (!r.referer?.startsWith(origin)) problems.push(`${r.tag}: referrer ${r.referer}`);
    }
    for (const r of seen.filter((r) => r.tag !== "form")) {
      if (!/(^|; )fmlax=1/.test(r.cookie)) problems.push(`${r.tag}: no Lax cookie (${r.cookie || "none"})`);
    }
    const form = seen.find((r) => r.tag === "form");
    if (form.method !== "POST" || form.body !== "v=posted") problems.push(`form: ${form.method} ${JSON.stringify(form.body)}`);
    if (problems.length) throw new Error(problems.join("; "));
    const st = await waitFor("the tabs at the other site", async () => {
      const st = await uiState();
      return ["link", "open", "form", "mixed"].every((t) => st.tabs.some((x) => x.title === `Fetch meta ${t}`)) ? st : null;
    });
    if (st.tabs.some((t) => t.url === pop)) throw new Error("the sized pop-up opened as a tab");
    if (!(await targets()).some((t) => t.url === pop)) throw new Error("the sized pop-up has no window");
    if (st.tabs.find((t) => t.title === "Fetch meta open")?.group !== st.tabs.find((t) => t.id === openerTab.id)?.group) throw new Error("a pop-up's tab is not placed as a link of its opener");

    // A data: pop-up opens nothing.
    const count = (await uiState()).tabs.length;
    await s.eval(`window.open("data:text/html,<title>Fetch meta data</title>"); true`, true);
    await sleep(1000);
    if ((await targets()).some((t) => t.url.startsWith("data:text/html,<title>Fetch meta")) || (await uiState()).tabs.length !== count) throw new Error("a page opened a data: pop-up");
    // The refusal is said in the tray.
    await waitFor("the notice about the data: pop-up", async () =>
      (await uiState()).notices.find((n) => !notices.has(n.id) && n.topic === "links" && n.text.includes("a data: address")));
  } finally {
    if (s) {
      await s.eval("window.metaPop?.close(); true").catch(() => {});
      s.close();
    }
    await waitFor("the pop-up closed", async () => !(await targets()).some((t) => t.url === pop));
    const st = await uiState();
    for (const g of st.groups.filter((g) => !groups.has(g.id))) await command({ cmd: "ungroup", id: g.id });
    for (const t of st.tabs.filter((t) => !known.has(t.id))) await command({ cmd: "close_tab", id: t.id });
    // A notice waiting in the tray keeps the compact sidebar wide for later checks.
    for (const n of st.notices.filter((n) => !notices.has(n.id))) await command({ cmd: "dismiss_notice", id: n.id });
    await waitFor("only the tabs from before", async () => (await uiState()).tabs.every((t) => known.has(t.id)));
    if ((await uiState()).tabs.some((t) => t.id === before.active)) await command({ cmd: "activate", id: before.active, focus: false });
  }
});

export const unreachableShowsErrorPage = check("unreachable address shows the error page and keeps the URL", async () => {
  await command({ cmd: "navigate", input: "http://127.0.0.1:1/" });
  await waitFor("url kept", async () => (await uiState()).url === "http://127.0.0.1:1/");
  await waitFor("error page", async () =>
    (await targets()).some((t) => t.title === "Page not available"));
});

export const reloadRetriesErrorPage = check("reload on the error page loads the address again", async () => {
  const query = `k=${Math.random().toString(16).slice(2, 10)}`;
  const url = `${origin}/flaky.html?${query}`;
  flakyDown.add(query);
  try {
    await command({ cmd: "open_tab", url });
    const tab = await waitFor("error page", async () =>
      (await uiState()).tabs.find((t) => t.url === url && t.title === "Page not available" && !t.loading));
    // The site is back: Reload loads the address, not the error page again.
    flakyDown.delete(query);
    await command({ cmd: "reload" });
    await waitFor("the page loaded", async () => (await uiState()).tabs.find((t) => t.id === tab.id)?.title === "Fixture Flaky");
    await command({ cmd: "close_tab", id: tab.id });
    await waitFor("tab closed", async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
  } finally {
    flakyDown.delete(query);
  }
});

/** The PIDs of this browser's renderer processes (Linux: read from /proc). */
function rendererPids() {
  const pids = new Set();
  for (const pid of readdirSync("/proc").filter((p) => /^\d+$/.test(p))) {
    let args;
    try {
      // Chromium rewrites a renderer's arguments as one string with spaces.
      args = ` ${readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " ")} `;
    } catch {
      continue; // exited meanwhile
    }
    if (args.includes(" --type=renderer ") && args.includes(` --user-data-dir=${profile} `)) pids.add(Number(pid));
  }
  return pids;
}

/**
 * Opens `url`, of a host no other tab shows, in a new tab and returns the tab and the
 * renderer process that started for it.
 */
async function tabWithOwnRenderer(url) {
  const before = rendererPids();
  await command({ cmd: "open_tab", url });
  const tab = (await waitFor("its tab", async () => (await uiState()).tabs.find((t) => t.url === url && t.title === "Fixture Two" && !t.loading))).id;
  const started = [...rendererPids()].filter((p) => !before.has(p));
  if (started.length !== 1) throw new Error(`expected one new renderer for ${url}, found ${started.length}`);
  return { tab, pid: started[0] };
}

// The renderers are killed as the kernel's out-of-memory killer does (SIGKILL) rather
// than crashed through DevTools: a crashed renderer lives on until systemd-coredump has
// read it, which takes from seconds to minutes.
export const crashedTabShowsCrashPage = check("a tab whose renderer ended shows the crash page, at once or when shown, and Reload brings the page back", async () => {
  const host = () => `crash${Math.random().toString(16).slice(2, 10)}.localhost:${server.address().port}`;
  const title = async (id) => (await uiState()).tabs.find((t) => t.id === id)?.title;
  const before = (await uiState()).active;
  const opened = [];
  try {
    // The shown tab: the crash page at once, the address kept for Reload.
    const shownUrl = `http://${host()}/two.html`;
    const shown = await tabWithOwnRenderer(shownUrl);
    opened.push(shown.tab);
    process.kill(shown.pid, "SIGKILL");
    await waitFor("the crash page", async () => {
      const t = (await uiState()).tabs.find((x) => x.id === shown.tab);
      return t?.title === "Page crashed" && t.url === shownUrl;
    });
    await command({ cmd: "reload" });
    await waitFor("the page back", async () => (await title(shown.tab)) === "Fixture Two");
    // A tab in the background starts no renderer for its crash page until it is shown.
    const hidden = await tabWithOwnRenderer(`http://${host()}/two.html`);
    opened.push(hidden.tab);
    // Another of this check's own tabs is shown, so that the check does not depend on
    // the tab earlier checks left active.
    await command({ cmd: "activate", id: shown.tab, focus: false });
    await waitFor("the tab in the background", async () => (await uiState()).active === shown.tab);
    process.kill(hidden.pid, "SIGKILL");
    await waitFor("the renderer gone", () => !rendererPids().has(hidden.pid));
    await sleep(1500);
    if ((await title(hidden.tab)) !== "Fixture Two") throw new Error(`a background tab loaded ${await title(hidden.tab)}`);
    await command({ cmd: "activate", id: hidden.tab, focus: true });
    await waitFor("the crash page once shown", async () => (await title(hidden.tab)) === "Page crashed");
  } finally {
    for (const id of opened) await command({ cmd: "close_tab", id });
    if ((await uiState()).tabs.some((t) => t.id === before)) await command({ cmd: "activate", id: before, focus: false });
  }
});

export const pdfViewer = check("PDFs open in the built-in viewer", async () => {
  await command({ cmd: "navigate", input: `${origin}/doc.pdf` });
  await waitFor("PDF viewer frame", async () =>
    (await allTargets()).some((t) => t.url.startsWith("chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/")));
});

// Chromium's PDF viewer (the frame of its extension in the tab "PDFs open in the
// built-in viewer" leaves on doc.pdf) in the theme's dark look, in the light and the
// dark variant alike: the viewer paints the space around the pages dark itself. Read
// from what the viewer draws with the tokens (its toolbar, side panel and menu
// backgrounds), so that a CEF bump that renames them fails here; Chromium's own are
// rgb(60, 60, 60), rgb(40, 41, 42) and rgb(32, 33, 36).
export const pdfViewerTheme = check("the PDF viewer takes the theme's dark look, follows a theme change and has no Google Drive button", async () => {
  const frame = await waitFor("PDF viewer frame", async () =>
    (await allTargets()).find((t) => t.url.startsWith("chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/")));
  const viewer = new Session(frame.webSocketDebuggerUrl);
  try {
    const look = () => viewer.eval(`(() => {
      const shell = document.querySelector("pdf-viewer")?.shadowRoot;
      const toolbar = shell?.querySelector("viewer-toolbar")?.shadowRoot;
      const menu = toolbar?.querySelector("cr-action-menu")?.shadowRoot?.querySelector("dialog");
      const side = shell?.querySelector("viewer-pdf-sidenav");
      if (!toolbar || !menu || !side) return "the viewer's parts are missing";
      return [toolbar.querySelector("#toolbar"), side, menu].map((e) => getComputedStyle(e).backgroundColor).join(" / ");
    })()`);
    // The built-in dark ground #1c1c1e and surface #27272a; Fjord's dark ones, #151a21
    // and #1f2630 (ui::theme::pdf_viewer_sheet).
    const builtin = "rgb(28, 28, 30) / rgb(28, 28, 30) / rgb(39, 39, 42)";
    const fjord = "rgb(21, 26, 33) / rgb(21, 26, 33) / rgb(31, 38, 48)";
    await waitFor("the viewer in the built-in dark look", async () => (await look()) === builtin);
    const light = (await uiState()).light;
    await command({ cmd: "set_theme", light: !light });
    await sleep(1000);
    if ((await look()) !== builtin) throw new Error(`the other variant changed the viewer: ${await look()}`);
    await command({ cmd: "set_theme", light });
    try {
      await command({ cmd: "choose_theme", id: "builtin.fjord" });
      await waitFor("the viewer in Fjord", async () => (await look()) === fjord);
    } finally {
      await command({ cmd: "choose_theme", id: "builtin.default" });
    }
    await waitFor("the viewer back in the built-in look", async () => (await look()) === builtin);
    // Saving to Google Drive needs a Google account in the browser; the button is off
    // (feature PdfSaveToDrive, docs/privacy.md).
    const drive = await viewer.eval(`!!document.querySelector("pdf-viewer").shadowRoot
      .querySelector("viewer-toolbar").shadowRoot.querySelector("viewer-save-to-drive-controls")`);
    if (drive) throw new Error("the viewer shows a Google Drive button");
  } finally {
    viewer.close();
  }
});

/** The PDF viewer's toolbar, as an expression in the viewer's frame. */
const viewerToolbar = `document.querySelector("pdf-viewer").shadowRoot.querySelector("viewer-toolbar").shadowRoot`;

/** Picks the viewer's pen and draws one stroke across the first page. */
async function drawStroke(viewer) {
  // The pen's button stays disabled until the document has loaded, and a click on it
  // then does nothing.
  await waitFor("the viewer's pen enabled", () => viewer.eval(`${viewerToolbar}.querySelector("#annotate")?.disabled === false`));
  await viewer.eval(`${viewerToolbar}.querySelector("#annotate").click(), true`);
  await waitFor("the pen picked", () => viewer.eval(`${viewerToolbar}.querySelector("#annotate").getAttribute("aria-pressed") === "true"`));
  // The pen's panel opens beside the pages; the document is drawn on where the plugin
  // shows it.
  await sleep(500);
  const box = await viewer.eval(`(() => { const r = document.querySelector("pdf-viewer").shadowRoot.querySelector("#plugin").getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
  const at = (f) => ({ x: Math.round(box.x + box.w * (0.2 + 0.4 * f)), y: Math.round(box.y + box.h * (0.3 + 0.1 * f)) });
  const mouse = (type, p, buttons) => viewer.send("Input.dispatchMouseEvent", { type, x: p.x, y: p.y, button: "left", buttons, clickCount: 1 });
  await mouse("mouseMoved", at(0), 0);
  await mouse("mousePressed", at(0), 1);
  for (let i = 1; i <= 12; i++) await mouse("mouseMoved", at(i / 12), 1);
  await mouse("mouseReleased", at(1), 0);
}

// The viewer's annotations (Chromium's Ink2): in CEF 158 drawing and text annotations are
// on without a feature switch, and a stroke drawn with the pen can be undone. The
// viewer's features that send the document to Google stay off: saving to Drive,
// summaries and searchable text (Searchify), as the viewer's own flags say. An edited
// document asks before the page is left; the check leaves the tab on one.html.
export const pdfAnnotations = check("the PDF viewer draws annotations that can be undone, and its Google features stay off", async () => {
  const frame = await waitFor("PDF viewer frame", async () =>
    (await allTargets()).find((t) => t.url.startsWith("chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/")));
  const viewer = new Session(frame.webSocketDebuggerUrl);
  try {
    const flags = JSON.parse(await viewer.eval(`new Promise((r) => chrome.resourcesPrivate.getStrings("pdf", (s) => r(JSON.stringify(s))))`));
    const expected = { pdfInk2Enabled: true, pdfTextAnnotationsEnabled: true, pdfSaveToDrive: false, pdfGlicSummarizeEnabled: false, pdfSearchifySaveEnabled: false };
    for (const [name, value] of Object.entries(expected)) {
      if (flags[name] !== value) throw new Error(`the viewer's ${name} is ${flags[name]}, not ${value}`);
    }
    const undoable = () => viewer.eval(`!${viewerToolbar}.querySelector("#undo").disabled`);
    if (await undoable()) throw new Error("undo is offered before anything was drawn");
    await drawStroke(viewer);
    await waitFor("the stroke can be undone", undoable);
    await viewer.eval(`${viewerToolbar}.querySelector("#undo").click(), true`);
    await waitFor("nothing left to undo", async () => !(await undoable()));
  } finally {
    viewer.close();
  }
  // The edit was made: leaving asks first.
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  const leave = await waitFor("asked before leaving", async () => {
    const x = await uiState();
    return x.prompt ?? ((await activeTitle()) === "Fixture One" ? "left" : null);
  });
  if (leave !== "left") {
    if (leave.kind !== "leave") throw new Error(`asked ${JSON.stringify(leave)}`);
    await command({ cmd: "answer_prompt", id: leave.id, accept: true, text: "" });
  }
  await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
});

// Downloading an annotated PDF "With your changes": the viewer asks for a file through
// chrome.fileSystem.chooseEntry, which reaches the browser's file chooser (the fake
// portal, as in files.mjs), and writes the document with the stroke drawn into its page.
// Opens doc.pdf in a tab of its own and closes it; skipped without the fake portal.
export const pdfSavesAnnotations = check("the PDF viewer saves a document with its annotations where the file chooser says", async () => {
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-pdf-"));
  const answers = join(dir, "answer.json");
  let fake;
  try {
    fake = await startFakePortal(answers);
  } catch (e) {
    rmSync(dir, { recursive: true, force: true });
    if (process.env.BROWSER_E2E_PORTAL) throw new Error(`BROWSER_E2E_PORTAL asks for the fake portal: ${e.message}`);
    throw new Skipped(`${e.message}; BROWSER_E2E_PORTAL=1 makes this a failure`);
  }
  const saved = join(dir, "annotated.pdf");
  const url = `${origin}/doc.pdf`;
  let viewer;
  let tab;
  try {
    await command({ cmd: "open_tab", url });
    tab = await waitFor("its tab", async () => {
      const state = await uiState();
      return state.tabs.find((t) => t.id === state.active && t.url === url)?.id;
    });
    // The only viewer: "the PDF viewer draws annotations" left its PDF.
    const frame = await waitFor("its PDF viewer", async () =>
      (await allTargets()).find((t) => t.url.startsWith("chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/")));
    viewer = new Session(frame.webSocketDebuggerUrl);
    await waitFor("the viewer's toolbar", () => viewer.eval(`!!document.querySelector("pdf-viewer")?.shadowRoot?.querySelector("viewer-toolbar")?.shadowRoot?.querySelector("#annotate")`));
    await drawStroke(viewer);
    await waitFor("the stroke drawn", () => viewer.eval(`!${viewerToolbar}.querySelector("#undo").disabled`));
    answerWith(answers, { response: 0, uris: [`file://${saved.split("/").map(encodeURIComponent).join("/")}`] });
    const download = `${viewerToolbar}.querySelector("viewer-download-controls").shadowRoot`;
    await viewer.eval(`${download}.querySelector("#save").click(), true`);
    await waitFor("the download menu", () => viewer.eval(`${download}.querySelector("#menu").open`));
    await viewer.eval(`${download}.querySelector("#save-edited").click(), true`);
    const request = await waitFor("the file asked for", () => fake.requests[0]);
    if (request.method !== "SaveFile" || request.options.current_name !== "doc.pdf") throw new Error(`saving was asked as ${JSON.stringify(request)}`);
    const bytes = await waitFor("the document written", () => {
      const written = existsSync(saved) && readFileSync(saved);
      return written && written.toString("latin1").trimEnd().endsWith("%%EOF") && written;
    });
    if (bytes.subarray(0, 5).toString("latin1") !== "%PDF-") throw new Error("the saved file is not a PDF");
    // doc.pdf's only content is text (BT ... ET); the stroke is saved as a path in the
    // page's content: a move ("m") followed by lines ("l").
    const contents = [...bytes.toString("latin1").matchAll(/stream\r?\n([\s\S]*?)endstream/g)].map(([, s]) => {
      const raw = Buffer.from(s, "latin1");
      try {
        return inflateSync(raw).toString("latin1");
      } catch {
        return raw.toString("latin1");
      }
    });
    if (!contents.some((c) => /\d m\s[\s\S]*\d l\s/.test(c))) throw new Error("the saved document has no stroke");
  } finally {
    viewer?.close();
    fake.stop();
    // The edited document asks before its tab closes.
    if (tab !== undefined) {
      await command({ cmd: "close_tab", id: tab });
      await waitFor("its tab closed", async () => {
        const state = await uiState();
        if (state.prompt?.kind === "leave") await command({ cmd: "answer_prompt", id: state.prompt.id, accept: true, text: "" });
        return !state.tabs.some((t) => t.id === tab);
      });
    }
    rmSync(dir, { recursive: true, force: true });
  }
});

export const findInPage = check("find in page counts and steps through matches", async () => {
  await command({ cmd: "navigate", input: `${origin}/find.html` });
  await waitFor("find page", async () => (await activeTitle()) === "Fixture Find");
  // A new search makes its first match the active one ("1/3", never "0/3"), as typing
  // in the find bar does; the next one moves on.
  const shows = (current, count) => waitFor(`${current}/${count}`, async () => {
    const f = (await uiState()).find;
    return f?.current === current && f.count === count;
  });
  await command({ cmd: "find", text: "needle", forward: true, next: false });
  await shows(1, 3);
  await command({ cmd: "find", text: "needle", forward: true, next: true });
  await shows(2, 3);
  await command({ cmd: "find", text: "needle hay needle hay", forward: true, next: false });
  await shows(1, 1);
  // A search that ends the one before leaves no selection behind in the page.
  await command({ cmd: "find", text: "needlez", forward: true, next: false });
  await shows(0, 0);
  const page = new Session((await targets()).find((t) => t.url === `${origin}/find.html`).webSocketDebuggerUrl);
  try {
    const selected = await page.eval("String(getSelection())");
    if (selected !== "") throw new Error(`the page has "${selected}" selected`);
  } finally {
    page.close();
  }
  await command({ cmd: "stop_find" });
  await waitFor("find closed", async () => (await uiState()).find === null);
});

export const zoom = check("zoom steps through presets and resets", async () => {
  await command({ cmd: "zoom_in" });
  await waitFor("110%", async () => (await uiState()).zoom === 110);
  await command({ cmd: "zoom_out" });
  await command({ cmd: "zoom_out" });
  await waitFor("90%", async () => (await uiState()).zoom === 90);
  await command({ cmd: "zoom_reset" });
  await waitFor("100%", async () => (await uiState()).zoom === 100);
});

/** The active tab's address and zoom, as the address bar shows them. */
const activeZoom = async () => {
  const s = await uiState();
  return { url: s.tabs.find((t) => t.id === s.active)?.url ?? "", zoom: s.zoom };
};

export const zoomPerSite = check("zoom is kept per site in memory, not in the profile", async () => {
  const prefsFile = join(profile, "Default", "Preferences");
  const before = existsSync(prefsFile) ? statSync(prefsFile).mtimeMs : 0;
  const start = await waitFor("fixture origin", async () => {
    const a = await activeZoom();
    return a.url.startsWith(origin) && a.url;
  });
  await command({ cmd: "zoom_in" });
  await waitFor("110%", async () => (await uiState()).zoom === 110);
  // Another site has its own zoom, and the first one keeps its own.
  await command({ cmd: "navigate", input: `${cardOrigin}/one.html` });
  await waitFor("the other site at 100%", async () => {
    const a = await activeZoom();
    return a.url.startsWith(cardOrigin) && a.zoom === 100;
  });
  // Back to the page it found, which later checks rely on (no other tab at /one.html).
  await command({ cmd: "navigate", input: start });
  await waitFor("the first site at 110% again", async () => {
    const a = await activeZoom();
    return a.url.startsWith(origin) && a.zoom === 110;
  });
  // Chromium writes its preferences some seconds after a change; once it has, the
  // sites with a zoom of their own must not be in the file.
  await waitFor("Preferences written", () => existsSync(prefsFile) && statSync(prefsFile).mtimeMs > before, 30000);
  const zoomed = JSON.parse(readFileSync(prefsFile, "utf8")).partition?.per_host_zoom_levels ?? {};
  const hosts = Object.values(zoomed).flatMap((byHost) => Object.keys(byHost));
  if (hosts.length > 0) throw new Error(`Preferences lists zoomed sites: ${hosts.join(", ")}`);
  await command({ cmd: "zoom_reset" });
  await waitFor("100%", async () => (await uiState()).zoom === 100);
});

export const pageDialogs = check("page dialogs are asked in the browser UI and answered", async () => {
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  await waitFor("page", async () => (await activeTitle()) === "Fixture One");
  const page = (await targets()).find((t) => t.url === `${origin}/one.html`);
  const s = new Session(page.webSocketDebuggerUrl);
  // confirm() blocks the page until answered, so it runs after this call returns.
  await s.eval(`setTimeout(() => { window.answer = confirm("Proceed?"); }, 0); true`);
  const prompt = await waitFor("confirm shown", async () => (await uiState()).prompt);
  if (prompt.kind !== "confirm" || prompt.message !== "Proceed?" || prompt.origin !== origin) {
    throw new Error(`unexpected prompt ${JSON.stringify(prompt)}`);
  }
  await command({ cmd: "answer_prompt", id: prompt.id, accept: true, text: "" });
  await waitFor("prompt gone", async () => (await uiState()).prompt === null);
  const answer = await waitFor("answer", async () => (await s.eval("window.answer")) !== undefined && s.eval("window.answer"));
  s.close();
  if (answer !== true) throw new Error(`confirm returned ${answer}`);
});

export const permissionRequests = check("permission requests are asked and can be blocked; location is denied without asking", async () => {
  const page = (await targets()).find((t) => t.url === `${origin}/one.html`);
  const s = new Session(page.webSocketDebuggerUrl);
  await s.eval(`navigator.mediaDevices.getUserMedia({ video: true }).then(
    () => { window.cam = "granted"; }, (e) => { window.cam = "error " + e.name; }); true`);
  const prompt = await waitFor("permission shown", async () => (await uiState()).prompt);
  if (prompt.kind !== "permission" || prompt.message !== "use your camera") {
    throw new Error(`unexpected prompt ${JSON.stringify(prompt)}`);
  }
  await command({ cmd: "answer_prompt", id: prompt.id, accept: false, text: "" });
  const cam = await waitFor("denied", async () => s.eval("window.cam"));
  if (cam !== "error NotAllowedError") throw new Error(`the camera request ended with ${cam}`);
  // The browser has no location service, so an "Allow" would grant nothing: the
  // request is denied (PERMISSION_DENIED, error code 1) without a prompt.
  await s.eval(`navigator.geolocation.getCurrentPosition(
    () => { window.geo = "granted"; }, (e) => { window.geo = "error " + e.code; }); true`);
  const geo = await waitFor("location denied", async () => s.eval("window.geo"));
  s.close();
  if (geo !== "error 1") throw new Error(`geolocation ended with ${geo}`);
  if ((await uiState()).prompt) throw new Error("the location request was asked");
});
