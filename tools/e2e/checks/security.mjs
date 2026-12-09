// Security of the process and of the pages: no component extension, no bridge,
// FedCM or new tab photo in web content, no way into Chromium's extension installer from
// the Chrome Web Store, the UI page stays put, clipboard access, and the browser
// process's /proc files.
//
// Order: "no component extension worker runs" must run within the first 30 s after
// launch (the worker it looks for stops when idle). The bridge and FedCM checks need a
// tab showing a fixture page; the store check leaves the tab on one. The two clipboard
// checks run while the gestures' own workspace is shown (see gestures.mjs): copying
// presses empty sidebar space. So does
// "a disguised command a page copies", which reads the clipboard the same way and
// leaves the tab on a fixture page.

import { readFileSync } from "node:fs";
import { copy, marker } from "../lib/clipboard.mjs";
import { origin, clickfixInstall, clickfixHidden, secure, certProblem } from "../lib/fixtures.mjs";
import { sleep, windows, child, launchedAt, allTargets, targets, waitFor, Session, check, ui, uiState, command, activeTitle, stderr, noticeMatching, dismissNotices } from "../lib/harness.mjs";
import { fixturePage, click, centerOf } from "../lib/input.mjs";
import { clickWarning, clipboardText } from "./passwords.mjs";

export const noComponentExtensionWorker = check("no component extension worker runs (Gemini in Chrome)", async () => {
  // Without the switch the worker starts within seconds and stops after 30 s idle.
  await sleep(Math.max(0, launchedAt + 6000 - Date.now()));
  const workers = (await allTargets()).filter((t) => t.url.startsWith("chrome-extension://") && t.type !== "iframe");
  if (workers.length) throw new Error(`running: ${workers.map((t) => `${t.type} ${t.url}`).join(", ")}`);
});

export const noBridgeInWebContent = check("web content cannot reach the UI bridge", async () => {
  const page = (await targets()).find((t) => t.url.startsWith(origin));
  const s = new Session(page.webSocketDebuggerUrl);
  const type = await s.eval("typeof window.cefQuery");
  s.close();
  if (type !== "undefined") throw new Error(`cefQuery is ${type} in web content`);
});

export const noFedCm = check("federated sign-in (FedCM) is not exposed to pages", async () => {
  const page = (await targets()).find((t) => t.url.startsWith(origin));
  const s = new Session(page.webSocketDebuggerUrl);
  const type = await s.eval("typeof window.IdentityCredential");
  s.close();
  if (type !== "undefined") throw new Error(`IdentityCredential is ${type}`);
});

export const newTabFilesHidden = check("web pages cannot load the new tab page's files or call it", async () => {
  const page = (await targets()).find((t) => t.url.startsWith(origin));
  const s = new Session(page.webSocketDebuggerUrl);
  // Directly, and from a data: frame, which looks most like the browser's own pages.
  // The calls carry a token of the right form: only the browser's pages hold the real one.
  const urls = ["cabin.jpg", "landing.js", "landing.css", "look.css", `landing/state?t=${"0".repeat(32)}`].map((p) => `https://new-tab.invalid/${p}`);
  const results = await s.eval(`(async () => {
    const urls = ${JSON.stringify(urls)};
    const direct = await Promise.all(urls.map((u) => fetch(u).then(() => "loaded", () => "failed")));
    const frame = document.createElement("iframe");
    frame.src = "data:text/html," + encodeURIComponent("<script>Promise.all(" + JSON.stringify(urls) + ".map((u) => fetch(u).then(() => 'loaded', () => 'failed'))).then((r) => parent.postMessage(r.join(), '*'))</" + "script>");
    const framed = new Promise((r) => addEventListener("message", (e) => r(e.data), { once: true }));
    document.body.append(frame);
    const inFrame = await Promise.race([framed, new Promise((r) => setTimeout(() => r("no answer"), 10000))]);
    frame.remove();
    return [direct.join(), inFrame];
  })()`);
  s.close();
  const failed = urls.map(() => "failed").join();
  if (results[0] !== failed || results[1] !== failed) throw new Error(`the new tab page's files from a web page: ${results.join(" / ")}`);
});

