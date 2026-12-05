# 0052. libcef refuses keyboard lock

Status: Proposed
Date: 2026-12-05

## Context

ADR 0047 left a gap: a page that was fullscreen and called `navigator.keyboard.lock()`
receives every key press but Escape before the browser, the browser's shortcuts and
the escape chord Ctrl+Shift+L included, until it unlocks or navigates; leaving
fullscreen does not end it. No switch changed this, and no permission is asked.

Why, in the Chromium 158 sources CEF commit `23f1736e` builds:

- `KeyboardLockServiceImpl::RequestKeyboardLock`
  (`content/browser/keyboard_lock/keyboard_lock_service_impl.cc`) passes the request
  to `RenderWidgetHostImpl::RequestKeyboardLock`, which asks
  `WebContentsImpl::RequestKeyboardLock`, which asks the `WebContentsDelegate`. The
  delegate's default (`content/public/browser/web_contents_delegate.cc`) grants every
  request at once. Chrome's `Browser` overrides it with `KeyboardLockController`
  (permission, prompt, release on leaving fullscreen); in Alloy style the delegate is
  CEF's `AlloyBrowserHostImpl`, which does not override it, so the default grants.
- A granted lock is applied by `RenderWidgetHostImpl::LockKeyboard` only while the
  page is fullscreen and focused, which is why a page never fullscreen captures
  nothing. `WebContentsImpl::EnterFullscreenMode` asks the delegate again, and
  `ExitFullscreenMode` only calls `CancelKeyboardLockRequest`, which the default
  ignores, so the lock outlives fullscreen.
- While locked, `RenderWidgetHostViewEventHandler::OnKeyEvent` marks every locked key
  except Escape `skip_if_unhandled`, and such an event bypasses
  `PreHandleKeyboardEvent`, so `CefKeyboardHandler::OnPreKeyEvent` never sees it.
- The switches tried cannot reach this path: Blink exposes `lock()` without a runtime
  feature, so `--disable-blink-features=KeyboardLock` names nothing;
  `SystemKeyboardLock` only gates the platform keyboard grab
  (`ui/aura/window_tree_host.cc`), not the browser-side lock; `KeyboardLockPrompt` is
  read only by Chrome's `KeyboardLockController`, which Alloy never uses.

Closing the gap in the browser alone is not possible: CEF reports no keyboard lock
requests, and a script that calls `navigator.keyboard.unlock()` can be replaced by the
page. The project already builds libcef with its own patches (ADR 0037, ADR 0040) on
scheduled builds (ADR 0044).

## Decision

A fourth libcef patch refuses every keyboard lock request.

- `patches/cef/keyboard-lock.patch` (against CEF commit `23f1736e`) overrides
  `RequestKeyboardLock` in `libcef/browser/alloy/alloy_browser_host_impl.{h,cc}` to
  answer `GotResponseToKeyboardLockRequest(false)`. The widget then completes the
  page's request with `kRequestFailedError`, so `lock()` rejects, and the request made
  again on entering fullscreen is refused the same way. Escape is untouched: it never
  was lockable and still leaves fullscreen (ADR 0047).
- The override is the smallest change that covers every entry point: the page's
  request and the one repeated on entering fullscreen both go through the delegate.
  Patching Chromium itself (the delegate's default or `KeyboardLockServiceImpl`)
  would need the build to reset and patch the Chromium checkout as well as CEF's,
  which `ci/libcef/build.sh` does not do. Granting only Escape-free locks, or asking
  the user, would need an API CEF does not have.
- The patch also exports `cef_keyboard_lock_refused` (C linkage, a `cef_` name that
  `libcef.lst` exports), which does nothing but mark the build. The browser looks it
  up with `dlsym` (`system/contents.rs`) and without it says once on standard error
  that pages can lock the keyboard; the end-to-end check reads that line to skip on a
  stock libcef. `ci/libcef/build.sh` refuses a build that lacks the export. The marker
  counts only if `dladdr` places it in the same loaded object as `cef_initialize`:
  `dlsym` with `RTLD_DEFAULT` would find it in any library, a preloaded one included.
  The warning therefore reflects the marker, not the behaviour; the end-to-end check
  is what shows the behaviour.
- With a stock libcef the browser also says it in a notice in the window at every
  start.
- The browser disables `SystemKeyboardLock` (`tuning::DISABLED_FEATURES`) whatever its
  libcef; with the patch no page holds a lock, so it changes nothing there. That
  feature only gates the platform keyboard grab (see Context), so it does not close the
  gap inside the browser; with a stock libcef it is meant to keep a locking page from
  also taking the desktop's own shortcuts. UNVERIFIED: no check observes the platform
  grab. Chromium 158 names features after their identifiers, so the library holds the
  name as `kSystemKeyboardLock`, as it holds `MemoryPurgeInBackground` only as
  `kMemoryPurgeInBackground`, whose parameters the browser sets with a measured effect
  (`results/purge-before-compress-2026-12-02`).
- Pop-up windows (`shell/popup_windows.rs`) take the escape chord and the Escape that
  leaves a page's fullscreen like tabs; a pop-up's page leaves fullscreen inside its
  window, which never becomes fullscreen itself.
- `BROWSER_E2E_REQUIRE_PATCHED=1` turns the end-to-end checks that need a libcef patch
  from skipped into failed, and fails the run when the browser reports a missing patch,
  for release runs (`docs/libcef-builds.md`).
- No API header changes; the API hash and the bindings stay as they are.

## Consequences

- With the patched libcef, Ctrl+Shift+L and the browser's shortcuts reach the browser
  from a page that went fullscreen and asked for the lock. "a page that went
  fullscreen and asked for the keyboard lock keeps neither Ctrl+Shift+L nor Ctrl+T
  from the browser" presses both on the real keyboard (XTEST on Xvfb); DevTools key
  events pass a keyboard lock by and cannot show the gap. Forced to run on a stock
  libcef, the check fails at either key.
- With a stock libcef the gap stays as ADR 0047 describes; the claim in
  `docs/security/claims.md` holds only with the patched libcef.
- No page can lock the keyboard: web remote desktops, cloud gaming and terminals in
  the browser cannot take Ctrl+W, Ctrl+T or the other browser shortcuts for
  themselves, and their `lock()` rejects. They work as in a browser window where the user declined the
  lock. Revisit if users need it; an opt-in would need a prompt the page cannot draw
  over, and an escape chord that the lock never covers.
- Chrome-style browsers (none of the browser's views are) would still use Chrome's
  `KeyboardLockController`; inner contents (the PDF viewer, guest views) are already
  refused by `WebContentsImpl`.
- The patch is rebased with the others on every CEF bump (`docs/libcef-builds.md`);
  the end-to-end check fails if a rebased build grants the lock again, because the
  marker is then present.
- Revisit when CEF exposes keyboard lock requests to the embedder.
