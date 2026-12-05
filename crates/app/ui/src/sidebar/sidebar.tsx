// The sidebar: the address bar (unless it is in the top bar), the find bar, the pinned
// tabs and the tab list, the sheets and prompts that rise from its bottom, the link
// status and the footer.

import { createEffect, on, onCleanup, onMount, Show } from "solid-js";
import { send } from "../app/bridge";
import { FindBar } from "./findbar";
import { escapeRequest, findOpen, focusAddress, requestAddressFocus, requestFind, setFindStep } from "../app/focus";
import { emptySpaceClicks, runGesture } from "../app/gestures";
import { moveHighlight } from "../app/highlight";
import { SearchIcon } from "../components/icons";
import { onPerform } from "../overlays/menu/actions";
import { menuOpen } from "../overlays/menu/state";
import { Omnibox } from "../omnibox/omnibox";
import { DownloadsSheet } from "../sheets/downloads";
import { HistorySheet } from "../sheets/history";
import { TabSearchSheet } from "../sheets/tabsearch";
import {
  CrashLoopSheet,
  LockedSavesSheet,
  NoticeSheet,
  PluginNoticeSheet,
  PromptSheet,
  RestoreSheet,
  SessionSheet,
  UpdateSheet,
  UpdateStaleSheet,
  WarningSheet,
} from "../sheets/prompt";
import { createSheet, SHEET_CLOSE_MS, SIDEBAR_MOTION_MS } from "../sheets/sheet";
import { WorkspacesSheet } from "../sheets/workspaces";
import { PasswordSheetSlot, sheetCard } from "../sheets/passwords";
import { deleteWorkspace, renameWorkspace } from "./spaces";
import { placed, status, ui } from "../app/store";
import { NewTabRow } from "./tablist/newtab";
import { TabsDivider } from "./tablist/divider";
import { ClearNotice } from "./clearnotice";
import { PinnedGrid } from "./tablist/pinned";
import { TabRows } from "./tablist/rows";
import { acceptsRows, dropInList, rowsMoving, setSlot, shownTabs, slotFromY, viewedWorkspace } from "./tablist/state";
import { target } from "../app/interact";
import { topBarShown } from "../layout/topbar";
import { Footer } from "./footer";
import { SkipNotice } from "./skipnotice";
import { PluginSlot, WidgetLibrary } from "../plugins/slot";
import { setLayoutMode } from "../plugins/state";

