// SponsorBlock (docs/adr/0055-sponsorblock.md): segments drawn on the player's progress
// bar, skips, mutes, buttons and the highlight in the player, against the fake API and
// the YouTube-shaped watch pages of lib/fixtures.mjs. Every launch passes
// --sponsorblock-api and --sponsorblock-video-host, so lookups reach the fake server only
// and its host counts as YouTube's.
//
// The page script draws in closed shadow roots and acts only on trusted events, so the
// checks read its elements through DevTools' DOM domain (which pierces closed roots) and
// press its buttons with DevTools input, as a user would; the page itself cannot.
//
// Order: anywhere after the first tab loads, in the order listed here. The first check
// opens the watch page with the feature off; the next ones turn it on and use that tab
// (the page script then arrives late, after the page's own scripts). The SPA checks
// change the tab's video; the last of them turns the feature off and closes the tab. The
// check without a player and the sessions check open tabs of their own with the feature
// on (the page script then comes at document start), turn it off again and close them;
// both rely on video A's answer still being fresh in the default session.

import { check, command, shownTarget, sleep, stderr, ui, uiState, waitFor } from "../lib/harness.mjs";
import { sha256, sponsorApi, sponsorLog, sponsorVideoHost, sponsorVideos } from "../lib/fixtures.mjs";

const A = "sbVideoAAAA";
const B = "sbVideoBBBB";
const C = "sbVideoCCCC";
const watchUrl = (id) => `http://${sponsorVideoHost}:${new URL(sponsorApi).port}/watch?v=${id}`;
const apiRequests = () => sponsorLog.filter((r) => r.path.startsWith("/api/"));
const ALL_CATEGORIES = ["sponsor", "selfpromo", "exclusive_access", "interaction", "intro", "outro", "preview", "hook", "filler", "music_offtopic", "poi_highlight"];
const ALL_ACTIONS = ["skip", "mute", "full", "poi"];
// The fixture's progress bar: 600 px wide; the video lasts 30 s.
const BAR_WIDTH = 600;
const SPONSOR_GREEN = "rgb(0, 212, 0)";
const SELFPROMO_YELLOW = "rgb(255, 255, 0)";

let page = null;
/** The watch page's tab, as a DevTools session (the shown one). */
const watchPage = async () => {
  page ??= await shownTarget("the watch page", (t) => t.type === "page" && t.url.includes(sponsorVideoHost));
  return page;
};
/** The video's current time. */
const now = async (session) => (session ?? (await watchPage())).eval("document.getElementById('v').currentTime");
/** Seeks to `t` and plays at normal speed (muted unless `sound`), as after a click. */
const playFrom = async (t, { session, sound = false } = {}) =>
  (session ?? (await watchPage())).eval(`(async () => { const v = document.getElementById('v');
    if (v.readyState < 1) await new Promise((r) => v.addEventListener('loadedmetadata', r, { once: true }));
    v.muted = ${!sound}; v.currentTime = ${Number(t)}; await v.play(); return v.duration; })()`, true);
const pause = async (session) => (session ?? (await watchPage())).eval("document.getElementById('v').pause()");
const defaults = async () => (await uiState()).settings.sponsorblock;
const setChoices = (sponsorblock) => command({ cmd: "set_sponsor_block", sponsorblock });

/**
 * The elements matching `selector` inside the page script's closed shadow root on the
 * host `host` ("bar" or "player"), with their text, box, class and background colour.
 * Empty when the host is not in the document.
 */
