// File choosers: `<input type=file>` and the file system pickers ask the desktop portal
// on the test's own bus (lib/portal.mjs), never the desktop's.
//
// Order: anywhere. Each check opens /files.html (or /upload.html) in a tab of its own
// and closes it, waiting until it is gone, and dismisses the notice it causes. The upload menu is the default;
// the checks of the system's chooser set it and put the menu back, except "a file
// picked just before exit". "the upload menu offers this session's last downloads"
// downloads files of its own. "files chosen in the portal reach the page" starts
// the fake portal, which needs dbus-daemon and Python's GObject bindings; without them
// it is skipped, or fails when BROWSER_E2E_PORTAL=1 asks for it; so are "leaving a page
// or closing its tab withdraws its open file chooser" and "the settings'
// file and folder choosers", which needs sync off and leaves it off. "a file picked just
// before exit" runs right before the browser exits (shutdown.mjs then reads the profile).

import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { certProblem, origin, privateToken, secure, uploadHost, uploadLog } from "../lib/fixtures.mjs";
import { Session, Skipped, check, command, display, downloads, findProgram, sleep, surf, targets, ui, uiState, waitFor, noticeMatching, dismissNotices } from "../lib/harness.mjs";
import { openSettingsPage } from "../lib/settings.mjs";
import { leftClick, press } from "../lib/input.mjs";
import { nativeClickWindow, nativeKeyboard } from "../lib/keyboard.mjs";
import { answerWith, startFakePortal } from "../lib/portal.mjs";
import { drawnMenu } from "../lib/surface.mjs";

/**
 * Opens the fixture page in a new tab, private with `privateTab`; returns its session
 * and a function closing it.
 */
async function openFiles(privateTab = false) {
  // `origin` is known once the fixtures run, not when this module loads; a page of its
  // own keeps a private tab's target apart from another tab's.
  const page = `${origin}/${privateTab ? "files-private" : "files"}.html`;
  if (privateTab) {
    await command({ cmd: "new_private_tab" });
    await waitFor("private tab", async () => {
      const state = await uiState();
      return state.tabs.find((t) => t.id === state.active)?.session.kind === "private";
    });
    await command({ cmd: "navigate", input: page });
  } else {
    await command({ cmd: "open_tab", url: page });
  }
  const target = await waitFor("files page", async () => (await targets()).find((t) => t.url === page));
  const s = new Session(target.webSocketDebuggerUrl);
  await waitFor("page script", () => s.eval("Array.isArray(window.events)"));
  return { s, close: () => closePage(s, page) };
}

/**
 * Closes the tab showing `page` and waits until the UI state no longer lists it: the
 * next check counts the tabs, and a closing tab still counted makes it skip opening
 * one it needs.
 */
