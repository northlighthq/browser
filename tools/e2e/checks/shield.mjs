// Ad blocking: network rules from the stored filter lists, cosmetic rules, site
// exceptions, the filter list settings, scriptlets, and the shield's card.
//
// Order: "known ad requests are blocked" runs first: it waits up to 20 s for the engine
// compiled at start; the checks after it load their own pages but rely on the engine
// being ready. "clicking the shield opens its card" switches to another tab and back, so
// it needs a second tab. The scriptlet checks run in their listed order: the first
// needs scriptlets never turned on in this profile, the next ones turn them on from the
// fixture server (--test-scriptlet-resources), and the last turns them and uBlock
// Origin's lists off again. "scriptlets run late..." needs its active tab created before
// scriptlets were turned on (it carries no scriptlet index); the checks after it open
// tabs of their own, close them, and leave that tab active on the fixture origin.

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { cardOrigin, filterListFixture, origin, scriptletFixture, server } from "../lib/fixtures.mjs";
import { sleep, profile, allTargets, targets, waitFor, Session, check, ui, surf, uiState, command, activeTitle } from "../lib/harness.mjs";
import { clickWarning } from "./passwords.mjs";
import { centerOf, press, leftClick } from "../lib/input.mjs";
import { insideWindow, drawnCard, cardClosed } from "../lib/surface.mjs";
import { openSettingsPage } from "../lib/settings.mjs";

// Why the ad engine was not ready yet, for the message of the first blocking check.
let adDiagnostic = "";

export const adRequestsBlocked = check("known ad requests are blocked (stored filter list)", async () => {
  // The stored lists are compiled on start; reload until the engine is ready.
  await waitFor("ad script blocked", async () => {
    await command({ cmd: "navigate", input: `${origin}/ads.html` });
    await sleep(1500);
    const page = (await targets()).find((t) => t.url === `${origin}/ads.html`);
    if (!page) return false;
    const s = new Session(page.webSocketDebuggerUrl);
    const state = await s.eval("window.adState");
    s.close();
    if (state !== "blocked") adDiagnostic = `adState=${state}`;
    return state === "blocked";
  }, 20000).catch((e) => { throw new Error(`${e.message}; ${adDiagnostic}`); });
});

export const blockedRequestsCounted = check("blocked requests are counted for the active tab", async () => {
  // Its own load of the ad page, rather than the one the previous check leaves.
  await command({ cmd: "navigate", input: `${origin}/ads.html` });
  await waitFor("ad page", async () => (await uiState()).url === `${origin}/ads.html`);
  await waitFor("a blocked request counted", async () => (await uiState()).shield.blocked >= 1);
  const st = await uiState();
  if (!st.shield.applies || st.shield.allowed) throw new Error(`shield ${JSON.stringify(st.shield)}`);
});

// Which fixture elements are shown, in the page at `url` or in its first frame.
const visibility = async (url, inFrame = false) => {
  const page = (await allTargets()).find((t) => t.url === url && (t.type === "page" || t.type === "iframe"));
  if (!page) return null;
  const s = new Session(page.webSocketDebuggerUrl);
  const doc = inFrame ? "document.querySelector('iframe')?.contentDocument" : "document";
  try {
    return await s.eval(`(() => { const d = ${doc}; if (!d || d.readyState !== "complete") return null;
      return JSON.stringify(Object.fromEntries(["generic", "attribute", "site", "content"]
        .map((id) => [id, getComputedStyle(d.getElementById(id)).display !== "none"]))); })()`);
  } finally {
    s.close();
  }
};

const expectVisibility = async (url, expected, inFrame = false) => {
  const want = JSON.stringify(expected);
  let last;
  await waitFor(`${url} showing ${want}`, async () => (last = await visibility(url, inFrame)) === want, 8000)
    .catch((e) => { throw new Error(`${e.message}; shown: ${last}`); });
};