async function inShadow(host, selector, session) {
  const s = session ?? (await watchPage());
  const { root } = await s.send("DOM.getDocument", { depth: -1, pierce: true });
  const find = (n) => {
    const a = n.attributes ?? [];
    for (let i = 0; i < a.length; i += 2) if (a[i] === "data-sponsorblock" && a[i + 1] === host) return n;
    for (const c of [...(n.children ?? []), ...(n.shadowRoots ?? [])]) {
      const f = find(c);
      if (f) return f;
    }
    return null;
  };
  const found = find(root);
  const shadow = found?.shadowRoots?.[0];
  if (!shadow) return [];
  if (shadow.shadowRootType !== "closed") throw new Error(`the ${host} host's shadow root is ${shadow.shadowRootType}, not closed`);
  const { nodeIds } = await s.send("DOM.querySelectorAll", { nodeId: shadow.nodeId, selector });
  const out = [];
  for (const nodeId of nodeIds) {
    const { object } = await s.send("DOM.resolveNode", { nodeId });
    const r = await s.send("Runtime.callFunctionOn", {
      objectId: object.objectId, returnByValue: true,
      functionDeclaration: `function () { const r = this.getBoundingClientRect(); const st = getComputedStyle(this);
        return { text: this.textContent, x: r.x, y: r.y, width: r.width, height: r.height, cls: this.getAttribute("class") ?? "",
          colour: st.backgroundColor, opacity: st.opacity }; }`,
    });
    out.push(r.result.value);
  }
  return out;
}
/** The notice in the player, if one shows. */
const notice = async (session) => (await inShadow("player", ".notice", session))[0] ?? null;
const waitNotice = (what, test, session, timeout = 5000) =>
  waitFor(what, async () => { const n = await notice(session); return n && test(n.text) ? n : null; }, timeout);
/** The box of an element of the watch page. */
const box = async (selector, session) => (session ?? (await watchPage())).call((selector) => {
  const r = document.querySelector(selector)?.getBoundingClientRect();
  return r ? { x: r.x, y: r.y, width: r.width, height: r.height } : null;
}, selector);
/** Clicks the notice's button number `n` (0: its main action) with DevTools input. */
async function pressNoticeButton(n, session) {
  const s = session ?? (await watchPage());
  const buttons = await inShadow("player", ".notice button", s);
  const b = buttons[n];
  if (!b) throw new Error(`the notice has no button ${n}`);
  const x = b.x + b.width / 2, y = b.y + b.height / 2;
  for (const type of ["mousePressed", "mouseReleased"]) {
    await s.send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 });
  }
}
/** The segments drawn on the bar: their offset and width in px from the bar's left. */
async function drawn(session) {
  const bar = await box(".ytp-progress-bar", session);
  const segs = await inShadow("bar", ".seg, .poi", session);
  return segs.map((s) => ({ left: s.x - bar.x, width: s.width, colour: s.colour, cls: s.cls }));
}
const near = (a, b, tolerance = 1.5) => Math.abs(a - b) <= tolerance;
/** Throws unless a segment from `start` to `end` seconds is drawn in `colour` on a bar `barWidth` px wide. */
function expectDrawn(segs, start, end, colour, barWidth = BAR_WIDTH) {
  const left = (start / 30) * barWidth, width = ((end - start) / 30) * barWidth;
  if (!segs.some((s) => near(s.left, left) && near(s.width, width) && s.colour === colour)) {
    throw new Error(`no ${colour} segment from ${start} s to ${end} s at ${left.toFixed(1)} px, ${width.toFixed(1)} px wide: ${JSON.stringify(segs)}`);
  }
}

export const sponsorBlockOffSendsNothing = check("SponsorBlock is off by default: a watch page plays through its segment, nothing is looked up or added to the page", async () => {
  if ((await defaults()).enabled) throw new Error("SponsorBlock is on by default");
  await command({ cmd: "open_tab", url: watchUrl(A) });
  const duration = await playFrom(1.5);
  if (Math.abs(duration - 30) > 0.5) throw new Error(`the fixture medium lasts ${duration} s`);
  // Through the sponsor segment's start (2 s) and on.
  await waitFor("playback past 3.5 s", async () => (await now()) > 3.5, 8000);
  const t = await now();
  await pause();
  if (t > 11) throw new Error(`the video skipped to ${t} s with SponsorBlock off`);
  if (apiRequests().length) throw new Error(`looked up with SponsorBlock off: ${apiRequests().map((r) => r.path).join(", ")}`);
  if (await (await watchPage()).eval("document.querySelectorAll('[data-sponsorblock]').length")) throw new Error("the page script added elements with SponsorBlock off");
});