export function Sidebar() {
  const downloads = createSheet();
  let panel: HTMLElement | undefined;
  // Absent while the layout in use does not place the downloads button.
  let downloadsButton: HTMLButtonElement | undefined;
  const setCompact = (compact: boolean) => send({ cmd: "set_compact", compact });
  const emptyClicks = emptySpaceClicks();

  // The compact sidebar is too narrow for the address bar, the find bar, sheets and
  // prompts: anything that needs them widens it first (the top bar has its own room).
  createEffect(on(focusAddress, () => ui.compact && !topBarShown() && setCompact(false), { defer: true }));
  // The escape chord's lock card opens from the address bar, which needs the room too.
  createEffect(on(escapeRequest, () => ui.compact && !topBarShown() && setCompact(false), { defer: true }));
  createEffect(() => {
    if (ui.compact && (findOpen() || ui.prompt || (sheetCard() && !ui.settingsOpen))) setCompact(false);
  });

  // One highlight for the active tab that slides between rows instead of each row
  // painting its own background (see highlight.ts).
  // While rows move under a drag, it belongs to the active tab, not to a slot: the active
  // row paints it and it is hidden (styles/tabs.css); the landing puts it back (tablist/glide.ts).
  let list!: HTMLDivElement;
  let highlight!: HTMLSpanElement;
  const placeHighlight = () => {
    if (rowsMoving()) return;
    const row = list.querySelector<HTMLElement>(`.tab[data-id="${ui.active}"]`);
    // The density changes the row's height without moving any row: the highlight
    // follows the active row's size.
    if (row && row !== watchedRow) {
      if (watchedRow) rowResize.unobserve(watchedRow);
      watchedRow = row;
      rowResize.observe(row);
    }
    moveHighlight(highlight, row);
  };
  let watchedRow: HTMLElement | undefined;
  const rowResize = new ResizeObserver(() => placeHighlight());
  createEffect(() => {
    // Track what moves the active row: the active id, the tab order and the layout.
    void ui.active;
    void ui.compact;
    void findOpen();
    void shownTabs().map((t) => `${t.id}:${t.pinned}:${t.group}`).join();
    void ui.groups.map((g) => `${g.id}:${g.collapsed}`).join();
    void rowsMoving();
    queueMicrotask(placeHighlight);
  });
  // The list's size, and the rows' together: a row added, or a closing row that shrinks
  // and goes, moves the rows below it without resizing the active one.
  const resize = new ResizeObserver(placeHighlight);
  onMount(() => {
    resize.observe(list);
    const rows = list.querySelector<HTMLElement>(".tabs");
    if (rows) resize.observe(rows);
    else console.error("the tab list has no rows container; the highlight may lag behind added or closed tabs");
  });

  // Switching workspaces slides the tab list in from the side of the new workspace (by
  // its place in the switcher); coming back from the settings fades the sidebar in.
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  createEffect(
    on(
      viewedWorkspace,
      (now, before) => {
        if (before === undefined || reduced.matches) return;
        const at = (id: number) => ui.workspaces.findIndex((w) => w.id === id);
        const from = at(now) > at(before) ? 28 : -28;
        list.animate(
          [
            { transform: `translateX(${from}px)`, opacity: 0 },
            { transform: "none", opacity: 1 },
          ],
          { duration: 240, easing: "cubic-bezier(0.2, 0.8, 0.2, 1)" },
        );
      },
      { defer: true },
    ),
  );
  onMount(() => {
    if (reduced.matches) return;
    document.body.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: "ease-out" });
  });
  onCleanup(() => {
    resize.disconnect();
    rowResize.disconnect();
  });

  const spaces = createSheet();
  let spacesPanel: HTMLElement | undefined;
  let spacesButton: HTMLButtonElement | undefined;
  const history = createSheet();
  let historyPanel: HTMLElement | undefined;
  const tabSearch = createSheet();
  let tabSearchPanel: HTMLElement | undefined;
  const hideAll = () => {
    downloads.hide();
    spaces.hide();
    history.hide();
    tabSearch.hide();
  };
  // A sheet needs the wide sidebar. From the compact one, the sidebar widens first and
  // the sheet rises once it has its width; when the last sheet has gone down, the
  // sidebar narrows again, unless the user changed it meanwhile.
  let widenedForSheet = false;
  let pendingSheet: (() => void) | undefined;
  createEffect(on(() => ui.compact, (compact) => compact && (widenedForSheet = false), { defer: true }));
  const showWide = (show: () => void) => {
    if (!ui.compact) {
      pendingSheet = undefined;
      show();
      return;
    }
    const waiting = pendingSheet !== undefined;
    pendingSheet = show;
    if (waiting) return;
    widenedForSheet = true;
    setCompact(false);
    setTimeout(() => {
      const next = pendingSheet;
      pendingSheet = undefined;
      next?.();
    }, SIDEBAR_MOTION_MS);
  };
  createEffect(
    on(
      () => downloads.open() || spaces.open() || history.open() || tabSearch.open(),
      (anyOpen) => {
        if (anyOpen || !widenedForSheet) return;
        setTimeout(() => {
          if (!widenedForSheet || downloads.open() || spaces.open() || history.open() || tabSearch.open() || pendingSheet) return;
          widenedForSheet = false;
          setCompact(true);
        }, SHEET_CLOSE_MS);
      },
      { defer: true },
    ),
  );
  const showSpaces = () =>
    showWide(() => {
      downloads.hide();
      history.hide();
      tabSearch.hide();
      spaces.show();
    });
  const showDownloads = () =>
    showWide(() => {
      spaces.hide();
      history.hide();
      tabSearch.hide();
      downloads.show();
    });
  const showHistory = () =>
    showWide(() => {
      spaces.hide();
      downloads.hide();
      tabSearch.hide();
      history.show();
    });
  const showTabSearch = () =>
    showWide(() => {
      spaces.hide();
      downloads.hide();
      history.hide();
      tabSearch.show();
    });
  // A download the browser warns about opens the sheet, once for each download.
  const warned = new Set<number>();
  createEffect(() => {
    const fresh = ui.downloads.filter((d) => d.warning !== null && !warned.has(d.id));
    for (const d of fresh) warned.add(d.id);
    if (fresh.length > 0) showDownloads();
  });
  // Menu entries that need the workspaces sheet open; it renders before the next task.
  onPerform("workspace.manage", showSpaces);
  onPerform("history.show", showHistory);
  onPerform("tabs.search", showTabSearch);
  onPerform("downloads.show", showDownloads);
  // F3 and Ctrl+G step through the matches, or open the find bar when it is closed.
  const stepFind = (forward: boolean) => (findOpen() ? setFindStep({ forward }) : requestFind());
  onPerform("find.next", () => stepFind(true));
  onPerform("find.previous", () => stepFind(false));
  onPerform("widgets.arrange", () => setLayoutMode(true));
  onPerform("workspace.rename", (target) => {
    showSpaces();
    if (target?.kind === "workspace") setTimeout(() => renameWorkspace(target.id));
  });
  onPerform("workspace.delete", (target) => {
    if (target?.kind !== "workspace") return;
    showSpaces();
    setTimeout(() => deleteWorkspace(target.id));
  });

  // Close sheets and menus on any click outside them. Clicks on the page never reach
  // this document, but they take focus from it, which `blur` reports.
  const onPointerDown = (e: PointerEvent) => {
    const target = e.target as Element;
    if (!(downloads.held() || panel?.contains(target) || downloadsButton?.contains(target))) downloads.hide();
    if (!(history.held() || historyPanel?.contains(target) || target.closest(".menu"))) history.hide();
    if (!(tabSearch.held() || tabSearchPanel?.contains(target) || target.closest(".menu"))) tabSearch.hide();
    // A choice in a menu can open the workspaces sheet: the click that made it does
    // not count as a click outside.
    if (!(spaces.held() || spacesPanel?.contains(target) || spacesButton?.contains(target) || target.closest(".menu"))) spaces.hide();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") hideAll();
  };
  document.addEventListener("pointerdown", onPointerDown);
  document.addEventListener("keydown", onKeyDown);
  // The focus moving into a menu opened from a sheet does not close the sheet.
  const onBlur = () => {
    if (menuOpen()) return;
    if (!downloads.held()) downloads.hide();
    if (!spaces.held()) spaces.hide();
    if (!history.held()) history.hide();
    if (!tabSearch.held()) tabSearch.hide();
  };
  window.addEventListener("blur", onBlur);
  onCleanup(() => {
    document.removeEventListener("pointerdown", onPointerDown);
    document.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("blur", onBlur);
  });
  // The browser's own sheets about the last runs come before the other notices.
  const sessionSheets = () => ui.sessionRestore.crashLoop !== null || (ui.sessionRestore.offer?.shown ?? false);

  return (
    <>
      <Show when={placed("sidebar", "omnibox")}>
        <Omnibox />
        <button class="icon compact-only" title="Search or type a URL (Ctrl+L)" aria-label="Search or type a URL" onClick={requestAddressFocus}>
          <SearchIcon />
        </button>
      </Show>
      <Show when={findOpen()}>
        <FindBar />
      </Show>
      <WidgetLibrary />
      <PluginSlot placement="sidebar.top" />
      <PluginSlot placement="sidebar.compact" />
      <PinnedGrid />
      <TabsDivider />
      <div
        class="list"
        classList={{ moving: rowsMoving() }}
        ref={list}
        data-autoscroll
        // Middle-click and double-click on empty space run their gesture's binding. The
        // middle press itself is kept from scrolling or moving the focus.
        onMouseDown={(e) => emptyClicks.press(e) && e.button === 1 && e.preventDefault()}
        onAuxClick={(e) => emptyClicks.middle(e) && runGesture("sidebar_empty_middle_click")}
        onDblClick={(e) => emptyClicks.double(e) && runGesture("sidebar_empty_double_click")}
      >
        <span ref={highlight} class="highlight" aria-hidden="true" />
        {/* Above the tabs or after the last one (Appearance settings); placed in the
            document there, so the keyboard reaches it in the order it is seen. */}
        <Show when={ui.settings.newTabPosition === "top"}>
          <NewTabRow />
        </Show>
        <TabRows />
        <Show when={ui.settings.newTabPosition === "bottom"}>
          <NewTabRow />
        </Show>
        {/* The room below the tabs: a drop there puts rows at the end of the list. */}
        <div
          class="tabs-end"
          ref={(el) =>
            target(el, {
              accepts: acceptsRows,
              over: (p, _x, y) => setSlot(slotFromY(y, p)),
              drop: (p, _x, y) => dropInList(p, y),
            })
          }
        />
      </div>
      <DownloadsSheet sheet={downloads} ref={(el) => (panel = el)} />
      <HistorySheet sheet={history} ref={(el) => (historyPanel = el)} />
      <TabSearchSheet sheet={tabSearch} ref={(el) => (tabSearchPanel = el)} />
      <WorkspacesSheet sheet={spaces} ref={(el) => (spacesPanel = el)} />
      <Show when={ui.prompt} keyed>
        {(prompt) => <PromptSheet prompt={prompt} />}
      </Show>
      <Show when={!ui.prompt && ui.warning} keyed>
        {(warning) => <WarningSheet warning={warning} />}
      </Show>
      <Show when={!ui.prompt && !ui.warning && ui.notice}>{(notice) => <NoticeSheet notice={notice()} />}</Show>
      <Show when={!ui.prompt && !ui.warning && !ui.notice && ui.sessionRestore.crashLoop}>
        {(failures) => <CrashLoopSheet failures={failures()} />}
      </Show>
      <Show when={!ui.prompt && !ui.warning && !ui.notice && !ui.sessionRestore.crashLoop && ui.restoreOffer} keyed>
        {(offer) => <RestoreSheet offer={offer} />}
      </Show>
      <Show
        when={
          !ui.prompt &&
          !ui.warning &&
          !ui.notice &&
          !ui.sessionRestore.crashLoop &&
          !ui.restoreOffer &&
          ui.sessionRestore.offer?.shown &&
          ui.sessionRestore.offer
        }
        keyed
      >
        {(offer) => <SessionSheet offer={offer} />}
      </Show>
      <Show when={!ui.prompt && !ui.warning && !ui.notice && !sessionSheets() && !ui.restoreOffer && ui.lockedSaves} keyed>
        {(saves) => <LockedSavesSheet saves={saves} />}
      </Show>
      <Show
        when={
          !ui.prompt &&
          !ui.warning &&
          !ui.notice &&
          !sessionSheets() &&
          !ui.restoreOffer &&
          !ui.lockedSaves &&
          !ui.update &&
          !ui.updateStale &&
          ui.pluginNotices.at(-1)
        }
        keyed
      >
        {(notice) => <PluginNoticeSheet notice={notice} />}
      </Show>
      {/* The browser's own, before the plugins' notices. */}
      <Show when={!ui.prompt && !ui.warning && !ui.notice && !sessionSheets() && !ui.restoreOffer && !ui.lockedSaves && ui.update} keyed>
        {(update) => <UpdateSheet update={update} />}
      </Show>
      <Show
        when={
          !ui.prompt &&
          !ui.warning &&
          !ui.notice &&
          !sessionSheets() &&
          !ui.restoreOffer &&
          !ui.lockedSaves &&
          !ui.update &&
          ui.updateStale
        }
        keyed
      >
        {(stale) => <UpdateStaleSheet stale={stale} />}
      </Show>
      {/* Over the others: what it asks for is what the user just did. */}
      {/* While the settings are open, their column shows it instead. */}
      <Show when={!ui.settingsOpen}>
        <PasswordSheetSlot />
      </Show>
      <Show when={ui.split !== null}>
        <button class="chip" title="Show one page" onClick={() => send({ cmd: "close_split" })}>
          Close split view
        </button>
      </Show>
      <PluginSlot placement="sidebar.bottom" />
      <Show when={ui.skipNotice} keyed>
        {(notice) => <SkipNotice notice={notice} />}
      </Show>
      <Show when={!ui.skipNotice && ui.clearNotice} keyed>
        {(notice) => <ClearNotice notice={notice} />}
      </Show>
      <span class="status" classList={{ visible: status() !== "" }} title={status()} aria-live="polite">
        {status()}
      </span>
      <PluginSlot placement="status" />
      <PluginSlot placement="footer" />
      <Footer
        downloads={downloads}
        spaces={spaces}
        showSpaces={showSpaces}
        showDownloads={showDownloads}
        downloadsRef={(el) => (downloadsButton = el)}
        spacesRef={(el) => (spacesButton = el)}
      />
    </>
  );
}
