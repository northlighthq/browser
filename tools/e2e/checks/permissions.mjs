// Site permissions: answers given only this time, requests the browser cannot describe,
// answers remembered for a site, forgetting them in the lock card (which stops a stream
// they allowed, also in a protected container), private sessions, pop-ups blocked
// without a click, and what lasts across a restart.
//
// Camera requests use Chromium's fake camera (`--use-fake-device-for-media-stream` in the
// harness); every request still goes through the browser's prompt. Each check uses
// hosts of its own under localhost (`perm-*.localhost`, loopback in Chromium and a
// secure context), so no other tab shows the site and no other check sees its answers.
//
// Order: after "permission requests are asked" (navigation.mjs). "a blocked site" leaves
// notifications blocked on perm-site.localhost, which "remembered answers survive a
// restart" expects after the restart; "a private tab's remembered answers" uses the
// private token, which "nothing a private tab saw was written to the profile"
// (shutdown.mjs) then looks for in the whole profile. "forgetting a camera remembered
// in a protected container" runs after the passwords checks (the vault exists) and
// deletes the container it made. Every check leaves the start tab active on a fixture
// page.

import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { origin, server, privateToken } from "../lib/fixtures.mjs";
import { targets, waitFor, Session, check, step, ui, surf, uiState, command, profile, sleep, stderr, STOCK_LIBCEF, needsPatch, Skipped, child, display, exited, relaunch, useProfile } from "../lib/harness.mjs";
import { centerOf, leftClick, press } from "../lib/input.mjs";
import { drawnCard, cardClosed } from "../lib/surface.mjs";
import { clickInPasswordCard, drawnPassword, passwordCardGone, typeInPasswordCard } from "./passwords.mjs";

const site = (host) => `http://${host}.localhost:${server.address().port}`;

/** Opens `url` in the active tab and returns a DevTools session on its page. */
async function openPage(url) {
  await command({ cmd: "navigate", input: url });
  const page = await waitFor(`page ${url}`, async () => (await targets()).find((t) => t.url === url));
  const s = new Session(page.webSocketDebuggerUrl);
  await waitFor("page loaded", () => s.eval("document.readyState === 'complete'"));
  return s;
}

/** Starts `expression` (a promise) in the page; its outcome lands in `window.outcome`. */
const start = (s, expression) =>
  s.eval(`window.outcome = undefined; (${expression}).then((v) => { window.outcome = "ok " + v; }, (e) => { window.outcome = "error " + e.name; }); true`, true);
const outcome = (s) => waitFor("the request's outcome", () => s.eval("window.outcome"));
const camera = `navigator.mediaDevices.getUserMedia({ video: true }).then((m) => { m.getTracks().forEach((t) => t.stop()); return "camera"; })`;
const notifications = `Notification.requestPermission()`;

/** The prompt shown for the active tab, once it asks for `message`. */
const promptFor = (message) => waitFor(`prompt "${message}"`, async () => {
  const p = (await uiState()).prompt;
  if (p && (p.kind !== "permission" || p.message !== message)) throw new Error(`unexpected prompt ${JSON.stringify(p)}`);
  return p;
});

/** Fails if a prompt shows within a second. */
async function noPrompt(what) {
  await sleep(1000);
  const p = (await uiState()).prompt;
  if (p) throw new Error(`${what} was asked: ${JSON.stringify(p)}`);
}

const permissionsFile = () => join(profile, "site-permissions.json");
const fileText = () => (existsSync(permissionsFile()) ? readFileSync(permissionsFile(), "utf8") : "");

