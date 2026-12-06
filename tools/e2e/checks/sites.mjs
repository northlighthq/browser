// Sites in the settings: the sites of a session with their cookies and storage, one
// site in detail, deleting one cookie and a site's data, permissions chosen per site and
// blocked for every site, and the contexts listed (each container on its own, a
// protected one only while unlocked, private sessions never).
//
// Each check uses hosts of its own under localhost (`sd-*.localhost`, loopback in
// Chromium and a secure context), so no other check sees their data or answers. A cookie
// value carries a marker that must never reach the UI page, its state or the log.
//
// Order: the first six run after the permission checks (permissions.mjs) and leave
// the start tab active on a fixture page with the settings closed and every default
// permission back on Ask; "the lock card's Site settings" needs the cookie sd-b keeps
// after "Delete site data". "containers are listed apart" runs after the container checks
// (sessions.mjs) made "Work" and before "deleting a container" removes it; it needs
// the protected container "Bank" (7) locked.

import { server, origin, secretCookieValue } from "../lib/fixtures.mjs";
import { targets, waitFor, Session, check, ui, uiState, command, profile, sleep, stderr } from "../lib/harness.mjs";
import { centerOf, leftClick } from "../lib/input.mjs";
import { clickCardButton } from "../lib/surface.mjs";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const host = (name) => `http://${name}.localhost:${server.address().port}`;
/** The value of `cardcookie` (/secret-cookie), which no UI may ever show. Pages that
 * put cookies in their title (/echo, /set-cookie) never get it before the checks for it. */
const marker = secretCookieValue;

/** The Sites state the UI page last got, or null. */
const sitesState = async () => JSON.parse(await ui.eval("JSON.stringify(globalThis.sitesState ?? null)"));

/** The Sites state once a listing is done and `ready` holds for it. */
const listed = (what, ready = () => true) =>
  waitFor(what, async () => {
    const s = await sitesState();
    return s && !s.busy && s.listed && ready(s) ? s : null;
  }, 30000);

const siteIn = (s, site) => s.listed.sites.find((x) => x.site === site);

/** Clicks the first element matching `selector` in the UI page once it exists. */
const click = (selector, what = selector) =>
  waitFor(what, () => ui.call((selector) => {
    const el = document.querySelector(selector);
    if (!el || el.disabled) return false;
    el.click();
    return true;
  }, selector));

/** Opens the settings at Sites and waits for the first listing. */
async function openSites() {
  await command({ cmd: "set_settings_open", open: true });
  await waitFor("settings", () => ui.eval("!!document.querySelector('.settings')"));
  await waitFor("the Sites category", () => ui.eval(`(() => {
    const b = [...document.querySelectorAll(".settings-category")].find((b) => b.textContent.trim() === "Sites");
    b?.click();
    return !!b && !!document.querySelector(".sites-manager");
  })()`));
  return listed("the first listing");
}

async function closeSettings() {
  await command({ cmd: "set_settings_open", open: false });
  await waitFor("settings closed", () => ui.eval("!document.querySelector('.settings')"));
}

/** Shows `site` in detail and returns the state once it is shown. */
async function showSite(site) {
  await click(`.site-row[data-site="${site}"]`, `the row of ${site}`);
  return waitFor(`${site} in detail`, async () => {
    const s = await sitesState();
    return s?.detail?.site === site && !s.busy ? s : null;
  }, 20000);
}

/** Opens `url` in the active tab and waits for `title`. */
async function visit(url, title) {
  await command({ cmd: "navigate", input: url });
  return waitFor(`"${title}"`, async () => {
    const s = await uiState();
    const t = s.tabs.find((t) => t.id === s.active)?.title ?? "";
    return t.startsWith(title) ? t : null;
  });
}

/** Fails if the marker is in the Sites state, the UI page's document, its state or the log. */
async function noValueAnywhere() {
  const places = [
    ["the Sites state", JSON.stringify(await sitesState())],
    ["the UI page", await ui.eval("document.documentElement.outerHTML")],
    ["the UI state", JSON.stringify(await uiState())],
    ["the log", stderr],
  ];
  for (const [where, text] of places) {
    if (text.includes(marker)) throw new Error(`a cookie value reached ${where}`);
  }
}

