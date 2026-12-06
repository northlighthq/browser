// Workspaces: their own tabs, finding a tab in any of them, creating, styling, renaming,
// reordering and deleting them, and dragging tabs and groups onto them.
//
// Order: "workspaces keep their own tabs" must start in the first workspace, and goes
// back to it; so does "tab search", which removes the tab and workspace it adds and gives
// the active tab back. The last four checks are a sequence: "workspaces can be created" makes the
// "Reading" workspace (kept in `reading`) and moves it first, the two drag checks move
// tabs and a group from the first other workspace into it, and "deleting a workspace"
// deletes it with them. The tab drag needs two unpinned tabs in that other workspace
// (left by the group checks).

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { sleep, profile, waitFor, check, ui, uiState, command } from "../lib/harness.mjs";
import { rightClick, press, nativeDrag } from "../lib/input.mjs";
import { shownIn, rectOf, groupOfLastTwo } from "../lib/sidebar.mjs";
import { openMenu, chooseItem } from "../lib/surface.mjs";

export const keepOwnTabs = check("workspaces keep their own tabs", async () => {
  const first = (await uiState()).activeWorkspace;
  const before = (await uiState()).tabs.length;
  await command({ cmd: "new_workspace" });
  // As above, wait for the state in which the new tab is active in the new workspace.
  const s = await waitFor("new workspace with its new tab active", async () => {
    const st = await uiState();
    const active = st.tabs.find((t) => t.id === st.active);
    return st.activeWorkspace !== first && st.tabs.length === before + 1 && active?.workspace === st.activeWorkspace ? st : null;
  });
  const fresh = s.tabs.find((t) => t.id === s.active);
  await command({ cmd: "next_tab" });
  await sleep(300);
  if ((await uiState()).active !== fresh.id) throw new Error("Ctrl+Tab left the workspace");
  await command({ cmd: "rename_workspace", id: s.activeWorkspace, name: "  Re\nsearch  " });
  await waitFor("renamed", async () =>
    (await uiState()).workspaces.find((w) => w.id === s.activeWorkspace)?.name === "Re search");
  // Alt+1 is the first workspace; an index past the last one does nothing.
  await command({ cmd: "switch_workspace_at", index: 99 });
  await sleep(300);
  if ((await uiState()).activeWorkspace !== s.activeWorkspace) throw new Error("index 99 switched workspace");
  await command({ cmd: "switch_workspace_at", index: 0 });
  await waitFor("back to first", async () => {
    const st = await uiState();
    return st.activeWorkspace === first && st.tabs.find((t) => t.id === st.active)?.workspace === first;
  });
  await command({ cmd: "close_tab", id: fresh.id });
  await waitFor("tab closed", async () => (await uiState()).tabs.length === before);
});

export const tabSearch = check("tab search finds a tab in another workspace and Enter shows it there", async () => {
  const url = `${origin}/one.html?tab-search`;
  const { activeWorkspace: first, active: was } = await uiState();
  await command({ cmd: "open_tab", url });
  const target = await waitFor("the tab to find", async () => (await uiState()).tabs.find((t) => t.url === url && t.workspace === first));
  await command({ cmd: "new_workspace" });
  const other = await waitFor("a new workspace shown", async () => { const st = await uiState(); return st.activeWorkspace !== first && st.activeWorkspace; });
  try {
    await command({ cmd: "run_action", action: "search_tabs" });
    await waitFor("the search field focused", () => ui.eval("document.activeElement?.closest('.tab-search') !== null && document.activeElement?.tagName === 'INPUT'"));
    await ui.eval(`(() => { const f = document.activeElement; f.value = "TAB-SEARCH"; f.dispatchEvent(new InputEvent("input", { bubbles: true })); })()`);
    // Matched whatever the case, through the address; the only tab that matches.
    await waitFor("one tab listed", () => ui.eval("document.querySelectorAll('.tab-search .visit').length === 1"));
    for (const type of ["rawKeyDown", "char", "keyUp"]) {
      await ui.send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, ...(type === "char" ? { text: "\r" } : {}) });
    }
    await waitFor("the tab shown in its workspace", async () => { const st = await uiState(); return st.active === target.id && st.activeWorkspace === first; });
    await waitFor("the sheet closed", () => ui.eval("document.querySelector('.tab-search') === null || document.querySelector('.tab-search').classList.contains('closing')"));
  } finally {
    await command({ cmd: "delete_workspace", id: other });
    // The tab that was active before is shown again before the found tab closes, so
    // closing it selects no neighbour: later checks act on the active tab.
    await command({ cmd: "activate", id: was, focus: true });
    await command({ cmd: "close_tab", id: target.id });
    await waitFor("back as before", async () => { const st = await uiState(); return !st.workspaces.some((w) => w.id === other) && !st.tabs.some((t) => t.id === target.id) && st.activeWorkspace === first && st.active === was; });
  }
});

let reading;

