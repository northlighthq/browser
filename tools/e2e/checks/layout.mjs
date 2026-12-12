// Window layout: the startup cover, the compact sidebar, the top bar and the sidebar's
// side, every combination of the layout settings under the browser's own layout, split
// view, a page in fullscreen, and the keyboard lock refused to it.
//
// Order: "the startup cover lifts" runs right after the first tab loaded and changes
// nothing. "the address bar moves to a top bar" types "fixture" and needs suggestions
// from fixture pages visited before. "every combination" opens and closes the dock
// (DevTools, throwaway profiles only). "split view" opens the two tabs it splits and
// closes them. Each check puts the layout back.

import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { origin } from "../lib/fixtures.mjs";
import { sleep, profile, windows, child, display, stderr, findProgram, targets, waitFor, Session, check, Skipped, ui, surf, uiState, command, STOCK_LIBCEF, needsPatch, keyboardLockNotice } from "../lib/harness.mjs";
import { beforeSafeMode } from "./shutdown.mjs";
import { centerOf, rightClick, press } from "../lib/input.mjs";
import { openMenu, drawnMenu, insideWindow, surfaceAway, chooseItem } from "../lib/surface.mjs";
import { nativeKeyboard, nativeClickWindow, nativeClickUi } from "../lib/keyboard.mjs";
import { screenColours } from "./settings.mjs";

// The cover over the window until the UI page has drawn (shell/startup_cover.rs) is a
// native overlay DevTools cannot see. Real clicks are sent until one reaches the UI
// page (the cover takes those before it lifts), and the browser must not have given up
// waiting for the page's first frame: a cover that never lifted goes only at its
// deadline, 5 s after the window appeared, with a warning.
export const startupCoverLifts = check("the startup cover lifts once the UI has drawn and leaves nothing that takes clicks", async () => {
  const gaveUp = "did not report its first frame";
  if (stderr.includes(gaveUp)) throw new Error("the browser waited for the UI page's first frame in vain");
  if (stderr.includes("cannot cover the window")) throw new Error("the startup cover was not added");
  if (!display || !findProgram("xdotool")) throw new Skipped("needs the isolated display and xdotool for a real click");
  // Caught before it does anything in the page.
  await ui.eval(`(() => { window.__clicksSeen = 0;
    window.__clickTrap ??= (e) => { if (e.type === "pointerdown") window.__clicksSeen++; e.preventDefault(); e.stopImmediatePropagation(); };
    for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) addEventListener(type, window.__clickTrap, true);
    return true; })()`);
  try {
    const [w, h] = JSON.parse(await ui.eval("JSON.stringify([innerWidth, innerHeight])"));
    await waitFor("a click in the UI page", async () => {
      await nativeClickUi({ x: Math.round(w / 2), y: Math.round(h / 2) });
      await sleep(200);
      return (await ui.eval("window.__clicksSeen")) > 0;
    }, 8000);
  } finally {
    await ui.eval(`(() => { for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) removeEventListener(type, window.__clickTrap, true); return true; })()`);
  }
  if (stderr.includes(gaveUp)) throw new Error("the browser waited for the UI page's first frame in vain");
});

export const compactSidebar = check("the sidebar can be compacted and widened", async () => {
  await command({ cmd: "set_compact", compact: true });
  await waitFor("compact", async () => (await uiState()).compact === true);
  if (!(await ui.eval("document.body.classList.contains('compact')"))) throw new Error("UI not compact");
  await command({ cmd: "set_compact", compact: false });
  await waitFor("wide", async () => (await uiState()).compact === false);
});