export const sponsorBlockSkipsAndUndoes = check("SponsorBlock on: one lookup by hash prefix only, segments on the progress bar, a skip with an in-player notice whose Undo plays the segment", async () => {
  const choices = await defaults();
  await setChoices({ ...choices, enabled: true });
  // Turning it on looks up the open watch page.
  const request = await waitFor("the lookup", () => apiRequests()[0], 10000);
  const prefix = sha256(A).slice(0, 5);
  if (request.path !== `/api/skipSegments/${prefix}`) throw new Error(`lookup path ${request.path}, expected the 5-character prefix ${prefix}`);
  const whole = `${request.path}?${request.query}`;
  if (whole.includes(A) || whole.includes(sha256(A).slice(0, 6))) throw new Error(`the lookup carries more than the prefix: ${whole}`);
  const query = new URLSearchParams(request.query);
  const categories = JSON.parse(query.get("categories") ?? "null");
  if (JSON.stringify(categories) !== JSON.stringify(ALL_CATEGORIES)) throw new Error(`categories ${JSON.stringify(categories)}: every lookup should ask for all`);
  const actions = JSON.parse(query.get("actionTypes") ?? "null");
  if (JSON.stringify(actions) !== JSON.stringify(ALL_ACTIONS)) throw new Error(`actionTypes ${JSON.stringify(actions)}`);
  for (const header of ["cookie", "referer", "origin"]) {
    if (request.headers[header] !== undefined) throw new Error(`the lookup sent ${header}: ${request.headers[header]}`);
  }
  if (request.host !== new URL(sponsorApi).host) throw new Error(`the lookup went to ${request.host}`);

  // Drawn before the video plays: the sponsor skip (2-12 s) and mute (14-16 s) in
  // green, the self-promotion (20-25 s) in yellow; the decoy's segment (0-29 s, another
  // video sharing the prefix) never.
  const segs = await waitFor("three segments on the bar", async () => { const d = await drawn(); return d.length === 3 && d; }, 5000);
  expectDrawn(segs, 2, 12, SPONSOR_GREEN);
  expectDrawn(segs, 14, 16, SPONSOR_GREEN);
  expectDrawn(segs, 20, 25, SELFPROMO_YELLOW);

  // Playback crossing the start (2 s) jumps to the end (12 s).
  await playFrom(1.2);
  await waitFor("the skip", async () => (await now()) >= 12, 8000);
  const after = await now();
  if (after > 14) throw new Error(`skipped to ${after} s, expected the segment's end (12 s)`);
  const skipped = await waitNotice("the skip notice", (t) => t.includes("Skipped: Sponsor"));
  if (!skipped.text.includes("Undo")) throw new Error(`the notice reads ${skipped.text}`);
  const player = await box("#movie_player");
  if (skipped.x < player.x || skipped.y < player.y || skipped.x + skipped.width > player.x + player.width || skipped.y + skipped.height > player.y + player.height) {
    throw new Error(`the notice ${JSON.stringify(skipped)} is not inside the player ${JSON.stringify(player)}`);
  }
  await waitFor("the skip counted", async () => {
    const s = (await uiState()).settings.sponsorblockStats;
    return s.skipped === 1 && near(s.saved, 10, 0.01);
  }, 5000);

  // Undo: back to the segment's start, the segment plays, and a Skip button is offered.
  await pressNoticeButton(0);
  await waitFor("the seek back", async () => { const t = await now(); return t >= 2 && t < 4; }, 5000);
  await waitNotice("the offer to skip it after all", (t) => t.includes("Sponsor") && t.includes("Skip") && !t.includes("Skipped"));
  await waitFor("playback inside the segment", async () => (await now()) > 4, 6000);
  const inside = await now();
  if (inside >= 11) throw new Error(`the undone segment was skipped again (at ${inside} s)`);
  await pause();
  await waitFor("the skip taken back from the count", async () => (await uiState()).settings.sponsorblockStats.skipped === 0, 5000);
  if (apiRequests().length !== 1) throw new Error(`${apiRequests().length} lookups for one video`);
});