async function closePage(s, page) {
  s.close();
  const tab = (await uiState()).tabs.find((t) => t.url === page);
  if (!tab) return;
  await command({ cmd: "close_tab", id: tab.id });
  await waitFor(`${page} closed`, async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
}

let activations = 0;

/**
 * Gives the page of `s` a user activation that the browser process already holds, for
 * the file system picker asked next. Chromium checks the activation in the browser
 * (`FileSystemAccessManagerImpl::ChooseEntries`), which learns of it from the frame's
 * own channel (`LocalFrameHost.UpdateUserActivationState`), while the picker's request
 * comes on a pipe of its own: on a loaded machine the request was handled first and
 * refused ("User activation required."). A title set in the same gesture follows the
 * activation on the frame's channel (`LocalFrameHost.UpdateTitle`), so once the browser
 * shows it, it holds the activation (for 5 s, Chromium's activation lifespan).
 */
async function activate(s) {
  const title = `Fixture Files ${++activations}`;
  await s.eval(`document.title = ${JSON.stringify(title)}; true`, true);
  await waitFor("the activation known to the browser", async () => (await uiState()).tabs.some((t) => t.title === title));
}

/** Clicks input `id` with a user gesture and returns the event it reports. */
async function choose(s, id) {
  const before = await s.eval("window.events.length");
  await s.eval(`document.getElementById(${JSON.stringify(id)}).click(); true`, true);
  return waitFor(`${id} answered`, async () => {
    const events = await s.eval("window.events");
    return events.length > before && events[events.length - 1];
  });
}

export const noPortalNotice = check("a file chooser without a portal is cancelled and the UI says what is missing", async () => {
  await useChooser("system");
  const { s, close } = await openFiles();
  try {
    const event = await choose(s, "one");
    if (event !== "one:cancel") throw new Error(`the page got ${event}`);
    await waitFor("notice", () => noticeMatching("xdg-desktop-portal"));
    // The file system pickers end as a cancel does, not in a hang.
    await activate(s);
    const picker = await s.eval(`showOpenFilePicker().then(() => "picked", (e) => e.name)`, true);
    if (picker !== "AbortError") throw new Error(`showOpenFilePicker ended with ${picker}`);
  } finally {
    await close();
    await dismissNotices({ topic: "files" });
    await useChooser("menu");
  }
});

export const portalChooses = check("files chosen in the portal reach the page; refused answers, filters and names are checked", async () => {
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-files-"));
  const answers = join(dir, "answer.json");
  let fake;
  try {
    fake = await startFakePortal(answers);
  } catch (e) {
    rmSync(dir, { recursive: true, force: true });
    if (process.env.BROWSER_E2E_PORTAL) throw new Error(`BROWSER_E2E_PORTAL asks for the fake portal: ${e.message}`);
    throw new Skipped(`${e.message}; BROWSER_E2E_PORTAL=1 makes this a failure`);
  }
  const files = join(dir, "chosen");
  const picked = join(files, "picked file ü.txt");
  const second = join(files, "second.txt");
  const saved = join(dir, "saved.txt");
  // As GLib writes file URIs: every byte outside the unreserved set percent-encoded.
  const uri = (path) => `file://${path.split("/").map(encodeURIComponent).join("/")}`;
  await useChooser("system");
  const { s, close } = await openFiles();
  const lastRequest = () => fake.requests[fake.requests.length - 1];
  try {
    mkdirSync(files);
    writeFileSync(picked, "picked content");
    writeFileSync(second, "second content");

    // Cancelled in the portal: the page hears a cancel.
    answerWith(answers, null);
    let event = await choose(s, "one");
    if (event !== "one:cancel") throw new Error(`after a cancel the page got ${event}`);

    // One file, with the page's filters passed on and the name decoded.
    answerWith(answers, { response: 0, uris: [uri(picked)] });
    event = await choose(s, "one");
    if (event !== "one:change:picked file ü.txt=picked content") throw new Error(`one file: the page got ${event}`);
    const one = lastRequest();
    const patterns = JSON.stringify(one.options.filters);
    if (one.method !== "OpenFile" || one.options.multiple || one.options.directory) {
      throw new Error(`one file was asked as ${JSON.stringify(one)}`);
    }
    for (const pattern of ['[0,"*.[tT][xX][tT]"]', '[1,"image/png"]', '[0,"*"]']) {
      if (!patterns.includes(pattern)) throw new Error(`the filters lack ${pattern}: ${patterns}`);
    }
    // Placed above the browser's window: on Xvfb the browser draws through X11 and names
    // the window by its id (on Wayland it cannot name it and sends nothing).
    if (display && !/^x11:[1-9a-f][0-9a-f]*$/.test(one.parent_window)) {
      throw new Error(`the chooser names the parent window ${JSON.stringify(one.parent_window)}`);
    }

    // Several files.
    answerWith(answers, { response: 0, uris: [uri(picked), uri(second)] });
    event = await choose(s, "many");
    if (event !== "many:change:picked file ü.txt=picked content|second.txt=second content") {
      throw new Error(`several files: the page got ${event}`);
    }
    if (lastRequest().options.multiple !== true) throw new Error("several files were asked without multiple");

    // A folder. Chromium then asks whether to upload its files, in a dialog of its own
    // that only the real keyboard reaches (focus is on Cancel; Tab moves to Upload).
    answerWith(answers, { response: 0, uris: [uri(files)] });
    const asked = fake.requests.length;
    const keyboard = nativeKeyboard();
    const folderEvent = choose(s, "folder");
    await waitFor("folder asked", () => fake.requests.length > asked);
    // The dialog is Chromium's own view, which DevTools cannot see: give it time to show.
    await sleep(2000);
    keyboard.press("Tab");
    keyboard.press("Return");
    event = await folderEvent;
    // Keys pressed before the dialog showed would have reached the page instead.
    if (fake.requests.length !== asked + 1) throw new Error("the keys meant for Chromium's upload dialog reached the page");
    const listed = event.split(":").slice(2).join(":").split("|").sort().join("|");
    if (!event.startsWith("folder:change:") || listed !== "picked file ü.txt=picked content|second.txt=second content") {
      throw new Error(`a folder: the page got ${event}`);
    }
    if (lastRequest().options.directory !== true) throw new Error("a folder was asked without directory");

    // Answers the browser refuses: the page gets nothing and the UI says why.
    for (const refused of [`http://127.0.0.1/${encodeURIComponent(picked)}`, `${uri(files)}/../chosen/second.txt`, `${uri(picked)}%00`]) {
      answerWith(answers, { response: 0, uris: [refused] });
      event = await choose(s, "other");
      if (event !== "other:cancel") throw new Error(`for ${refused} the page got ${event}`);
      const notice = await waitFor(`the notice for ${refused}`, () => noticeMatching(/^The file chooser failed/));
      await command({ cmd: "dismiss_notice", id: notice.id });
    }

    // A private tab's folder stays in its session: Chromium remembers the last folder
    // per profile, and a private session's profile lives in memory only. The folder is
    // named after the private token, which "nothing a private tab saw was written to the
    // profile" (shutdown.mjs) looks for on disk.
    const elsewhere = join(dir, `elsewhere-${privateToken}`);
    mkdirSync(elsewhere);
    writeFileSync(join(elsewhere, "private.txt"), "private content");
    const priv = await openFiles(true);
    try {
      answerWith(answers, { response: 0, uris: [uri(join(elsewhere, "private.txt"))] });
      event = await choose(priv.s, "other");
      if (event !== "other:change:private.txt=private content") throw new Error(`in a private tab the page got ${event}`);
    } finally {
      await priv.close();
    }
    answerWith(answers, null);
    await choose(s, "other");
    if (lastRequest().options.current_folder === elsewhere) throw new Error("a normal tab's chooser starts in a private tab's folder");

    // The file system picker for opening.
    answerWith(answers, { response: 0, uris: [uri(picked)] });
    await activate(s);
    const opened = await s.eval(`showOpenFilePicker().then(async ([handle]) => {
      const file = await handle.getFile();
      return file.name + "=" + await file.text();
    }, (e) => "error " + e.name + " (" + e.message + ")")`, true);
    if (opened !== "picked file ü.txt=picked content") throw new Error(`showOpenFilePicker ended with ${opened}`);

    // Saving: the suggested name reaches the portal, the page writes where it answered.
    answerWith(answers, { response: 0, uris: [uri(saved)] });
    await activate(s);
    const name = await s.eval(`showSaveFilePicker({ suggestedName: "report.txt" }).then(async (handle) => {
      const writable = await handle.createWritable();
      await writable.write("saved content");
      await writable.close();
      return handle.name;
    }, (e) => "error " + e.name + " (" + e.message + ")")`, true);
    if (name !== "saved.txt") throw new Error(`showSaveFilePicker ended with ${name}`);
    if (readFileSync(saved, "utf8") !== "saved content") throw new Error("the page's file was not written where the portal said");
    const save = lastRequest();
    if (save.method !== "SaveFile" || save.options.current_name !== "report.txt") {
      throw new Error(`saving was asked as ${JSON.stringify(save)}`);
    }

    // With the upload menu, "From your computer…" asks the portal as the system's
    // chooser does; saving still asks the portal at once.
    await useChooser("menu");
    answerWith(answers, { response: 0, uris: [uri(picked)] });
    const requested = fake.requests.length;
    const before = await s.eval("window.events.length");
    await s.eval(`(() => { const e = document.getElementById("one"); e.focus(); e.click(); return true; })()`, true);
    await waitFor("upload menu", () => drawnMenu(UPLOAD_MENU));
    if (fake.requests.length !== requested) throw new Error("the portal was asked before the menu's item was chosen");
    await sleep(450);
    await clickUpload('[data-upload="computer"]');
    event = await pageEvent(s, before);
    if (event !== "one:change:picked file ü.txt=picked content") throw new Error(`From your computer: the page got ${event}`);
    if (lastRequest().method !== "OpenFile" || !JSON.stringify(lastRequest().options.filters).includes('[0,"*.[tT][xX][tT]"]')) {
      throw new Error(`From your computer asked ${JSON.stringify(lastRequest())}`);
    }
  } finally {
    fake.stop();
    await close();
    await dismissNotices({ topic: "files" });
    rmSync(dir, { recursive: true, force: true });
    await useChooser("menu");
  }
});

export const portalWithdrawn = check("leaving a page or closing its tab withdraws its open file chooser; a same-page navigation keeps it", async () => {
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-files-"));
  const answers = join(dir, "answer.json");
  let fake;
  try {
    fake = await startFakePortal(answers);
  } catch (e) {
    rmSync(dir, { recursive: true, force: true });
    if (process.env.BROWSER_E2E_PORTAL) throw new Error(`BROWSER_E2E_PORTAL asks for the fake portal: ${e.message}`);
    throw new Skipped(`${e.message}; BROWSER_E2E_PORTAL=1 makes this a failure`);
  }
  // The fake portal holds every request, as a chooser the user leaves open, and says
  // when its caller (the browser's helper) leaves the bus, which closes a real dialog.
  answerWith(answers, { hold: true });
  const heldOpen = async (s) => {
    const asked = fake.requests.length;
    await s.eval(`document.getElementById("one").click(); true`, true);
    const request = await waitFor("the chooser held open", () => fake.requests.slice(asked).find((r) => r.method === "OpenFile"));
    return request.sender;
  };
  const left = (sender) => fake.requests.some((r) => r.gone === sender);
  await useChooser("system");
  let page = null;
  let tab = null;
  try {
    page = await openFiles();
    tab = (await uiState()).active;
    let sender = await heldOpen(page.s);
    // A same-document navigation is the same page: its chooser stays.
    await page.s.eval(`location.hash = "kept"; true`);
    await sleep(1500);
    if (left(sender)) throw new Error("a same-page navigation withdrew the chooser");
    // Another document: the chooser it asked for is withdrawn.
    await command({ cmd: "navigate", input: `${origin}/one.html` });
    await waitFor("the chooser withdrawn after the page left", () => left(sender));
    page.s.close();
    await command({ cmd: "close_tab", id: tab });
    tab = null;
    // A closed tab: withdrawn too.
    page = await openFiles();
    sender = await heldOpen(page.s);
    await page.close();
    page = null;
    await waitFor("the chooser withdrawn after its tab closed", () => left(sender));
    // Withdrawn on purpose: no failure to report.
    await sleep(500);
    const notice = await noticeMatching({ topic: "files" });
    if (notice) throw new Error(`a withdrawn chooser left the notice ${JSON.stringify(notice.text)}`);
  } finally {
    fake.stop();
    if (page) await page.close();
    if (tab !== null && (await uiState()).tabs.some((t) => t.id === tab)) await command({ cmd: "close_tab", id: tab });
    await dismissNotices({ topic: "files" });
    rmSync(dir, { recursive: true, force: true });
    await useChooser("menu");
  }
});

/** Shows settings page `page` and waits for `selector` in it. */
async function showPage(page, selector) {
  await command({ cmd: "set_settings_open", open: true });
  await openSettingsPage(page);
  await waitFor(`${selector} on ${page}`, () => ui.eval(`!!document.querySelector(${JSON.stringify(selector)})`));
}

export const settingsChoosers = check("the settings' file and folder choosers ask the portal and take its answer", async () => {
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-files-"));
  const answers = join(dir, "answer.json");
  let fake;
  try {
    fake = await startFakePortal(answers);
  } catch (e) {
    rmSync(dir, { recursive: true, force: true });
    if (process.env.BROWSER_E2E_PORTAL) throw new Error(`BROWSER_E2E_PORTAL asks for the fake portal: ${e.message}`);
    throw new Skipped(`${e.message}; BROWSER_E2E_PORTAL=1 makes this a failure`);
  }
  const uri = (path) => `file://${path.split("/").map(encodeURIComponent).join("/")}`;
  /** Clicks `selector` on the UI page and returns the portal's request it caused. */
  const ask = async (selector) => {
    const asked = fake.requests.length;
    await ui.eval(`document.querySelector(${JSON.stringify(selector)}).click(), true`);
    return waitFor(`the portal asked by ${selector}`, () => fake.requests.length > asked && fake.requests[fake.requests.length - 1]);
  };
  try {
    // Import a backup: the file reaches the import, named in the settings.
    const backup = join(dir, "chosen.backup");
    writeFileSync(backup, "not a backup");
    await showPage("backups", "#backup-choose");
    answerWith(answers, { response: 0, uris: [uri(backup)] });
    const request = await ask("#backup-choose");
    if (request.method !== "OpenFile" || request.title !== "Import a backup" || request.options.directory) {
      throw new Error(`the backup was asked as ${JSON.stringify(request)}`);
    }
    if (!JSON.stringify(request.options.filters).includes('[0,"*.[bB][aA][cC][kK][uU][pP]"]')) {
      throw new Error(`the backup's filters: ${JSON.stringify(request.options.filters)}`);
    }
    const chosen = await waitFor("the backup chosen", async () => (await uiState()).backups?.chosen);
    if (chosen !== "chosen.backup") throw new Error(`the settings show ${chosen}`);
    await command({ cmd: "backups", action: { do: "cancel" } });
    await waitFor("the choice dropped", async () => !(await uiState()).backups?.chosen);

    // Install a plugin: the package is read (and refused, being none).
    const pkg = join(dir, "chosen.nlplugin");
    writeFileSync(pkg, "not a package");
    await showPage("add-plugins", "#plugin-choose");
    answerWith(answers, { response: 0, uris: [uri(pkg)] });
    const install = await ask("#plugin-choose");
    if (install.method !== "OpenFile" || install.title !== "Install a plugin") throw new Error(`the package was asked as ${JSON.stringify(install)}`);
    // Plugins' own notices are listed in their category.
    await waitFor("the package refused", () =>
      ui.eval(`[...document.querySelectorAll(".plugin-notice")].some((p) => p.textContent.startsWith("The package cannot be installed"))`),
    );

    // Sync through a folder: asked as a folder, connected, then left.
    const folder = join(dir, "sync folder");
    mkdirSync(folder);
    await showPage("sync", "#sync-choose-folder");
    answerWith(answers, { response: 0, uris: [uri(folder)] });
    const sync = await ask("#sync-choose-folder");
    if (sync.method !== "OpenFile" || sync.options.directory !== true) throw new Error(`the folder was asked as ${JSON.stringify(sync)}`);
    await waitFor("the folder connected", async () => (await uiState()).sync?.phase === "new");
    await command({ cmd: "sync", action: { do: "cancel" } });
    await waitFor("sync left off", async () => (await uiState()).sync?.phase === "off");
  } finally {
    fake.stop();
    await command({ cmd: "set_settings_open", open: false });
    rmSync(dir, { recursive: true, force: true });
  }
});

export const pickedBeforeExit = check("a file picked just before exit reaches the page, and its site is left for the exit to forget", async () => {
  // Chromium keeps the site of a file system pick in memory and writes it to its
  // Preferences again when the site's last tab closes and while the profile shuts down,
  // after the browser emptied that record; "Chromium's preferences name no visited site
  // after exit" (shutdown.mjs) checks that none of it is left on disk.
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-files-"));
  const answers = join(dir, "answer.json");
  let fake;
  try {
    fake = await startFakePortal(answers);
  } catch (e) {
    rmSync(dir, { recursive: true, force: true });
    if (process.env.BROWSER_E2E_PORTAL) throw new Error(`BROWSER_E2E_PORTAL asks for the fake portal: ${e.message}`);
    throw new Skipped(`${e.message}; BROWSER_E2E_PORTAL=1 makes this a failure`);
  }
  const picked = join(dir, "picked.txt");
  // Left set: the browser exits after this check.
  await useChooser("system");
  const { s, close } = await openFiles();
  try {
    writeFileSync(picked, "picked content");
    answerWith(answers, { response: 0, uris: [`file://${picked.split("/").map(encodeURIComponent).join("/")}`] });
    await activate(s);
    const opened = await s.eval(`showOpenFilePicker().then(async ([handle]) => (await handle.getFile()).text(),
      (e) => "error " + e.name + " (" + e.message + ")")`, true);
    if (opened !== "picked content") throw new Error(`showOpenFilePicker ended with ${opened}`);
  } finally {
    fake.stop();
    await close();
    rmSync(dir, { recursive: true, force: true });
  }
});

// The upload menu (shell/upload_menu.rs): what a page's request for files shows by
// default. The checks above set the system's chooser and put the menu back.

export const UPLOAD_MENU = ".upload-layer .upload-menu.placed:not(.closing)";

/** Sets what a page's request for files shows: "menu" or "system". */
async function useChooser(chooser) {
  await command({ cmd: "set_file_chooser", chooser });
  await waitFor(`file chooser ${chooser}`, async () => (await uiState()).settings.fileChooser === chooser);
}

/** Opens the upload fixture in a new tab (private with `privateTab`). */
export async function openUpload(privateTab = false) {
  const page = `${origin}/${privateTab ? "upload-private" : "upload"}.html`;
  if (privateTab) {
    await command({ cmd: "new_private_tab" });
    await waitFor("private tab", async () => {
      const state = await uiState();
      return state.tabs.find((t) => t.id === state.active)?.session.kind === "private";
    });
    await command({ cmd: "navigate", input: page });
  } else {
    await command({ cmd: "open_tab", url: page });
  }
  const target = await waitFor("upload page", async () => (await targets()).find((t) => t.url === page));
  const s = new Session(target.webSocketDebuggerUrl);
  await waitFor("page script", () => s.eval("Array.isArray(window.events)"));
  return { s, close: () => closePage(s, page) };
}

/**
 * Focuses input `id` and clicks it with a user gesture, as a click on it does; returns
 * the menu as drawn, in window coordinates, once it took choices (`uploads::ARMING_MS`),
 * and the number of events before.
 */
export async function askFiles(s, id) {
  const before = await s.eval("window.events.length");
  await s.eval(`(() => { const e = document.getElementById(${JSON.stringify(id)}); e.focus(); e.click(); return true; })()`, true);
  const drawn = await waitFor(`upload menu for ${id}`, () => drawnMenu(UPLOAD_MENU));
  await sleep(450);
  return { drawn, before };
}

/** The page's next event after `before`. */
export const pageEvent = (s, before) =>
  waitFor("the page's answer", async () => {
    const events = await s.eval("window.events");
    return events.length > before && events[events.length - 1];
  });

/** The open menu's contents as the browser sent them (read on the UI page). */
export const uploadMenuSent = () => ui.eval("globalThis.uploadMenu ?? null");

/** Clicks the item of the drawn menu matching `selector`, with mouse input. */
export async function clickUpload(selector) {
  const at = await surf.call((selector) => {
    const e = document.querySelector(selector);
    if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  }, `${UPLOAD_MENU} ${selector}`);
  if (!at) throw new Error(`no ${selector} in the upload menu`);
  await leftClick(surf, at);
}

/** Types `text` into the menu's link field and presses Enter. */
async function fetchLink(text) {
  await waitFor("link field", () => surf.eval(`!!document.querySelector(".upload-link-field:not(:disabled)")`));
  await surf.eval(`(() => { const f = document.querySelector(".upload-link-field"); f.value = ""; f.focus(); return true; })()`);
  await surf.send("Input.insertText", { text });
  for (const type of ["keyDown", "keyUp"]) {
    await surf.send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: type === "keyDown" ? "\r" : undefined });
  }
}