export const webStoreCannotInstall = check("the Chrome Web Store gets no install bindings and the browser says Chrome extensions cannot be installed", async () => {
  if (!secure) throw new Error(certProblem);
  const logged = stderr.length;
  await command({ cmd: "navigate", input: "https://chromewebstore.google.com/detail/e2e/abcdefghijklmnopabcdefghijklmnop" });
  await waitFor("the store fixture", async () => (await activeTitle()) === "Store fixture");
  const target = await waitFor("its target", async () => (await targets()).find((t) => t.url.startsWith("https://chromewebstore.google.com/")));
  const s = new Session(target.webSocketDebuggerUrl);
  const bindings = await s.eval("window.storeBindings");
  s.close();
  // Chromium treated the page as the store and tried to add its bindings (it logs that
  // it could not), and the installer's were kept out before the page's first script,
  // in a frame the page adds too.
  await waitFor("Chromium's attempt to add the store's bindings", () => stderr.slice(logged).includes("Failed to create API on Chrome object."));
  for (const [where, kinds] of Object.entries(bindings)) {
    if (kinds.webstorePrivate !== "undefined" || kinds.management !== "undefined") {
      throw new Error(`the store's ${where} can reach the installer: ${JSON.stringify(kinds)}`);
    }
  }
  // A message next to the page it explains, not in the tray.
  const notice = await waitFor("the notice", () => noticeMatching("Chrome extensions cannot be installed"));
  try {
    const placed = (await uiState()).noticeOrder.find((s) => s.kind === "notice" && s.id === notice.id)?.placement;
    if (notice.topic !== "extensions" || placed !== "page") throw new Error(`the notice is ${notice.topic} in ${placed}`);
  } finally {
    await command({ cmd: "dismiss_notice", id: notice.id });
  }
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
});

// The store's add button as the guard leaves it, the promo next to it, and the events
// that reached the page.
const storeButtons = `(() => {
  const add = document.getElementById("add");
  const promo = document.getElementById("promo");
  add.focus();
  return {
    add: { disabled: add.disabled, title: add.title, description: add.getAttribute("aria-description"), focused: document.activeElement === add },
    promo: { disabled: promo.disabled, title: promo.title },
    events: storeEvents.slice(),
  };
})()`;

export const webStoreButtonsStayOff = check("the Chrome Web Store's install button stays off and says why, even when the store turns it on", async () => {
  if (!secure) throw new Error(certProblem);
  const tooltip = "Chrome extensions aren't supported in this browser";
  const visit = async (url, title) => {
    await command({ cmd: "navigate", input: url });
    await waitFor(title, async () => (await activeTitle()) === title);
    const target = await waitFor("its target", async () => (await targets()).find((t) => t.url === url));
    return new Session(target.webSocketDebuggerUrl);
  };
  const pressBoth = async (s) => {
    await click(s, await centerOf(s, "#add"), "left");
    await click(s, await centerOf(s, "#promo"), "left");
    return waitFor("the promo's click", async () => {
      const seen = await s.eval(storeButtons);
      return seen.events.includes("promo click") && seen;
    });
  };
  // As the store does it (disabled without its bindings), and a store that turns the
  // button back on all the time.
  for (const variant of ["", "?enables"]) {
    const s = await visit(`https://chromewebstore.google.com/detail/e2e/abcdefghijklmnopabcdefghijklmnop${variant}`, "Store fixture");
    try {
      await waitFor("the add button marked", async () => (await s.eval(storeButtons)).add.title === tooltip);
      const before = (await targets()).map((t) => t.id).sort().join();
      const seen = await pressBoth(s);
      const { add, promo, events } = seen;
      if (!add.disabled || add.focused || add.description !== tooltip) throw new Error(`store${variant}: the add button is ${JSON.stringify(add)}`);
      const reached = events.filter((e) => e.startsWith("add "));
      if (reached.length) throw new Error(`store${variant}: the page saw ${reached.join(", ")}`);
      if (promo.disabled || promo.title) throw new Error(`store${variant}: the Install Chrome button was changed: ${JSON.stringify(promo)}`);
      await sleep(500);
      const after = (await targets()).map((t) => t.id).sort().join();
      if (after !== before) throw new Error(`store${variant}: a page or dialog opened`);
      await waitFor("the store's message", () => noticeMatching("Chrome extensions cannot be installed"));
    } finally {
      s.close();
      // Each load of the store queues its message; one left waiting keeps the compact
      // sidebar wide for the checks after this one.
      await dismissNotices("Chrome extensions cannot be installed");
    }
  }
  // The same markup elsewhere is left alone.
  const s = await visit(`${origin}/store-mimic.html?enables`, "Store mimic");
  try {
    const { add, events } = await pressBoth(s);
    if (add.title || add.description || !events.includes("add click")) throw new Error(`another site's button was changed: ${JSON.stringify({ add, events })}`);
  } finally {
    s.close();
  }
  await command({ cmd: "navigate", input: `${origin}/one.html` });
  await waitFor("title One", async () => (await activeTitle()) === "Fixture One");
});

