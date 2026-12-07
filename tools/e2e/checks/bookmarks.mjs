// Bookmarks in the sidebar (ADR 0068): folders, filing a tab by dragging it, moving
// bookmarks between folders by dragging, folding a folder, smart folders and opening a
// folder as a tab group; importing and exporting a bookmark file through the system's
// file chooser (the fake portal; skipped without it unless BROWSER_E2E_PORTAL is set).
//
// Order: runs after the group checks, which leave no group; it opens a tab of its own,
// and removes every bookmark and folder it made, closes the group it opened and that
// tab, so the bookmarks are as it found them.

import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { waitFor, check, ui, uiState, command, atRest, stderr, noticeMatching, dismissNotices, Skipped } from "../lib/harness.mjs";
import { answerWith, startFakePortal } from "../lib/portal.mjs";
import { nativeDrag } from "../lib/input.mjs";
import { rectOf } from "../lib/sidebar.mjs";

/** The sidebar's bookmark rows as the UI page shows them: url or folder id, depth, open. */
const tree = () => ui.eval(`JSON.stringify([...document.querySelectorAll(".bookmarks .bm-row")].map((e) => ({
  url: e.dataset.url ?? null, folder: e.dataset.folder ?? null, depth: +e.dataset.depth,
  title: e.querySelector(".bm-title")?.textContent ?? "", open: e.getAttribute("aria-expanded"),
  inside: e.closest(".bm-children")?.closest(".bm-folder")?.querySelector(":scope > .bm-row")?.dataset.folder ?? null,
  height: e.getBoundingClientRect().height,
})))`).then(JSON.parse);

const folderNamed = async (name) => (await tree()).find((r) => r.folder && r.title === name);

