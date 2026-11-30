# 0014. Top bar as the window's title bar

Status: Proposed
Date: 2026-11-30

## Context

ADR 0009 made the top bar a popup of the UI page, shown above the pages only while the
address bar is set to the top. The window kept the system's frame, so on Windows a
native title bar of about 32 DIP sat above the browser's own bar and the sidebar, and
the navigation buttons sat in the sidebar or the top bar depending on that setting.

Laying overlays out on Windows also showed that the window's own bounds include its
native frame: overlays placed from them (page corners, the menu surface, the split
view divider) were shifted by the frame's size.

CEF Views can make a window frameless (`WindowDelegate::is_frameless`). A browser view
then reports the regions its page marks `app-region: drag` (`DragHandler`), and
`Window::set_draggable_regions` turns them into the window's title bar: on Windows the
system moves the window, snaps it and maximizes it on a double-click there. Resizing by
the window's edges keeps working.

## Decision

The top bar is always shown, across the whole window above the sidebar and the pages,
and acts as the window's title bar. It holds the sidebar toggle, home, back, forward and
reload at the left, the address field in the middle when the address bar is set to the
top, and, on a frameless window, minimize, maximize and close at the right. Its empty
space is a draggable region.

- The window is frameless on Windows only. On Linux the frame stays the compositor's:
  Wayland compositors decorate windows themselves, and draggable regions of a CEF
  window there are not verified.
- Only the top bar's browser reports draggable regions to the window; they are in the
  window's coordinates because the bar sits at its top left across its whole width.
- Views and overlays are placed relative to the window's client area
  (`client_area_bounds_in_screen`), never its bounds.
- The address bar setting chooses where the address field is; the top bar no longer
  appears and disappears with it.

## Consequences

- One row of chrome less on Windows, and the navigation buttons have one place.
- The top bar costs no renderer (ADR 0009), but it is now always present, so the
  sidebar's height is the window's less `TOP_BAR_HEIGHT`.
- The window buttons are ours: they follow the system's layout (top right, close in red
  on hover) but not its accessibility features such as Snap Layouts on hovering the
  maximize button.
- Revisit if CEF changes how frameless windows report draggable regions, or if Linux
  should get the same title bar (it needs verification on X11 and Wayland first).