export const answeredOnce = check("an answer given only this time lasts the visit and is asked again on the next", async () => {
  const once = `${site("perm-once")}/one.html`;
  const s = await openPage(once);
  await start(s, notifications);
  const prompt = await promptFor("show notifications");
  await command({ cmd: "answer_prompt", id: prompt.id, accept: false, text: "" });
  if ((await outcome(s)) !== "ok denied") throw new Error(`the page got ${await s.eval("window.outcome")}`);
  // Chromium holds the answer for the visit: the page is not asked twice.
  await start(s, notifications);
  await noPrompt("a second request in the same visit");
  if ((await outcome(s)) !== "ok denied") throw new Error("the second request was not denied");
  s.close();
  // Another site, then back: the answer is gone, the site is asked again.
  (await openPage(`${site("perm-other")}/one.html`)).close();
  const again = await openPage(once);
  await start(again, notifications);
  const asked = await promptFor("show notifications");
  await command({ cmd: "answer_prompt", id: asked.id, accept: false, text: "" });
  await outcome(again);
  again.close();
  if (fileText().includes("perm-once")) throw new Error("an answer given once was written to the profile");
});

export const undescribedForTheVisit = check("a request the browser cannot describe is denied, and Chromium keeps the denial for the visit only", async () => {
  const url = `${site("perm-sysex")}/one.html`;
  // MIDI with system exclusive messages: no words for it, so denied without asking.
  const sysex = `navigator.requestMIDIAccess({ sysex: true }).then(() => "granted")`;
  const state = (s) => s.eval(`navigator.permissions.query({ name: "midi", sysex: true }).then((p) => p.state)`, true);
  const denials = () => stderr.split("\n").filter((l) => l.startsWith("warning: denied a permission request from") && l.includes("perm-sysex")).length;
  const before = denials();
  const s = await openPage(url);
  await start(s, sysex);
  if ((await outcome(s)) !== "error NotAllowedError") throw new Error(`the page got ${await s.eval("window.outcome")}`);
  await waitFor("the denial reported", () => denials() === before + 1);
  if ((await state(s)) !== "denied") throw new Error(`the page sees ${await state(s)} during the visit`);
  s.close();
  (await openPage(`${site("perm-other")}/one.html`)).close();
  // Chromium's record of the denial is gone: the next visit's request reaches the
  // browser again, which denies it again.
  const again = await openPage(url);
  if ((await state(again)) !== "prompt") throw new Error(`Chromium still answers for the site: ${await state(again)}`);
  await start(again, sysex);
  if ((await outcome(again)) !== "error NotAllowedError") throw new Error(`the page got ${await again.eval("window.outcome")}`);
  await waitFor("the request asked of the browser again", () => denials() === before + 2);
  again.close();
});

/** Forgets, in the active tab's lock card, the one answer remembered for its site. */
async function forgetInLockCard() {
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("lock card", async () => (await uiState()).card?.card === "lock");
  await waitFor("lock card drawn", async () => (await drawnCard())?.text.includes("Permissions"));
  if (!(await surf.eval(`document.querySelector('[data-section="lock.permissions"] .card-fold')?.getAttribute("aria-expanded") === "true"`))) {
    await leftClick(surf, await centerOf(surf, '[data-section="lock.permissions"] .card-fold'));
  }
  await waitFor("remembered answer listed", async () => (await drawnCard())?.text.includes("Always allowed"));
  await leftClick(surf, await centerOf(surf, '[data-section="lock.permissions"] dd.remembered button'));
  await waitFor("forgotten", async () => !(await drawnCard())?.text.includes("Always allowed"));
  await press(surf, "Escape");
  await cardClosed();
}