export const bookmarkFolders = check("bookmark folders take dragged tabs and bookmarks, fold, match by site, take a colour and an icon in their card and open as a group", async () => {
  const before = await uiState();
  const url = `${origin}/one.html?bookmark-folders`;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("the tab to file", async () => (await uiState()).tabs.find((t) => t.url === url && t.title));
  const made = [];
  let group = null;
  try {
    // Two folders, made as the heading's button makes them.
    for (const name of ["E2E reading", "E2E work"]) {
      await command({ cmd: "new_bookmark_folder", name, parent: null, rule: null });
      made.push((await waitFor(`folder ${name}`, () => folderNamed(name))).folder);
    }
    const [reading, work] = made;

    // A tab dragged onto a folder is bookmarked inside it.
    const tabRow = await rectOf(`.tab[data-id="${tab.id}"]`);
    const readingRow = await rectOf(`.bm-row[data-folder="${reading}"]`);
    await nativeDrag(tabRow, readingRow);
    const filed = await waitFor("the tab's bookmark inside the reading folder", async () =>
      (await tree()).find((r) => r.url === url && r.inside === reading));
    if (filed.depth !== 1) throw new Error(`the filed bookmark is at depth ${filed.depth}`);
    if (!(await uiState()).tabs.find((t) => t.id === tab.id)?.bookmarked) throw new Error("the tab is not marked as bookmarked");

    // The bookmark dragged onto the other folder moves there; nothing is copied.
    await nativeDrag(await rectOf(`.bm-row[data-url="${url}"]`), await rectOf(`.bm-row[data-folder="${work}"]`));
    await waitFor("the bookmark inside the work folder", async () => {
      const rows = (await tree()).filter((r) => r.url === url);
      return rows.length === 1 && rows[0].inside === work;
    });

    // A folder dragged into the other nests there; a folder dragged into itself is refused
    // by the page and the browser alike.
    await nativeDrag(await rectOf(`.bm-row[data-folder="${work}"]`), await rectOf(`.bm-row[data-folder="${reading}"]`));
    await waitFor("the work folder inside the reading folder", async () =>
      (await tree()).find((r) => r.folder === work && r.inside === reading && r.depth === 1));
    await command({ cmd: "move_bookmarks", nodes: [{ kind: "folder", id: reading }], folder: work, before: null });
    await waitFor("the browser refusing a folder moved into a folder inside it", () => stderr.includes("a folder cannot go into itself"));
    const kept = (await tree()).find((r) => r.folder === reading);
    if (kept.inside !== null || kept.depth !== 0) throw new Error(`the reading folder moved: ${JSON.stringify(kept)}`);

    // Folding hides the contents (their row has no height once the fold settles) and is
    // kept by the browser.
    await command({ cmd: "set_bookmark_folder_collapsed", id: reading, collapsed: true });
    await waitFor("the reading folder folded", async () => (await tree()).find((r) => r.folder === reading)?.open === "false");
    await atRest(ui);
    const hidden = await ui.eval(`document.querySelector('.bm-row[data-folder="${reading}"]').parentElement.querySelector(".bm-children").getBoundingClientRect().height`);
    if (hidden !== 0) throw new Error(`a folded folder's contents are ${hidden} px high`);
    await command({ cmd: "set_bookmark_folder_collapsed", id: reading, collapsed: false });
    await waitFor("the reading folder open", async () => (await tree()).find((r) => r.folder === reading)?.open === "true");

    // An empty folder given a site in its card becomes a smart folder, which lists the
    // bookmark without moving it.
    await command({ cmd: "new_bookmark_folder", name: "E2E local", parent: null, rule: null });
    const smart = (await waitFor("the new folder", () => folderNamed("E2E local"))).folder;
    made.push(smart);
    await ui.eval(`document.querySelector('.bm-row[data-folder="${smart}"] .bm-edit').click(), true`);
    await waitFor("the empty folder's card offering a site", () => ui.eval(`!!document.querySelector('.bookmark-sheet:not(.closing) input[placeholder="example.org"]')`));
    await ui.eval(`(() => {
      const site = document.querySelector('.bookmark-sheet input[placeholder="example.org"]');
      site.value = "127.0.0.1";
      site.dispatchEvent(new InputEvent("input", { bubbles: true }));
      document.querySelector("#bookmark-card-save").click();
      return true;
    })()`);
    await waitFor("the card gone", () => ui.eval(`!document.querySelector(".bookmark-sheet")`));
    await waitFor("the bookmark listed by the smart folder and still filed", async () => {
      const rows = (await tree()).filter((r) => r.url === url);
      return rows.some((r) => r.inside === smart) && rows.some((r) => r.inside === work);
    });

    // The card, opened by the folder's edit button, renames it and gives it a colour
    // and an icon, which its row shows.
    await ui.eval(`document.querySelector('.bm-row[data-folder="${work}"] .bm-edit').click(), true`);
    await waitFor("the folder's card", () => ui.eval(`!!document.querySelector(".bookmark-sheet:not(.closing) #bookmark-card-title")`));
    await ui.eval(`(() => {
      const sheet = document.querySelector(".bookmark-sheet");
      const name = sheet.querySelector("#bookmark-card-title");
      name.value = "E2E work, renamed";
      name.dispatchEvent(new InputEvent("input", { bubbles: true }));
      sheet.querySelector('.color-swatch[data-color="green"]').click();
      sheet.querySelector('.icon-swatch[aria-label="briefcase"]').click();
      sheet.querySelector("#bookmark-card-save").click();
      return true;
    })()`);
    const styled = await waitFor("the folder renamed, coloured and with its icon", () => ui.eval(`(() => {
      const row = document.querySelector('.bm-row[data-folder="${work}"]');
      const folder = row?.closest(".bm-folder");
      return row?.querySelector(".bm-title").textContent === "E2E work, renamed" && folder.dataset.color === "green" && row.classList.contains("tinted")
        && getComputedStyle(row.querySelector(".folder-icon")).color;
    })()`));
    const plain = await ui.eval(`getComputedStyle(document.querySelector('.bm-row[data-folder="${reading}"] .folder-icon')).color`);
    if (styled === plain) throw new Error(`a coloured folder's icon has the plain colour ${plain}`);
    await waitFor("the card gone", () => ui.eval(`!document.querySelector(".bookmark-sheet")`));
    await command({ cmd: "edit_bookmark_folder", id: work, name: "E2E work", colour: null, icon: null, workspace: null, rule: null });
    await waitFor("the folder's name back", async () => (await folderNamed("E2E work"))?.folder === work);

    // The work folder opens as a group named after it, with the bookmark's page.
    const tabsBefore = new Set((await uiState()).tabs.map((t) => t.id));
    await command({ cmd: "open_bookmark_folder", id: work });
    const opened = await waitFor("the folder's group", async () => {
      const st = await uiState();
      const fresh = st.tabs.filter((t) => !tabsBefore.has(t.id));
      const g = fresh[0] && st.groups.find((g) => g.id === fresh[0].group);
      return g && fresh.length === 1 && fresh[0].url === url && g;
    });
    group = opened.id;
    if (opened.name !== "E2E work") throw new Error(`the group is named ${JSON.stringify(opened.name)}`);
  } finally {
    if (group !== null) {
      for (const t of (await uiState()).tabs.filter((t) => t.group === group)) await command({ cmd: "close_tab", id: t.id });
    }
    // Removing the top folders removes what they hold, the bookmark included.
    if (made.length) await command({ cmd: "remove_bookmarks", nodes: made.map((id) => ({ kind: "folder", id })) });
    await command({ cmd: "close_tab", id: tab.id });
    await command({ cmd: "activate", id: before.active, focus: false });
  }
  const after = await uiState();
  if ((await tree()).some((r) => r.url === url || made.includes(r.folder))) throw new Error("a bookmark or folder of the check is left");
  if (after.tabs.some((t) => t.url === url)) throw new Error("the check's tab is left");
});

