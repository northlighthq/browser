# 0051. More than one window

Status: Proposed
Date: 2026-12-05

## Context

The browser had one window. Users asked for more than one: to put two sites side by
side on different screens, and to drag a tab out of the window or into another one, as
other browsers allow. Before this change everything the shell kept for the window (its
tabs, layout, dock, overlays, menus and cards) was a single value in `Shell`.

Forces at play:

- Memory is the browser's first goal. Every top-level browser view gets a renderer
  process of its own, and the interface is a browser view (ADR 0002). ADR 0009 avoided
  a second renderer for the top bar by opening it as a blank popup of the UI page.
- CEF Views lets a browser view move from one window to another: tested on X11 with
  CEF 158, removing a tab's view from one window's page area and adding it to another
  window's keeps the same browser and page (no reload, the page's JavaScript state
  stays). Nothing documents this for Wayland.
- The sidebar's drags are native HTML drag and drop (`interact.ts`), so the system
  draws the drag image over other windows and other applications can take the tabs'
  addresses. A page that is not the UI page can start a drag too, with any media type,
  including the one the sidebar uses for tabs.
- Workspaces, groups and containers are browser-wide definitions; tabs belong to a
  workspace.
- The sealed session of ADR 0048 kept the tabs of one window, with a format version.

## Decision

Each window is a full copy of the browser window, with its own interface page, tabs and
layout; tabs move between windows with their browsers; workspaces stay shared and each
window shows one of them. Details:

**State.** `Shell::windows` maps a window id to a `WindowState` holding everything that
was the window's: its tabs (`TabList`), selection, split view, dock, overlays, menus,
cards, the UI page and its popups. What is the browser's stays in `Shell` (tab entries,
workspaces, settings, plugins, the vault). Work that has no window of its own (a notice,
a vault prompt no tab asked for, an import) goes to the window the user last activated.
Handlers find a tab's window when they run, so a tab can change windows.

**One UI page per window, each in its own renderer.** A new window creates its own UI
browser view, as the first window does. The alternative of ADR 0009, opening the new
window's interface as a popup of the first window's UI page, would share one renderer,
but the interface of every window would then depend on the first window's page: closing
the first window would have to keep its UI browser alive, hidden, or move the others'
pages to a new opener, and a stall or crash of that one renderer would take every
window's interface with it. It would also widen what the UI page may open
(`on_before_popup`), which ADR 0009 keeps to two named popups. The extra renderer is
paid only by users who open more than one window, and it can be revisited without
changing the state model.

**Workspaces and windows.** Workspaces, groups and containers are shared by all
windows; each window owns its tabs and shows one workspace of its own
(`WindowState::active_workspace`). Two windows can show the same workspace, each with
its own tabs in it, as in Zen. One workspace per window was considered and rejected:
it would make the workspace switcher meaningless in every window but one, force a
window open for every workspace, and give workspaces two meanings. A tab that moves to
another window keeps its workspace (or takes the workspace it is dropped on) and leaves
its group, because a group's tabs are laid out together in one window's list.

**Moving tabs.** `windows::move_tabs_to_window` takes a tab's view out of its window's
page area and adds it to the other window's, keeping the browser; the tab's DevTools,
fullscreen and split view in the old window close first, because they are views of that
window. A window left without tabs closes.

- *Tear-off*: a tab drag that ends outside the window opens a new window with the
  dragged tabs, placed so that the pointer is over its sidebar and kept on the display
  (`torn_off_bounds`), unless another window's sidebar takes the tabs first. The page
  cannot tell where a drag outside the window landed: on X11 Chromium reports in
  `dropEffect` the last operation a target offered, even after the pointer left every
  target (a drag straight out of the sidebar reports "move", one across the page area
  "copy", both let go over the bare screen). So the dragging page always asks for the
  tear-off, and the browser waits for a drop on another window's sidebar before it
  opens the window. A drop on another application gives it the tabs' addresses and
  also moves the tabs. A window never tears off all its tabs (that would only move the
  window).
