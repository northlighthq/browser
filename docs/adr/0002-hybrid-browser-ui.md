# 0002. Browser UI in HTML on CEF Views, with native overlays

Status: Proposed
Date: 2026-11-29

## Context

The browser's own interface (sidebar, address bar, tabs, downloads, prompts) has to be
drawn by the browser: CEF's Alloy style, which a custom tab strip requires, shows none
of Chrome's UI. Two ways were considered:

- A native toolkit (GPUI, GTK4, iced, Slint) drawing the whole window. Embedding a CEF
  browser as a child of a foreign native window is unsupported on Wayland, so every
  tab would need off-screen rendering (OSR). OSR copies each frame (the shared-texture
  path, `on_accelerated_paint`, avoids the copy but is unverified with CEF 158 on
  Linux) and moves input, IME, accessibility, drag and drop, `<select>` popups and
  cursors onto the browser, which would have to reimplement them.
- An HTML page in its own CEF browser view next to the tab views, as the browser
  already did with a single top bar. Firefox draws most of its interface with HTML and
  CSS and Vivaldi draws all of it with web technology, so the approach scales to a full
  browser interface.

What a page in a browser view cannot do: paint over another view (the page area is a
native surface), or extend outside its own rectangle. CEF Views also has no API to
round a view's corners.

## Decision

The interface is an HTML page (SolidJS and TypeScript, see `crates/app/ui/`) in one
Alloy browser view laid out by CEF Views, and everything that must sit on top of the
page area is a native CEF Views overlay (`Window::add_overlay_view`).

- The sidebar is the UI view; the page views sit in a panel with a margin.
- Rounded page corners are native overlay panels: per corner row, an opaque strip in the
  window colour plus one partly transparent pixel for anti-aliasing (`corners.rs`). They
  are panels, not browser views, so they start no renderer.
- Menus use CEF's native context menu, extended through `ContextMenuHandler`.
- Page dialogs and permission requests are answered in the UI page (a sheet in the
  sidebar), naming the requesting origin; requests the browser cannot describe are
  denied without asking (`prompts.rs`).
- Drag and drop in the sidebar uses the system's native drag and drop, so the dragged
  image shows over the page and outside the window and dropped tabs give their URLs to
  text fields and other applications. Targets are declared in the page (`interact.ts`).
  CEF offers no way to start a native drag from code in windowed mode, so a drag is
  native from its first move. Switching workspace during a drag only shows the other
  workspace's tabs (changing the page views would end the drag).
- Split view's divider is an overlay browser view with a tiny page of its own: Views
  panels get no mouse input, so a draggable divider needs web content. It exists only
  while split view is on (one small renderer) and may send one command, moving the
  split; every other request from it is refused.
- The settings are shown in the UI view laid out over the whole window, with the content
  panel and the corner overlays hidden, so no web content can reach them.
- The window keeps the system frame: CEF offers no resize handles for frameless windows
  on Linux, and a custom title bar would remove resizing.

## Consequences

- Interface work is CSS and TSX with the type checking and CSP the UI build already
  enforces; animations run inside the UI view, and Rust only changes view geometry in
  discrete steps (sidebar width, compact mode).
- The UI view costs a renderer process. Its memory, and that of the corner overlays, is
  UNVERIFIED: it has not been measured with the benchmark in `tools/bench/`.
- Corner overlays are 1 DIP strips: on displays without scaling the anti-aliased edge
  is still visible as steps on close inspection.
- Anything drawn over the page beyond small native shapes (address-bar suggestions,
  large menus) needs a transparent overlay browser view, which is not built yet and
  would add a renderer while shown.
- Revisit if measurements show the UI renderer dominating the browser's memory with
  few tabs, or if CEF gains clipping or frameless resizing on Linux.