export const sponsorBlockButtonAndKey = check("SponsorBlock offers a Skip button for a segment set to Button while it plays, and Enter presses it", async () => {
  if (!(await defaults()).enabled) throw new Error("relies on the previous check turning SponsorBlock on");
  if ((await defaults()).categories.selfpromo !== "button") throw new Error("self-promotion is not offered with a button by default");
  const session = await watchPage();
  // The self-promotion (20-25 s) is offered, not skipped.
  await playFrom(19.4);
  const offer = await waitNotice("the offer", (t) => t.includes("Self-promotion") && t.includes("Skip"), session, 6000);
  if (!offer.text.includes("0:20") || !offer.text.includes("0:25")) throw new Error(`the offer reads ${offer.text}`);
  if ((await now()) >= 24) throw new Error("the segment set to Button was skipped by itself");
  // An Enter the page makes up is not the user's: nothing happens.
  await session.eval("window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })), document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))");
  await sleep(400);
  if ((await now()) >= 24.5) throw new Error("an untrusted Enter from the page skipped the segment");
  // Enter on the page (focus on the player, as after a click on the video) skips it.
  const player = await box("#movie_player");
  const at = { x: player.x + 40, y: player.y + 40 };
  for (const type of ["mousePressed", "mouseReleased"]) {
    await session.send("Input.dispatchMouseEvent", { type, ...at, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 });
  }
  for (const type of ["keyDown", "keyUp"]) {
    await session.send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, ...(type === "keyDown" ? { text: "\r" } : {}) });
  }
  await waitFor("the skip to 25 s", async () => (await now()) >= 25, 5000);
  await waitNotice("the skip notice", (t) => t.includes("Skipped: Self-promotion"), session);
  await pause();
  await waitFor("the skip counted", async () => (await uiState()).settings.sponsorblockStats.skipped === 1, 5000);
});

export const sponsorBlockMutes = check("SponsorBlock mutes a mute segment while it plays and gives the sound back after it", async () => {
  const session = await watchPage();
  try {
    await playFrom(13.2, { sound: true });
    await waitFor("muted inside the segment (14-16 s)", () => session.eval("(() => { const v = document.getElementById('v'); return v.muted && v.currentTime >= 14 && v.currentTime < 16.2; })()"), 6000);
    await waitNotice("the mute notice", (t) => t.includes("Muted: Sponsor") && t.includes("Unmute"), session);
    await waitFor("the sound back after 16 s", () => session.eval("(() => { const v = document.getElementById('v'); return !v.muted && v.currentTime > 16; })()"), 6000);
    const t = await now();
    if (t > 19) throw new Error(`playback jumped to ${t} s: a mute segment is not skipped`);
  } finally {
    await session.eval("(() => { const v = document.getElementById('v'); v.pause(); v.muted = true; })()");
  }
});

