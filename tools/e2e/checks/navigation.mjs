// Navigation: the address bar, history, popups, error and PDF pages, find, zoom, and
// the page dialogs and permission prompts asked in the browser UI.
//
// Order: "address bar input navigates" runs on the start tab, and "back and forward"
// walks the history it leaves. "window.open from a page opens a tab" needs the tab that
// shows Fixture Two and expects it to be the only tab. "zoom steps through presets"
// expects the fixture origin at 100 %. "permission requests are asked" asks from the
// page that "page dialogs are asked" leaves open.

import { origin, server } from "../lib/fixtures.mjs";
import { allTargets, targets, waitFor, Session, check, uiState, command, activeTitle, ui, stderr, sleep } from "../lib/harness.mjs";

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
