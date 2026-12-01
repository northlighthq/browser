# 0006. Context menus: one model, drawn by the UI page over the window

Status: Proposed
Date: 2026-11-30

## Context

Every surface of the browser needs a context menu of its own: tabs, groups,
workspaces, the sidebar, the address bar and other text fields, the settings,
downloads, the split view divider and web pages. Until now there were two unrelated
systems: CEF's default menu for pages (with one added entry) and two menus written by
hand in the UI page. The plugin design (`docs/plugins.md`, section 13, ADR 0005)
requires menus to be data assembled from contributions, evaluated without a round
trip to any plugin.

Constraints on drawing a menu:

- The UI page is a browser view with fixed bounds (ADR 0002). It cannot paint outside
  them: in the compact sidebar it is 52 DIP wide (`COMPACT_SIDEBAR_WIDTH`), and its
  hand-written menus were cut off there. It cannot paint over the page area either.
- Native overlay views (`Window::add_overlay_view`) are hit-tested on every pointer
  move in the window, so the project does not add them for transient UI.
- A spike on 2026-11-30 (CEF 158.0.6, Linux, Wayland, Hyprland; observations, not a
  stored measurement) tried two ways to show a menu over a page:
  - A frameless CEF Views window whose `WindowDelegate::parent_window` sets
    `is_menu`, holding a browser view with a styled HTML menu on a transparent
    background. It opened at the requested screen point, but the window stayed
    opaque: the corners and shadow area outside the menu's rounded rectangle were
    painted as a solid rectangle. `cef_window_delegate.h` and `cef_window.h` have no
    translucency option. It also started an extra renderer process while it was open
    (seen in the process list; its memory is UNVERIFIED). Opening it through `window.open`
    from the UI page (which could share the UI renderer) was not tried, because the
    window would be just as opaque.
  - `Window::show_menu` with a `MenuModel`: Chromium's own menu, drawn with rounded
    corners and a shadow, extending past the window's edge, with keyboard
    navigation, submenus, check and radio items, accelerators and accessibility. No
    process was added. `MenuModel::set_color` had no visible
    effect, and `RequestContext::set_chrome_color_scheme` did not change it: native
    menus follow the system theme, not the browser's light or dark choice.
- DevTools cannot open or click native menus, so end-to-end tests cannot drive them
  directly.
- A second spike on 2026-11-30 (same setup) tried a third way: a blank `window.open`
  popup of the UI page, like the top bar (ADR 0009), whose browser view is the contents
  of a window overlay (`add_overlay_view` with `can_activate`) instead of part of the
  layout. Observations, not stored measurements (debug build, Hyprland, Wayland):
  - The view shows over the pages, takes clicks, typing and the focus, and can be
    hidden and shown, or removed from its overlay and added to a new one, without
    losing its browser. It runs in the UI page's renderer process.
  - Pointer latency (pointer frame to the window's next commit, ydotool moving the
    pointer over a page for 8 s, `WAYLAND_DEBUG`): p50 3.9-4.5 ms with no surface,
    3.9-4.5 ms after a surface was shown and hidden five times, and the same after it
    was removed five times (three interleaved runs each). A hidden overlay costs no
    measurable latency; this machine's spread between runs is larger than any
    difference. One run with the surface left visible outside the window: p50 4.6 ms
    (UNVERIFIED); the surface no longer rests there (see the decision), and its
    resting state, one pixel inside the window, was not measured (UNVERIFIED).
  - A view is opaque (`cef_types.h`, `background_color`), so a menu's rounded corners
    and shadow need what lies under them. `Page.captureScreenshot` of a page's whole
    view (`fromSurface`, PNG, `optimizeForSpeed`) took 170-200 ms on Wayland with the
    window idle, and 35-45 ms when a panel of the window was repainted every 7 ms while
    it was pending: Chromium completes the copy with the window's next frame, which an
    idle Wayland window does not draw. On X11 (Xvfb) it took 17-31 ms either way. A
    large page (Wikipedia, 693x1172 DIP) took 44-80 ms. With `clip`, Chromium resizes
    the page's view and emulates the clipped viewport to take it; the trace showed a
    frame redrawn at the clip's size, so clips are not used.
  - The whole-view image is at the device scale factor and independent of page zoom
    and scroll: checked on Xvfb at scale 1, 1.5 and 2, at 150 % zoom and scrolled.
  - Clicks move the focus into the overlay's view even with `can_activate` off,
    `set_focusable(0)`, or a focus handler (`on_set_focus` is not called for them).
    `Input.setIgnoreInputEvents` on a page also stops the click from moving the focus,
    so it cannot be used to swallow the click that closes a menu.

## Decision

Every menu is built in the browser process from one table of entries
(`menus.rs`): each entry is bound to a built-in action with a stable id
(`menu_actions.rs`), belongs to a context (the contribution points: `tab`, `link`,
`editable`, ...), and is shown when its `when` predicate holds for the facts of what
was right-clicked. The UI page only reports what was right-clicked
(`Command::OpenMenu`); pages and the divider are reported by CEF. Every choice comes
back by item id to one function, `choose_menu_item`, which carries out the action.