export const listsCookiesAndStorage = check("Sites lists each site's cookies and storage kinds, apart from other sites, and never a cookie value", async () => {
  await visit(`${host("sd-a")}/secret-cookie`, "secret cookie set");
  await visit(`${host("sd-a")}/set-cookie?sdsecond=1`, "set sdsecond");
  await visit(`${host("sd-b")}/set-cookie?sdother=1`, "set sdother");
  await visit(`${host("sd-a")}/sitedata.html?write=sdmark`, "written sdmark");
  try {
    const s = await openSites();
    if (s.contexts[0]?.context.kind !== "default") throw new Error(`the first context is ${JSON.stringify(s.contexts[0])}`);
    const done = await listed("sd-a with its storage", (s) => {
      const a = siteIn(s, "sd-a.localhost");
      return a && a.cookies === 2 && a.kinds.includes("indexeddb") && a.kinds.includes("cache_storage") && a.bytes > 0;
    }).catch(async (e) => {
      throw new Error(`${e.message}: ${JSON.stringify((await sitesState())?.listed?.sites.filter((x) => x.site.startsWith("sd-")))}`);
    });
    const b = siteIn(done, "sd-b.localhost");
    if (!b || b.cookies !== 1 || b.bytes !== 0) throw new Error(`sd-b is listed as ${JSON.stringify(b)}`);
    if (siteIn(done, "sd-a.localhost").openTabs !== 1) throw new Error("the open tab of sd-a is not counted");
    await waitFor("the rows drawn", () => ui.eval(`!!document.querySelector('.site-row[data-site="sd-a.localhost"]') && !!document.querySelector('.site-row[data-site="sd-b.localhost"]')`));
    const detail = (await showSite("sd-a.localhost")).detail;
    const names = detail.cookies.cookies.map((c) => c.name).sort();
    if (JSON.stringify(names) !== JSON.stringify(["cardcookie", "sdsecond"])) throw new Error(`cookies ${names}`);
    const flags = detail.cookies.cookies.find((c) => c.name === "cardcookie");
    if (!flags.httpOnly || flags.sameSite !== "Lax" || flags.path !== "/") throw new Error(`cardcookie is listed as ${JSON.stringify(flags)}`);
    const pageOrigin = host("sd-a");
    const o = detail.origins.find((o) => o.origin === pageOrigin);
    const kinds = o?.storage?.parts.map((p) => p.storageType) ?? [];
    if (!kinds.includes("indexeddb") || !kinds.includes("cache_storage")) throw new Error(`the origin's storage is ${JSON.stringify(o)}`);
    if (detail.openTabs !== 1) throw new Error(`the detail counts ${detail.openTabs} open tabs`);
    await waitFor("the detail drawn", () => ui.eval(`!!document.querySelector('.cookie[data-cookie="sdsecond"]') && !!document.querySelector('.site-open-banner')`));
    await noValueAnywhere();
  } finally {
    await closeSettings();
  }
});

export const deletesOneCookie = check("deleting one cookie in Sites removes only that cookie", async () => {
  try {
    await openSites();
    await listed("sd-a listed", (s) => siteIn(s, "sd-a.localhost")?.cookies === 2);
    await showSite("sd-a.localhost");
    await click('.cookie[data-cookie="sdsecond"] .card-icon-button', "the delete button of sdsecond");
    const after = await waitFor("sdsecond deleted", async () => {
      const s = await sitesState();
      const names = s?.detail?.cookies.cookies.map((c) => c.name);
      return !s?.busy && names && names.length === 1 ? s : null;
    }, 20000);
    if (after.detail.cookies.cookies[0].name !== "cardcookie") throw new Error(`left ${JSON.stringify(after.detail.cookies)}`);
    if (!siteIn(after, "sd-b.localhost")) throw new Error("sd-b is gone");
    await noValueAnywhere();
  } finally {
    await closeSettings();
  }
  const echoed = await visit(`${host("sd-a")}/echo?one`, "echo one");
  if (!echoed.includes("cardcookie=") || echoed.includes("sdsecond")) throw new Error(`the site was sent: ${echoed}`);
});

export const deletesSiteData = check("Delete site data in Sites clears the site's cookies and storage and keeps other sites'", async () => {
  await visit(`${host("sd-a")}/sitedata.html`, "read sdmark");
  try {
    await openSites();
    await showSite("sd-a.localhost");
    await click(".site-detail .sites-actions .button", "Delete site data");
    await click(".site-detail .confirm-row .button.danger", "the confirmation");
    const after = await listed("sd-a gone", (s) => !siteIn(s, "sd-a.localhost") && !s.detail);
    if (!after.notice?.includes("sd-a.localhost")) throw new Error(`the notice says ${after.notice}`);
    if (siteIn(after, "sd-b.localhost")?.cookies !== 1) throw new Error("sd-b lost its cookie");
  } finally {
    await closeSettings();
  }
  const echoed = await visit(`${host("sd-a")}/echo?gone`, "echo gone");
  if (echoed.includes("cardcookie")) throw new Error(`the site was sent: ${echoed}`);
  // The page finds nothing of what it kept, in any storage.
  const found = await visit(`${host("sd-a")}/sitedata.html?after`, "read ");
  if (found !== "read none,none,none,none") throw new Error(`the page still finds: ${found}`);
  const other = await visit(`${host("sd-b")}/echo?kept`, "echo kept");
  if (!other.includes("sdother=")) throw new Error(`sd-b was sent: ${other}`);
});