export const rememberedAllow = check("a camera allowed for the site is not asked again until the lock card forgets it", async () => {
  const url = `${site("perm-site")}/one.html`;
  const s = await openPage(url);
  await start(s, camera);
  const prompt = await promptFor("use your camera");
  if (prompt.remember !== "site") throw new Error(`the prompt offers to remember ${prompt.remember}`);
  const label = await ui.eval(`document.querySelector(".notice.prompt .notice-remember")?.textContent ?? ""`);
  if (!label.includes("Remember for this site")) throw new Error(`the request shows "${label}"`);
  await command({ cmd: "answer_prompt", id: prompt.id, accept: true, text: "", remember: true });
  if ((await outcome(s)) !== "ok camera") throw new Error(`the page got ${await s.eval("window.outcome")}`);
  s.close();
  await waitFor("the answer in the profile", () => fileText().includes(`"origin": "${site("perm-site")}"`) && fileText().includes(`"camera"`));
  // A new visit: allowed without asking.
  const again = await openPage(url);
  await start(again, camera);
  await noPrompt("the remembered camera");
  if ((await outcome(again)) !== "ok camera") throw new Error(`the page got ${await again.eval("window.outcome")}`);
  // A stream the remembered answer allowed, still running when the answer is forgotten.
  await again.eval(`navigator.mediaDevices.getUserMedia({ video: true }).then((m) => { window.stream = m; })`, true);
  if ((await again.eval("window.stream.getVideoTracks()[0].readyState")) !== "live") throw new Error("the stream did not start");
  // The lock card lists it and forgets it, which stops the stream.
  await forgetInLockCard();
  await waitFor("the running stream stopped", () => again.eval(`window.stream.getVideoTracks()[0].readyState === "ended"`), 5000);
  await waitFor("the file without it", () => !fileText().includes(`"camera"`));
  await start(again, camera);
  const asked = await promptFor("use your camera");
  await command({ cmd: "answer_prompt", id: asked.id, accept: false, text: "" });
  if ((await outcome(again)) !== "error NotAllowedError") throw new Error(`the page got ${await again.eval("window.outcome")}`);
  again.close();
});

export const rememberedBlock = check("a site blocked from notifications is not asked again", async () => {
  const url = `${site("perm-site")}/one.html`;
  const s = await openPage(url);
  await start(s, notifications);
  const prompt = await promptFor("show notifications");
  await command({ cmd: "answer_prompt", id: prompt.id, accept: false, text: "", remember: true });
  if ((await outcome(s)) !== "ok denied") throw new Error(`the page got ${await s.eval("window.outcome")}`);
  s.close();
  // Elsewhere and back: still blocked, and the page sees it from the start.
  (await openPage(`${site("perm-other")}/one.html`)).close();
  const again = await openPage(url);
  const state = await again.eval("Notification.permission");
  if (state !== "denied") throw new Error(`the page sees notifications as ${state}`);
  await start(again, notifications);
  await noPrompt("the blocked notifications");
  if ((await outcome(again)) !== "ok denied") throw new Error("the request was not denied");
  again.close();
  await waitFor("the answer in the profile", () => fileText().includes(`"notifications"`));
  if (process.platform !== "win32" && (statSync(permissionsFile()).mode & 0o077) !== 0) {
    throw new Error("the file is readable by other users");
  }
});

export const privateRemembered = check("a private tab's remembered answers stay in memory and end with it", async () => {
  const normalTab = (await uiState()).active;
  await command({ cmd: "new_private_tab" });
  await waitFor("private tab", async () => (await uiState()).active !== normalTab);
  const privateTab = (await uiState()).active;
  try {
    const url = `${site(privateToken)}/one.html`;
    const s = await openPage(url);
    await start(s, camera);
    const prompt = await promptFor("use your camera");
    if (prompt.remember !== "private_session") throw new Error(`the prompt offers to remember ${prompt.remember}`);
    await command({ cmd: "answer_prompt", id: prompt.id, accept: true, text: "", remember: true });
    await outcome(s);
    await start(s, camera);
    await noPrompt("the camera remembered in the private session");
    if ((await outcome(s)) !== "ok camera") throw new Error(`the page got ${await s.eval("window.outcome")}`);
    s.close();
    // Written nowhere: the whole profile is searched for the token at shutdown.
    await sleep(500);
    if (fileText().includes(privateToken)) throw new Error("a private answer was written to the file");
  } finally {
    await command({ cmd: "close_tab", id: privateTab });
  }
  await command({ cmd: "activate", id: normalTab, focus: true });
  (await openPage(`${origin}/one.html`)).close();
});

/** The prompt about pop-ups blocked in the active tab, once it says `message`. */
const popupNotice = (message) => waitFor(`notice "${message}"`, async () => {
  const p = (await uiState()).prompt;
  if (p && p.kind !== "popup") throw new Error(`unexpected prompt ${JSON.stringify(p)}`);
  return p?.message === message ? p : null;
});

