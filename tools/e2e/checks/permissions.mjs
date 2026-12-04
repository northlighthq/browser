// Site permissions: answers given only this time, requests the browser cannot describe,
// answers remembered for a site, forgetting them in the lock card, private sessions,
// and what lasts across a restart.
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
// (shutdown.mjs) then looks for in the whole profile. Every check leaves the start tab
// active on a fixture page.

import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { origin, server, privateToken } from "../lib/fixtures.mjs";
import { targets, waitFor, Session, check, step, ui, surf, uiState, command, profile, sleep, stderr } from "../lib/harness.mjs";
import { centerOf, leftClick, press } from "../lib/input.mjs";
import { drawnCard, cardClosed } from "../lib/surface.mjs";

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

export const rememberedAllow = check("a camera allowed for the site is not asked again until the lock card forgets it", async () => {
  const url = `${site("perm-site")}/one.html`;
  const s = await openPage(url);
  await start(s, camera);
  const prompt = await promptFor("use your camera");
  if (prompt.remember !== "site") throw new Error(`the prompt offers to remember ${prompt.remember}`);
  const label = await ui.eval(`document.querySelector(".prompt-remember")?.textContent ?? ""`);
  if (!label.includes("Remember for this site")) throw new Error(`the sheet shows "${label}"`);
  await command({ cmd: "answer_prompt", id: prompt.id, accept: true, text: "", remember: true });
  if ((await outcome(s)) !== "ok camera") throw new Error(`the page got ${await s.eval("window.outcome")}`);
  s.close();
  await waitFor("the answer in the profile", () => fileText().includes(`"origin": "${site("perm-site")}"`) && fileText().includes(`"camera"`));
  // A new visit: allowed without asking.
  const again = await openPage(url);
  await start(again, camera);
  await noPrompt("the remembered camera");
  if ((await outcome(again)) !== "ok camera") throw new Error(`the page got ${await again.eval("window.outcome")}`);
  // The lock card lists it and forgets it.
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("lock card", async () => (await uiState()).card?.card === "lock");
  await waitFor("lock card drawn", async () => (await drawnCard())?.text.includes("Permissions"));
  if (!(await surf.eval(`document.querySelector('[data-section="lock.permissions"] .card-fold')?.getAttribute("aria-expanded") === "true"`))) {
    await leftClick(surf, await centerOf(surf, '[data-section="lock.permissions"] .card-fold'));
  }
  await waitFor("remembered camera listed", async () => (await drawnCard())?.text.includes("Always allowed"));
  await leftClick(surf, await centerOf(surf, '[data-section="lock.permissions"] dd.remembered button'));
  await waitFor("forgotten", async () => !(await drawnCard())?.text.includes("Always allowed"));
  await press(surf, "Escape");
  await cardClosed();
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