/** The menu closed and the surface is put away. */
export const uploadMenuGone = () => waitFor("upload menu closed", async () => (await uploadMenuSent()) === null && !(await drawnMenu(UPLOAD_MENU)));

export const uploadMenuAnchored = check("a page's request for files shows the upload menu below the element that asked; Escape, a tab switch and a click elsewhere cancel it", async () => {
  if ((await uiState()).settings.fileChooser !== "menu") throw new Error("the upload menu is not the default");
  const { s, close } = await openUpload();
  try {
    const top = await askFiles(s, "top");
    const items = await surf.eval(`[...document.querySelectorAll("${UPLOAD_MENU} [role=menuitem]")].map((e) => e.textContent.trim())`);
    if (items[0] !== "From your computer…" || items[1] !== "From a link…") throw new Error(`the menu offers ${JSON.stringify(items)}`);
    const sent = await uploadMenuSent();
    if (JSON.stringify([...sent.body.accept].sort()) !== '[".txt","image/png"]' || sent.body.multiple) throw new Error(`the menu was sent ${JSON.stringify(sent.body)}`);
    if (sent.body.remote !== null) throw new Error("remote storage is offered without a connection");
    // The keyboard is in the menu, on its first item; Down moves on.
    const focused = () => surf.eval(`document.activeElement?.dataset?.upload ?? null`);
    await waitFor("first item focused", async () => (await focused()) === "computer");
    await press(surf, "ArrowDown");
    if ((await focused()) !== "link") throw new Error("Down did not move to the next item");
    // Escape: the page hears a cancel, and the keyboard goes back to it.
    await press(surf, "Escape");
    if ((await pageEvent(s, top.before)) !== "top:cancel") throw new Error("Escape did not cancel the request");
    await uploadMenuGone();

    // Below the other input: the menu moves with the element that asked.
    const low = await askFiles(s, "low");
    const shift = await s.eval(`document.getElementById("low").getBoundingClientRect().top - document.getElementById("top").getBoundingClientRect().top`);
    const moved = low.drawn.top - top.drawn.top;
    if (Math.abs(moved - shift) > 2 || Math.abs(low.drawn.left - top.drawn.left) > 2) {
      throw new Error(`the inputs are ${shift} px apart, the menus ${moved} px (left ${top.drawn.left} and ${low.drawn.left})`);
    }
    const input = await s.eval(`(() => { const r = document.getElementById("low").getBoundingClientRect(); return [r.top, r.bottom]; })()`);
    if (low.drawn.top <= top.drawn.top + (input[1] - input[0])) throw new Error("the menu covers the input it hangs from");
    // A tab switch cancels it.
    const pageTab = (await uiState()).active;
    await command({ cmd: "open_tab", url: `${origin}/two.html` });
    if ((await pageEvent(s, low.before)) !== "low:cancel") throw new Error("a tab switch did not cancel the request");
    await uploadMenuGone();
    const other = (await uiState()).active;
    await command({ cmd: "activate", id: pageTab, focus: true });
    await command({ cmd: "close_tab", id: other });
    await waitFor("page tab active", async () => (await uiState()).active === pageTab);

    // A click on the page (the real mouse: only it moves the focus) cancels it, and the
    // input asks again afterwards.
    if (display && findProgram("xdotool")) {
      const again = await askFiles(s, "top");
      await nativeClickWindow({ x: again.drawn.right + 200, y: again.drawn.bottom + 120 });
      if ((await pageEvent(s, again.before)) !== "top:cancel") throw new Error("a click on the page did not cancel the request");
      await uploadMenuGone();
    }
    const last = await askFiles(s, "top");
    await press(surf, "Escape");
    if ((await pageEvent(s, last.before)) !== "top:cancel") throw new Error("the input did not ask again");
    await uploadMenuGone();
  } finally {
    await close();
  }
});

