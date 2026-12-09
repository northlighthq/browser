// Downloads: a sanitized file name, the downloads sheet and its menu, printing, which
// saves a PDF in the download folder, and saving a page there as MHTML.
//
// Order: "downloads are saved with a sanitized name" must download the run's first
// file; printing and "downloads that are programs in disguise" download more later.

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { activeTitle } from "../lib/harness.mjs";
import { basename, join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { downloads, downloadsBefore, waitFor, check, ui, surf, uiState, command, allTargets, targets, Session, sleep, Skipped, windows } from "../lib/harness.mjs";
import { centerOf, rightClick, press, mouse } from "../lib/input.mjs";
import { findItem, labelsOf, openMenu, menuClosed, drawnMenu, chooseItem, surfaceAway } from "../lib/surface.mjs";

export const sanitizedName = check("downloads are saved with a sanitized name", async () => {
  await command({ cmd: "navigate", input: `${origin}/report.txt` });
  const file = await waitFor("downloaded file", async () => {
    const done = readdirSync(downloads).filter((f) => !f.endsWith(".crdownload") && !downloadsBefore.has(f));
    return done.length ? join(downloads, done[0]) : null;
  });
  if (!file.endsWith("_report.txt") && !file.endsWith("report.txt")) throw new Error(`unexpected name ${file}`);
  if (existsSync(join(downloads, "..", "report.txt"))) throw new Error("file escaped the download directory");
  if (readFileSync(file, "utf8") !== "downloaded content") throw new Error("wrong content");
  const name = basename(file);
  await waitFor("download listed in the UI", async () =>
    (await uiState()).downloads.some((d) => d.name === name && d.state === "done"));
  // Each download has a menu in the downloads sheet.
  await ui.eval(`document.querySelector('.footer button[aria-label="Downloads"]').click(); true`);
  await waitFor("sheet", () => ui.eval("!!document.querySelector('[data-download]')"));
  // The sheet slides in: aim at the row once it has arrived.
  await waitFor("sheet in place", () => ui.eval("!document.querySelector('.sheet.downloads').getAnimations({ subtree: true }).length"));
  await rightClick(ui, await centerOf(ui, "[data-download]"));
  const menu = await openMenu("download");
  for (const label of ["Copy file name", "Show in folder"]) {
    if (!findItem(menu.items, label)) throw new Error(`no ${label}: ${JSON.stringify(labelsOf(menu.items))}`);
  }
  if (findItem(menu.items, "Cancel download")) throw new Error("a finished download offers to cancel");
  // The menu has the keyboard; Escape closes it and gives the focus back to the sheet.
  await waitFor("download menu drawn", () => drawnMenu());
  await press(surf, "Escape");
  await menuClosed();
  await press(ui, "Escape");
  await waitFor("sheet closed", async () => !(await ui.eval("!!document.querySelector('.sheet.downloads')")));
});

// A finished download's row starts a native drag that carries the file itself, which
// the UI page holds and may read (shell/download_drag.rs). What the system then hands
// to another application or a page is not checked here: XTEST presses on Xvfb never
// start a drag in the UI page, and DevTools' intercepted drag data lists no files.
export const downloadDrags = check("a finished download's row drags its file", async () => {
  // One saved in the harness's folder: the download folder check before this one saved
  // into a folder of its own, which it removed.
  const done = (await uiState()).downloads.find((d) => d.state === "done" && existsSync(join(downloads, d.name)));
  if (!done) throw new Error("needs a finished download");
  await ui.eval(`document.querySelector('.footer button[aria-label="Downloads"]').click(); true`);
  const row = `[data-download="${done.id}"][draggable="true"]`;
  await waitFor("its row draggable", () => ui.eval(`!!document.querySelector('${row}')`));
  await waitFor("sheet in place", () => ui.eval("!document.querySelector('.sheet.downloads').getAnimations({ subtree: true }).length"));
  // Records what the drag carries once the row's own handler has run.
  await ui.eval(`window.draggedFiles = null;
    document.addEventListener("dragstart", (e) => { window.draggedFiles = [...e.dataTransfer.files]; }, { once: true });
    true`);
  const at = await centerOf(ui, row);
  await ui.send("Input.setInterceptDrags", { enabled: true });
  try {
    const intercepted = ui.once("Input.dragIntercepted", 5000);
    await mouse("mousePressed", at.x, at.y);
    for (let i = 1; i <= 4; i++) await mouse("mouseMoved", at.x + i * 4, at.y);
    const { data } = await intercepted;
    await ui.send("Input.dispatchDragEvent", { type: "dragCancel", x: at.x, y: at.y, data });
    await mouse("mouseReleased", at.x, at.y);
  } finally {
    await ui.send("Input.setInterceptDrags", { enabled: false });
  }
  const carried = await ui.eval(`Promise.all((window.draggedFiles ?? []).map(async (f) => f.name + "=" + await f.text()))`, true);
  const want = `${done.name}=${readFileSync(join(downloads, done.name), "utf8")}`;
  if (JSON.stringify(carried) !== JSON.stringify([want])) throw new Error(`the drag carried ${JSON.stringify(carried)}, not ${want}`);
  await press(ui, "Escape");
  await waitFor("sheet closed", async () => !(await ui.eval("!!document.querySelector('.sheet.downloads')")));
});

// Printing to a printer is not supported: every print job (the PDF viewer's print
// button, Print in the page menu, Ctrl+P, a page's window.print()) asks in the browser
// UI, then saves the job as a PDF in the download folder and lists it with the
// downloads (ADR 0043). The viewer's download button saves the document as served.
// Works in a tab of its own and closes it. Linux only: CEF calls the print handler only
// there, and shows the system's print dialog on Windows.
export const printSavesPdf = check("printing asks, then saves a PDF in the download folder; the PDF viewer's print and download buttons work", async () => {
  if (windows) throw new Skipped("CEF prints through the system's print dialog on Windows (ADR 0043)");
  const before = (await uiState()).active;
  const saved = () => new Set(readdirSync(downloads).filter((f) => !f.endsWith(".crdownload")));
  // The file a step saves: the one new in the folder, listed as a finished download.
  const savedBy = async (what, step) => {
    const old = saved();
    await step();
    const name = await waitFor(`${what} saved`, async () => [...saved()].find((f) => !old.has(f)));
    await waitFor(`${name} listed`, async () => (await uiState()).downloads.some((d) => d.name === name && d.state === "done"));
    return { name, bytes: readFileSync(join(downloads, name)) };
  };
  const asked = async (how) => {
    const prompt = await waitFor(`${how} asked`, async () => (await uiState()).prompt);
    if (prompt.kind !== "print" || !prompt.message.startsWith("Printing to a printer is not supported yet.")) {
      throw new Error(`${how} asked ${JSON.stringify(prompt)}`);
    }
    return prompt;
  };
  const answer = async (prompt, accept) => {
    await command({ cmd: "answer_prompt", id: prompt.id, accept, text: "" });
    await waitFor("prompt gone", async () => (await uiState()).prompt === null);
  };
  // A print job is the page laid out again by Chromium (by PDFium for a PDF), never
  // the served file, which names no producer.
  const printed = (file, producer) => {
    if (file.bytes.subarray(0, 5).toString() !== "%PDF-" || !file.bytes.includes(producer)) {
      throw new Error(`${file.name} is not a PDF made by ${producer}: ${file.bytes.subarray(0, 40)}`);
    }
  };
  let viewer, page;
  try {
    await command({ cmd: "open_tab", url: `${origin}/doc.pdf` });
    await waitFor("the PDF's tab", async () => {
      const st = await uiState();
      return st.active !== before && st.url === `${origin}/doc.pdf`;
    });
    // The only PDF open: the checks before left none.
    const frame = await waitFor("the PDF viewer", async () =>
      (await allTargets()).find((t) => t.url.startsWith("chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/")));
    viewer = new Session(frame.webSocketDebuggerUrl);
    // The print button is the toolbar's; the download button sits in the toolbar's
    // download controls.
    const toolbar = `document.querySelector("pdf-viewer")?.shadowRoot?.querySelector("viewer-toolbar")?.shadowRoot`;
    const button = (id) => id === "save"
      ? `${toolbar}?.querySelector("viewer-download-controls")?.shadowRoot?.querySelector("#save")`
      : `${toolbar}?.querySelector("#${id}")`;
    // Both stay disabled until the document has loaded, and a click then does nothing.
    await waitFor("the viewer's buttons enabled", () => viewer.eval(`${button("print")}?.disabled === false && ${button("save")}?.disabled === false`));

    const job = await savedBy("the viewer's print job", async () => {
      // The viewer enables its print button before it can print: a click soon after the
      // document loaded can do nothing (seen with the button enabled, visible and the
      // tab shown), so the click is repeated until the question comes.
      const prompt = await waitFor("the viewer's print button asked", async () => {
        const shown = (await uiState()).prompt;
        if (shown) return shown;
        await viewer.eval(`${button("print")}.click(); true`);
        await sleep(1500);
        return (await uiState()).prompt;
      }, 15000);
      if (prompt.kind !== "print" || !prompt.message.startsWith("Printing to a printer is not supported yet.")) {
        throw new Error(`the viewer's print button asked ${JSON.stringify(prompt)}`);
      }
      await answer(prompt, true);
    });
    if (!/^doc( \(\d+\))?\.pdf$/.test(job.name)) throw new Error(`saved as ${job.name}`);
    printed(job, "PDFium");

    const served = Buffer.from(await (await fetch(`${origin}/doc.pdf`)).arrayBuffer());
    const copy = await savedBy("the viewer's download", () => viewer.eval(`${button("save")}.click(); true`));
    if (!copy.bytes.equals(served)) throw new Error(`the viewer's download differs from the served file: ${copy.bytes.subarray(0, 40)}`);

    // An HTML page: Print in the page menu, declined, saves nothing.
    await command({ cmd: "navigate", input: `${origin}/one.html` });
    await waitFor("Fixture One", async () => (await activeTitle()) === "Fixture One");
    page = new Session((await waitFor("its target", async () => (await targets()).find((t) => t.url === `${origin}/one.html`))).webSocketDebuggerUrl);
    await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
    const old = saved();
    await rightClick(page, await centerOf(page, "body"));
    const menu = await openMenu("page");
    const item = findItem(menu.items, "Print…");
    if (!item) throw new Error(`no Print…: ${JSON.stringify(labelsOf(menu.items))}`);
    if (item.shortcut !== "Ctrl+P") throw new Error(`Print… shows ${JSON.stringify(item.shortcut)}`);
    await chooseItem(menu, "Print…");
    await answer(await asked("Print in the page menu"), false);
    await sleep(1000);
    if (saved().size !== old.size) throw new Error("a declined print job saved a file");

    // Ctrl+P (DevTools modifiers: Ctrl 2), accepted.
    const keyed = await savedBy("Ctrl+P's print job", async () => {
      for (const type of ["rawKeyDown", "keyUp"]) {
        await page.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode: 0x50, nativeVirtualKeyCode: 0x50, modifiers: 2 });
      }
      await answer(await asked("Ctrl+P"), true);
    });
    if (!/^Fixture One( \(\d+\))?\.pdf$/.test(keyed.name)) throw new Error(`saved as ${keyed.name}`);
    printed(keyed, "Skia/PDF");

    // window.print() waits for the answer and then returns to the page.
    await page.eval(`setTimeout(() => { print(); window.printed = true; }, 0); true`);
    await answer(await asked("window.print()"), false);
    await waitFor("window.print() returned", () => page.eval("window.printed === true"));
  } finally {
    viewer?.close();
    page?.close();
    if ((await uiState()).active !== before) await command({ cmd: "close_tab", id: null });
    await command({ cmd: "activate", id: before, focus: true });
  }
});