export const sponsorBlockSettings = check("Settings › SponsorBlock shows each category in its colour, and its choices change what the player does", async () => {
  const choices = await defaults();
  if (!choices.enabled) throw new Error("relies on the checks above turning SponsorBlock on");
  try {
    await command({ cmd: "set_settings_open", open: true });
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await ui.eval(`[...document.querySelectorAll(".settings-category")].find((b) => b.innerText.includes("SponsorBlock")).click()`);
    const rows = await waitFor("eleven category rows", () => ui.eval(`(() => {
      const rows = [...document.querySelectorAll(".sb-category")];
      return rows.length === 11 && rows.map((r) => ({ key: r.dataset.category, colour: getComputedStyle(r.querySelector(".sb-swatch")).backgroundColor }));
    })()`));
    if (rows.find((r) => r.key === "sponsor")?.colour !== SPONSOR_GREEN) throw new Error(`the sponsor swatch is ${JSON.stringify(rows[0])}`);
    const saved = await ui.eval(`document.querySelector("[data-setting='sponsorblock/saved']")?.innerText ?? ""`);
    if (!saved.includes("5 s saved in 1 segment")) throw new Error(`the time saved reads ${saved}`);
    // Sponsor to "Bar only" through the settings: drawn, not skipped.
    await ui.eval(`[...document.querySelectorAll(".sb-category[data-category='sponsor'] .segment")].find((b) => b.textContent === "Bar only").click()`);
    await waitFor("sponsor set to bar", async () => (await defaults()).categories.sponsor === "bar");
    await command({ cmd: "set_settings_open", open: false });
    await sleep(300);
    await playFrom(1.2);
    await waitFor("playback past 3.5 s", async () => (await now()) > 3.5, 8000);
    if ((await now()) > 11) throw new Error("a sponsor segment set to Bar only was skipped");
    await pause();
    if ((await drawn()).length !== 3) throw new Error("the segments set to Bar only are not drawn");
    // Off: not drawn at all; the self-promotion still is.
    await setChoices({ ...choices, categories: { ...choices.categories, sponsor: "off" } });
    await waitFor("only the self-promotion drawn", async () => { const d = await drawn(); return d.length === 1 && d[0].colour === SELFPROMO_YELLOW; }, 5000);
    // Skip again, but shorter than the minimum duration (10 s < 11 s): not skipped.
    await setChoices({ ...choices, min_duration: 11 });
    await waitFor("three segments again", async () => (await drawn()).length === 3, 5000);
    await playFrom(1.2);
    await waitFor("playback past 3.5 s", async () => (await now()) > 3.5, 8000);
    if ((await now()) > 11) throw new Error("a segment shorter than the minimum duration was skipped");
    await pause();
  } finally {
    await command({ cmd: "set_settings_open", open: false });
    await setChoices(choices);
  }
});

export const sponsorBlockFollowsSpaNavigation = check("SponsorBlock follows a watch page that changes videos without loading (history.pushState): new segments drawn and skipped", async () => {
  const choices = await defaults();
  if (!choices.enabled) throw new Error("relies on the checks above turning SponsorBlock on");
  const session = await watchPage();
  await session.eval(`{ history.pushState({}, "", "/watch?v=${B}"); const v = document.getElementById('v');
    v.src = "/media.wav?b"; v.load(); }`);
  const prefix = sha256(B).slice(0, 5);
  await waitFor("the second lookup", () => apiRequests().find((r) => r.path === `/api/skipSegments/${prefix}`), 10000);
  if (!sponsorVideos[B]) throw new Error("fixture missing");
  // B's one segment, 3-15 s, replaces A's three on the bar.
  const segs = await waitFor("B's segment on the bar", async () => { const d = await drawn(); return d.length === 1 && d; }, 5000);
  expectDrawn(segs, 3, 15, SPONSOR_GREEN);
  await playFrom(2.4);
  await waitFor("the skip in the second video", async () => (await now()) >= 15, 8000);
  await waitNotice("its notice", (t) => t.includes("Skipped: Sponsor"));
  await pause();

  // In fullscreen the segments follow the wider bar and the notice shows in the player.
  // Chromium grants fullscreen only to a focused page; Xvfb has no window manager to
  // focus it as a click would.
  await session.send("Page.bringToFront");
  await waitFor("the watch page focused", () => session.eval("document.hasFocus()"));
  const entered = await session.eval("document.getElementById('movie_player').requestFullscreen().then(() => true, (e) => String(e))", true);
  if (entered !== true) throw new Error(`fullscreen refused: ${entered}`);
  try {
    await waitFor("the player in fullscreen", () => session.eval("document.fullscreenElement?.id === 'movie_player'"));
    // Measured each time: the window takes a moment to settle at its fullscreen size.
    await waitFor("B's segment on the wider bar", async () => {
      const bar = await box(".ytp-progress-bar");
      if (bar.width < BAR_WIDTH + 50) throw new Error(`the bar is ${bar.width} px wide in fullscreen`);
      expectDrawn(await drawn(), 3, 15, SPONSOR_GREEN, bar.width);
      return true;
    }, 5000);
    await playFrom(2.4);
    await waitFor("the skip in fullscreen", async () => (await now()) >= 15, 8000);
    const n = await waitNotice("the notice in fullscreen", (t) => t.includes("Skipped: Sponsor"));
    const player = await box("#movie_player");
    if (n.x < player.x || n.y < player.y || n.x + n.width > player.x + player.width || n.y + n.height > player.y + player.height || n.width === 0) {
      throw new Error(`the notice ${JSON.stringify(n)} is not inside the fullscreen player ${JSON.stringify(player)}`);
    }
    await pause();
  } finally {
    await session.eval("document.fullscreenElement ? document.exitFullscreen().then(() => true) : true");
    await waitFor("fullscreen left", async () => !(await session.eval("!!document.fullscreenElement")));
  }
});