export const compactShortcutGlides = check("Ctrl+Shift+S compacts and widens the sidebar, which glides between its widths and bounces at the end", async () => {
  const st = await uiState();
  const url = st.tabs.find((t) => t.id === st.active)?.url;
  const target = await waitFor("active tab target", async () => (await targets()).find((t) => t.type === "page" && t.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  // Ctrl+Shift+S in the page, then every width the page took until the sidebar rests:
  // the page follows the sidebar in the same layout.
  const toggle = async (compact) => {
    // From a sidebar at rest: the check before may have just changed its width.
    await sleep(500);
    await page.eval("window.widths = [innerWidth]; addEventListener('resize', () => widths.push(innerWidth)); true");
    for (const type of ["rawKeyDown", "keyUp"]) {
      await page.send("Input.dispatchKeyEvent", { type, windowsVirtualKeyCode: 0x53, nativeVirtualKeyCode: 0x53, modifiers: 2 | 8 });
    }
    await waitFor(compact ? "compact" : "wide", async () => (await uiState()).compact === compact);
    await sleep(800);
    return page.eval("widths");
  };
  try {
    const narrowing = await toggle(true);
    // Widths of the page: wider beside the compact sidebar.
    const [wide, compact] = [narrowing[0], narrowing.at(-1)];
    if (!(compact > wide)) throw new Error(`the sidebar did not narrow: ${narrowing}`);
    if (!narrowing.some((w) => w > wide && w < compact)) throw new Error(`the sidebar jumped to its width: ${narrowing}`);
    // It passes its new width a little (the page is wider for a moment) and comes back.
    if (!narrowing.some((w) => w > compact)) throw new Error(`the narrowing sidebar did not bounce: ${narrowing}`);
    const widening = await toggle(false);
    if (widening.at(-1) !== wide) throw new Error(`the sidebar came back to ${widening.at(-1)}, not ${wide}`);
    if (!widening.some((w) => w < compact && w > wide)) throw new Error(`the sidebar jumped back: ${widening}`);
    if (!widening.some((w) => w < wide)) throw new Error(`the widening sidebar did not bounce: ${widening}`);
  } finally {
    // Later checks rely on the wide sidebar.
    await command({ cmd: "set_compact", compact: false });
    page.close();
  }
});

export const compactSidebarPeeks = check("the compact sidebar widens while the pointer rests on it, the page making room, and is compact again once the pointer has left", async () => {
  const st = await uiState();
  const url = st.tabs.find((t) => t.id === st.active)?.url;
  const target = await waitFor("active tab target", async () => (await targets()).find((t) => t.type === "page" && t.url === url));
  const page = new Session(target.webSocketDebuggerUrl);
  const move = (x, y) => ui.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  try {
    await command({ cmd: "set_compact", compact: true });
    await waitFor("compact", async () => (await uiState()).compact === true && (await ui.eval("innerWidth")) < 100);
    await sleep(400);
    const [compact, pageWidth] = [await ui.eval("innerWidth"), await page.eval("innerWidth")];
    await ui.eval("window.widths = []; addEventListener('resize', () => widths.push(innerWidth)); true");
    await page.eval("window.widths = []; addEventListener('resize', () => widths.push(innerWidth)); true");
    // The pointer comes from the page: a check before may have left it on the sidebar
    // (a real click there), where it would not enter the sidebar again.
    await move(compact + 200, 300);
    await sleep(300);
    // The pointer rests on the compact sidebar: it peeks, drawn wide.
    await move(compact / 2, 300);
    await waitFor("peeking", async () => (await uiState()).sidebarPeek === true);
    await waitFor("drawn wide", () => ui.eval("!document.body.classList.contains('compact')"));
    await sleep(500);
    const wide = await ui.eval("innerWidth");
    if (!(wide > compact + 100)) throw new Error(`the peeking sidebar is ${wide} wide, compact ${compact}`);
    const widening = await ui.eval("widths");
    if (!widening.some((w) => w > compact && w < wide)) throw new Error(`the sidebar jumped wide: ${widening}`);
    // Outside it, the sidebar narrows back.
    await ui.eval("widths = []; true");
    await move(wide + 200, 300);
    await waitFor("compact again", async () => (await uiState()).sidebarPeek === false && (await ui.eval("innerWidth")) === compact);
    const narrowing = await ui.eval("widths");
    if (!narrowing.some((w) => w > compact && w < wide)) throw new Error(`the sidebar jumped back: ${narrowing}`);
    // The page made room for the wide sidebar and took it back; the setting stayed.
    const pageWidths = await page.eval("widths");
    if (!pageWidths.some((w) => w < pageWidth)) throw new Error(`the page made no room: ${pageWidths}`);
    await waitFor("the page as wide as before", async () => (await page.eval("innerWidth")) === pageWidth);
    if (!(await uiState()).compact) throw new Error("the peek changed the compact setting");
  } finally {
    // Later checks rely on the wide sidebar.
    await command({ cmd: "set_compact", compact: false });
    page.close();
  }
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
  // The top bar is the window's title bar (40 high in the browser's own layout) across the whole width,
  // with the address field in it or in the sidebar. Below it the page sits under the
  // bar with a margin of 8 at the bottom and on the side away from the sidebar, the
  // same with the address field in either place, so its corners sit at its edges. The
  // page has its frame (1 on every side) inside that room.
  const barTarget = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
  const bar = new Session(barTarget.webSocketDebuggerUrl);
  const layout = async () => {
    const [[w, h], [uiWidth, uiHeight], barWidth] = await Promise.all([
      page.eval("[innerWidth, innerHeight]"), ui.eval("[innerWidth, innerHeight]"), bar.eval("innerWidth")]);
    return { w, h, uiWidth, uiHeight, barWidth };
  };
  const belowBar = async () => { const l = await layout(); return l.h === l.uiHeight - 8 - 2 && l.w === l.barWidth - l.uiWidth - 8 - 2; };
  const inSidebar = belowBar;
  await waitFor("page with margins", inSidebar);
  // Every size the page and the sidebar take from here on, for the report of a failure.
  for (const s of [page, ui]) {
    await s.eval(`window.__sizes = []; addEventListener("resize", () => __sizes.push([Math.round(performance.now()), innerWidth, innerHeight])); true`);
  }
  const moved = async (what) => {
    const sizes = { page: await page.eval("__sizes"), sidebar: await ui.eval("__sizes") };
    return new Error(`the page moved for ${what}: ${JSON.stringify({ now: await layout(), ...sizes })}`);
  };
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
  if (!(await belowBar())) throw await moved("the suggestions");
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
  if (!(await belowBar())) throw await moved("the menu");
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

// A colour no part of the browser's interface has.
const PAGE_COLOUR = "#ff00ff";

// The page's box on the browser's own display, found by its colour, as [x, y, width,
// height]; null on the shared desktop or without ImageMagick's `import` and `magick`.
const pageOnScreen = () => {
  if (!display?.env.DISPLAY || !findProgram("import") || !findProgram("magick")) return null;
  const file = join(profile, "layout.png");
  execFileSync("import", ["-display", display.env.DISPLAY, "-window", "root", file]);
  // Without the colour on screen (a frame in between) magick warns and reports a 1 by 1
  // box at -1, -1, which matches no page.
  const out = execFileSync("magick", [file, "-fill", "black", "+opaque", PAGE_COLOUR, "-trim", "-format", "%X %Y %w %h", "info:"], { stdio: ["ignore", "pipe", "ignore"] }).toString();
  return out.trim().split(" ").map(Number);
};

// The browser's own layout (uqlock/commons, crates/theme/layouts/default.json) for one
// combination of the settings, written out by hand: what `UiState.arrangement` must be.
const ownArrangement = ({ addressBar, sidebarSide, compact, dockSide }) => ({
  topBar: { size: 40, pieces: addressBar === "top" ? ["nav_buttons", "spacer", "omnibox", "spacer"] : ["nav_buttons", "spacer", "spacer"] },
  sidebar: {
    size: compact ? 52 : 272,
    pieces: [...(addressBar === "sidebar" ? ["omnibox"] : []), "tab_list", "footer", "workspaces", "downloads"],
  },
  sidebarSide,
  dockSide,
});

export const everyOwnLayout = check("every combination of the layout settings arranges the window as the browser's own layout", async () => {
  const url = `${origin}/one.html?own-layouts`;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("layouts tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url); });
  const pageTarget = await waitFor("layouts tab target", async () => (await targets()).find((t) => t.url === url));
  const page = new Session(pageTarget.webSocketDebuggerUrl);
  const barTarget = await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"));
  const bar = new Session(barTarget.webSocketDebuggerUrl);
  // The page in a colour of its own, to find it on screen.
  await page.eval(`document.documentElement.style.background = "${PAGE_COLOUR}"`);
  const size = "[innerWidth, innerHeight]";
  // The regions' sizes, read at the same moment (a tiling compositor may resize the
  // window at any time). The page's margin is 8 at the bottom and on the side away
  // from the sidebar, none below the top bar, and the page has its frame (1 on every
  // side) inside that room; the dock takes room on its side and makes the gap there
  // itself.
  const sized = async (want, dock) => {
    const [[bw, bh], [uw, uh], [pw, ph]] = await Promise.all([bar.eval(size), ui.eval(size), page.eval(size)]);
    if (bh !== 40 || uw !== (want.compact ? 52 : 272)) return null;
    const fullWidth = bw - uw - 8 - 2, fullHeight = uh - 8 - 2;
    const fits = !dock ? pw === fullWidth && ph === fullHeight
      : want.dockSide === "right" ? pw < fullWidth - 100 && ph === fullHeight : pw === fullWidth && ph < fullHeight - 100;
    return fits ? [pw, ph] : null;
  };
  // Where the page is: below the top bar, beside the sidebar on its side, at the size
  // it reports. The window is the only one on the browser's own display, at its origin
  // (no frame). Read in one go, so a dock still sliding in is not taken for its end.
  let sampled = true, miss = "";
  const placed = (want, dock) => async () => {
    const pageSize = await sized(want, dock);
    if (!pageSize) return (miss = "sizes", false);
    const box = pageOnScreen();
    if (box === null) return (sampled = false, true);
    const expected = [(want.sidebarSide === "left" ? (want.compact ? 52 : 272) : 8) + 1, 40 + 1, ...pageSize].join();
    return box.join() === expected || ((miss = `on screen at ${box.join()}, not ${expected}`), false);
  };
  const combinations = [];
  for (const dockSide of ["right", "bottom"]) for (const addressBar of ["sidebar", "top"])
    for (const sidebarSide of ["left", "right"]) for (const compact of [false, true]) combinations.push({ addressBar, sidebarSide, compact, dockSide });
  const apply = async (want) => {
    await command({ cmd: "set_address_bar", position: want.addressBar });
    await command({ cmd: "set_sidebar_side", side: want.sidebarSide });
    await command({ cmd: "set_compact", compact: want.compact });
    await command({ cmd: "set_dock_side", side: want.dockSide });
  };
  const checkOne = async (want, dock) => {
    const name = JSON.stringify(want);
    const expected = JSON.stringify(ownArrangement(want));
    await waitFor(`arrangement of ${name}`, async () => JSON.stringify((await uiState()).arrangement) === expected);
    const what = `${name}${dock ? " with the dock" : ""}`;
    try {
      await waitFor(`the page of ${what}`, placed(want, dock));
    } catch (e) {
      throw new Error(`${e.message}: ${miss}`);
    }
    const [inBar, inSidebar] = [await bar.eval("!!document.querySelector('.topbar-row .omnibox')"), await ui.eval("!!document.querySelector('.omnibox')")];
    if (inBar !== (want.addressBar === "top") || inSidebar !== (want.addressBar === "sidebar")) throw new Error(`${name}: the address field is in the top bar ${inBar}, in the sidebar ${inSidebar}`);
    if ((await ui.eval("document.body.classList.contains('right')")) !== (want.sidebarSide === "right")) throw new Error(`${name}: the sidebar's side class`);
  };
  try {
    // Without the dock, the dock's side changes nothing on screen.
    for (const want of combinations.filter((c) => c.dockSide === "right")) {
      await apply(want);
      await checkOne(want, false);
    }
    await command({ cmd: "toggle_dev_tools" });
    await waitFor("dock open", async () => (await uiState()).dockOpen);
    for (const want of combinations) {
      await apply(want);
      await checkOne(want, true);
    }
  } finally {
    // Back to the defaults the following checks expect.
    if ((await uiState()).dockOpen) await command({ cmd: "toggle_dev_tools" });
    await apply({ addressBar: "sidebar", sidebarSide: "left", compact: false, dockSide: "right" });
    await waitFor("dock closed", async () => !(await uiState()).dockOpen);
    bar.close();
    page.close();
  }
  await command({ cmd: "close_tab", id: tab.id });
  await waitFor("layouts tab closed", async () => !(await uiState()).tabs.some((t) => t.id === tab.id));
  if (!sampled) console.log("note: no own display or no ImageMagick; the page's place on screen was not checked");
}, 240000);

// After shutdown.restartInSafeMode: the browser runs in safe mode. Safe mode also
// leaves out themes' layouts and plugins' pieces; no built-in theme has a layout and no
// plugin is installed here, so those parts are covered by unit tests
// (`layout_in_use`, `Consent::replaced`).
export const safeModeOwnLayout = check("safe mode is announced and the window has the browser's own layout", async () => {
  const lines = stderr.slice(beforeSafeMode.length).split("\n").filter((l) => l.startsWith("warning: safe mode:"));
  if (lines.length !== 1) throw new Error(`the safe mode warning was printed ${lines.length} times by this launch`);
  const s = await waitFor("safe mode in the state", async () => { const x = await uiState(); return x.safeMode && x.arrangement && x; });
  const expected = ownArrangement({ ...s.settings, compact: s.compact });
  if (JSON.stringify(s.arrangement) !== JSON.stringify(expected)) throw new Error(`arranged as ${JSON.stringify(s.arrangement)}`);
  // Safe mode takes nothing from the settings: replacements stay as the user left them.
  if (!s.replacements) throw new Error("replacements are off in the state");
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

// What the browser says on standard error when its libcef lacks the keyboard lock patch.
const STOCK_KEYBOARD_LOCK = STOCK_LIBCEF.keyboardLock;

// A page in fullscreen (ADR 0047) has the whole window: the sidebar, the top bar and
// the other page of split view are hidden, and the browser draws a hint naming the site
// over the page for a few seconds. Escape gives the window back even while the page
// holds the keyboard lock, and never reaches the page; so do a dialog of the page and
// a switch to another tab. Opens its own tabs and closes them.
export const pageFullscreen = check("a page in fullscreen has the whole window under the browser's hint; Escape, a dialog or another tab give it back", async () => {
  const url = `${origin}/one.html?fullscreen`;
  const otherUrl = `${origin}/two.html?fullscreen-split`;
  const before = (await uiState()).active;
  await command({ cmd: "open_tab", url: otherUrl });
  const other = await waitFor("second tab", async () => (await uiState()).tabs.find((t) => t.url === otherUrl));
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("fullscreen tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url && !x.loading); });
  const page = new Session((await waitFor("its target", async () => (await targets()).find((t) => t.url === url))).webSocketDebuggerUrl);
  const bar = new Session((await waitFor("top bar", async () => (await targets()).find((t) => t.title === "Browser top bar"))).webSocketDebuggerUrl);
  const fills = "innerWidth === outerWidth && innerHeight === outerHeight";
  // Chromium grants fullscreen only to a page that has the keyboard focus, which a
  // click into the page gives it (activating the tab with the focus did not on Xvfb).
  const enter = async () => {
    await command({ cmd: "activate", id: tab.id, focus: true });
    const box = pageOnScreen();
    if (box) await nativeClickWindow({ x: box[0] + box[2] / 2, y: box[1] + box[3] / 2 });
    else console.log("note: no own display or ImageMagick; the page was not clicked to take the focus");
    await waitFor("the page focused", () => page.eval("document.hasFocus()"));
    const entered = await page.eval(`document.documentElement.requestFullscreen().then(() => true, (e) => String(e))`, true);
    if (entered !== true) throw new Error(`fullscreen refused: ${entered}`);
    await waitFor("the page fills the window", () => page.eval(fills));
    await waitFor("sidebar and top bar hidden", async () => (await ui.eval("document.visibilityState")) === "hidden" && (await bar.eval("document.visibilityState")) === "hidden");
  };
  // Left fullscreen, and the browser's regions are back; a page still on screen is back
  // inside them.
  const left = (how, { onScreen = true } = {}) => waitFor(`fullscreen left (${how})`, async () =>
    !(await page.eval("!!document.fullscreenElement")) && (!onScreen || !(await page.eval(fills))) && (await ui.eval("document.visibilityState")) === "visible" && (await bar.eval("document.visibilityState")) === "visible");
  let split = null;
  // Escape as the browser sees a key press (DevTools' keyDown is not one).
  const escape = async () => {
    if (keyboard) return keyboard.press("Escape");
    for (const type of ["rawKeyDown", "keyUp"]) await page.send("Input.dispatchKeyEvent", { type, key: "Escape", code: "Escape", windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 });
  };
  let locked = false;
  // The real keyboard where there is one; taking it gives the window the system's focus,
  // without which no page in it has the focus.
  const keyboard = display && findProgram("xdotool") ? nativeKeyboard() : null;
  try {
    await page.eval(`document.documentElement.style.background = "${PAGE_COLOUR}"; window.escapes = 0; addEventListener("keydown", (e) => { if (e.key === "Escape") escapes++; }); true`);
    await enter();
    // The hint, centred near the top, over the page whose colour fills the window up
    // to its bottom corner; gone a few seconds later (crates/app/src/ui/fullscreen.rs).
    const [width, height] = await page.eval("[outerWidth, outerHeight]");
    const points = [[Math.round(width / 2), 44], [4, height - 4]];
    const shown = screenColours(points);
    if (shown) {
      const colour = PAGE_COLOUR.slice(1);
      if (shown[1] !== colour) throw new Error(`the page does not reach the window's corner: ${shown[1]}`);
      if (shown[0] === colour) throw new Error("no hint over the page");
      await waitFor("the hint gone", () => screenColours(points)[0] === colour, 8000);
    } else {
      console.log("note: no own display or ImageMagick; the fullscreen hint was not looked at");
    }

    // Escape with the real keyboard, after the page asked for the keyboard lock: a stock
    // libcef grants it, the patched one refuses it (ADR 0052); Escape leaves either way.
    const refused = !stderr.includes(STOCK_KEYBOARD_LOCK);
    locked = (await page.eval("navigator.keyboard.lock().then(() => true, (e) => String(e))")) === true;
    if (locked && refused) throw new Error("the page locked the keyboard although the libcef refuses keyboard lock");
    if (!locked && !refused) throw new Error("the page could not lock the keyboard");
    if (!keyboard) console.log("note: no own display or xdotool; Escape was sent through DevTools, past the keyboard lock");
    await escape();
    await left("Escape");
    if ((await page.eval("escapes")) !== 0) throw new Error("the page saw the Escape that left fullscreen");
    await page.eval("navigator.keyboard.unlock(), true");
    locked = false;

    // A dialog is asked in the sidebar: the page leaves fullscreen to show it.
    await enter();
    await page.eval(`setTimeout(() => { window.answered = confirm("Still there?"); }, 0); true`);
    const prompt = await waitFor("the page's dialog", async () => (await uiState()).prompt);
    if (prompt.kind !== "confirm") throw new Error(`asked ${JSON.stringify(prompt)}`);
    await waitFor("sidebar shown for the dialog", async () => (await ui.eval("document.visibilityState")) === "visible");
    await command({ cmd: "answer_prompt", id: prompt.id, accept: false, text: "" });
    await left("dialog");

    // In split view, the other page is hidden and comes back.
    await command({ cmd: "split_with", id: other.id });
    await waitFor("split", async () => (await uiState()).split === other.id);
    split = new Session((await waitFor("other target", async () => (await targets()).find((t) => t.url === otherUrl))).webSocketDebuggerUrl);
    await enter();
    await waitFor("the other page hidden", async () => (await split.eval("document.visibilityState")) === "hidden");
    await escape();
    await left("Escape in split view");
    await waitFor("the other page back", async () => (await split.eval("document.visibilityState")) === "visible");
    if ((await uiState()).split !== other.id) throw new Error("split view ended with fullscreen");

    // Another tab ends it.
    await enter();
    await command({ cmd: "activate", id: before, focus: true });
    await left("another tab", { onScreen: false });
  } finally {
    if (locked) await page.eval("navigator.keyboard.unlock(), true");
    page.close();
    bar.close();
    split?.close();
    if ((await uiState()).split !== null) await command({ cmd: "close_split" });
    for (const id of [tab.id, other.id]) {
      if ((await uiState()).tabs.some((t) => t.id === id)) await command({ cmd: "close_tab", id });
    }
    await command({ cmd: "activate", id: before, focus: true });
  }
});

// The gap a stock libcef leaves is said in the window at every start, not only on
// standard error (the harness dismisses the notice after each start and keeps the first
// one it saw); the patched libcef shows none.
export const keyboardLockSaid = check("a stock libcef says in the window that pages in fullscreen can keep the browser's shortcuts", async () => {
  if (stderr.includes(STOCK_KEYBOARD_LOCK)) {
    if (!keyboardLockNotice?.includes("Pages in fullscreen can lock the keyboard and keep the browser's shortcuts and Ctrl+Shift+L")) {
      throw new Error(`the notice at start: ${keyboardLockNotice}`);
    }
  } else if ((await uiState()).notices.some((n) => n.text.includes("lock the keyboard"))) {
    throw new Error("the patched libcef's window says pages can lock the keyboard");
  }
});

// Keyboard lock (ADR 0052): the patched libcef refuses `navigator.keyboard.lock()`, so
// a page that went fullscreen and asked for the lock keeps no key from the browser:
// Ctrl+Shift+L and Ctrl+T pressed on the real keyboard (DevTools' key events pass a
// keyboard lock by) reach the browser, and the page never sees them. With a stock
// libcef such a page receives both and the check is skipped. Opens its own tab and the
// one Ctrl+T opens, and closes both.
export const windowFullscreen = check("F11 makes the window fill the screen with the sidebar still shown, and F11 again gives its size back", async () => {
  // Only a window manager makes a window fullscreen on X11, and the isolated display
  // has none unless one was started on it (_NET_SUPPORTING_WM_CHECK on the root window).
  if (display) {
    if (!findProgram("xprop")) throw new Skipped("needs xprop to tell whether the isolated display has a window manager");
    const root = execFileSync("xprop", ["-root", "_NET_SUPPORTING_WM_CHECK"], { env: { ...process.env, ...display.env }, encoding: "utf8" });
    if (!root.includes("window id")) throw new Skipped("the isolated display has no window manager, which X11 needs to make a window fullscreen");
  }
  // The window's size as the UI page sees it, and the screen's.
  const size = () => ui.eval("JSON.stringify([outerWidth, outerHeight, screen.width, screen.height])").then(JSON.parse);
  const [w, h, sw, sh] = await size();
  if (w === sw && h === sh) throw new Error(`the window already fills the screen (${w}x${h})`);
  await command({ cmd: "run_action", action: "toggle_fullscreen" });
  try {
    await waitFor("the window fills the screen", async () => { const [x, y] = await size(); return x === sw && y === sh; });
    if ((await ui.eval("document.visibilityState")) !== "visible") throw new Error("the sidebar was hidden");
  } finally {
    await command({ cmd: "run_action", action: "toggle_fullscreen" });
  }
  await waitFor(`the window back to ${w}x${h}`, async () => { const [x, y] = await size(); return x === w && y === h; });
});

export const keyboardLockRefused = check("a page that went fullscreen and asked for the keyboard lock keeps neither Ctrl+Shift+L nor Ctrl+T from the browser", async () => {
  if (stderr.includes(STOCK_KEYBOARD_LOCK)) {
    throw needsPatch("needs the libcef keyboard lock patch (patches/cef/keyboard-lock.patch, docs/adr/0052-libcef-refuses-keyboard-lock.md); a stock libcef lets such a page keep the browser's shortcuts");
  }
  if (!display || !findProgram("xdotool")) throw new Skipped("needs the isolated display and xdotool: only real key presses are held by a keyboard lock");
  const url = `${origin}/one.html?keyboard-lock`;
  const before = (await uiState()).active;
  await command({ cmd: "open_tab", url });
  const tab = await waitFor("keyboard lock tab active", async () => { const x = await uiState(); return x.tabs.find((t) => t.id === x.active && t.url === url && !x.loading); });
  const page = new Session((await waitFor("its target", async () => (await targets()).find((t) => t.url === url))).webSocketDebuggerUrl);
  const keyboard = nativeKeyboard();
  let opened = null;
  // Fullscreen as in "a page in fullscreen has the whole window": the page takes the
  // focus with a click, then asks.
  const enter = async () => {
    await command({ cmd: "activate", id: tab.id, focus: true });
    const box = pageOnScreen();
    if (box) await nativeClickWindow({ x: box[0] + box[2] / 2, y: box[1] + box[3] / 2 });
    else console.log("note: no ImageMagick; the page was not clicked to take the focus");
    await waitFor("the page focused", () => page.eval("document.hasFocus()"));
    const entered = await page.eval(`document.documentElement.requestFullscreen().then(() => true, (e) => String(e))`, true);
    if (entered !== true) throw new Error(`fullscreen refused: ${entered}`);
    await waitFor("the page fills the window", () => page.eval("innerWidth === outerWidth && innerHeight === outerHeight"));
  };
  const seen = () => page.eval("JSON.stringify(window.keysSeen)");
  try {
    // The page takes both shortcuts' key presses if it gets them, as a page that means
    // to keep them would (the modifiers' own presses reach every page).
    await page.eval(`document.documentElement.style.background = "${PAGE_COLOUR}"; window.keysSeen = [];
      addEventListener("keydown", (e) => { if (e.ctrlKey && (e.code === "KeyL" || e.code === "KeyT")) { keysSeen.push(e.code); e.preventDefault(); e.stopImmediatePropagation(); } }, true); true`);
    await enter();
    const lock = await page.eval("navigator.keyboard.lock().then(() => 'locked', (e) => e.name)");

    // The escape chord: out of fullscreen, under the browser's own lock card.
    keyboard.press("ctrl+shift+l");
    await waitFor("Ctrl+Shift+L reached the browser", async () => !(await page.eval("!!document.fullscreenElement")) && (await uiState()).card?.card === "lock");
    if ((await seen()) !== "[]") throw new Error(`the page saw ${await seen()}`);
    await press(surf, "Escape");
    await waitFor("lock card closed", async () => (await uiState()).card === null);

    // An ordinary shortcut, in fullscreen again: Ctrl+T opens a tab.
    await enter();
    const tabs = (await uiState()).tabs.map((t) => t.id);
    keyboard.press("ctrl+t");
    opened = await waitFor("Ctrl+T reached the browser", async () => { const x = await uiState(); return x.tabs.find((t) => !tabs.includes(t.id) && t.id === x.active); });
    if ((await seen()) !== "[]") throw new Error(`the page saw ${await seen()}`);
    if (await page.eval("!!document.fullscreenElement")) throw new Error("the page kept fullscreen after Ctrl+T");

    // Last, so that a libcef granting the lock fails on the keys above.
    if (lock === "locked") throw new Error("the page locked the keyboard");
  } finally {
    await page.eval("navigator.keyboard.unlock(), true");
    page.close();
    for (const id of [opened?.id, tab.id]) {
      if (id !== undefined && (await uiState()).tabs.some((t) => t.id === id)) await command({ cmd: "close_tab", id });
    }
    await command({ cmd: "activate", id: before, focus: true });
  }
});
