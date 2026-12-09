# 0081. Pop-ups and new-tab links are made by Chromium and adopted as tabs

Status: Proposed
Date: 2026-12-09

Security-sensitive: what a page's requests carry (cookies, `Sec-Fetch-Site`, referrer).
Needs review by both maintainers before it is accepted or merged, and references
`docs/security/threat-model.md` ("Pages that open tabs").

## Context

A link with `target=_blank`, `window.open` without window features and a form posted
to a new window reach CEF's `on_before_popup`. The browser returned 1 there, cancelling
Chromium's pop-up, and opened the address itself in a new tab (`link_tab`). Pop-up
windows (`window.open` with features, `shell::popup_windows`)
were already made by Chromium.

A navigation the browser starts is browser-initiated: Chromium sends it with
`Sec-Fetch-Site: none`, no referrer, every SameSite=Strict cookie of the target site,
and a form's POST becomes a GET without its body. Measured with the end-to-end check
"a page's pop-ups and new-tab links are its own cross-site requests, without Strict
cookies" on the build before this change, from a page on `127.0.0.1` to a site on
`*.localhost`: the link, `window.open` and the form all arrived with
`Sec-Fetch-Site: none`, the Strict cookie and no referrer, and the form as an empty GET;
the pop-up window (made by Chromium) arrived as `cross-site`, with the Lax cookie only
and the referrer.

So any page could make a request to another site carry that site's Strict cookies, as
if the user had typed the address: the cross-site request forgery that SameSite=Strict
and Fetch Metadata resource isolation policies exist to stop. Chromium itself also
refuses some addresses in a pop-up (`data:` top-level navigations from a page,
`javascript:` into another browsing context); a browser-made tab skipped those checks
and relied on the browser's own.

CEF Views lets a pop-up's view be placed by the embedder: `on_before_popup` returning
0 with a client makes Chromium create the browser, and the opener's
`BrowserViewDelegate::delegate_for_popup_browser_view` and
`on_popup_browser_view_created` hand over its delegate and its view, in the order the
pop-ups were made. The pop-up windows already use that path.

## Decision

Pop-ups and new-tab links that reach `on_before_popup` are made by Chromium and their
views adopted as tabs, placed as links of the opener (its group, after it, shown or in
the background as before); the browser opens nothing itself for them.

- `on_before_popup` records a tab request and returns 0 with a tab client of the
  opener's session and plugin reach; `popup_delegate` registers the tab before CEF
  creates the browser and returns the tab's view delegate, so `on_browser_created`
  binds it as for any tab; `show_popup` puts the view in the page area and reports the
  tab from a task. A tab that cannot be registered or placed has its browser closed
  rather than left in a window of CEF's making.
- `noopener` is Chromium's: a `target=_blank` link has no opener unless it asks for
  one, and `window.open` keeps `window.opener` as on the web.
- Only web pages open in a tab from a page (`page_may_open`): `http`, `https`,
  `about:blank` (an empty `window.open()` now becomes a blank tab its opener can fill),
  and a `blob:` of the asking frame's own origin. `data:`, `javascript:`, `file:`,
  `filesystem:`, another origin's `blob:` and internal pages are refused, and the tab
  says so. The same filter applies to the links the browser still opens itself.
- A link to another program in a new tab (`<a target=_blank href="mailto:…">`) is asked
  about in the opener's tab, like one without a target.

## Consequences

- The tab's first request is the page's own: `Sec-Fetch-Site: cross-site` for another
  site, its referrer under the page's policy, a form's POST with its body, and no Strict
  cookie of another site.
- Still browser-initiated, so still with Strict cookies and no referrer: a link opened
  with a modifier or the middle button (`on_open_urlfrom_tab`, which CEF only reports
  and which can only cancel or load in the same tab), the pop-ups and links of a pop-up
  window, and a blocked pop-up opened from the notice's question. They are limited to
  web pages by the same filter. Revisit if CEF lets `on_open_urlfrom_tab` hand the
  navigation to a new browser.
- Chromium's opener rules now hold in tabs: a tab opened by `window.open` without
  `noopener` has `window.opener` and can navigate its opener, as on the web, which a
  browser-made tab could not. Opener and pop-up share a browsing instance, so a
  same-site pop-up tab can share its opener's renderer, as same-site tabs already can;
  freezing or compressing one of them then reaches the other's process. How the
  governor behaves with such a pair was not measured.
- The view pairing depends on CEF delivering pop-up delegates and views in the order of
  `on_before_popup`; a mismatch would put a page in the wrong place. Checked by the
  end-to-end checks of tabs from links, pop-up windows and groups. A pop-up Chromium
  does not create after all (`on_before_popup_aborted`) has its request, window entry
  or registered tab removed by its pop-up id, so the opener's next pop-up does not take
  its place; no end-to-end check makes Chromium abort one.