export const sponsorBlockHighlightAndLabel = check("SponsorBlock labels a whole-video category in the player, offers the highlight when a video starts, and leaves nothing behind when turned off", async () => {
  const choices = await defaults();
  try {
    if (!choices.enabled) throw new Error("relies on the checks above turning SponsorBlock on");
    const session = await watchPage();
    await session.eval(`{ history.pushState({}, "", "/watch?v=${C}"); const v = document.getElementById('v');
      v.src = "/media.wav?c"; v.load(); }`);
    const label = await waitFor("the whole-video label", async () => (await inShadow("player", ".label .pill"))[0], 10000);
    if (!label.text.includes("Exclusive access")) throw new Error(`the label reads ${label.text}`);
    const poi = await waitFor("the highlight's mark on the bar", async () => (await drawn()).find((s) => s.cls === "poi"), 5000);
    if (!near(poi.left + poi.width / 2, (20 / 30) * BAR_WIDTH, 2.5)) throw new Error(`the highlight mark is at ${JSON.stringify(poi)}`);
    await playFrom(1);
    const offer = await waitNotice("the highlight offer", (t) => t.includes("Highlight at 0:20"), session, 6000);
    if (!offer.text.includes("Jump")) throw new Error(`the offer reads ${offer.text}`);
    await pressNoticeButton(0);
    await waitFor("the jump to 20 s", async () => { const t = await now(); return t >= 20 && t < 23; }, 5000);
    await pause();
    // Turned off: the page script takes everything of its own out of the page.
    await setChoices({ ...choices, enabled: false });
    await waitFor("nothing of SponsorBlock left in the page", () => session.eval("document.querySelectorAll('[data-sponsorblock]').length === 0"), 5000);
  } finally {
    await setChoices({ ...choices, enabled: false });
    page?.close();
    page = null;
    const tab = (await uiState()).tabs.find((t) => t.url.includes(sponsorVideoHost));
    if (tab) await command({ cmd: "close_tab", id: tab.id });
  }
});

