# 0006. Context menus: one model, drawn by the UI page or shown natively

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

## Decision

Every menu is built in the browser process from one table of entries
(`menus.rs`): each entry is bound to a built-in action with a stable id
(`menu_actions.rs`), belongs to a context (the contribution points: `tab`, `link`,
`editable`, ...), and is shown when its `when` predicate holds for the facts of what
was right-clicked. The UI page only reports what was right-clicked
(`Command::OpenMenu`); pages and the divider are reported by CEF. Every choice comes
back by item id to one function, `choose_menu_item`, which carries out the action.

The same menu is then shown in one of two ways:

- **Drawn by the UI page** when it fits there: the expanded sidebar (248 DIP) and the
  settings, which cover the window. These menus use the browser's motion (the
  `--spring` curve), icons, colour dots, and submenus that overlap their parent where
  the sidebar is too narrow for both.
- **Native** (`Window::show_menu`) where the UI page cannot draw: web pages, the split
  view divider and the compact sidebar. CEF's own page menu is emptied in
  `on_before_context_menu` and dismissed in `run_context_menu`, so it never appears;
  the UI browser and the divider get the same handlers.

The open menu is part of the state pushed to the UI page (`UiState.menu`), whichever
way it is shown, so the page can mark what it belongs to and tests can read its
items and choose one through `Command::ChooseMenuItem`, which also closes a native
menu that is still open.

## Consequences

- One model for every menu and for future plugin entries; menus never wait for a
  plugin, a renderer or the disk.
- Two looks: page menus are Chromium's native menus, without the browser's spring,
  icons or colour dots, and they follow the system theme, so a light browser theme on
  a dark system shows dark page menus. Menus over pages cost no renderer and no
  overlay, cannot be clipped, and are drawn in a window of their own, outside the
  surface the page draws on.
- The UI page may copy to the clipboard without a gesture of its own
  (`javascript_access_clipboard`), so native menu entries such as "Copy link address"
  work. It may also read the clipboard (`javascript_dom_paste`), which the sidebar's
  clipboard gesture needs (`docs/plugins.md`, section 14); Chromium hands the contents
  over only while the page handles the user's own input. Web pages are unaffected:
  tabs keep Chromium's defaults and cannot read the clipboard.
- "Inspect" (developer tools) appears only on throwaway profiles and is checked
  again when chosen.
- End-to-end tests cover native menus through their state and the choose command,
  not by clicking them; how they look is checked by hand.
- Revisit if CEF Views windows gain translucency (a styled menu window would then
  match the UI page's menus), if `MenuModel` colours start to apply (native menus
  could follow the browser's theme), or if overlays stop being hit-tested on every
  pointer move.