/** Opens `url` in the active tab and returns a DevTools session on its page. */
async function openPage(url) {
  await command({ cmd: "navigate", input: url });
  const page = await waitFor(`page ${url}`, async () => (await targets()).find((t) => t.url === url));
  const s = new Session(page.webSocketDebuggerUrl);
  await waitFor("page loaded", () => s.eval("document.readyState === 'complete'"));
  return s;
}

/** Asks for notifications in `s` and returns what the page got, or the prompt shown. */
async function requestNotifications(s) {
  await s.eval(`window.outcome = undefined; Notification.requestPermission().then((v) => { window.outcome = v; }); true`, true);
  return waitFor("the request's outcome or a prompt", async () => {
    const prompt = (await uiState()).prompt;
    if (prompt) return { prompt };
    const outcome = await s.eval("window.outcome");
    return outcome ? { outcome } : null;
  });
}

const notificationsRow = (o) => `.site-origin[data-origin="${o}"] .site-permission[data-permission="notifications"]`;

export const blockAndReset = check("a permission blocked in Sites is denied without asking, and resetting it asks again", async () => {
  const pageOrigin = host("sd-perm");
  await visit(`${pageOrigin}/set-cookie?sdperm=1`, "set sdperm");
  try {
    await openSites();
    await showSite("sd-perm.localhost");
    // Only remembered answers show at first; the rest unfold.
    await click(`.site-origin[data-origin="${pageOrigin}"] .site-more`, "All permissions");
    await click(`${notificationsRow(pageOrigin)} .segment[data-value="block"]`, "Block");
    await waitFor("blocked", async () => {
      const o = (await sitesState())?.detail?.origins.find((o) => o.origin === pageOrigin);
      return o?.permissions.find((r) => r.permission === "notifications")?.state === "block";
    });
  } finally {
    await closeSettings();
  }
  const s = await openPage(`${pageOrigin}/one.html`);
  const blocked = await requestNotifications(s);
  if (blocked.outcome !== "denied") throw new Error(`the blocked site got ${JSON.stringify(blocked)}`);
  s.close();
  try {
    await openSites();
    await showSite("sd-perm.localhost");
    await click(`${notificationsRow(pageOrigin)} .card-icon-button`, "Reset");
    await waitFor("back to Ask", async () => {
      const o = (await sitesState())?.detail?.origins.find((o) => o.origin === pageOrigin);
      return o?.permissions.find((r) => r.permission === "notifications")?.state === "ask";
    });
  } finally {
    await closeSettings();
  }
  const again = await openPage(`${pageOrigin}/one.html?again`);
  const asked = await requestNotifications(again);
  if (!asked.prompt) throw new Error(`the reset site was not asked: ${JSON.stringify(asked)}`);
  await command({ cmd: "answer_prompt", id: asked.prompt.id, accept: false, text: "" });
  again.close();
});

export const fromLockCard = check("the lock card's Site settings opens its site in Sites", async () => {
  await visit(`${host("sd-b")}/echo?card`, "echo card");
  await leftClick(ui, await centerOf(ui, ".omnibox .site-button"));
  await waitFor("lock card", async () => (await uiState()).card?.card === "lock");
  await clickCardButton("Site settings");
  try {
    await waitFor("sd-b in detail", async () => {
      const s = await sitesState();
      return s?.detail?.site === "sd-b.localhost" && !s.busy;
    }, 20000);
    await waitFor("the settings show it", () => ui.eval(`document.querySelector(".site-detail .site-title")?.textContent === "sd-b.localhost"`));
    if ((await uiState()).card) throw new Error("the lock card stayed open");
  } finally {
    await closeSettings();
  }
});

const defaultSlot = '[data-setting="sites/default-notifications"]';

