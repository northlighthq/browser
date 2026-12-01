// Window layout: the compact sidebar, the top bar and the sidebar's side, and split
// view.
//
// Order: "the address bar moves to a top bar" types "fixture" and needs suggestions
// from fixture pages visited before. "split view" opens the two tabs it splits and closes
// them. Each check puts the layout back.

import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { sleep, profile, windows, child, targets, waitFor, Session, check, ui, surf, uiState, command } from "../lib/harness.mjs";
import { centerOf, rightClick, press } from "../lib/input.mjs";
import { openMenu, drawnMenu, insideWindow, surfaceAway, chooseItem } from "../lib/surface.mjs";

export const compactSidebar = check("the sidebar can be compacted and widened", async () => {
  await command({ cmd: "set_compact", compact: true });
  await waitFor("compact", async () => (await uiState()).compact === true);
  if (!(await ui.eval("document.body.classList.contains('compact')"))) throw new Error("UI not compact");
  await command({ cmd: "set_compact", compact: false });
  await waitFor("wide", async () => (await uiState()).compact === false);
});

// Renderer processes of the browser (Linux: the process tree in /proc).
const renderers = () => {
  const all = readdirSync("/proc").filter((p) => /^\d+$/.test(p)).flatMap((pid) => {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
      const ppid = +stat.slice(stat.lastIndexOf(")") + 2).split(" ")[1];
      return [{ pid: +pid, ppid, cmd: readFileSync(`/proc/${pid}/cmdline`, "utf8") }];
    } catch { return []; }
  });
  const tree = new Set([child.pid]);
  for (let grew = true; grew;) {
    grew = false;
    for (const p of all) if (!tree.has(p.pid) && tree.has(p.ppid)) { tree.add(p.pid); grew = true; }
  }
  return all.filter((p) => tree.has(p.pid) && p.cmd.includes("--type=renderer")).length;
};