const hiddenAt127 = { generic: false, attribute: false, site: false, content: true };

export const cosmeticHides = check("cosmetic rules hide matched elements; site rules only on their site", async () => {
  await command({ cmd: "navigate", input: `${origin}/cosmetic.html` });
  await expectVisibility(`${origin}/cosmetic.html`, hiddenAt127);
  // One rule each for the attribute, site and class rules, even when the document-start
  // rules arrive after the page has loaded and are asked for again.
  const page = (await targets()).find((t) => t.url === `${origin}/cosmetic.html`);
  const s = new Session(page.webSocketDebuggerUrl);
  const rules = await s.eval("document.adoptedStyleSheets.reduce((n, sheet) => n + sheet.cssRules.length, 0)");
  s.close();
  if (rules !== 3) throw new Error(`${rules} rules added, expected 3`);
});

export const siteException = check("a site exception (#@#) keeps a generic rule from hiding there", async () => {
  const url = `http://localhost:${server.address().port}/cosmetic.html`;
  await command({ cmd: "navigate", input: url });
  await expectVisibility(url, { generic: true, attribute: false, site: true, content: true });
});

export const cosmeticUnderCsp = check("cosmetic rules apply under a strict Content-Security-Policy", async () => {
  await command({ cmd: "navigate", input: `${origin}/csp.html` });
  await expectVisibility(`${origin}/csp.html`, hiddenAt127);
});

export const cosmeticInFrames = check("cosmetic rules apply in frames", async () => {
  await command({ cmd: "navigate", input: `${origin}/frame.html` });
  await expectVisibility(`${origin}/frame.html`, hiddenAt127, true);
});

export const cosmeticInCrossSiteFrames = check("cosmetic rules apply in frames from another site, by the frame's site", async () => {
  await command({ cmd: "navigate", input: `${origin}/xframe.html` });
  const frame = `http://localhost:${server.address().port}/cosmetic.html`;
  await expectVisibility(frame, { generic: true, attribute: false, site: true, content: true });
});

export const cosmeticSurvivesAddressChanges = check("cosmetic rules survive address changes without a new document", async () => {
  await command({ cmd: "navigate", input: `${origin}/history.html` });
  await expectVisibility(`${origin}/history.html?x=1`, hiddenAt127);
  await command({ cmd: "navigate", input: `${origin}/history-late.html` });
  await expectVisibility(`${origin}/history-late.html?y=1`, hiddenAt127);
});

export const cosmeticAddsNoGlobals = check("cosmetic filtering adds nothing pages can call", async () => {
  await command({ cmd: "navigate", input: `${origin}/cosmetic.html` });
  await expectVisibility(`${origin}/cosmetic.html`, hiddenAt127);
  const page = (await targets()).find((t) => t.url === `${origin}/cosmetic.html`);
  const s = new Session(page.webSocketDebuggerUrl);
  const found = await s.eval(`Object.getOwnPropertyNames(window).filter((n) => /shield|cosmetic|adblock|cef/i.test(n)).join()`);
  s.close();
  if (found) throw new Error(`globals visible to the page: ${found}`);
});

export const allowAdsOnSite = check("allowing ads on a site shows them until blocked again", async () => {
  const url = `${origin}/cosmetic.html`;
  await command({ cmd: "navigate", input: url });
  await expectVisibility(url, hiddenAt127);
  await command({ cmd: "set_site_allowed", allowed: true });
  await waitFor("allowed", async () => (await uiState()).shield.allowed);
  await expectVisibility(url, { generic: true, attribute: true, site: true, content: true });
  await command({ cmd: "set_site_allowed", allowed: false });
  await waitFor("blocked again", async () => !(await uiState()).shield.allowed);
  await expectVisibility(url, hiddenAt127);
  const settingsFile = join(profile, "settings.json");
  if (existsSync(settingsFile) && readFileSync(settingsFile, "utf8").includes("127.0.0.1")) {
    throw new Error("the allowed site was written to settings.json");
  }
});

