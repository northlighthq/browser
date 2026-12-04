// Navigation: the address bar, history, popups, error, crash and PDF pages, find, zoom, and
// the page dialogs and permission prompts asked in the browser UI.
//
// Order: "address bar input navigates" runs on the start tab, and "back and forward"
// walks the history it leaves. "window.open from a page opens a tab" needs the tab that
// shows Fixture Two and expects it to be the only tab. "zoom steps through presets"
// expects the fixture origin at 100 %. "permission requests are asked" asks from the
// page that "page dialogs are asked" leaves open. "a tab whose renderer ended" (Linux
// only) kills the renderers of hosts of its own, which no other open tab shares.

import { readdirSync, readFileSync } from "node:fs";
import { origin, server, flakyDown } from "../lib/fixtures.mjs";
import { allTargets, targets, waitFor, Session, check, uiState, command, activeTitle, ui, stderr, sleep, profile } from "../lib/harness.mjs";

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