export const disguisedPrograms = check("downloads that are programs in disguise are saved, never deleted, and the downloads sheet opens to say why", async () => {
  const port = new URL(origin).port;
  const before = (await uiState()).active;
  const sheetOpen = () => ui.eval("!!document.querySelector('.sheet.downloads')");
  const download = async (page, name) => {
    const ids = new Set((await uiState()).downloads.map((d) => d.id));
    await command({ cmd: "navigate", input: `${page}/attachment?name=${encodeURIComponent(name)}` });
    return waitFor(`${name} downloaded`, async () => (await uiState()).downloads.find((d) => !ids.has(d.id) && d.state === "done"));
  };
  const closeSheet = async () => {
    if (await sheetOpen()) {
      await press(ui, "Escape");
      await waitFor("sheet closed", async () => !(await sheetOpen()));
    }
  };
  try {
    await command({ cmd: "new_tab" });
    await waitFor("a new tab", async () => (await uiState()).active !== before);
    // A PDF that is a program, from a site with two pages in the session history
    // (127.0.0.1).
    for (const [url, title] of [[`${origin}/two.html`, "Fixture Two"], [`${origin}/one.html`, "Fixture One"]]) {
      await command({ cmd: "navigate", input: url });
      await waitFor(title, async () => (await uiState()).url === url && (await activeTitle()) === title);
    }
    const disguised = await download(origin, "invoice.pdf.exe");
    if (disguised.warning !== "invoice.pdf.exe is a program named like a PDF document.") throw new Error(`warning: ${JSON.stringify(disguised)}`);
    await waitFor("the sheet opened", sheetOpen);
    const shown = await waitFor("the warning in the sheet", () => ui.eval(`document.querySelector('[data-download="${disguised.id}"] .download-warning')?.innerText ?? null`));
    if (shown !== disguised.warning) throw new Error(`the sheet says ${JSON.stringify(shown)}`);
    if (!readdirSync(downloads).includes(disguised.name)) throw new Error(`${disguised.name} is not in the download folder`);
    // Names read left to right, isolated from the text around them.
    const look = await ui.eval(`(() => { const s = getComputedStyle(document.querySelector('[data-download="${disguised.id}"] .name')); return s.direction + " " + s.unicodeBidi; })()`);
    if (look !== "ltr isolate") throw new Error(`the name is drawn with ${look}`);
    await closeSheet();

    // A right-to-left override would make the program read "invoiceexe.pdf": it is
    // replaced, on disk and in the list.
    const reordered = await download(origin, "invoice\u202Efdp.exe");
    if (reordered.name !== "invoice_fdp.exe") throw new Error(`saved as ${JSON.stringify(reordered.name)}`);
    if (!readdirSync(downloads).includes("invoice_fdp.exe")) throw new Error("invoice_fdp.exe is not in the download folder");
    await closeSheet();

    // A script from that well-known site is not marked; the same from a site new to the
    // session is.
    const known = await download(origin, "setup.sh");
    if (known.warning !== null) throw new Error(`a script from a known site: ${known.warning}`);
    if (await sheetOpen()) throw new Error("the sheet opened for a download without a warning");
    // The site is the page's, where the user clicked: one page of fresh.localhost.
    const freshSite = `http://fresh.localhost:${port}`;
    await command({ cmd: "navigate", input: `${freshSite}/one.html` });
    await waitFor("fresh page", async () => (await uiState()).url === `${freshSite}/one.html` && (await activeTitle()) === "Fixture One");
    const fresh = await download(freshSite, "setup.sh");
    if (fresh.warning !== "setup.sh is a program from fresh.localhost, a site you had not visited in this session and have no bookmark or saved password for.") {
      throw new Error(`warning: ${JSON.stringify(fresh)}`);
    }
    await waitFor("the sheet opened again", sheetOpen);
    // Every file is still there: the browser warns and never deletes.
    for (const d of [disguised, known, fresh]) {
      if (!readdirSync(downloads).includes(d.name)) throw new Error(`${d.name} is not in the download folder`);
    }
    await closeSheet();
  } finally {
    await closeSheet();
    if ((await uiState()).active !== before) await command({ cmd: "close_tab", id: null });
    await command({ cmd: "activate", id: before, focus: true });
  }
});

