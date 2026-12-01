# 0013. DevTools dock in the browser window

Status: Proposed
Date: 2026-11-30

## Context

"Inspect" in the page menu opened Chromium's DevTools in a window of their own. They
should open inside the browser window, beside or below the page, in a panel of our own
that can later hold more developer tools, and open and close with the interface's
motion. DevTools are offered on throwaway profiles only (`guard::is_throwaway`): on the
real profile, anything able to drive them would reach its cookies and storage.

What CEF 158 does, found by running it (Xvfb, debug build) and reading its sources
(`libcef/browser/views/browser_view_impl.cc`, `chrome/chrome_browser_delegate.cc`,
`chrome/chrome_browser_host_impl.cc`, `chrome/views/chrome_browser_widget.cc`):

- `BrowserHost::show_dev_tools` creates DevTools with Chrome's `DevToolsWindow`, as a
  Chrome-style browser, whatever the inspected browser's style; a delegate asking for
  Alloy style is overridden.
- CEF hands that browser view to `on_popup_browser_view_created` and builds the Chrome
  `Browser` right after, casting the view's widget to `ChromeBrowserWidget`. In our
  Alloy window, or in an overlay, the browser process crashes (SIGSEGV in
  `ChromeBrowserWidget::Init` and `BrowserWidget::GetThemeProvider`). With the window
  made Chrome style, DevTools docked and showed, but the window then belongs to the
  DevTools `Browser`: closing DevTools asks to close the browser window; refusing that
  leaves a dead `Browser` that Chrome's download code reached later (SIGSEGV in
  `DownloadToolbarUIController::UpdateIcon`); removing the view first crashed Chrome's
  tab strip code. A Chrome-style window also holds one such view only.
- DevTools' frontend (`devtools://devtools/bundled/devtools_app.html`) runs in an
  ordinary Alloy browser view and talks to a page over a WebSocket (`?ws=`): shown in a
  tab and pointed at the remote debugging server, it showed the page's elements.
- CEF offers a server for HTTP and WebSocket (`CefServer`), and a page's DevTools
  session to any client in the browser process (`send_dev_tools_message`,
  `add_dev_tools_message_observer`), which the browser already uses for snapshots and
  freezing. That session lives as long as the page: used directly by DevTools, what
  they turned on stayed after they closed (reopened DevTools got no execution contexts
  or scripts; a debugger statement paused the page). A session attached from it
  (`Target.attachToTarget` with `flatten`) is allowed, and detaching it ends what was
  turned on in it.
- Views' `BoxLayout` shrinks a child larger than its room rather than clipping it, so a
  view cannot slide inside a panel at a fixed size.

## Decision

DevTools' frontend is shown in an Alloy browser view of our own in a dock laid out
after the pages. The browser connects it to the inspected page itself, through a
WebSocket server of its own that lives only while those DevTools are open. The window
stays Alloy style.

- **Connection** (`devtools.rs`). One `CefServer` per open DevTools, bound to
  127.0.0.1 on a random port (20000 to 31999, five attempts), with a random 128-bit
  token as the only path it serves. It accepts one WebSocket connection at a time,
  from the `devtools://devtools` origin only, answers 404 to plain HTTP, and shuts down
  when its DevTools close. No remote debugging port is opened.
- **Session.** DevTools get a session of their own, attached to the page from the
  browser's session, and detached when they close. Messages from the frontend must be
  commands with an id; they get that session's id on the way in and lose it on the way
  out. The browser's own requests and their answers stay in its own session and never
  reach the frontend. Commands that reach beyond the inspected page are refused with an
  error answer: attaching to or creating other targets and browser contexts, and the
  `Browser` domain. Through them, DevTools could reach other tabs and the browser's
  interface page, which drives the browser.
- **Their view.** DevTools open in the inspected tab's session, so a private tab's
  DevTools keep nothing on disk either. Only `devtools://` pages load in their main
  frame; web addresses they open become tabs in the inspected tab's session; of our
  shortcuts only the toggle works in them, so that DevTools keep their own keys. Each
  tab can have DevTools; the dock shows the active tab's. Closing a tab, or discarding
  it, closes its DevTools.