Every menu is drawn by the UI page on **the surface**: a blank popup of the UI page,
opened once when the page is ready and kept in a window overlay for the browser's
lifetime. Between menus, and while a menu is drawn into it, it rests as one pixel in
the window's top left corner, in the window's background colour. It is not left
outside the window: CEF 158 hit-tests a visible overlay there as if it were at the
window's top left, at the size its page last had, so the views under that rectangle
stopped taking clicks. It is not hidden either: showing an overlay that can take the
focus takes it. CEF clips an overlay to the window, so the surface's page has its size
only once the surface is moved to its place, and draws at that size a few frames
later; moved and resized in one step, its first frame showed the bare window colour or
its old frame stretched (recorded at 60 frames a second on X11). The UI page therefore
sends the backdrop it drew, with the boxes of the panels drawn over it, as a JPEG with
`ShowSurface`; the browser shows it in the veil, a label button overlay above the
surface, and hides it when the UI page reports its first frame at its size
(`SurfaceDrawn`, one frame after it is shown), or after 300 ms with a warning. A veil
drawn for a size the surface had before does not move the surface: the UI page shows
the newer size with its own veil. Opening animations hold their first frame until
then, and the panels' boxes do not fade or grow in, so the first frame on screen is
the one the veil showed.

- Opening a menu requests snapshots of the views near the pointer (UI, top bar,
  pages, divider) at once, while the UI page draws every panel of the menu out of
  sight and reports their sizes (`LayoutMenu`). The browser places the panels within
  the window (`surface.rs`: open below and right of the pointer, move left or up to
  fit, submenus beside their row or cascading over their parent), once, so no panel
  moves while the menu is open. The surface covers the root panel and the submenus
  open now (`MenuPanels`); panels cast no shadow past their edges, so it covers
  nothing else.
- The browser sends the place at once (`UiSurface`) and the snapshots again when they
  have all arrived; the UI page paints them on a canvas (pages with their rounded
  corners), draws the menu over them, and asks the browser to move the surface onto
  the window (`ShowSurface`) without waiting for them: they show only in a panel's
  corners and beside an open submenu, the window background until they arrive.
  Snapshots that fail or take over 400 ms leave the window background there, with a
  warning.
- The focus moves into the menu and goes back to the view that opened it on Escape
  or a choice. A text field's menu leaves the keyboard in the field.
- The menu closes on Escape, a choice, a click outside it, the focus leaving it, a tab
  or workspace switch, a navigation or scroll of a page it covers (`Page.getLayoutMetrics`
  every 120 ms), a window resize, the tab closing and the settings opening. After its
  closing animation the UI page releases the surface (`ReleaseSurface`), or the
  browser does after 400 ms.
- `Window::show_menu` remains only for when the surface cannot be opened, with a
  warning. CEF's own page menu is emptied in `on_before_context_menu` and dismissed in
  `run_context_menu`, so it never appears.

The open menu is part of the state pushed to the UI page (`UiState.menu`), so the
page can mark what it belongs to and tests can read its items; the surface is a
DevTools target on throwaway profiles, where tests click its rows.

## Consequences

- One model and one look for every menu: the browser's motion, icons, colour dots
  and theme, in the sidebar, the compact sidebar, the top bar, over pages and on the
  divider. No menu is cut off at the sidebar's edge; none can leave the window.
- No extra renderer process: the surface runs in the UI page's.
- Opening a menu waits for its snapshots and one round trip through the UI page. In
  a debug build, from the request to the surface on the window: 60-90 ms on Wayland
  (Hyprland, six page menus over Wikipedia, the screen locked during the run) and
  about 130 ms on X11 (Xvfb, software rendering). These are observations, not stored
  measurements; a release build is UNVERIFIED. What a menu covers is frozen while it
  is open, which is why scrolling and navigation close it.
- Page pixels reach the UI page's renderer. They stay in memory, are never logged or
  written to disk (private tabs included), and are released (`ImageBitmap.close`)
  when the menu closes. They are decoded with `createImageBitmap` and drawn on a
  canvas, so the UI page's Content-Security-Policy is unchanged: no `img-src`,
  `blob:` or `data:` source was added for them.
- The click that closes a menu reaches what is under it (a link activates), except
  on the menu's shadow, which belongs to the surface and swallows it. Pressing the
  right button on a page and releasing it on a menu row does not choose the row: the
  page keeps the pointer until the release.
- Snapshots depend on `Page.captureScreenshot` (a stable DevTools method)
  and on repainting the window while they are pending; a CEF bump that changes either
  slows menus down, which the end-to-end test does not catch.
- The UI page may copy to the clipboard without a gesture of its own
  (`javascript_access_clipboard`), so menu entries such as "Copy link address" work.
  It may also read the clipboard (`javascript_dom_paste`), which the sidebar's
  clipboard gesture needs (`docs/plugins.md`, section 14); Chromium hands the contents
  over only while the page handles the user's own input. Web pages are unaffected:
  tabs keep Chromium's defaults and cannot read the clipboard.
- "Inspect" (developer tools) appears only on throwaway profiles and is checked
  again when chosen.
- This lets the UI page open a second window and gives it page pixels, so it is
  security-sensitive and needs review by both maintainers.
- Revisit if CEF Views windows or browser views gain translucency (the surface would
  need no snapshots), if overlays start to cost pointer latency, or if snapshots stop
  completing quickly.
