// The sidebar: the address bar (unless it is in the top bar), the find bar, the pinned
// tabs and the tab list, the sheets and prompts that rise from its bottom, the link
// status and the footer.

import { createEffect, on, onCleanup, onMount, Show } from "solid-js";
import { send } from "../bridge";
import { FindBar } from "../findbar";
import { findOpen, focusAddress, requestAddressFocus } from "../focus";
import { emptySpaceClicks, runGesture } from "../gestures";
import { moveHighlight } from "../highlight";
import { SearchIcon } from "../icons";
import { onPerform } from "../menu/actions";
import { menuOpen } from "../menu/state";
import { Omnibox } from "../omnibox/omnibox";
import { DownloadsSheet } from "../sheets/downloads";
import { LockedSavesSheet, NoticeSheet, PromptSheet, RestoreSheet } from "../sheets/prompt";
import { createSheet } from "../sheets/sheet";
import { WorkspacesSheet } from "../sheets/workspaces";
import { deleteWorkspace, renameWorkspace } from "../spaces";
import { status, ui } from "../store";
import { NewTabRow } from "../tablist/newtab";
import { PinnedGrid } from "../tablist/pinned";
import { TabRows } from "../tablist/rows";
import { rowsMoving, shownTabs } from "../tablist/state";
import { topBarShown } from "../topbar";
import { Footer } from "./footer";

export function Sidebar() {
  const downloads = createSheet();
  let panel: HTMLElement | undefined;
  let downloadsButton!: HTMLButtonElement;
  const setCompact = (compact: boolean) => send({ cmd: "set_compact", compact });
  const emptyClicks = emptySpaceClicks();

  // The compact sidebar is too narrow for the address bar, the find bar, sheets and
  // prompts: anything that needs them widens it first (the top bar has its own room).
  createEffect(on(focusAddress, () => ui.compact && !topBarShown() && setCompact(false), { defer: true }));
  createEffect(() => {
    if (ui.compact && (findOpen() || ui.prompt)) setCompact(false);
  });

  // One highlight for the active tab that slides between rows instead of each row
  // painting its own background (see highlight.ts).
  // While rows move under a drag, it belongs to the active tab, not to a slot: the active
  // row paints it and it is hidden (styles/tabs.css); the landing puts it back (tablist/glide.ts).
  let list!: HTMLDivElement;
  let highlight!: HTMLSpanElement;
  const placeHighlight = () => {
    if (rowsMoving()) return;
    moveHighlight(highlight, list.querySelector<HTMLElement>(`.tab[data-id="${ui.active}"]`));
  };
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
  const resize = new ResizeObserver(placeHighlight);
  onMount(() => resize.observe(list));
  onCleanup(() => resize.disconnect());

  const spaces = createSheet();
  let spacesPanel: HTMLElement | undefined;
  let spacesButton: HTMLButtonElement | undefined;
  const hideAll = () => {
    downloads.hide();
    spaces.hide();
  };
  const showSpaces = () => {
    if (ui.compact) setCompact(false);
    downloads.hide();
    spaces.show();
  };
  const showDownloads = () => {
    if (ui.compact) setCompact(false);
    spaces.hide();
    downloads.show();
  };
  // Menu entries that need the workspaces sheet open; it renders before the next task.
  onPerform("workspace.manage", showSpaces);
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
    if (!(downloads.held() || panel?.contains(target) || downloadsButton.contains(target))) downloads.hide();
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
  };
  window.addEventListener("blur", onBlur);
  onCleanup(() => {
    document.removeEventListener("pointerdown", onPointerDown);
    document.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("blur", onBlur);
  });

  return (
    <>
      <Show when={!topBarShown()}>
        <Omnibox />
        <button class="icon compact-only" title="Search or type a URL (Ctrl+L)" aria-label="Search or type a URL" onClick={requestAddressFocus}>
          <SearchIcon />
        </button>
      </Show>
      <Show when={findOpen()}>
        <FindBar />
      </Show>
      <PinnedGrid />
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
        <NewTabRow />
        <TabRows />
      </div>
      <DownloadsSheet sheet={downloads} ref={(el) => (panel = el)} />
      <WorkspacesSheet sheet={spaces} ref={(el) => (spacesPanel = el)} />
      <Show when={ui.prompt} keyed>
        {(prompt) => <PromptSheet prompt={prompt} />}
      </Show>
      <Show when={!ui.prompt && ui.notice}>{(notice) => <NoticeSheet notice={notice()} />}</Show>
      <Show when={!ui.prompt && !ui.notice && ui.restoreOffer} keyed>
        {(offer) => <RestoreSheet offer={offer} />}
      </Show>
      <Show when={!ui.prompt && !ui.notice && !ui.restoreOffer && ui.lockedSaves} keyed>
        {(saves) => <LockedSavesSheet saves={saves} />}
      </Show>
      <Show when={ui.split !== null}>
        <button class="chip" title="Show one page" onClick={() => send({ cmd: "close_split" })}>
          Close split view
        </button>
      </Show>
      <span class="status" classList={{ visible: status() !== "" }} title={status()} aria-live="polite">
        {status()}
      </span>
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