export const topBarAndSidebarSide = check("the address bar moves to a top bar above the page, and the sidebar to the right", async () => {
  const url = `${origin}/one.html?layout`;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("layout tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url); });
  const pageTarget = await waitFor("layout tab target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(pageTarget.webSocketDebuggerUrl);
  // Sizes are compared with the sidebar's height (the window's) and the top bar's width
  // read at the same moment, as a tiling compositor may resize the window at any time.
  // The top bar is the window's title bar (TOP_BAR_HEIGHT, 40) across the whole width,
  // with the address field in it or in the sidebar. Below it the page sits under the
  // bar with a margin of 8 at the bottom and on the side away from the sidebar, the
  // same with the address field in either place, so its corners sit at its edges.
  const barTarget = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
  const bar = new Session(barTarget.webSocketDebuggerUrl);
  const layout = async () => {
    const [[w, h], [uiWidth, uiHeight], barWidth] = await Promise.all([
      page.eval("[innerWidth, innerHeight]"), ui.eval("[innerWidth, innerHeight]"), bar.eval("innerWidth")]);
    return { w, h, uiWidth, uiHeight, barWidth };
  };
  const belowBar = async () => { const l = await layout(); return l.h === l.uiHeight - 8 && l.w === l.barWidth - l.uiWidth - 8; };
  const inSidebar = belowBar;
  await waitFor("page with margins", inSidebar);
  const before = windows ? 0 : renderers();
  await command({ cmd: "set_address_bar", position: "top" });
  await waitFor("address bar in the top bar only", async () =>
    (await bar.eval("!!document.querySelector('.topbar-row .omnibox')")) && !(await ui.eval("!!document.querySelector('.omnibox')")));
  await waitFor("page below the bar", belowBar);
  // The bar is a popup of the UI page: no renderer process of its own, and no bridge.
  if (!windows && renderers() !== before) throw new Error(`renderers: ${before} before, ${renderers()} with the top bar`);
  if ((await bar.eval("typeof window.cefQuery")) !== "undefined") throw new Error("the top bar has the bridge");
  // Ctrl+L focuses the address bar where it is.
  await command({ cmd: "focus_address_bar" });
  await waitFor("focused in the top bar", async () => (await bar.eval("document.activeElement?.getAttribute('aria-label')")) === "Address and search bar");
  // Suggestions float over the page on the surface, below the field: the page never
  // moves, and the field keeps the focus.
  await bar.eval(`(() => { const i = document.querySelector(".omnibox input"); i.focus(); i.value = "fixture";
    i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
  const dropdown = await waitFor("suggestions over the page", () => surf.eval(`(() => {
    const l = document.querySelector(".dropdown-layer .suggestions"), place = document.body.dataset.place;
    if (!l || !place || !document.body.classList.contains("shown") || !l.querySelector(".suggestion")) return null;
    const [x, y] = JSON.parse(place), r = l.getBoundingClientRect();
    // The surface follows the list as it grows: wait until it holds all of it.
    const onSurface = r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
    return onSurface && { top: y + r.top, rows: l.querySelectorAll(".suggestion").length }; })()`));
  if (!(await belowBar())) throw new Error("the page moved for the suggestions");
  if (dropdown.top < 40) throw new Error(`suggestions at ${dropdown.top}, over the address field`);
  if ((await bar.eval("document.activeElement?.getAttribute('aria-label')")) !== "Address and search bar") throw new Error("the field lost the focus");
  // The keyboard still walks the list from the field.
  await press(bar, "ArrowDown");
  await waitFor("first suggestion selected", () => surf.eval("!!document.querySelector('.dropdown-layer .suggestion.selected')"));
  await press(bar, "Escape");
  await surfaceAway();
  await bar.eval(`document.querySelector(".omnibox input").blur()`);
  // The top bar's address field gets the browser's menu on the surface, which leaves
  // the keyboard in the field; its edit entries act on the top bar's field.
  await bar.eval(`(() => { const i = document.querySelector(".omnibox input"); i.focus(); i.value = "menu words";
    i.setSelectionRange(0, 0); })()`);
  await rightClick(bar, await centerOf(bar, ".omnibox input"));
  const fieldMenu = await openMenu("address_bar");
  if (fieldMenu.native) throw new Error("the top bar's menu is native");
  const fieldDrawn = await waitFor("field menu drawn", () => drawnMenu());
  if (!insideWindow(fieldDrawn)) throw new Error(`the field menu is cut off: ${JSON.stringify(fieldDrawn)}`);
  await chooseItem(fieldMenu, "Select all");
  await waitFor("selected in the top bar", () => bar.eval(`(() => { const i = document.querySelector(".omnibox input");
    return i.selectionStart === 0 && i.selectionEnd === i.value.length; })()`));
  await bar.eval(`(() => { const i = document.querySelector(".omnibox input"); i.value = "";
    i.dispatchEvent(new Event("input", { bubbles: true })); i.blur(); })()`);
  await surfaceAway();
  if (!(await belowBar())) throw new Error("the page moved for the menu");
  // The sidebar moves to the other side: the page keeps its size.
  await command({ cmd: "set_sidebar_side", side: "right" });
  await waitFor("right", async () => (await uiState()).settings.sidebarSide === "right" && (await ui.eval("document.body.classList.contains('right')")));
  await waitFor("page below the bar, sidebar on the right", belowBar);
  const saved = await waitFor("layout saved", () => {
    try { const j = JSON.parse(readFileSync(join(profile, "settings.json"), "utf8")); return j.address_bar === "top" && j.sidebar_side === "right" && j; } catch { return null; }
  });
  if (!saved) throw new Error("layout not saved");
  // Back to the sidebar: the address field leaves the bar, which stays as the title bar.
  await command({ cmd: "set_address_bar", position: "sidebar" });
  await command({ cmd: "set_sidebar_side", side: "left" });
  await waitFor("page back", inSidebar);
  await waitFor("address bar back in the sidebar", async () => (await ui.eval("!!document.querySelector('.omnibox')")) && !(await bar.eval("!!document.querySelector('.omnibox')")));
  await command({ cmd: "set_address_bar", position: "top" });
  await waitFor("shown again", belowBar);
  const bars = (await targets()).filter((t) => t.title === "Browser top bar").length;
  if (bars !== 1) throw new Error(`${bars} top bars`);
  await command({ cmd: "set_address_bar", position: "sidebar" });
  await waitFor("page back again", inSidebar);
  bar.close();
  page.close();
  await command({ cmd: "close_tab", id: tab.id });
  await waitFor("layout tab closed", async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
});

export const splitView = check("split view shows a second tab and can be closed", async () => {
  // A page's width is read from the target with its address, so both pages are at
  // addresses no other tab shows: /json/list orders targets by their last activity, and
  // another tab at the same address (or the browser's own about:blank pages) could come
  // first.
  const mainUrl = `${origin}/one.html?split-left`;
  const url = `${origin}/two.html?split`;
  await command({ cmd: "open_tab", url: mainUrl });
  const main = await waitFor("first tab", async () => (await uiState()).tabs.find((t) => t.url === mainUrl));
  await command({ cmd: "open_tab", url });
  const other = await waitFor("second tab", async () => (await uiState()).tabs.find((t) => t.url === url));
  await command({ cmd: "activate", id: main.id, focus: true });
  await command({ cmd: "split_with", id: other.id });
  await waitFor("split", async () => {
    const st = await uiState();
    return st.split === other.id && st.active === main.id;
  });
  // The divider is a small browser that exists only in split view.
  const dividerTarget = await waitFor("divider", async () => (await targets()).find((t) => t.title === "Split divider"));
  const divider = new Session(dividerTarget.webSocketDebuggerUrl);
  const ask = (request) => divider.call((request) => new Promise((r) => cefQuery({ request,
    onSuccess: () => r("ok"), onFailure: (c) => r("ERR " + c) })), JSON.stringify(request));
  const width = async (u) => {
    const t = (await targets()).find((x) => x.url === u);
    const page = new Session(t.webSocketDebuggerUrl);
    const w = await page.eval("innerWidth");
    page.close();
    return w;
  };
  // Dragging the divider far to the left gives the left page the smallest share.
  if ((await ask({ cmd: "drag_split", screen_x: -100000 })) !== "ok") throw new Error("drag refused");
  await waitFor("left page narrower", async () => (await width(mainUrl)) < (await width(url)) * 0.5);
  // Double-click (null) puts it back in the middle.
  await ask({ cmd: "drag_split", screen_x: null });
  await waitFor("halves", async () => Math.abs((await width(mainUrl)) - (await width(url))) <= 4);
  // The divider's menu is opened by the browser: its own bridge may only move the split.
  await ask({ cmd: "drag_split", screen_x: -100000 });
  await waitFor("left page narrower again", async () => (await width(mainUrl)) < (await width(url)) * 0.5);
  await rightClick(divider, await divider.eval("({ x: innerWidth / 2, y: innerHeight / 2 })"));
  const dividerMenu = await openMenu("divider");
  if (dividerMenu.native) throw new Error("the divider menu is native");
  const dividerDrawn = await waitFor("divider menu drawn", () => drawnMenu());
  if (!insideWindow(dividerDrawn)) throw new Error(`divider menu cut off: ${JSON.stringify(dividerDrawn)}`);
  await chooseItem(dividerMenu, "Center the divider");
  await waitFor("halves from the menu", async () => Math.abs((await width(mainUrl)) - (await width(url))) <= 4);
  // The divider may only move the split: anything else is refused.
  const tabs = (await uiState()).tabs.length;
  const refused = await ask({ cmd: "new_tab" });
  divider.close();
  if (refused !== "ERR 403") throw new Error(`divider sent another command: ${refused}`);
  await sleep(300);
  if ((await uiState()).tabs.length !== tabs) throw new Error("the divider opened a tab");
  await command({ cmd: "close_split" });
  await waitFor("no split", async () => (await uiState()).split === null);
  await waitFor("divider gone", async () => !(await targets()).some((t) => t.title === "Split divider"));
  await command({ cmd: "close_tab", id: other.id });
  await command({ cmd: "close_tab", id: main.id });
  await waitFor("tabs closed", async () => !(await uiState()).tabs.some((t) => t.id === other.id || t.id === main.id));
});