export const uiPageStays = check("the UI page cannot be navigated away", async () => {
  await ui.eval(`location.href = "${origin}/one.html"; true`);
  await sleep(800);
  const uiTargets = (await targets()).filter((t) => t.title === "Browser UI");
  if (uiTargets.length !== 1) throw new Error("UI page was replaced");
});

export const uiClipboardOnlyOnInput = check("the UI page gets the clipboard only while handling the user's input", async () => {
  await copy(`https://after.test/${marker}`);
  // Transient user activation lasts about 5 s after the last input.
  await sleep(6000);
  const late = await ui.eval(`new Promise((r) => { let got = null;
    document.addEventListener("paste", (e) => { got = e.clipboardData.getData("text/plain"); e.preventDefault(); }, { capture: true, once: true });
    document.execCommand("paste"); r(got ?? ""); })`);
  if (late !== "") throw new Error("the UI page read the clipboard without user input");
});

export const pagesCannotReadClipboard = check("web pages cannot read the clipboard, even in a click", async () => {
  await copy(`https://page.test/${marker}`);
  const page = await fixturePage();
  await page.eval(`window.__read = "none"; document.addEventListener("mousedown", () => { let got = null;
    document.addEventListener("paste", (e) => { got = e.clipboardData.getData("text/plain"); }, { once: true });
    const ok = document.execCommand("paste"); window.__read = ok + " " + got; }, { capture: true, once: true }), 1`);
  await click(page, { x: 50, y: 50 }, "left");
  const read = await waitFor("page handler ran", () => page.eval("window.__read !== 'none' && window.__read"));
  page.close();
  if (read !== "false null") throw new Error(`a page read the clipboard: ${read}`);
});

export const pageCommandsLeaveClipboard = check("a disguised command a page copies is removed from the clipboard and explained; an install command stays", async () => {
  const url = `${origin}/clickfix.html`;
  await command({ cmd: "navigate", input: url });
  await waitFor("the fixture", async () => (await activeTitle()) === "Verify");
  const target = await waitFor("its target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  try {
    // An install command hides nothing: it stays on the clipboard and nothing is said.
    await click(page, await centerOf(page, "#good"), "left");
    await waitFor("install command copied", () => page.eval(`window.__done === "good"`));
    await sleep(1000);
    if ((await uiState()).warning) throw new Error(`warned about an install command: ${JSON.stringify((await uiState()).warning)}`);
    const kept = await clipboardText();
    if (kept !== clickfixInstall) throw new Error(`the install command did not stay: ${JSON.stringify(kept)}`);
    // A page that only reports a command, without putting it on the clipboard (setData
    // on a DataTransfer of its own, no click), leaves what the user copied alone.
    const mine = `${marker}-mine`;
    await copy(mine);
    await page.eval(`new DataTransfer().setData("text/plain", ${JSON.stringify(clickfixHidden)}), 1`);
    await waitFor("its report judged", async () => (await uiState()).warning);
    await sleep(1000);
    const untouched = await clipboardText();
    if (untouched !== mine) throw new Error(`the user's clipboard was changed to ${JSON.stringify(untouched)}`);
    await clickWarning("Dismiss");
    await waitFor("dismissed", async () => !(await uiState()).warning);
    // writeText, then setData in a copy event.
    for (const [button, done, expected] of [
      ["#bad", "bad", '127.0.0.1 put a command on your clipboard that downloads and runs a program in a hidden window, hidden behind the text "I am not a robot - Verification ID: 4821". The browser removed it. Never paste commands a page asks you to run.'],
      ["#viaevent", "event", '127.0.0.1 put a command on your clipboard that downloads and runs a program, hidden behind the text "I am not a robot". The browser removed it. Never paste commands a page asks you to run.'],
    ]) {
      await click(page, await centerOf(page, button), "left");
      await waitFor(`${button} copied`, async () => { const d = await page.eval("String(window.__done)"); if (d !== done) throw new Error(`copied: ${d}`); return true; });
      const warning = await waitFor(`warning after ${button}`, async () => (await uiState()).warning);
      if (warning.kind !== "clipboard_command" || warning.site !== "127.0.0.1" || warning.text !== expected) {
        throw new Error(`warning: ${JSON.stringify(warning)}`);
      }
      const shown = await waitFor("the command in the warning", () => ui.eval(`document.querySelector(".notice.warning code")?.textContent ?? null`));
      if (button === "#bad" && shown !== clickfixHidden) throw new Error(`shown: ${JSON.stringify(shown)}`);
      // After the second removal.
      await sleep(800);
      const left = await clipboardText();
      if (left !== "") throw new Error(`the clipboard still holds ${JSON.stringify(left)}`);
      await clickWarning("Dismiss");
      await waitFor("dismissed", async () => !(await uiState()).warning);
    }
  } finally {
    page.close();
    await command({ cmd: "navigate", input: `${origin}/one.html` });
    await waitFor("back on the fixture", async () => (await activeTitle()) === "Fixture One");
  }
});