/**
 * Opens `url` from page `s` without a click, with window `features` if given; returns
 * whether the page got a window (only a pop-up window: the browser opens one without
 * features as a tab of its own, and the page gets none).
 */
const openUnasked = (s, url, features = "") =>
  s.eval(`(window.popup = window.open(${JSON.stringify(url)}, "_blank", ${JSON.stringify(features)})) !== null`);

/** The tab showing `url`, once there is one. */
const tabShowing = (url) => waitFor(`a tab showing ${url}`, async () => (await uiState()).tabs.find((t) => t.url === url));

export const blockedPopups = check("a pop-up opened without a click is blocked, announced, and opened on request", async () => {
  const startTab = (await uiState()).active;
  const target = `${site("popup-target")}/two.html`;
  const host = new URL(target).host;
  const asker = await openPage(`${site("popup-ask")}/one.html`);
  if (await openUnasked(asker, target)) throw new Error("the page got a window without a click");
  if (stderr.includes(STOCK_LIBCEF.blockedPopups)) {
    await noPrompt("a pop-up without the pop-up patch");
    asker.close();
    throw needsPatch("the notice needs the libcef pop-up patch (docs/adr/0040-blocked-popup-notice.md); the pop-up stayed blocked");
  }
  const first = await popupNotice(`tried to open a pop-up to ${host} without a click. It was blocked.`);
  if (first.remember !== "site") throw new Error(`the notice offers to remember ${first.remember}`);
  const label = await ui.eval(`[...document.querySelectorAll(".notice.prompt .notice-actions button")].map((b) => b.textContent).join("|")`);
  if (label !== "Keep blocked|Open") throw new Error(`the notice's buttons are ${label}`);
  // A second one joins the waiting notice instead of queueing another.
  await openUnasked(asker, target);
  const second = await popupNotice(`tried to open 2 pop-ups without a click, the latest to ${host}. They were blocked.`);
  if (second.id !== first.id) throw new Error("the second pop-up made a second notice");
  // "Open" this time: a new tab, and the next pop-up is blocked and announced again.
  const tabs = (await uiState()).tabs.length;
  await command({ cmd: "answer_prompt", id: second.id, accept: true, text: "" });
  const opened = await tabShowing(target);
  if ((await uiState()).tabs.length !== tabs + 1) throw new Error("Open did not open exactly one tab");
  await command({ cmd: "close_tab", id: opened.id });
  await command({ cmd: "activate", id: startTab, focus: true });
  if (await openUnasked(asker, target)) throw new Error("an answer given once allowed the next pop-up");
  const again = await popupNotice(`tried to open a pop-up to ${host} without a click. It was blocked.`);
  // Kept blocked for the site: no window and no notice from then on.
  await command({ cmd: "answer_prompt", id: again.id, accept: false, text: "", remember: true });
  await waitFor("the answer in the profile", () => fileText().includes(site("popup-ask")) && fileText().includes(`"popups"`));
  if (await openUnasked(asker, target)) throw new Error("a site whose pop-ups are blocked got a window");
  await noPrompt("a pop-up of a site whose pop-ups are blocked");
  asker.close();
  // Allowed for another site: "Open" opens this one, and the next opens by itself as
  // after a click: a pop-up window the page holds (`window.opener` works).
  const allower = await openPage(`${site("popup-allow")}/one.html`);
  await openUnasked(allower, target);
  const allow = await popupNotice(`tried to open a pop-up to ${host} without a click. It was blocked.`);
  await command({ cmd: "answer_prompt", id: allow.id, accept: true, text: "", remember: true });
  await command({ cmd: "close_tab", id: (await tabShowing(target)).id });
  await command({ cmd: "activate", id: startTab, focus: true });
  const tabsBefore = (await uiState()).tabs.length;
  if (!(await openUnasked(allower, target, "width=400,height=400"))) throw new Error("a site whose pop-ups are allowed got no window");
  await noPrompt("a pop-up of a site whose pop-ups are allowed");
  await waitFor("the pop-up's page", async () => (await targets()).some((t) => t.url === target));
  if ((await uiState()).tabs.length !== tabsBefore) throw new Error("the allowed pop-up opened as a tab");
  await allower.eval("window.popup.close(); true");
  await waitFor("the pop-up closed", async () => !(await targets()).some((t) => t.url === target));
  allower.close();
  (await openPage(`${origin}/one.html`)).close();
});