export const filterListsInSettings = check("filter lists are listed in the settings and can be turned off", async () => {
  const lists = (await uiState()).settings.filters.lists;
  const easylist = lists.find((l) => l.list === "easy_list");
  // Nine ad and tracker lists, and three threat lists, of which only the phishing list
  // is on, with its stored copy.
  const threats = lists.filter((l) => l.threat);
  const phishing = threats.find((l) => l.list === "phishing_filter");
  if (lists.length - threats.length !== 9 || threats.length !== 3 || threats.some((l) => l.enabled !== (l.list === "phishing_filter") || !l.terms)
    || !phishing?.terms.includes("On by default: ") || phishing.updated === null || phishing.error
    || !easylist?.enabled || easylist.updated === null || easylist.error) {
    throw new Error(`lists: ${JSON.stringify(lists)}`);
  }
  const url = `${origin}/cosmetic.html`;
  // The page that is reloaded below, loaded here rather than left by the previous check.
  await command({ cmd: "navigate", input: url });
  await waitFor("cosmetic page", async () => (await uiState()).url === url);
  await command({ cmd: "set_filter_list", list: "easy_list", enabled: false });
  await command({ cmd: "set_filter_list", list: "easy_privacy", enabled: false });
  await waitFor("both off", async () => (await uiState()).settings.filters.lists.every((l) => l.enabled === (l.list === "phishing_filter")));
  const saved = await waitFor("saved", () => {
    try { const j = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")); return JSON.stringify(j.filter_lists) === JSON.stringify(["phishing_filter"]) && j; } catch { return null; }
  });
  if (!saved) throw new Error("filter lists not saved");
  await waitFor("rules dropped", async () => {
    await command({ cmd: "reload" });
    await sleep(500);
    return (await visibility(url)) === JSON.stringify({ generic: true, attribute: true, site: true, content: true });
  });
  await command({ cmd: "set_filter_list", list: "easy_list", enabled: true });
  await command({ cmd: "set_filter_list", list: "easy_privacy", enabled: true });
  await waitFor("rules back", async () => {
    await command({ cmd: "reload" });
    await sleep(500);
    return (await visibility(url)) === JSON.stringify(hiddenAt127);
  });
});

const adState = async () => {
  await command({ cmd: "navigate", input: `${origin}/ads.html` });
  await sleep(1500);
  const page = (await targets()).find((t) => t.url === `${origin}/ads.html`);
  const s = new Session(page.webSocketDebuggerUrl);
  const state = await s.eval("window.adState");
  s.close();
  return state;
};

export const adBlockingToggle = check("turning ad blocking off lets the ad through, and on blocks it again", async () => {
  await command({ cmd: "set_ad_blocking", enabled: false });
  await waitFor("loaded with blocking off", async () => (await adState()) === "loaded", 15000);
  await command({ cmd: "set_ad_blocking", enabled: true });
  await waitFor("blocked again", async () => (await adState()) === "blocked", 15000);
});

let scriptletVisit = 0;
/**
 * Opens the scriptlet page of `base` at a new address in the active tab (or a new tab)
 * and returns what its first script saw (fixtures `/scriptlet.html`).
 */
const seenAt = async (base, newTab = false) => {
  const url = `${base}/scriptlet.html?visit=${++scriptletVisit}`;
  await command(newTab ? { cmd: "open_tab", url } : { cmd: "navigate", input: url });
  return waitFor(`the scriptlet page at ${base}`, async () => {
    const page = (await targets()).find((t) => t.url === url);
    if (!page) return null;
    const s = new Session(page.webSocketDebuggerUrl);
    try {
      const seen = await s.eval("window.seen ?? null");
      return seen ? JSON.parse(seen) : null;
    } finally {
      s.close();
    }
  });
};
const scriptletState = async () => (await uiState()).settings.filters.scriptlets;
const scriptletDir = () => join(profile, "filter-lists", "scriptlets");
/** What the page sees with no scriptlet. */
const SEEN_NONE = JSON.stringify({ mark: null, value: null, trusted: null, leaked: [] });
/**
 * What it sees on 127.0.0.1 with scriptlets on: the EasyList rule's mark and value, the
 * trusted mark from Quick fixes but not EasyList's, and none of the scriptlets' internals.
 */
const SEEN_RUN = JSON.stringify({ mark: "hello;", value: "hello", trusted: "quick;", leaked: [] });
const expectSeen = async (base, expected, what, newTab = false) => {
  const seen = JSON.stringify(await seenAt(base, newTab));
  if (seen !== expected) throw new Error(`${what}: the page saw ${seen}`);
};

export const scriptletsOffUntilChosen = check("scriptlet code is not downloaded before scriptlets are turned on, and none runs", async () => {
  const st = await scriptletState();
  if (st.enabled || st.version !== null || st.downloading) throw new Error(`scriptlets: ${JSON.stringify(st)}`);
  if (scriptletFixture.requests !== 0) throw new Error(`the scriptlet file was fetched ${scriptletFixture.requests} times`);
  if (existsSync(scriptletDir())) throw new Error("scriptlet code is stored");
  await expectSeen(origin, SEEN_NONE, "scriptlets off");
});

export const scriptletsRefuseWrongHash = check("a scriptlet file that is not the reviewed one is refused, and the settings say why", async () => {
  scriptletFixture.tampered = true;
  await command({ cmd: "set_scriptlets", enabled: true });
  const st = await waitFor("the download refused", async () => {
    const s = await scriptletState();
    return s.enabled && s.error && !s.downloading ? s : null;
  });
  if (st.version !== null || !st.error.includes("src/js/resources/e2e.js") || !st.error.includes("SHA-256")) {
    throw new Error(`scriptlets: ${JSON.stringify(st)}`);
  }
  if (scriptletFixture.requests < 1) throw new Error("the scriptlet file was not fetched");
  if (existsSync(join(scriptletDir(), "release.json"))) throw new Error("the refused file was stored");
  const lists = (await uiState()).settings.filters.lists;
  if (!["ublock_filters", "ublock_quick_fixes"].every((id) => lists.find((l) => l.list === id)?.enabled)) {
    throw new Error("turning scriptlets on did not turn uBlock Origin's lists on");
  }
  await expectSeen(origin, SEEN_NONE, "refused code");
  await command({ cmd: "set_settings_open", open: true });
  try {
    await waitFor("settings shown", () => ui.eval("!!document.querySelector('.settings')"));
    await openSettingsPage("blocking");
    const shown = await waitFor("the scriptlet status", () =>
      ui.eval(`document.querySelector("[data-setting='blocking/scriptlets-status']")?.innerText ?? ""`));
    if (!shown.includes("Not in use") || !shown.includes("does not match the reviewed")) throw new Error(`the settings show ${JSON.stringify(shown)}`);
  } finally {
    await command({ cmd: "set_settings_open", open: false });
  }
});

/** The marks scriptlets left on the page at `url` by now, late ones included. */
const marksNow = async (url) => {
  const page = (await targets()).find((t) => t.url === url);
  if (!page) return null;
  const s = new Session(page.webSocketDebuggerUrl);
  try {
    return await s.eval("JSON.stringify(window.e2eMarks ?? null)");
  } finally {
    s.close();
  }
};
/** Whether `marks` are those of the scriptlets on 127.0.0.1, each run once (in any order). */
const marksRan = (marks) => {
  const m = JSON.parse(marks ?? "null");
  return m !== null && Object.keys(m).length === 2 && m.e2eScriptlet === "hello;" && m.e2eTrusted === "quick;";
};
const currentUrl = () => `${origin}/scriptlet.html?visit=${scriptletVisit}`;

export const scriptletsRunFirst = check("scriptlets run in the page's world, before its first script while its renderer stays and late in a new one of an older tab, only on the site their rules name", async () => {
  scriptletFixture.tampered = false;
  // Off and on again downloads at once.
  await command({ cmd: "set_scriptlets", enabled: false });
  await command({ cmd: "set_scriptlets", enabled: true });
  await waitFor("the code in use", async () => {
    const s = await scriptletState();
    return s.version === "test" && !s.error;
  });
  if (!existsSync(join(scriptletDir(), "release.json"))) throw new Error("the code was not stored");
  // The stored copies of uBlock Origin's lists may not use trusted scriptlets; only a
  // copy downloaded in this run may, so turning scriptlets on downloaded them again.
  for (const name of ["ublock-filters.txt", "ublock-quick-fixes.txt"]) {
    if (!filterListFixture.requests[name]) throw new Error(`${name} was not downloaded again`);
  }
  // The engine takes the code a moment after the status shows it. The active tab shows
  // 127.0.0.1, so the renderer stays the same and gets the scriptlets ahead.
  await waitFor("the scriptlets running", async () => JSON.stringify(await seenAt(origin)) === SEEN_RUN, 20000);
  await expectSeen(origin, SEEN_RUN, "after a same-site navigation");
  await command({ cmd: "reload" });
  await waitFor("reloaded", async () => marksRan(await marksNow(currentUrl())));
  // A site that no rule names: none runs, early or late.
  await expectSeen(cardOrigin, SEEN_NONE, "a site without rules");
  await sleep(1000);
  if ((await marksNow(`${cardOrigin}/scriptlet.html?visit=${scriptletVisit}`)) !== "null") throw new Error("a scriptlet ran on a site without rules");
  // This tab was created before scriptlets were on, so it carries no scriptlet index: a
  // document in a renderer of its own gets them late, from the document-start request
  // (CEF delivers nothing else to it before its first script). Its next document, in the
  // same renderer, gets them first again.
  await seenAt(origin);
  await waitFor("late scriptlets after a cross-site navigation", async () => marksRan(await marksNow(currentUrl())));
  await expectSeen(origin, SEEN_RUN, "the next document after a cross-site navigation");
});

/** Expects the page of `base` at the current visit to have no scriptlet mark, late ones included. */
const expectNoneLate = async (what, base = origin) => {
  await sleep(1000);
  const marks = await marksNow(`${base}/scriptlet.html?visit=${scriptletVisit}`);
  if (marks !== "null") throw new Error(`${what}: scriptlets ran late: ${marks}`);
};

export const scriptletsFirstLoad = check("a site's first page in a new tab, and after a cross-site navigation in it, runs its scriptlets before its first script, once", async () => {
  // A tab opened now carries the scriptlet index in its extra_info.
  await expectSeen(origin, SEEN_RUN, "the first page in a new tab", true);
  try {
    await sleep(1000);
    if (!marksRan(await marksNow(currentUrl()))) throw new Error("the scriptlets ran more than once in the new tab");
    await expectSeen(cardOrigin, SEEN_NONE, "a site without rules");
    await expectNoneLate("a site without rules", cardOrigin);
    // Back to the site: a new renderer of the same tab, which gets the tab's index too.
    await expectSeen(origin, SEEN_RUN, "the first page after a cross-site navigation");
    await sleep(1000);
    if (!marksRan(await marksNow(currentUrl()))) throw new Error("the scriptlets ran more than once after the navigation");
  } finally {
    await command({ cmd: "close_tab", id: null });
  }
});

export const scriptletsFirstLoadFollowsChoices = check("a tab's scriptlet index stops being used when blocking, a site's exception or scriptlets change", async () => {
  // The tab opened now carries the index of the current gate.
  await expectSeen(origin, SEEN_RUN, "the first page in a new tab", true);
  try {
    // Blocking off: a new renderer of this tab still gets the tab's index, but the gate
    // on its command line is newer, so it does not use it (and blocking off sends none).
    await command({ cmd: "set_ad_blocking", enabled: false });
    await expectSeen(cardOrigin, SEEN_NONE, "a site without rules, blocking off");
    await expectSeen(origin, SEEN_NONE, "an older tab's new renderer, blocking off");
    await expectNoneLate("an older tab's new renderer, blocking off");
    await command({ cmd: "set_ad_blocking", enabled: true });
    // The same navigation with blocking on again: the index is still of an older gate,
    // so the scriptlets come late, from the browser.
    await expectSeen(cardOrigin, SEEN_NONE, "a site without rules, blocking on");
    await seenAt(origin);
    await waitFor("late scriptlets in an older tab's new renderer", async () => marksRan(await marksNow(currentUrl())));
    // A tab opened while a site is allowed gets no index: its first page runs nothing,
    // early or late; disallowing the site (in that tab, which reloads) runs them again.
    await command({ cmd: "set_site_allowed", allowed: true });
    await waitFor("allowed", async () => (await uiState()).shield.allowed);
    await expectSeen(origin, SEEN_NONE, "a new tab while the site is allowed", true);
    try {
      await expectNoneLate("a new tab while the site is allowed");
      await command({ cmd: "set_site_allowed", allowed: false });
      await waitFor("blocked again", async () => !(await uiState()).shield.allowed);
      await waitFor("scriptlets after the reload", async () => marksRan(await marksNow(currentUrl())));
    } finally {
      await command({ cmd: "close_tab", id: null });
    }
  } finally {
    await command({ cmd: "close_tab", id: null });
  }
  // Scriptlets off: a tab opened while they were on runs none in a new renderer.
  await expectSeen(origin, SEEN_RUN, "the first page in a new tab", true);
  try {
    await command({ cmd: "set_scriptlets", enabled: false });
    await waitFor("scriptlets off", async () => !(await scriptletState()).enabled);
    await expectSeen(cardOrigin, SEEN_NONE, "a site without rules, scriptlets off");
    await expectSeen(origin, SEEN_NONE, "an older tab's new renderer, scriptlets off");
    await expectNoneLate("an older tab's new renderer, scriptlets off");
  } finally {
    await command({ cmd: "close_tab", id: null });
    await command({ cmd: "set_scriptlets", enabled: true });
    await waitFor("the code in use again", async () => {
      const st = await scriptletState();
      return st.version === "test" && !st.error;
    });
  }
  // The old tab is active again, on the fixture origin, with scriptlets running.
  await waitFor("the scriptlets running again", async () => JSON.stringify(await seenAt(origin)) === SEEN_RUN, 20000);
});

export const scriptletsFollowShield = check("allowing a site or turning scriptlets off stops them from the next page", async () => {
  await expectSeen(origin, SEEN_RUN, "before allowing the site");
  await command({ cmd: "set_site_allowed", allowed: true });
  await waitFor("allowed", async () => (await uiState()).shield.allowed);
  await expectSeen(origin, SEEN_NONE, "the site allowed");
  await command({ cmd: "set_site_allowed", allowed: false });
  await waitFor("blocked again", async () => !(await uiState()).shield.allowed);
  await expectSeen(origin, SEEN_RUN, "the site blocked again");
  await command({ cmd: "set_scriptlets", enabled: false });
  await waitFor("scriptlets off", async () => {
    const s = await scriptletState();
    return !s.enabled && s.version === null;
  });
  if (existsSync(scriptletDir())) throw new Error("the code stayed stored after turning scriptlets off");
  await expectSeen(origin, SEEN_NONE, "scriptlets off");
  // uBlock Origin's lists, which turning scriptlets on turned on, go off again.
  await command({ cmd: "set_filter_list", list: "ublock_filters", enabled: false });
  await command({ cmd: "set_filter_list", list: "ublock_quick_fixes", enabled: false });
  await waitFor("saved", () => {
    try {
      const j = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8"));
      return j.scriptlets === false && !j.filter_lists.includes("ublock_filters") && !j.filter_lists.includes("ublock_quick_fixes");
    } catch { return false; }
  });
});

export const shieldCard = check("clicking the shield opens its card with the blocked hosts, not the address field", async () => {
  await waitFor("ads blocked", async () => {
    await command({ cmd: "navigate", input: `${origin}/ads.html` });
    await sleep(800);
    return (await uiState()).shield.blocked >= 2;
  }, 15000);
  // The count is shown: the shield has its final width.
  await waitFor("count shown", async () => (await ui.eval(`document.querySelector(".omnibox .shield-count")?.textContent`)) === String((await uiState()).shield.blocked));
  await leftClick(ui, await centerOf(ui, ".omnibox .shield"));
  const ref = await waitFor("shield card", async () => (await uiState()).card);
  if (ref.card !== "shield") throw new Error(`opened ${JSON.stringify(ref)}`);
  const drawn = await waitFor("shield card drawn", drawnCard);
  if (!insideWindow(drawn)) throw new Error(`the card is cut off: ${JSON.stringify(drawn)}`);
  if (await ui.eval("document.activeElement?.matches('.omnibox input') ?? false")) throw new Error("the address field took the focus");
  // The card is as tall as its content, up to the window's bottom edge (6 px): only the
  // room below the address field limits its scroll area, which has nothing hidden here
  // and so no fade at its foot.
  const scrollBox = `document.querySelector(".site-card .site-card-scroll")`;
  const fit = await surf.eval(`(() => { const s = ${scrollBox};
    return { max: parseFloat(s.style.maxHeight), scroll: s.scrollHeight, client: s.clientHeight, more: s.closest(".site-card").hasAttribute("data-more") }; })()`);
  if (fit.max < drawn.wh - 6 - drawn.top - 2) throw new Error(`the card stops short of the window: ${JSON.stringify({ ...fit, top: drawn.top, wh: drawn.wh })}`);
  if (fit.scroll > fit.client + 1 || fit.more) throw new Error(`the card hides some of its content: ${JSON.stringify(fit)}`);
  // Shorter than its content, the card marks its foot: more is below.
  await surf.eval(`${scrollBox}.style.maxHeight = "120px", 1`);
  await waitFor("the card's foot marked", () => surf.eval(`${scrollBox}.closest(".site-card").hasAttribute("data-more")`));
  await surf.eval(`(() => { const s = ${scrollBox}; s.scrollTop = s.scrollHeight; })(), 1`);
  await waitFor("the mark gone at the end", () => surf.eval(`!${scrollBox}.closest(".site-card").hasAttribute("data-more")`));
  await surf.eval(`${scrollBox}.style.maxHeight = "${fit.max}px", 1`);
  // The hosts are drawn from the browser's own section through the component model.
  const hosts = JSON.parse(await surf.eval(`JSON.stringify([...document.querySelectorAll(
    ".site-card [data-section='browser.hosts'] .cm-meter")].map((m) => ({
      host: m.querySelector(".cm-meter-label").textContent,
      tags: [...m.querySelectorAll(".cm-tag")].map((t) => t.textContent) })))`));
  if (!hosts.some((h) => h.host === "127.0.0.1")) throw new Error(`blocked hosts: ${JSON.stringify(hosts)}`);
  if (!hosts.some((h) => h.host === "localhost" && h.tags.includes("third-party"))) {
    throw new Error(`no third-party host: ${JSON.stringify(hosts)}`);
  }
  // Hosts only: no path or query of a blocked request reaches the card.
  if (/e2e-ad-ping|third=1/.test(drawn.text)) throw new Error("a blocked URL is shown");
  // The keyboard is in the card: Escape closes it.
  await press(surf, "Escape");
  await cardClosed();
  // A tab switch closes it too.
  await leftClick(ui, await centerOf(ui, ".omnibox .shield"));
  await waitFor("shield card drawn again", drawnCard);
  const s = await uiState();
  const other = s.tabs.find((t) => t.id !== s.active);
  await command({ cmd: "activate", id: other.id, focus: true });
  await cardClosed();
  await command({ cmd: "activate", id: s.active, focus: true });
  await waitFor("back", async () => (await uiState()).active === s.active);
});

export const shieldCardSwitch = check("the shield card's switch stops hiding elements on the site while requests stay blocked", async () => {
  const url = `${origin}/cosmetic.html`;
  const toggleHide = async () => {
    await leftClick(ui, await centerOf(ui, ".omnibox .shield"));
    await waitFor("shield card", drawnCard);
    const at = await surf.eval(`(() => { const s = document.querySelector(".site-card [data-key='hide'] input");
      if (!s) return null; s.scrollIntoView({ block: "nearest" }); const r = s.getBoundingClientRect();
      return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    await leftClick(surf, at);
    // The page reloads with the new rule, which closes the card.
    await waitFor("card closed by the reload", async () => (await uiState()).card === null);
  };
  await command({ cmd: "navigate", input: url });
  await expectVisibility(url, hiddenAt127);
  await toggleHide();
  await expectVisibility(url, { generic: true, attribute: true, site: true, content: true });
  if ((await uiState()).shield.allowed) throw new Error("turning hiding off allowed the site's requests");
  if ((await adState()) !== "blocked") throw new Error("requests are no longer blocked on the site");
  // Loaded first: a navigation still starting would close the card it opens.
  await command({ cmd: "navigate", input: url });
  await expectVisibility(url, { generic: true, attribute: true, site: true, content: true });
  await toggleHide();
  await expectVisibility(url, hiddenAt127);
});

export const threatListStops = check("a site on the phishing threat list, on by default, is stopped with the browser's page, which names the list and its date", async () => {
  // The profile holds a fresh copy (fixtures), as a download would leave it: it is not
  // downloaded again for a day, so nothing is fetched. The list stays on at the end.
  const port = new URL(origin).port;
  const before = (await uiState()).active;
  const ids = (await uiState()).tabs.map((t) => t.id);
  try {
    await waitFor("the threat list loaded", async () => {
      const list = (await uiState()).settings.filters.lists.find((l) => l.list === "phishing_filter");
      return list?.enabled && list.updated !== null && !list.error;
    });
    await command({ cmd: "new_tab" });
    await waitFor("a new tab", async () => !ids.includes((await uiState()).active));
    await command({ cmd: "navigate", input: `http://phish.localhost:${port}/one.html` });
    const warning = await waitFor("threat warning", async () => (await uiState()).warning);
    const text = /^phish\.localhost is on the Phishing URL Blocklist \(malware-filter\), updated \d{4}-\d\d-\d\d \d\d:\d\d UTC, as a phishing site\.$/;
    if (warning.kind !== "threat_list" || warning.site !== "phish.localhost" || !text.test(warning.text) || !warning.stopped) {
      throw new Error(`warning: ${JSON.stringify(warning)}`);
    }
    await waitFor("the browser's page", async () => (await activeTitle()) === "This site is on a threat list");
    // The ad engine does not hold the threat list: the shield names only ad lists.
    if ((await uiState()).settings.filters.lists.some((l) => l.list === "phishing_filter" && l.error)) throw new Error("the list failed");
    await clickWarning("Continue anyway");
    await waitFor("the site loaded", async () => (await activeTitle()) === "Fixture One" && !(await uiState()).warning);
  } finally {
    await command({ cmd: "set_filter_list", list: "phishing_filter", enabled: true });
    if (!ids.includes((await uiState()).active)) await command({ cmd: "close_tab", id: null });
    await command({ cmd: "activate", id: before, focus: true });
  }
});