export const lookalikeStopped = check("an address that imitates a site visited in the session is stopped with the browser's page, and the sidebar goes on, back or to the real site", async () => {
  // `*.localhost` names reach the fixture server and are sites of their own.
  const port = new URL(origin).port;
  const real = `http://paypal.localhost:${port}`;
  const before = (await uiState()).active;
  const openTab = async () => {
    const ids = (await uiState()).tabs.map((t) => t.id);
    await command({ cmd: "new_tab" });
    await waitFor("a new tab", async () => { const s = await uiState(); return !ids.includes(s.active); });
  };
  const go = async (url, title) => {
    await command({ cmd: "navigate", input: url });
    await waitFor(title, async () => (await activeTitle()) === title);
  };
  const stopped = async (expected) => {
    const warning = await waitFor("look-alike warning", async () => (await uiState()).warning);
    if (warning.kind !== "lookalike" || warning.text !== expected || warning.goTo !== "paypal.localhost") {
      throw new Error(`warning: ${JSON.stringify(warning)}`);
    }
    await waitFor("the browser's page", async () => (await activeTitle()) === "This address imitates another site");
    return warning;
  };
  await openTab();
  try {
    // Three pages make the site known.
    for (const [page, title] of [["one.html", "Fixture One"], ["two.html", "Fixture Two"], ["form.html", "Fixture Form"]]) {
      await go(`${real}/${page}`, title);
    }
    await command({ cmd: "navigate", input: `http://paypa1.localhost:${port}/one.html` });
    const warning = await stopped("paypa1.localhost is not paypal.localhost: it uses look-alike characters (1 in place of l) to imitate paypal.localhost, a site you visited in this session.");
    if (warning.site !== "paypa1.localhost") throw new Error(`site: ${warning.site}`);
    // Going on loads it, and the site stays allowed in this tab.
    await clickWarning("Continue anyway");
    await waitFor("the imitation loaded", async () => { const t = await activeTitle(), w = (await uiState()).warning; if (t !== "Fixture One" || w) throw new Error(t + " " + JSON.stringify(w)); return true; });
    await go(`http://paypa1.localhost:${port}/two.html`, "Fixture Two");
    if ((await uiState()).warning) throw new Error("warned again in the tab that went on");
    // One character more, in this tab: going back leaves the browser's page.
    await command({ cmd: "navigate", input: `http://paypall.localhost:${port}/one.html` });
    await stopped("paypall.localhost is not paypal.localhost: its name differs by one character (an extra l) from paypal.localhost, a site you visited in this session.");
    await clickWarning("Go back");
    await waitFor("back on the page before", async () => (await activeTitle()) === "Fixture Two" && !(await uiState()).warning);
  } finally {
    await command({ cmd: "close_tab", id: null });
  }
  // Another tab: the allowance was for the first one; Go to opens the real site.
  await openTab();
  try {
    await command({ cmd: "navigate", input: `http://paypa1.localhost:${port}/form.html` });
    await stopped("paypa1.localhost is not paypal.localhost: it uses look-alike characters (1 in place of l) to imitate paypal.localhost, a site you visited in this session.");
    await clickWarning("Go to paypal.localhost");
    await waitFor("the real site", async () => (await activeTitle()) === "Fixture Form" && !(await uiState()).warning);
  } finally {
    await command({ cmd: "close_tab", id: null });
    await command({ cmd: "activate", id: before, focus: true });
  }
});