export const blockedForEverySite = check("notifications blocked for every site are denied without asking, and Ask brings the question back", async () => {
  try {
    await openSites();
    await click(`${defaultSlot} .segment:last-child`, "Block for every site");
    await waitFor("kept in the settings", () => {
      const file = join(profile, "settings.json");
      return existsSync(file) && JSON.parse(readFileSync(file, "utf8")).blocked_permissions?.includes("notifications");
    });
  } finally {
    await closeSettings();
  }
  const s = await openPage(`${host("sd-default")}/one.html`);
  const denied = await requestNotifications(s);
  if (denied.outcome !== "denied") throw new Error(`a site got ${JSON.stringify(denied)} while notifications are blocked`);
  s.close();
  try {
    await openSites();
    await click(`${defaultSlot} .segment:first-child`, "Ask");
    await waitFor("no longer blocked", async () => !(await uiState()).settings.blockedPermissions.includes("notifications"));
  } finally {
    await closeSettings();
  }
  // Chromium keeps the denial for the visit: another site, then back.
  (await openPage(`${origin}/one.html`)).close();
  const again = await openPage(`${host("sd-default")}/one.html`);
  const asked = await requestNotifications(again);
  if (!asked.prompt) throw new Error(`the site was not asked: ${JSON.stringify(asked)}`);
  await command({ cmd: "answer_prompt", id: asked.prompt.id, accept: false, text: "" });
  again.close();
  await sleep(200);
});

export const containersApart = check("Sites lists each container apart, a locked protected one without its sites, and never a private session", async () => {
  const work = (await uiState()).containers.find((c) => c.name === "Work");
  if (!work) throw new Error("no Work container (made by the container checks)");
  const normal = (await uiState()).active;
  await command({ cmd: "new_private_tab" });
  await waitFor("private tab", async () => (await uiState()).active !== normal);
  const privateTab = (await uiState()).active;
  try {
    const s = await openSites();
    const kinds = s.contexts.map((c) => c.context.kind);
    if (kinds.some((k) => k !== "default" && k !== "container")) throw new Error(`contexts ${JSON.stringify(s.contexts)}`);
    if (s.contexts.find((c) => c.context.kind === "container" && c.context.id === 7)?.state !== "sealed") {
      throw new Error(`the locked container is listed as ${JSON.stringify(s.contexts)}`);
    }
    await click(`.sites-context[data-context="container-${work.id}"]`, "the Work chip");
    const inWork = await listed("Work's sites", (s) => s.listed.context.kind === "container" && s.listed.context.id === work.id && siteIn(s, "127.0.0.1"));
    const shown = await showSite("127.0.0.1");
    if (!shown.detail.cookies.cookies.some((c) => c.name === "work")) throw new Error(`Work's cookies: ${JSON.stringify(shown.detail.cookies)}`);
    // Renaming the container draws the settings page again: the context and the site
    // shown stay.
    await command({ cmd: "rename_container", id: work.id, name: "Work renamed" });
    await waitFor("renamed", async () => (await uiState()).containers.find((c) => c.id === work.id)?.name === "Work renamed");
    await command({ cmd: "rename_container", id: work.id, name: "Work" });
    await waitFor("named back", async () => (await uiState()).containers.find((c) => c.id === work.id)?.name === "Work");
    await sleep(300);
    const kept = await sitesState();
    if (kept?.context?.id !== work.id || kept?.detail?.site !== "127.0.0.1") throw new Error(`after a redraw the page shows ${JSON.stringify({ context: kept?.context, site: kept?.detail?.site })}`);
    await waitFor("the detail still drawn", () => ui.eval(`!!document.querySelector(".site-detail")`));
    if (inWork.listed.sites.some((x) => x.site.startsWith("sd-"))) throw new Error("Work lists the default session's sites");
    await click(".site-head .icon", "Back");
    await click('.sites-context[data-context="container-7"]', "the Bank chip");
    const sealed = await waitFor("Bank without sites", async () => {
      const s = await sitesState();
      return s?.context?.id === 7 && !s.listed ? s : null;
    });
    if (sealed.listed) throw new Error("a locked container's sites were listed");
    await waitFor("the page says it is protected", () => ui.eval(`document.querySelector(".sites-manager")?.textContent.includes("Unlock it")`));
    await click('.sites-context[data-context="default"]', "the profile chip");
    const back = await listed("the profile's sites", (s) => s.listed.context.kind === "default");
    const local = await showSite("127.0.0.1").catch(() => null);
    if (local?.detail.cookies.cookies.some((c) => c.name === "work")) throw new Error("the profile lists Work's cookie");
    if (!back) throw new Error("no listing of the profile");
  } finally {
    await closeSettings();
    await command({ cmd: "close_tab", id: privateTab });
    await command({ cmd: "activate", id: normal, focus: true });
  }
});
