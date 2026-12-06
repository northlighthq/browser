// File choosers: `<input type=file>` and the file system pickers ask the desktop portal
// on the test's own bus (lib/portal.mjs), never the desktop's.
//
// Order: anywhere. Each check opens /files.html in a tab of its own and closes it, and
// dismisses the notice it causes. "files chosen in the portal reach the page" starts
// the fake portal, which needs dbus-daemon and Python's GObject bindings; without them
// it is skipped, or fails when BROWSER_E2E_PORTAL=1 asks for it. "a file picked just
// before exit" runs right before the browser exits (shutdown.mjs then reads the profile).

import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { origin, privateToken } from "../lib/fixtures.mjs";
import { Session, Skipped, check, command, sleep, targets, uiState, waitFor } from "../lib/harness.mjs";
import { nativeKeyboard } from "../lib/keyboard.mjs";
import { answerWith, startFakePortal } from "../lib/portal.mjs";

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
  const close = async () => {
    s.close();
    const tab = (await uiState()).tabs.find((t) => t.url === page);
    if (tab) await command({ cmd: "close_tab", id: tab.id });
  };
  return { s, close };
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
  const { s, close } = await openFiles();
  try {
    const event = await choose(s, "one");
    if (event !== "one:cancel") throw new Error(`the page got ${event}`);
    const notice = await waitFor("notice", async () => (await uiState()).notice);
    if (!notice.includes("xdg-desktop-portal")) throw new Error(`the notice says: ${notice}`);
    // The file system pickers end as a cancel does, not in a hang.
    const picker = await s.eval(`showOpenFilePicker().then(() => "picked", (e) => e.name)`, true);
    if (picker !== "AbortError") throw new Error(`showOpenFilePicker ended with ${picker}`);
  } finally {
    await close();
    await command({ cmd: "dismiss_notice" });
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
      const notice = await waitFor("notice", async () => (await uiState()).notice);
      if (!notice.startsWith("The file chooser failed")) throw new Error(`for ${refused} the notice says ${notice}`);
      await command({ cmd: "dismiss_notice" });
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
    const opened = await s.eval(`showOpenFilePicker().then(async ([handle]) => {
      const file = await handle.getFile();
      return file.name + "=" + await file.text();
    }, (e) => "error " + e.name)`, true);
    if (opened !== "picked file ü.txt=picked content") throw new Error(`showOpenFilePicker ended with ${opened}`);

    // Saving: the suggested name reaches the portal, the page writes where it answered.
    answerWith(answers, { response: 0, uris: [uri(saved)] });
    const name = await s.eval(`showSaveFilePicker({ suggestedName: "report.txt" }).then(async (handle) => {
      const writable = await handle.createWritable();
      await writable.write("saved content");
      await writable.close();
      return handle.name;
    }, (e) => "error " + e.name)`, true);
    if (name !== "saved.txt") throw new Error(`showSaveFilePicker ended with ${name}`);
    if (readFileSync(saved, "utf8") !== "saved content") throw new Error("the page's file was not written where the portal said");
    const save = lastRequest();
    if (save.method !== "SaveFile" || save.options.current_name !== "report.txt") {
      throw new Error(`saving was asked as ${JSON.stringify(save)}`);
    }
  } finally {
    fake.stop();
    await close();
    await command({ cmd: "dismiss_notice" });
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
  const { s, close } = await openFiles();
  try {
    writeFileSync(picked, "picked content");
    answerWith(answers, { response: 0, uris: [`file://${picked.split("/").map(encodeURIComponent).join("/")}`] });
    const opened = await s.eval(`showOpenFilePicker().then(async ([handle]) => (await handle.getFile()).text(),
      (e) => "error " + e.name)`, true);
    if (opened !== "picked content") throw new Error(`showOpenFilePicker ended with ${opened}`);
  } finally {
    fake.stop();
    await close();
    rmSync(dir, { recursive: true, force: true });
  }
});
