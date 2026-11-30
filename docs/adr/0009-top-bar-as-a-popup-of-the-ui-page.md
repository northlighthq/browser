# 0009. Top bar as a popup of the UI page

Status: Proposed
Date: 2026-11-30

## Context

The address bar and the navigation buttons can be placed in a bar above the pages
instead of the sidebar. The interface is one HTML page in one CEF browser view (see
0002), and a browser view is one rectangle: with the sidebar kept for the tabs, the
interface needs a second region, and nothing may be drawn over the page area.

Options considered:

- A second browser view loading the UI page or a page of its own. Each top-level
  browser starts in its own browsing instance; the split view divider, built this way,
  runs in a renderer process of its own. It would cost one renderer and a second copy
  of the interface's script and state, kept in step over the bridge.
- An overlay view (`add_overlay_view`) holding the bar. Chromium hit-tests the view
  tree once per overlay on every pointer motion (see the corner masks in `corners.rs`),
  and the bar would still need a browser of its own.
- The whole window as the UI view with the pages as overlays: every page view would
  become an overlay, with the same cost, and focus, drag and drop and the corner masks
  would all change.
- A window opened by the UI page with `window.open`, which CEF Views lets the client
  place in its own layout (`BrowserViewDelegate::on_popup_browser_view_created`). A
  blank popup of a page is in the page's browsing instance and inherits its origin and
  Content-Security-Policy, so it stays in the page's renderer process and the page can
  draw into its document directly.

Measured on the debug build (the browser's process tree in `/proc`, one tab, split view
off): 2 renderer processes before the top bar opened and 2 with it.

## Decision

The top bar is a popup of the UI page, opened with `window.open("", "browser-top-bar")`
and placed by the browser in a column above the content panel. The sidebar view keeps
the full window height, so moving the sidebar to the other side only reorders the
window's two children.

- `UiLifeSpanHandler::on_before_popup` allows this popup: from the UI page's main
  frame, a blank URL with that window name, while the address bar is set to the top
  and no top bar exists. The only other window it allows is the UI page's surface for
  menus (ADR 0006), under the same conditions and once. Everything else stays blocked.
- The popup gets its own client: it shows only `about:blank`, opens nothing, has the
  keyboard shortcuts and no extra info, so the renderer does not inject the bridge into
  it. The UI page renders the bar's contents into its document with the same Solid
  state, copies its style elements (allowed by the inherited policy's hashes) and
  registers Solid's delegated events on that document.
- Chromium's popup blocker allows `window.open` only during a user gesture, and the
  bar must also open at startup. The browser process asks the UI page to open it by
  running `openTopBar()` through DevTools (`Runtime.evaluate` with `userGesture`) on
  the UI browser, and checks the answer. The popup blocker stays on for web pages.
- The bar is opened the first time it is needed and hidden, not closed, when the
  address bar moves back, so switching is immediate both ways.
- Address-bar suggestions are drawn over the page on the UI page's surface, the
  overlay that also shows its menus (ADR 0006): the UI page reports the list's place
  below the address field (`PlaceDropdown`) as it grows and shrinks, and the browser
  sizes the surface to it. The surface starts below the field, so its snapshots never
  hold the text being typed, and they are taken again only when the suggestions
  appear, the page under them finishes loading, the tab changes or the window is
  resized; size changes per keystroke reuse them. The keyboard stays in the address
  field; a click on a suggestion moves the focus to the surface, and the UI page keeps
  the field's state until it knows where the focus went.

## Consequences

- No extra renderer process and a single copy of the interface's script and state.
- The page never moves for suggestions; what they cover is frozen while they show.
- If the UI page's renderer process ends, the top bar ends with it.
- The bar depends on CEF placing popups of a browser view in the client's layout and
  on `Runtime.evaluate` granting a user gesture; a CEF bump that changes either breaks
  the top bar, which the end-to-end test covers.
- This changes the process model of the interface and lets the UI page open a window
  (two with the surface of ADR 0006), so it is security-sensitive and needs review by
  both maintainers.
- Revisit if CEF gains a way to draw a view over another, or to open such a popup
  without a gesture.