export const sponsorBlockWithoutPlayer = check("SponsorBlock without YouTube's player around the video still skips, shows its notice in the page's corner and logs it once", async () => {
  const choices = await defaults();
  const url = `${watchUrl(A)}&bare=1`;
  let session = null;
  try {
    await setChoices({ ...choices, enabled: true });
    await command({ cmd: "open_tab", url });
    session = await shownTarget("the bare watch page", (t) => t.type === "page" && t.url === url);
    await playFrom(1.2, { session });
    await waitFor("the skip", async () => (await now(session)) >= 12, 8000);
    const n = await waitNotice("the notice", (t) => t.includes("Skipped: Sponsor"), session);
    const stack = (await inShadow("player", ".stack", session))[0];
    if (!stack?.cls.split(" ").includes("corner")) throw new Error(`the notice is not in the corner: ${JSON.stringify(stack)}`);
    const view = await session.eval("JSON.stringify([innerWidth, innerHeight])").then(JSON.parse);
    if (n.width === 0 || n.x < 0 || n.y < 0 || n.x + n.width > view[0] || n.y + n.height > view[1]) throw new Error(`the notice ${JSON.stringify(n)} is outside the page's ${view}`);
    if (n.x + n.width < view[0] - 80 || n.y + n.height < view[1] - 80) throw new Error(`the notice ${JSON.stringify(n)} is not in the bottom right corner of ${view}`);
    await pause(session);
    const warning = "warning: sponsorblock: no YouTube player found";
    await waitFor("the warning", () => stderr.includes(warning), 3000);
    // Again in the same page: no second warning.
    await playFrom(1.2, { session });
    await waitFor("the skip again", async () => (await now(session)) >= 12, 8000);
    await pause(session);
    await sleep(300);
    const count = stderr.split(warning).length - 1;
    if (count !== 1) throw new Error(`the missing player was logged ${count} times`);
  } finally {
    session?.close();
    await setChoices({ ...choices, enabled: false });
    const tab = (await uiState()).tabs.find((t) => t.url === url);
    if (tab) await command({ cmd: "close_tab", id: tab.id });
  }
});

// Answers are kept per session: video A, answered for the default session by the checks
// above (and still fresh there), is looked up again for a private tab, and again for
// the next private session once the first ended with its tab. Turns the feature on and
// off again, and closes its tabs.
export const sponsorBlockSessionsApart = check("SponsorBlock answers of one session never serve another: a private tab looks the video up itself", async () => {
  const choices = await defaults();
  const before = (await uiState()).active;
  const prefix = `/api/skipSegments/${sha256(A).slice(0, 5)}`;
  const lookupsOfA = () => apiRequests().filter((r) => r.path === prefix).length;
  const opened = [];
  let session = null;
  try {
    await setChoices({ ...choices, enabled: true });
    const start = lookupsOfA();
    if (start < 1) throw new Error("relies on the checks above looking A up in the default session");
    // The default session still has its answer: no request, and the page (with the page
    // script from its start this time) draws the segments before it plays.
    await command({ cmd: "open_tab", url: watchUrl(A) });
    opened.push(await waitFor("the default tab", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === watchUrl(A) && !x.loading)?.id; }));
    session = await shownTarget("the new watch page", (t) => t.type === "page" && t.url === watchUrl(A));
    await waitFor("its segments drawn", async () => (await drawn(session)).length === 3, 8000);
    await playFrom(1.2, { session });
    await waitFor("its skip", async () => (await now(session)) >= 12, 8000);
    await pause(session);
    if (lookupsOfA() !== start) throw new Error("the default session looked A up again within its answer's lifetime");
    for (const n of [1, 2]) {
      await command({ cmd: "new_private_tab" });
      const priv = await waitFor("a private tab", async () => { const x = await uiState(); const t = x.tabs.find((t) => t.id === x.active); return t?.session.kind === "private" && t; });
      await command({ cmd: "navigate", input: watchUrl(A) });
      await waitFor(`private session ${n}'s own lookup`, () => lookupsOfA() === start + n, 10000);
      await command({ cmd: "close_tab", id: priv.id });
      await waitFor("the private tab closed", async () => !(await uiState()).tabs.some((t) => t.id === priv.id));
    }
  } finally {
    session?.close();
    await setChoices({ ...choices, enabled: false });
    for (const id of opened) if ((await uiState()).tabs.some((t) => t.id === id)) await command({ cmd: "close_tab", id });
    await command({ cmd: "activate", id: before, focus: true });
  }
});
