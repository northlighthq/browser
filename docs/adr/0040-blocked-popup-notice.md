# 0040. Telling the user about blocked pop-ups

Status: Proposed
Date: 2026-12-04

## Context

A page that calls `window.open` without a user gesture gets no window: Chrome's pop-up
blocker refuses it. In CEF 158, `ChromeContentBrowserClientCef::CanCreateWindow`
calls `ChromeContentBrowserClient::CanCreateWindow`, which calls
`blocked_content::MaybeBlockPopup` and `ShouldBlockPopup`
(`components/blocked_content/popup_blocker.cc`): the `POPUPS` content setting of the
opener's top-level URL decides, and without an allow a window without a gesture is
refused. CEF's `OnBeforePopup` is never called for a refused window, so the browser
cannot see it. Chrome then shows its blocked-pop-up icon in the omnibox; Alloy-style
views have none of Chrome's UI, so the pop-up disappears silently. Sites whose
sign-in, payment or export flows open a window after an asynchronous step (no gesture
left by then) look broken, and the user has no way to let them through.

Allowing pop-ups for every site (`POPUPS` default `ALLOW`) is not an option.
`PageSpecificContentSettings` passes the setting to the renderer as
`allow_popup`, which also lifts Blink's check that stops a cross-origin frame from
navigating the top-level page without a click (framebusting,
`LocalFrame::CanNavigate`). A per-site allow has the same effect for that site only,
which is what Chrome does when the user allows a site's pop-ups.

## Decision

A third patch to libcef reports refused pop-ups, and the browser asks in the tab, as for
any permission, keeping the answer per site.

- The patch (`patches/cef/blocked-popups.patch`, against CEF commit `23f1736e`) adds
  `cef_set_blocked_popup_callback(callback)` to
  `libcef/browser/chrome/chrome_content_browser_client_cef.cc`, with C linkage and a
  `cef_` name so that `libcef.lst` exports it. When Chrome refuses a window and the page
  had no user gesture, it calls the callback on the UI thread with the opener's browser
  identifier, the target URL, the disposition and the size asked for. The window stays
  refused whatever the callback does. No API header changes; the API hash and bindings
  stay as they are. It builds with the other two patches and the same arguments
  (ADR 0037).
- The browser looks the function up with `dlsym` (`system/contents.rs`). Without it
  the pop-ups stay blocked, silently, and the browser says so once on standard error.
- A report becomes a prompt in the opener's tab (`shell/popup_blocker.rs`) naming the
  host the pop-up was going to, with "Open" and "Keep blocked". Further pop-ups of the
  same site while it waits join it and are counted. "Open" opens the latest address in
  a new tab of the opener's session and group, only for http(s) addresses: a blank,
  `javascript:`, `data:` or `blob:` pop-up is the opener's to fill and means nothing on
  its own, and the prompt says that only allowing the site's pop-ups opens it.
- Pop-ups are a remembered permission (`Permission::Popups`, ADR 0038) mapped to
  `POPUPS`. "Remember" with "Open" sets `ALLOW` for the site in Chromium, so the next
  pop-up opens as after a click, through `OnBeforePopup` (a pop-up window keeps its
  opener); with "Keep blocked" it sets `BLOCK` and the site is not asked again. The lock
  card lists and forgets the answer like any other. An answer given once only opens
  that pop-up; Chromium's setting is not changed, so the next one is asked about again.
  `profile.content_settings.exceptions.popups` is cleared with the other exception
  lists when a context starts, so only the browser's own record applies.
- The opener's site is its tab's top-level origin, the URL Chrome's blocker looks up.

## Consequences

- A page can no longer lose a pop-up without the user knowing, and the user can let a
  site's pop-ups through without lifting the blocker for other sites. Checked on a
  non-official build with the three patches: "a pop-up opened without a click is
  blocked, announced, and opened on request" in `tools/e2e/smoke.mjs` passes (the notice,
  the count, Open, an answer given once, a remembered block and a remembered allow that
  opens a pop-up window). On a stock libcef the same check confirms the pop-up stays
  blocked and reports itself as skipped.
- A site whose pop-ups the user allowed may also navigate the top-level page from a
  cross-origin frame without a click, as in Chrome. The prompt says only that pop-ups
  are allowed; the lock card shows the answer and forgets it.
- "Open" without remembering gives the new tab no `window.opener`: the page does not
  know it opened. Flows that need the opener work after a remembered allow and a retry.
- The callback reports every refusal of a window without a gesture by Chrome's
  `CanCreateWindow`, not only the pop-up blocker's; other refusals there need a gesture
  either way, and the worst outcome is asking about an address the user can open in a
  tab anyway. The target URL comes from the renderer after the browser filtered it
  (`RenderProcessHost::FilterURL`); the browser never opens one that is not http(s).
- Security assumptions: as for ADR 0037, the export lives in the browser process and a
  library preloaded into it already controls it. Renderers cannot call it; a page can
  only cause a prompt in its own tab, merged while one waits, so it cannot flood the
  user with prompts. This is a security-sensitive change: it needs both maintainers'
  review.
- The official build in ADR 0037 predates this patch; releases need a rebuild with all
  three.
- Revisit if CEF gains a blocked-pop-up callback (the patch could be offered upstream),
  or if Chromium decouples `allow_popup` from framebusting.
