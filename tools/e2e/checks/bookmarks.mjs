// Bookmarks in the sidebar (ADR 0068): folders, filing a tab by dragging it, moving
// bookmarks between folders by dragging, folding a folder, smart folders and opening a
// folder as a tab group.
//
// Order: runs after the group checks, which leave no group; it opens a tab of its own,
// and removes every bookmark and folder it made, closes the group it opened and that
// tab, so the bookmarks are as it found them.

import { origin } from "../lib/fixtures.mjs";
import { waitFor, check, ui, uiState, command, atRest, stderr } from "../lib/harness.mjs";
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

export const bookmarkFolders = check("bookmark folders take dragged tabs and bookmarks, fold, match by site and open as a group", async () => {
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

    // A smart folder by site lists the bookmark without moving it.
    await command({ cmd: "new_bookmark_folder", name: "E2E local", parent: null, rule: { tag: null, site: "127.0.0.1" } });
    const smart = (await waitFor("the smart folder", () => folderNamed("E2E local"))).folder;
    made.push(smart);
    await waitFor("the bookmark listed by the smart folder and still filed", async () => {
      const rows = (await tree()).filter((r) => r.url === url);
      return rows.some((r) => r.inside === smart) && rows.some((r) => r.inside === work);
    });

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