export const workspaceLifecycle = check("workspaces can be created, restyled, renamed and reordered, and are kept on disk", async () => {
  const before = await uiState();
  await command({ cmd: "new_workspace" });
  const id = await waitFor("new workspace", async () => { const x = await uiState(); return x.workspaces.length === before.workspaces.length + 1 && x.activeWorkspace; });
  await command({ cmd: "style_workspace", id, icon: "code", color: "purple" });
  await command({ cmd: "rename_workspace", id, name: "Reading" });
  await command({ cmd: "move_workspace", id, before: before.workspaces[0].id });
  reading = await waitFor("styled, renamed, first", async () => {
    const w = (await uiState()).workspaces;
    return w[0].id === id && w[0].name === "Reading" && w[0].icon === "code" && w[0].color === "purple" && w[0];
  });
  const saved = await waitFor("settings.json", () => {
    try { return JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")); } catch { return null; }
  });
  const kept = saved.workspaces?.find((w) => w.name === "Reading");
  if (!kept || kept.icon !== "code" || kept.color !== "purple") throw new Error(`not kept: ${JSON.stringify(saved)}`);
  if (JSON.stringify(saved).includes("http")) throw new Error("settings.json holds browsing data");
  // "Rename workspace…" in its menu opens the workspaces sheet with the name editable.
  await rightClick(ui, await rectOf(`.switch[data-workspace="${id}"]`));
  await chooseItem(await openMenu("workspace"), "Rename workspace…");
  await waitFor("name editable", () => ui.eval(`!!document.querySelector('.space-row[data-workspace="${id}"] .inline-edit')`));
  await press(ui, "Escape");
  await press(ui, "Escape");
  await waitFor("sheet closed", async () => !(await ui.eval("!!document.querySelector('.spaces-sheet')")));
});

export const tabDraggedToWorkspace = check("a dragged tab moves to the workspace it is dropped on, or the one it rests on", async () => {
  if (!reading) throw new Error("needs the workspace from the previous check");
  const main = (await uiState()).workspaces.find((w) => w.id !== reading.id);
  await command({ cmd: "switch_workspace", id: main.id, focus: true });
  let st = await waitFor("main shown", async () => { const x = await uiState(); return x.activeWorkspace === main.id && shownIn(x, main.id).length >= 2 ? x : null; });
  const [first, second] = shownIn(st, main.id);
  // Drop on the workspace button: the tab moves there and the workspace stays.
  await nativeDrag(await rectOf(`.tab[data-id="${first.id}"]`), await rectOf(`.switch[aria-label="Reading"]`));
  await waitFor("moved by drop", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === first.id)?.workspace === reading.id && x.activeWorkspace === main.id; });
  // Rest on it: the workspace opens during the drag, then the tab lands in its list.
  const from = await rectOf(`.tab[data-id="${second.id}"]`);
  const sw = await rectOf(`.switch[aria-label="Reading"]`);
  // Resting shows Reading's tabs in the sidebar; the tab lands on one of its rows.
  const readingRow = async () => {
    const ids = (await uiState()).tabs.filter((t) => t.workspace === reading.id).map((t) => t.id);
    const row = await rectOf(`.tab[data-id="${ids[0]}"]`);
    if (!row) throw new Error("resting on the workspace did not show its tabs");
    return { x: row.x, y: row.y + row.h * 0.3 };
  };
  await nativeDrag(from, readingRow, { via: [{ ...sw, rest: 900 }] });
  await waitFor("landed in the list, and the workspace opened", async () => {
    const x = await uiState();
    return x.tabs.find((t) => t.id === second.id)?.workspace === reading.id && x.activeWorkspace === reading.id;
  });
});

export const groupDraggedToWorkspace = check("a dragged group moves with its tabs to the workspace it is dropped on", async () => {
  if (!reading) throw new Error("needs the workspace from the previous checks");
  const main = (await uiState()).workspaces.find((w) => w.id !== reading.id);
  await command({ cmd: "switch_workspace", id: main.id, focus: true });
  await waitFor("main shown", async () => (await uiState()).activeWorkspace === main.id);
  const { g } = await groupOfLastTwo(3);
  await command({ cmd: "set_group_collapsed", id: g, collapsed: true });
  await waitFor("collapsed", async () => (await uiState()).groups.find((x) => x.id === g)?.collapsed === true);
  await nativeDrag(await rectOf(`.group-header[data-group="${g}"]`), await rectOf(`.switch[aria-label="Reading"]`));
  await waitFor("group and tabs in Reading, Main still shown, still collapsed", async () => {
    const x = await uiState();
    const group = x.groups.find((gr) => gr.id === g);
    const members = x.tabs.filter((t) => t.group === g);
    return group?.workspace === reading.id && group.collapsed && members.length === 2
      && members.every((t) => t.workspace === reading.id) && x.activeWorkspace === main.id;
  });
});

export const deleteWorkspace = check("deleting a workspace closes its tabs", async () => {
  if (!reading) throw new Error("needs the workspace from the previous checks");
  await command({ cmd: "delete_workspace", id: reading.id });
  await waitFor("gone with its tabs", async () => {
    const x = await uiState();
    return !x.workspaces.some((w) => w.id === reading.id) && !x.tabs.some((t) => t.workspace === reading.id) && x.active !== null;
  });
});