export const memoryClosed = check("the browser process's memory is closed to other programs of the user", async () => {
  if (windows) return;
  try {
    readFileSync(`/proc/${child.pid}/environ`);
  } catch (e) {
    if (e.code === "EACCES") return;
    throw e;
  }
  throw new Error("another process of the user could read the browser process's /proc files");
});

export const dialogFloodStopped = check("a page that shows dialog after dialog is stopped at the fourth in ten seconds, stays stopped when reloaded, and does not keep the user from closing its tab", async () => {
  const url = `${origin}/one.html?flood`;
  const before = (await uiState()).active;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("flood tab", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url && !x.loading); });
  const target = await waitFor("flood tab target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  const scam = (await uiState()).settings.scam;
  try {
    // Alerts block the page until answered, so they run after this call returns; the
    // loop is bounded so that suppressed alerts do not spin forever.
    await page.eval(`window.shown = 0; setTimeout(() => { for (let i = 0; i < 10; i++) { alert("Your computer is infected " + i); window.shown++; } window.done = true; }, 0); true`);
    for (let i = 0; i < 3; i++) {
      const prompt = await waitFor(`dialog ${i}`, async () => { const p = (await uiState()).prompt; return p?.message === `Your computer is infected ${i}` && p; });
      await command({ cmd: "answer_prompt", id: prompt.id, accept: true, text: "" });
    }
    const warning = await waitFor("flood warning", async () => (await uiState()).warning);
    if (warning.kind !== "dialog_flood" || warning.site !== "127.0.0.1" || warning.text !== "127.0.0.1 opened 4 dialogs in 10 seconds; its further dialogs are not shown." || warning.stopped) {
      throw new Error(`warning: ${JSON.stringify(warning)}`);
    }
    await waitFor("the other dialogs not shown", () => page.eval("window.done === true"));
    if ((await uiState()).prompt) throw new Error(`a dialog was shown after the page was stopped: ${JSON.stringify((await uiState()).prompt)}`);
    await clickWarning("Dismiss");
    await waitFor("warning gone", async () => !(await uiState()).warning);

    // Reloaded, the page is still the same site: a confirm is declined without asking.
    await command({ cmd: "reload" });
    await waitFor("reloaded", async () => (await page.eval("window.done === undefined")) && !(await uiState()).loading);
    await page.eval(`setTimeout(() => { window.answer = confirm("Call support now?"); }, 0); true`);
    await waitFor("confirm declined unseen", () => page.eval("window.answer === false"));
    if ((await uiState()).prompt) throw new Error("the confirm was shown");

    // With the setting off, a new page of the same site shows its dialogs again only
    // if the page was not stopped: stopped stays stopped.
    await command({ cmd: "set_scam_protection", scam: { ...scam, dialog_floods: false } });
    await page.eval(`setTimeout(() => { window.answer2 = confirm("Still there?"); }, 0); true`);
    await waitFor("still declined unseen", () => page.eval("window.answer2 === false"));
    await command({ cmd: "set_scam_protection", scam });

    // "Leave this page?" is answered "Leave" for a stopped page: the tab closes at once.
    await page.eval(`addEventListener("beforeunload", (e) => { e.preventDefault(); e.returnValue = ""; }); true`, true);
  } finally {
    page.close();
    await command({ cmd: "set_scam_protection", scam });
  }
  await command({ cmd: "close_tab", id: tab.id });
  await waitFor("flood tab closed without asking", async () => { const x = await uiState(); return !x.tabs.some((t) => t.id === tab.id) && !x.prompt; });
  await command({ cmd: "activate", id: before, focus: true });
});
