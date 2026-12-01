// Security of the process and of the pages: no component extension, no bridge,
// FedCM or new tab photo in web content, the UI page stays put, clipboard access, and the browser
// process's /proc files.
//
// Order: "no component extension worker runs" must run within the first 30 s after
// launch (the worker it looks for stops when idle). The bridge and FedCM checks need a
// tab showing a fixture page. The two clipboard checks run while the gestures' own
// workspace is shown (see gestures.mjs): copying presses empty sidebar space.

import { readFileSync } from "node:fs";
import { copy, marker } from "../lib/clipboard.mjs";
import { origin } from "../lib/fixtures.mjs";
import { sleep, windows, child, launchedAt, allTargets, targets, waitFor, Session, check, ui } from "../lib/harness.mjs";
import { fixturePage, click } from "../lib/input.mjs";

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

export const newTabPhotoHidden = check("web pages cannot load the new tab page's photo", async () => {
  const page = (await targets()).find((t) => t.url.startsWith(origin));
  const s = new Session(page.webSocketDebuggerUrl);
  // Directly, and from a data: frame, which looks most like the browser's own pages.
  const results = await s.eval(`(async () => {
    const load = (doc) => new Promise((r) => { const i = doc.createElement("img"); i.onload = () => r("loaded");
      i.onerror = () => r("failed"); i.src = "https://new-tab.invalid/photo.jpg"; doc.body.append(i); });
    const direct = await load(document);
    const frame = document.createElement("iframe");
    frame.src = "data:text/html,<img src='https://new-tab.invalid/photo.jpg' onload='parent.postMessage(\\"loaded\\", \\"*\\")' onerror='parent.postMessage(\\"failed\\", \\"*\\")'>";
    const framed = new Promise((r) => addEventListener("message", (e) => r(e.data), { once: true }));
    document.body.append(frame);
    const inFrame = await Promise.race([framed, new Promise((r) => setTimeout(() => r("no answer"), 10000))]);
    frame.remove();
    return [direct, inFrame];
  })()`);
  s.close();
  if (results.join() !== "failed,failed") throw new Error(`photo from a web page: ${results.join(", ")}`);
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