/** The origin whose answer Chromium recorded by itself before the restart. */
const staleSite = () => site("perm-stale");

// Not a check: while the browser is stopped, puts an answer into Chromium's own
// preferences, as Chromium recorded every answer before the browser kept them itself.
export const plantChromiumAnswer = step(() => {
  const file = join(profile, "Default", "Preferences");
  const prefs = JSON.parse(readFileSync(file, "utf8"));
  const exceptions = (((prefs.profile ??= {}).content_settings ??= {}).exceptions ??= {});
  (exceptions.notifications ??= {})[`${staleSite()},*`] = { last_modified: "13440781363745339", setting: 1 };
  writeFileSync(file, JSON.stringify(prefs));
});

export const afterRestart = check("remembered answers survive a restart; answers Chromium recorded by itself do not", async () => {
  const blocked = await openPage(`${site("perm-site")}/one.html`);
  const state = await blocked.eval("Notification.permission");
  blocked.close();
  if (state !== "denied") throw new Error(`the remembered block became ${state}`);
  const stale = await openPage(`${staleSite()}/one.html`);
  const before = await stale.eval("Notification.permission");
  if (before !== "default") throw new Error(`Chromium's own answer still applies: ${before}`);
  await start(stale, notifications);
  const prompt = await promptFor("show notifications");
  await command({ cmd: "answer_prompt", id: prompt.id, accept: false, text: "" });
  await outcome(stale);
  stale.close();
  (await openPage(`${origin}/one.html`)).close();
});

export const protectedStreamForgotten = check("forgetting a camera remembered in a protected container stops the stream it allowed", async () => {
  // Level "passwords": the container's context is on disk, so Chromium never holds its
  // remembered answers (they would reach its Preferences file), and the stream runs
  // on the browser's answer alone.
  const startTab = (await uiState()).active;
  const before = (await uiState()).containers.map((c) => c.id);
  await command({ cmd: "passwords", action: { do: "new_protected_container", protection: "passwords" } });
  await waitFor("method choice", async () => (await drawnPassword())?.text.includes("New protected container"));
  await clickInPasswordCard(".vault-method", "Password");
  await typeInPasswordCard(0, "stream-container-passphrase");
  await typeInPasswordCard(1, "stream-container-passphrase");
  await clickInPasswordCard("button", "Continue");
  await passwordCardGone();
  const added = await waitFor("protected container", async () => (await uiState()).containers.find((c) => !before.includes(c.id) && c.keyring));
  try {
    if (added.protection !== "passwords") throw new Error(`level ${added.protection}`);
    await command({ cmd: "new_container_tab", container: added.id });
    await waitFor("container tab", async () => {
      const s = await uiState();
      return s.tabs.find((t) => t.id === s.active && t.session.kind === "container" && t.session.id === added.id);
    });
    const s = await openPage(`${site("perm-sealed")}/one.html`);
    await start(s, `navigator.mediaDevices.getUserMedia({ video: true }).then((m) => { window.stream = m; return "camera"; })`);
    const prompt = await promptFor("use your camera");
    if (prompt.remember !== "until_locked") throw new Error(`the prompt offers to remember ${prompt.remember}`);
    await command({ cmd: "answer_prompt", id: prompt.id, accept: true, text: "", remember: true });
    if ((await outcome(s)) !== "ok camera") throw new Error(`the page got ${await s.eval("window.outcome")}`);
    await forgetInLockCard();
    await waitFor("the running stream stopped", () => s.eval(`window.stream.getVideoTracks()[0].readyState === "ended"`), 5000);
    s.close();
  } finally {
    for (const tab of (await uiState()).tabs.filter((t) => t.session.kind === "container" && t.session.id === added.id)) {
      await command({ cmd: "close_tab", id: tab.id });
    }
    await command({ cmd: "delete_container", id: added.id });
    await command({ cmd: "activate", id: startTab, focus: true });
  }
});