export const uploadMenuLink = check("From a link hands the page the file under the server's name and type, without cookies; http, the local network, redirects out of them, large files and other types are refused", async () => {
  if (!secure) throw new Skipped(certProblem);
  const { s, close } = await openUpload();
  try {
    // A cookie for the link's host, set by a page of it.
    await command({ cmd: "open_tab", url: `https://${uploadHost}/upload/set-cookie` });
    await waitFor("cookie page", async () => (await targets()).some((t) => t.url === `https://${uploadHost}/upload/set-cookie`));
    await command({ cmd: "close_tab", id: (await uiState()).active });
    const tab = (await uiState()).tabs.find((t) => t.url === `${origin}/upload.html`);
    await command({ cmd: "activate", id: tab.id, focus: true });

    const { before } = await askFiles(s, "top");
    await clickUpload('[data-upload="link"]');
    const failure = async (link, words) => {
      await fetchLink(link);
      // The previous link's refusal stays in the last message until this one is
      // judged, so wait for a refusal with these words rather than the first one seen.
      let last = null;
      const state = await waitFor(`refusal of ${link}`, async () => {
        const m = await uploadMenuSent();
        last = m?.body.link ?? null;
        return last?.state === "failed" && last.error.includes(words) ? last : null;
      }).catch(() => {
        throw new Error(`${link}: "${last?.error}" lacks "${words}"`);
      });
      const shown = await surf.eval(`document.querySelector(".upload-error")?.textContent ?? ""`);
      if (shown !== state.error) throw new Error(`the menu shows "${shown}" for "${state.error}"`);
      // The address never comes back to the page or the UI.
      if (JSON.stringify(await uploadMenuSent()).includes("/upload/")) throw new Error("the menu was sent the link's path");
    };
    await failure(`http://${uploadHost}/upload/report`, "Only https");
    await failure(`https://127.0.0.1:${new URL(secure).port}/upload/report`, "local network");
    await failure(`https://${uploadHost}/upload/to-http`, "Only https");
    await failure(`https://${uploadHost}/upload/to-local`, "local network");
    await failure(`https://${uploadHost}/upload/huge`, "larger than");
    await failure(`https://${uploadHost}/upload/archive`, "accepts only");
    await failure(`https://${uploadHost}/upload/missing`, "error 404");
    if ((await s.eval("window.events.length")) !== before) throw new Error("a refused link gave the page an answer");

    // Through a redirect, with the server's name.
    uploadLog.length = 0;
    await fetchLink(`https://${uploadHost}/upload/redirect`);
    const event = await pageEvent(s, before);
    if (event !== "top:change:linked report.txt(text/plain)=linked content") throw new Error(`the page got ${event}`);
    await uploadMenuGone();
    const asked = uploadLog.map((r) => r.what).join(",");
    if (asked !== "redirect,report") throw new Error(`the menu asked for ${asked}`);
    for (const request of uploadLog) {
      for (const header of ["cookie", "referer", "authorization"]) {
        if (request.headers[header]) throw new Error(`the request for ${request.what} sent ${header}: ${request.headers[header]}`);
      }
    }

    // Without a name, the type the page accepts gives the extension.
    const second = await askFiles(s, "top");
    await clickUpload('[data-upload="link"]');
    await fetchLink(`https://${uploadHost}/upload/photo`);
    const photo = await pageEvent(s, second.before);
    if (photo !== "top:change:photo.png(image/png)=png bytes") throw new Error(`the page got ${photo}`);
    await uploadMenuGone();
  } finally {
    await close();
  }
});