export const savePageMhtml = check("the page menu saves the page as one MHTML file in the download folder", async () => {
  // Page.captureSnapshot is experimental (navigation/saved_page.rs): a CEF bump that
  // drops it or changes its answer fails here.
  const url = `${origin}/menu.html`;
  const name = "Fixture Menu.mhtml";
  const before = (await uiState()).active;
  const old = new Set(readdirSync(downloads));
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("menu page shown", async () => {
    const st = await uiState();
    return st.active !== before && st.url === url && st.active;
  });
  const target = await waitFor("menu page target", async () => (await targets()).find((x) => x.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  try {
    await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
    await rightClick(page, { x: 300, y: 5 });
    await chooseItem(await openMenu("page"), "Save page");
  } finally {
    page.close();
  }
  await surfaceAway();
  const saved = await waitFor(`${name} saved`, async () => readdirSync(downloads).find((f) => !old.has(f) && f.startsWith("Fixture Menu")));
  if (saved !== name) throw new Error(`the page was saved as ${saved}, not ${name}`);
  await waitFor(`${name} listed`, async () => (await uiState()).downloads.some((d) => d.name === name && d.state === "done"));
  const text = readFileSync(join(downloads, name), "latin1");
  if (!text.includes("multipart/related") || !text.includes(`Snapshot-Content-Location: ${url}`) || !text.includes("Fixture Menu")) {
    throw new Error(`${name} is not an MHTML snapshot of ${url}: ${text.slice(0, 200)}`);
  }
  await command({ cmd: "close_tab", id: tab });
  await waitFor("menu page closed", async () => !(await uiState()).tabs.some((t) => t.id === tab));
});

export const pageKeepsSaveAndBookmarkChords = check("Ctrl+S saves the page and Ctrl+D bookmarks it and opens its card unless the page takes the key first", async () => {
  // Pressed in a tab, these chords reach the page first (keymap::PAGE_FIRST).
  const url = `${origin}/menu.html`;
  const name = "Fixture Menu.mhtml";
  const before = (await uiState()).active;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("menu page shown", async () => {
    const st = await uiState();
    return st.active !== before && st.url === url && st.active;
  });
  const target = await waitFor("menu page target", async () => (await targets()).find((x) => x.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  // A key event without a native key code is never handed back to the browser when
  // the page leaves it (DevTools marks it skip_if_unhandled), so it would not reach
  // `on_key_event` the way a real key does.
  const chord = async (key, code) => {
    for (const type of ["rawKeyDown", "keyUp"]) {
      await page.send("Input.dispatchKeyEvent", { type, key, code: `Key${key.toUpperCase()}`, windowsVirtualKeyCode: code, nativeVirtualKeyCode: code, modifiers: 2 });
    }
  };
  const bookmarked = async () => { const st = await uiState(); return st.tabs.find((t) => t.id === tab)?.bookmarked; };
  const copies = () => readdirSync(downloads).filter((f) => f.startsWith("Fixture Menu") && f.endsWith(".mhtml")).length;
  try {
    await waitFor("loaded", () => page.eval("document.readyState === 'complete'"));
    if (await bookmarked()) throw new Error("the fixture page starts bookmarked");
    const card = () => ui.eval(`(() => { const s = document.querySelector(".bookmark-sheet:not(.closing)"); return s ? s.querySelector("#bookmark-card-title")?.value ?? "" : null; })()`);
    await chord("d", 0x44);
    await waitFor("bookmarked by Ctrl+D", bookmarked);
    await waitFor("the bookmark card open", async () => (await card()) !== null);
    // Pressed again, it keeps the bookmark and the card; the card's Remove removes it.
    await chord("d", 0x44);
    await sleep(500);
    if (!(await bookmarked()) || (await card()) === null) throw new Error("a second Ctrl+D removed the bookmark or closed the card");
    await ui.eval(`document.querySelector("#bookmark-card-remove").click(), true`);
    await waitFor("bookmark removed by the card", async () => (await bookmarked()) === false);
    await waitFor("the bookmark card closed", async () => (await card()) === null);
    const saved = copies();
    const listed = async () => (await uiState()).downloads.filter((d) => d.name.startsWith("Fixture Menu")).length;
    const listedBefore = await listed();
    await chord("s", 0x53);
    await waitFor("saved by Ctrl+S", async () => copies() === saved + 1);
    await waitFor(`${name} listed`, async () => (await listed()) === listedBefore + 1);
    await page.eval("window.taken = 0; addEventListener('keydown', (e) => { if (e.ctrlKey && (e.key === 's' || e.key === 'd')) { e.preventDefault(); window.taken++; } })");
    await chord("s", 0x53);
    await chord("d", 0x44);
    await waitFor("the page took both keys", async () => (await page.eval("window.taken")) === 2);
    await sleep(1500);
    if (copies() !== saved + 1) throw new Error("Ctrl+S saved the page after the page took the key");
    if (await bookmarked()) throw new Error("Ctrl+D bookmarked the page after the page took the key");
  } finally {
    page.close();
  }
  await command({ cmd: "close_tab", id: tab });
  await waitFor("menu page closed", async () => !(await uiState()).tabs.some((t) => t.id === tab));
});
