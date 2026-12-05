# 0050. The browser UI view in an overlay

Status: Accepted
Date: 2026-12-04

## Context

The window is a column: the top bar, then a row holding the sidebar (the UI page's
browser view) and the page column, laid out by `BoxLayout`s (`shell/window.rs`). The
compact sidebar is a rail of icons. We want it to peek: while the pointer rests on it,
it shows wide over the pages, and narrows back when the pointer leaves, without
moving or resizing the pages under it.

Three ways to draw the sidebar over the pages were considered:

1. Laying the row's children out by hand so that the sidebar overlaps the page column.
   A browser view is drawn by its own native window above the views around it, so a
   view can never draw over a page; and a `BoxLayout` shrinks a child that does not fit
   instead of letting it overlap (see the pitfalls in `CLAUDE.md`).
2. Drawing the wide sidebar into the surface, the overlay the UI page already draws
   menus and cards into (a popup of the UI page, as the top bar is in ADR 0009). The
   sidebar's code queries its own `document` (drags, gestures, the highlight, focus),
   and would act on the wrong document there.
3. Putting the UI view itself in an overlay (`Window::add_overlay_view`), which CEF
   draws above the window's views and browser views. The surface already shows that a
   browser view works in an overlay in CEF 158 and survives moving between overlays
   (`restack_surface`).

## Decision

The UI view lives in an overlay (`adopt_sidebar`). The row holds the sidebar's room, a
plain panel as wide as the sidebar (`SidebarRoomDelegate`); the overlay is placed over
the room whenever the room's layout changes (`place_sidebar`), and covers the whole
window while the settings are open, as the UI view did.

The compact sidebar peeks by widening only the overlay (`peek_sidebar`): the room, the
pages and their layout do not change. The UI page asks for a peek when the pointer
rests on it for 150 ms and ends it when the pointer leaves its view, except while a menu
opened from it is shown (`sidebar/peek.ts`). The overlay widens and narrows with the
dock's spring and durations; the page corners under it are not masked while it peeks.

The overlay is added once the window is shown, before the corner masks, the surface and
the split view's divider, so those stay above it. When the UI browser closes, the
overlay is destroyed with its view held, as for the surface; leaving the view in a
destroyed overlay made Chromium abort at exit.

## Consequences

- The compact sidebar can peek without laying out the pages, so its motion is cheap:
  only the UI page is resized on each step.
- One more overlay is hit-tested on every pointer motion. Overlays stay few for that
  reason (see the pitfalls in `CLAUDE.md`); this one replaces no view, so the count
  grows by one.
- Code that needs the sidebar's place or width uses the room (its preferred size, its
  side in the row); code that needs the UI page's view (focus, anchoring cards and
  menus) still uses the UI view, which keeps its screen bounds in the overlay.
- Anything added later as an overlay is drawn above the sidebar. An overlay that must
  stay below it has to be added before `adopt_sidebar`.
- Revisit if CEF changes how overlays take focus or are hit-tested, if a CEF bump breaks
  a browser view in an overlay, or if Views gains a way to stack a browser view over
  another inside one layout.