- *Drop on another window*: the dragging page tells the browser which tabs the drag
  carries (`StartTabDrag`), and the browser tells the other windows' pages
  (`foreign_drag`). A page accepts a drag from outside only while the browser has told
  it of one and the drag carries the tab media type; it never reads tab ids from the
  drag's data. When it drops, it sends the usual `MoveTabs`, and the browser moves tabs
  of another window only if they are the tabs of the registered drag
  (`take_dragged_tabs`), which the drop consumes. A web page that drags data with the
  tab media type onto a sidebar therefore moves nothing. The dragging page's end and
  the other page's drop come from different renderers in no fixed order, so the
  browser keeps an ended drag for 1 s for a late drop, and a tear-off waits 200 ms for
  one.

**Closing.** Closing a window that is not the last closes its tabs and the browsers of
its interface, waits for them (up to 5 s), then closes the window; its tabs are not
offered by "Reopen closed tab" and leave the saved session. Closing the last window, or
two windows at once that are the last ones, quits as before (session saved, keyring
sealed). "Quit" closes every window through that same exit, so the session keeps all
of them; without it, a user who closes windows one by one would get only the last one
back.

**Session restore.** The sealed session's plaintext has format version 2: version 1
followed by the windows (bounds, the workspace each showed, the tab each showed) and
each tab's window. Version 1 files are still read as one window. Restoring puts the
window that showed the shown tab into the current window and opens the others where
they were, kept on a display that exists. The current window is not moved.

## Consequences

- Users can open windows with Ctrl+N and the menus, and move tabs between windows by
  menu or by dragging; tabs keep their pages when they move.
- Each window costs one more renderer process for its interface. Measured on the debug
  build (the browser's process tree in `/proc`, on Xvfb, a new tab page in each
  window): 2 renderer processes with one window, 4 after Ctrl+N (the second window's
  interface and its new tab). Its memory cost was not measured with the benchmark
  protocol and is UNVERIFIED. One window costs what it cost before.
- The shell's code takes a window id almost everywhere; a function that forgets it
  falls back to the focused window, which shows a menu or card in the wrong window, not
  a crash. `Shell::win` returns an empty window for one that is gone.
- Dragging tabs onto another application now also moves them to a new window.
- On Wayland the page cannot know where the pointer is on the screen: `screenX` and
  `screenY` are 0 in every window, and the `dragend` point is in the coordinates of
  the window that last had the pointer. Measured with real pointer drags
  (`tools/e2e/wayland-drag.mjs`, CEF 158, debug build, stock and patched libcef):
  - mutter 51 (headless) reports the last point inside the window, so a drag let go
    outside ends like one let go at the window's edge and nothing moves. Let go on the
    tab's page or on the top bar, the UI page sees the same events, so the browser
    cannot tell these apart or say anything about it; "Move to new window" in the tab
    menu works there.
  - Hyprland 0.57 (nested in a headless mutter, one and two outputs) reports the
    point past the window's edge, and the tab opens in a new window, which the
    compositor places (Wayland lets no client choose where its window goes).
  - A drop on another browser window's page area reports that window's coordinates,
    so whether the tab tears off depends on the windows' sizes; on X11 it always does.
  Moving a browser view between windows kept the page on both compositors.
- Drags between windows depend on the system delivering a drag from one Chromium
  window to another of the same process; on X11 without a window manager Chromium
  picks the window under the pointer in its own order of its windows, not the stacking
  on screen.
- This changes the process model (one UI renderer per window) and adds a path by which
  one window's page moves another window's tabs, guarded by the drag the browser
  registered. It is security-sensitive and needs review by both maintainers.
- Revisit the renderer per window if users keep many windows open and the measured
  cost matters, or if CEF gains a way to share one interface renderer without tying
  windows to one page.