// In a Wayland session the browser cannot give a page the screen (ADR 0064): Chromium
// would ask the desktop portal from the browser process, which the portal cannot
// identify. The session is what Chromium's screen capture reads from the environment
// (`permissions::wayland_session`), so a Wayland session is simulated on the test's own
// X server by `XDG_SESSION_TYPE` and a `WAYLAND_DISPLAY` that names no compositor: the
// browser still draws on X11 (`--ozone-platform=x11`). Needs the browser stopped; runs on
// a profile of its own, with the suite's filter lists, and leaves the browser stopped.
export const screenInWayland = check("in a Wayland session a page asking for the screen is refused with a notice that says why, and in an X11 session it is asked", async () => {
  if (child.exitCode === null) throw new Error("the browser is still running");
  if (!display) throw new Skipped("needs the test's own X server: on the desktop's display the session is the desktop's");
  const own = mkdtempSync(join(tmpdir(), "browser-e2e-screen-"));
  cpSync(join(profile, "filter-lists"), join(own, "filter-lists"), { recursive: true });
  // A settings file keeps the first-run flow from covering the window.
  writeFileSync(join(own, "settings.json"), "{}");
  const suite = useProfile(own);
  const page = `${origin}/one.html`;
  const stop = async () => {
    if (child.exitCode !== null || child.signalCode !== null) return;
    await command({ cmd: "close_window" }).catch((e) => {
      if (!e.message.includes("connection closed")) throw e;
    });
    await Promise.race([exited, sleep(15000)]);
    if (child.exitCode !== 0) throw new Error(`the browser exited with ${child.exitCode} (signal ${child.signalCode})`);
  };
  const screen = `navigator.mediaDevices.getDisplayMedia({ video: true }).then((m) => { m.getTracks().forEach((t) => t.stop()); return "screen"; })`;
  const pageSession = async () => {
    const t = await waitFor("the page", async () => (await targets()).find((x) => x.url === page));
    const s = new Session(t.webSocketDebuggerUrl);
    await waitFor("the page loaded", () => s.eval("document.readyState === 'complete'"));
    return s;
  };
  try {
    const logged = stderr.length;
    await relaunch(page, [], [], { XDG_SESSION_TYPE: "wayland", WAYLAND_DISPLAY: "browser-e2e-no-compositor" });
    let s = await pageSession();
    await start(s, screen);
    if ((await outcome(s)) !== "error NotAllowedError") throw new Error(`the page got ${await s.eval("window.outcome")}`);
    await noPrompt("the screen");
    const notice = (await uiState()).notices.find((n) => n.topic === "screen_sharing");
    if (!notice || !/isn't available in Wayland sessions/.test(notice.text) || !/not given your screen/.test(notice.text)) throw new Error(`the notice is ${JSON.stringify(notice)}`);
    // Asked again, the same notice stays the only one.
    await start(s, screen);
    await outcome(s);
    if ((await uiState()).notices.filter((n) => n.topic === "screen_sharing").length !== 1) throw new Error("a second notice was added");
    if (!stderr.slice(logged).includes("refused a request for the screen")) throw new Error("the refusal was not logged");
    await stop();
    // Without a Wayland session the request is asked, as before; declined here.
    await relaunch(page);
    s = await pageSession();
    await start(s, screen);
    const prompt = await promptFor("see your screen");
    await command({ cmd: "answer_prompt", id: prompt.id, accept: false, text: "" });
    if ((await outcome(s)) !== "error NotAllowedError") throw new Error(`the page got ${await s.eval("window.outcome")}`);
    if ((await uiState()).notices.some((n) => n.topic === "screen_sharing")) throw new Error("the Wayland notice was shown in an X11 session");
  } finally {
    await stop();
    useProfile(suite);
    rmSync(own, { recursive: true, force: true });
  }
});