export const uploadMenuRecent = check("the upload menu offers this session's last downloads that still exist and that the page accepts; private tabs see only their own", async () => {
  const download = async (name) => {
    await command({ cmd: "navigate", input: `${origin}/attachment?name=${encodeURIComponent(name)}` });
    await waitFor(`${name} downloaded`, async () => (await uiState()).downloads.some((d) => d.name === name && d.state === "done"));
  };
  const { s, close } = await openUpload();
  // The downloads start from a tab of their own, of the session they belong to.
  await command({ cmd: "open_tab", url: `${origin}/two.html` });
  for (const name of ["upload-notes.txt", "upload-archive.zip", "upload-gone.txt"]) await download(name);
  rmSync(join(downloads, "upload-gone.txt"));
  await command({ cmd: "close_tab", id: (await uiState()).active });
  const tab = (await uiState()).tabs.find((t) => t.url === `${origin}/upload.html`);
  await command({ cmd: "activate", id: tab.id, focus: true });
  let priv;
  try {
    const { before } = await askFiles(s, "top");
    const recent = await waitFor("recent downloads", async () => (await uploadMenuSent())?.body.recent ?? null);
    if (!recent.includes("upload-notes.txt")) throw new Error(`the menu offers ${JSON.stringify(recent)}`);
    for (const left of ["upload-archive.zip", "upload-gone.txt"]) {
      if (recent.includes(left)) throw new Error(`the menu offers ${left}: ${JSON.stringify(recent)}`);
    }
    if (recent.length > 4) throw new Error(`the menu offers ${recent.length} downloads`);
    const row = recent.indexOf("upload-notes.txt");
    await clickUpload(`[data-upload="recent"]:nth-of-type(${row + 1})`);
    const event = await pageEvent(s, before);
    if (event !== "top:change:upload-notes.txt(text/plain)=#!/bin/sh\necho downloaded\n") throw new Error(`the page got ${JSON.stringify(event)}`);
    await uploadMenuGone();

    // A private tab: none of the normal downloads, then only its own.
    priv = await openUpload(true);
    let menu = await askFiles(priv.s, "low");
    let offered = await waitFor("private recent downloads", async () => (await uploadMenuSent())?.body.recent ?? null);
    if (offered.length !== 0) throw new Error(`a private tab is offered ${JSON.stringify(offered)}`);
    if (await surf.eval(`!!document.querySelector("${UPLOAD_MENU} [data-upload=recent]")`)) throw new Error("an empty list is drawn");
    await press(surf, "Escape");
    await pageEvent(priv.s, menu.before);
    await uploadMenuGone();
    const privateTab = (await uiState()).active;
    await command({ cmd: "navigate", input: `${origin}/attachment?name=upload-private.txt` });
    await waitFor("private download", async () => (await uiState()).downloads.some((d) => d.name === "upload-private.txt" && d.state === "done"));
    await command({ cmd: "navigate", input: `${origin}/upload-private.html` });
    const reloaded = await waitFor("private upload page", async () => (await targets()).find((t) => t.url === `${origin}/upload-private.html`));
    priv.s.close();
    priv.s = new Session(reloaded.webSocketDebuggerUrl);
    await waitFor("page script", () => priv.s.eval("Array.isArray(window.events)"));
    menu = await askFiles(priv.s, "low");
    offered = await waitFor("private recent downloads", async () => (await uploadMenuSent())?.body.recent ?? null);
    if (JSON.stringify(offered) !== '["upload-private.txt"]') throw new Error(`the private tab is offered ${JSON.stringify(offered)}`);
    await press(surf, "Escape");
    await pageEvent(priv.s, menu.before);
    await uploadMenuGone();
    await command({ cmd: "close_tab", id: privateTab });
    priv = null;
    // And the normal tab is not offered the private download.
    await command({ cmd: "activate", id: tab.id, focus: true });
    const normal = await askFiles(s, "low");
    offered = await waitFor("recent downloads", async () => (await uploadMenuSent())?.body.recent ?? null);
    if (offered.includes("upload-private.txt")) throw new Error("a normal tab is offered a private tab's download");
    await press(surf, "Escape");
    await pageEvent(s, normal.before);
    await uploadMenuGone();
  } finally {
    if (priv) await priv.close();
    await close();
  }
});