// A bookmark file as another browser writes it, with what an import must refuse: a
// script link and markup in a title, which must stay text. Made when the check runs:
// the fixture server's address is known only then.
const fileText = () => `<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1700000000">E2E travel</H3>
    <DL><p>
        <DT><A HREF="${origin}/one.html?trains" ADD_DATE="1700000001" TAGS="rail,europe">Trains &amp; timetables</A>
        <DT><A HREF="javascript:alert(1)">Run me</A>
    </DL><p>
    <DT><A HREF="${origin}/two.html?maps">&lt;img src=x onerror=alert(1)&gt; Maps</A>
</DL><p>
`;

export const bookmarkFile = check("a bookmark file imports into a new folder, refuses script links, and exports what is bookmarked", async () => {
  const dir = mkdtempSync(join(tmpdir(), "browser-e2e-bookmark-file-"));
  const answers = join(dir, "answer.json");
  const input = join(dir, "from another browser.html");
  const output = join(dir, "exported.html");
  writeFileSync(input, fileText());
  const uri = (path) => `file://${path.split("/").map(encodeURIComponent).join("/")}`;
  let fake = null;
  let imported = null;
  try {
    try {
      fake = await startFakePortal(answers);
    } catch (e) {
      if (process.env.BROWSER_E2E_PORTAL) throw new Error(`BROWSER_E2E_PORTAL asks for the fake portal: ${e.message}`);
      throw new Skipped(`no file chooser to answer: ${e.message}`);
    }
    answerWith(answers, { response: 0, uris: [uri(input)] });
    let asked = fake.requests.length;
    await command({ cmd: "import_bookmark_file", folder: "E2E imported" });
    const request = await waitFor("the chooser asked", () => fake.requests.length > asked && fake.requests[fake.requests.length - 1]);
    if (request.title !== "Import bookmarks") throw new Error(`the file was asked as ${JSON.stringify(request)}`);
    const notice = await waitFor("the import's message", () => noticeMatching('into "E2E imported"'));
    if (!notice.text.includes("Imported 2 bookmarks") || !notice.text.includes("1 not web addresses")) throw new Error(`the import says: ${notice.text}`);
    imported = (await waitFor("the imported folder", () => folderNamed("E2E imported"))).folder;
    const travel = await waitFor("the file's folder inside it", async () => (await tree()).find((r) => r.folder && r.title === "E2E travel" && r.inside === imported));
    const rows = await tree();
    const trains = rows.find((r) => r.url === `${origin}/one.html?trains`);
    const maps = rows.find((r) => r.url === `${origin}/two.html?maps`);
    if (trains?.inside !== travel.folder || trains.title !== "Trains & timetables") throw new Error(`the first bookmark is ${JSON.stringify(trains)}`);
    if (maps?.inside !== imported || maps.title !== "<img src=x onerror=alert(1)> Maps") throw new Error(`the second bookmark is ${JSON.stringify(maps)}`);
    if (rows.some((r) => r.url?.startsWith("javascript:"))) throw new Error("a script link was imported");
    if (await ui.eval(`document.querySelector('.bookmarks img[src="x"]') !== null`)) throw new Error("a title became markup");
    await dismissNotices('into "E2E imported"');

    answerWith(answers, { response: 0, uris: [uri(output)] });
    asked = fake.requests.length;
    await command({ cmd: "export_bookmark_file" });
    await waitFor("the export's message", () => noticeMatching("Bookmarks exported."));
    await dismissNotices("Bookmarks exported.");
    const text = readFileSync(output, "utf8");
    for (const want of ["<!DOCTYPE NETSCAPE-Bookmark-file-1>", ">E2E travel</H3>", `HREF="${origin}/one.html?trains"`, 'TAGS="rail,europe"', "&lt;img src=x onerror=alert(1)&gt; Maps"]) {
      if (!text.includes(want)) throw new Error(`the exported file lacks ${want}`);
    }
    if (text.includes("javascript:")) throw new Error("the exported file has a script link");
  } finally {
    if (imported) await command({ cmd: "remove_bookmarks", nodes: [{ kind: "folder", id: imported }] });
    fake?.stop();
    rmSync(dir, { recursive: true, force: true });
  }
  if (existsSync(dir)) throw new Error(`cannot remove ${dir}`);
  if ((await tree()).some((r) => r.title === "E2E imported")) throw new Error("the imported folder is left");
});
