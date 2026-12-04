# 0045. Page fullscreen takes the window

Status: Proposed
Date: 2026-12-04

Supersedes the fullscreen part of ADR 0033 ("Fullscreen" and "Keyboard lock" under its
findings, "Fullscreen and keyboard lock" under its decision).

## Context

A page asks for fullscreen with `requestFullscreen()`: a video's fullscreen button, a
slide deck, the PDF viewer's presentation mode (Present in its menu). With CEF's Alloy
style the request resolves and CEF reports it (`CefDisplayHandler::OnFullscreenModeChange`),
but nothing else happens: the tab's view keeps its size and the browser's own interface
stays on screen (ADR 0033). The page believes it is fullscreen; the user sees it in its
usual place, so video players and presentations draw a fullscreen layout into a small
view.

A page that covers the whole window can draw a fake address bar, fake dialogs or a fake
desktop, which is why scam pages use fullscreen. Chrome shows a hint naming the site
("press Esc to exit") and takes Escape for itself, with a long press under keyboard
lock.

What CEF 158 does, found on a throwaway profile (Xvfb, debug build):

- `OnFullscreenModeChange(true)` arrives after the page's promise resolves. The browser
  may then resize the view; `CefBrowserHost::ExitFullscreen(will_cause_resize)` takes
  the page out of fullscreen (the page sees `fullscreenchange`).
- Chromium grants `requestFullscreen()` only with a user activation and only to a page
  that has the keyboard focus: a DevTools `Runtime.evaluate` with `userGesture` was
  refused (`TypeError: not granted`) until the page had the focus.
- Escape reaches `CefKeyboardHandler::OnPreKeyEvent` before the page, also while the
  page holds a keyboard lock (`navigator.keyboard.lock()`).
- Keyboard lock is not what ADR 0033 found. A page that was fullscreen and called
  `navigator.keyboard.lock()` receives every other key press before the browser: the
  browser's shortcuts, Ctrl+Shift+L (the escape chord) included, never reach
  `OnPreKeyEvent`. The lock stays after the page left fullscreen, until the page
  unlocks or navigates. A lock taken by a page that was never fullscreen captures
  nothing. Neither `--disable-features=KeyboardLock`, `SystemKeyboardLock`,
  `--enable-features=KeyboardLockPrompt` nor `--disable-blink-features=KeyboardLock`
  changed this; no permission prompt is asked. The same holds for the build before this
  change, where fullscreen took no window.

## Decision

A page in fullscreen takes the whole window, and the browser keeps the ways out.

- On `OnFullscreenModeChange(true)` the browser hides the sidebar, the top bar, the
  dock and the other page of split view (`set_visible(0)`), drops the page's margins
  and rounded corners, makes the window fullscreen and gives the page the keyboard
  focus. On leaving, it puts back what it hid and gives the window its size again; a
  window the desktop had made fullscreen before stays so.
- For four seconds the browser draws a hint over the top of the page, in the theme's
  surface and text colours: "*site* is full screen. Press Esc to exit." The site is the
  page's host (`a local file`, `this page` for addresses without one); it is a native
  view over the page, which the page cannot cover or read.
- Escape always leaves fullscreen and never reaches the page, from any of the
  browser's views, also under keyboard lock.
- The page loses the window whenever the browser needs its interface: a question of
  that tab (dialog, permission, print), a warning about that tab or about a disguised
  download, another tab, closing the tab, the settings, developer tools, split view
  changes, any shortcut except zoom, and the desktop ending the window's fullscreen.
- A request is refused (the page is sent out of fullscreen at once) when the page is
  not on screen, the settings cover the pages, the tab has a question waiting, or
  another page has the window.
- The escape chord on a page in fullscreen leaves fullscreen as before (ADR 0033).

## Consequences

- Videos, slide decks and the PDF viewer's presentation mode fill the screen. Pages
  that relied on fullscreen not taking the window (none known) now do.
- A scam page can cover the window, as in every browser; the hint, Escape and the
  questions that end fullscreen are the defences. The hint is shown only when
  fullscreen starts, as in Chrome.
- Keyboard lock is a gap this change does not close: after fullscreen, a page with the
  lock receives the escape chord and every shortcut until it leaves the page or
  unlocks (claim in `docs/security/claims.md`, narrowed). Escape still leaves
  fullscreen, and the mouse still reaches the sidebar and the tab's close button
  outside fullscreen. Closing it needs CEF to refuse or cancel keyboard lock (a libcef
  patch, as in ADR 0037) or a release of the lock when fullscreen ends; a script
  calling `navigator.keyboard.unlock()` is not used, since the page can replace it.
  Revisit when CEF exposes keyboard lock requests.
- On Xvfb without a window manager the window keeps its size; the end-to-end check
  therefore asserts that the page fills the window and that the browser's regions are
  hidden, not the window's size. That the window covers the screen on a real desktop,
  and that the desktop ending fullscreen gives the browser its regions back
  (`on_window_fullscreen_transition`), is UNVERIFIED: not yet run on a desktop with a
  window manager.
- A page in a pop-up window of its own is not handled: its fullscreen takes no window.
- `layout.pageFullscreen` in the end-to-end test covers the hint, Escape under keyboard
  lock, a dialog, split view and a tab switch; `ui::fullscreen` covers the hint's text
  and placement.
- Revisit if CEF starts resizing the view itself in Alloy style, or if the desktop's
  fullscreen request is refused often enough that a fullscreen inside the window
  (browser regions hidden, window size unchanged) is the better default.