- **"Inspect".** Once the frontend has enabled its DOM domain, the browser asks for the
  element under the pointer (`DOM.getNodeForLocation`, in DevTools' session with an id
  above the frontend's) and sends the frontend the event it gets when the user picks
  that element in the page (`Overlay.inspectNodeRequested`).
- **Layout.** The page column holds a stage: `[pages][spacer][dock]`, in a row for a
  dock on the right and in a column for one at the bottom. The dock holds a splitter in
  the gap that faces the pages, then a column with a header above DevTools. The header
  and the splitter are popups of the UI page, opened like the top bar (ADR 0009), so
  they share its renderer and state; the UI page draws them (`ui/src/layout/dock.tsx`). The
  dock is built on throwaway profiles only.
- **Motion.** Opening moves room from the spacer to the dock while their sum stays the
  same, so the pages are laid out once at the start of an opening and once at the end
  of a closing, never on a frame of the motion. The steps follow the interface's spring
  (`--spring` in `styles.css`) with its overshoot cut off, placed by elapsed time from a
  UI-thread task every 8 ms. While the dock moves, DevTools are hidden and the header
  fills the dock, drawing its body and its rounded corners; only the header's small
  document is laid out on each frame. DevTools show again when the dock is at rest.
- **Size.** The dock takes a share of the room in permille on each side, saved in
  `settings.json` (`dock_side`, `dock_width`, `dock_height`) and held to 150..=800 when
  loaded. Dragging the splitter changes it; a double click restores the default.
- **Theme.** DevTools follow the `prefers-color-scheme` media feature. The browser
  emulates it in their browser through the DevTools protocol
  (`Emulation.setEmulatedMedia`) to match its light or dark theme.
- **Appearance.** DevTools get the browser's surfaces, text and divider colours, accent
  and font (`ui/devtools-theme.css`). Options considered:
  - DevTools' own "dynamic theme" (matching Chrome's colours) reads Chrome's colour
    provider (`devtools://theme/colors.css`) and the embedder's host config; our
    frontend has no embedder bindings, and Chrome's colour scheme
    (`RequestContext::set_chrome_color_scheme`) applies to every browser of the
    request context. Not used.
  - A patched frontend (`--custom-devtools-frontend`): a fork of a large, fast-moving
    frontend to rebuild on every CEF bump. Not used.
  - A script in the frontend (`Page.addScriptToEvaluateOnNewDocument`, a render
    process handler): code running in DevTools for what CSS alone does. Not used.
  - A stylesheet of the frontend's document, created through the DevTools protocol on
    the frontend's own browser once it has loaded (`CSS.createStyleSheet`,
    `CSS.setStyleSheetText`, then `CSS.disable`): chosen. It sets DevTools' design
    tokens (`--sys-color-*`, `--default-font-family`) on `:root` with `!important`,
    with a second set for `:root.theme-with-dark-background`. The tokens are read
    through `var()` everywhere, shadow roots included (none redefines them), so DevTools
    follow the light and dark switch by themselves. The fonts are data: URLs inlined by
    the UI build; nothing is loaded from elsewhere, and no script runs in the frontend.
    Syntax, error and warning colours are left as DevTools choose them.
- **Shortcuts and events.** `toggle_dev_tools` is an action of the keymap, bound by
  default to F12 and Ctrl+Shift+I; on the real profile it is refused and the UI says
  why. The dock's commands emit no events: developer tools are not in the event
  catalog.

## Consequences

- DevTools open inside the window, on either side, with the interface's motion, one per
  tab, and the panel around them is ours to extend.
- The browser listens on a local port while DevTools are open. Any local program can
  reach that port; it needs the 128-bit token, which only the DevTools browser's
  address holds, and the DevTools origin, which a program can send. This is less open
  than Chromium's remote debugging port (no token, every page), but it is a new
  listening socket, on throwaway profiles only, and it needs both maintainers' review.
- The frontend runs without Chromium's embedder bindings (`InspectorFrontendHost` is
  its stub): features that need them, such as saving files or "Open in new window" for
  DevTools themselves, behave as in a remotely debugged browser, and the refused
  commands are missing (for example inspecting another target from the Application
  panel). This is not yet checked feature by feature.
- DevTools' appearance relies on the names of their design tokens in Chromium 158
  (`--sys-color-*`, `--default-font-family`, the `theme-with-dark-background` class).
  A CEF bump that renames them leaves DevTools in Chromium's appearance; the dock's
  end-to-end check reads DevTools' drawn background and font in both themes to catch
  it. Their layout and behaviour stay Chromium's. Inter is wider than DevTools' own
  font, so narrow toolbars shorten more labels.
- DevTools depend on Chromium allowing a page's session to attach a session to its own
  target; a CEF bump must rerun the dock's end-to-end check, which fails if closed
  DevTools leave the debugger on.
- DevTools of a background tab stay alive while hidden, with their renderer and server.
