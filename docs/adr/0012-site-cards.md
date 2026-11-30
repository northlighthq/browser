# 0012. Site cards: blocking, connection and site data drawn on the surface

Status: Proposed
Date: 2026-11-30

## Context

The address bar shows a lock (or a warning) and a shield with the number of requests
blocked on the page. Neither told the user more: the shield toggled the per-site
exception on a click, and the lock did nothing (a click on it focused the address
field). Users need to see, for the page in front of them, what was blocked, how the
connection is secured, which certificate the server presented, and what the site keeps
in the browser, and to clear that data.

Facts that shaped the design:

- Panels over the page are drawn by the UI page on the surface, a popup of the UI page in
  a window overlay, with snapshots of what it covers painted under them
  (`docs/adr/0006-context-menus.md`). It already handles placement inside the window,
  focus, closing on navigation, tab switches, scrolling and resizing, and runs in the UI
  page's renderer.
- CEF reports a page's connection through `NavigationEntry::GetSSLStatus` and its
  certificate through `CefX509Certificate` (names, validity, DER encoding, chain). It has
  no accessor for the subject alternative names.
- The cef crate (158.0.0) types `SslStatus::cert_status` and `content_status` as Rust
  enums, but CEF returns combinations of their flags (for example an untrusted authority
  together with an unchecked revocation). A combination is not a value of the enum, so
  reading one through the enum type would be undefined behaviour.
- Cookies are read with `CefCookieManager::VisitAllCookies` on the manager of the tab's
  own request context, which is the default, a private or a container session (ADR 0007).
  The visitor runs on the UI thread, once per cookie, and is not called at all for an empty
  jar; CEF releases it when the visit ends. `VisitUrlCookies` would miss cookies whose path
  is not the page's, and `DeleteCookies` with a URL deletes host cookies but not domain
  cookies.
- DevTools `Storage.getUsageAndQuota` and `Storage.clearDataForOrigin`, sent through the
  tab's own `execute_dev_tools_method` (no remote debugging), report and clear the
  origin's storage in the tab's partition. Both are stable protocol methods.
- A cookie value is a credential: a session cookie on screen, or in the UI page's memory,
  is what an infostealer looks for.
- No crate already in the build computes SHA-256 for the fingerprint except `ring`, which
  ureq's TLS stack (rustls) compiles in.

## Decision

The shield and the lock open **site cards**, drawn by the UI page on the surface like the
menus, below the address field (sidebar or top bar) and lined up with the edge its icon is
on. The browser gathers what a card shows and sends it as one message (`UiSiteCard`)
when it opens and whenever it changes; the open card's token and kind are part of the
state. The card closes on Escape, a press outside it, the focus leaving it, and for the
same reasons as a menu (another tab, a navigation or scroll of the page, a window resize,
the settings, a menu opening).

- Shield card: requests blocked on the page grouped by host with counts, third-party hosts
  marked, cosmetic rules sent to the page's frames, the filter lists in use, the per-site
  exception (`SetSiteAllowed`), and a note for private and container tabs. The browser
  records only the host of a blocked request, in memory, per browser, bounded (64 hosts,
  saturating counts) and reset on every top-level navigation (`shield::PageRecord`).
- Lock card: the connection (scheme, protocol, certificate errors, mixed content, with the
  insecure states stated plainly), the certificate (subject, issuer, validity, subject
  alternative names read from the DER encoding by a bounded reader, SHA-256 fingerprint,
  chain length), the site's cookies (name, domain, path, expiry, Secure, HttpOnly,
  SameSite), its storage use, the answers given to its permission requests while the
  browser runs, the tab's session, and "Clear site data".
- **Cookie values are never read.** The visitor copies only the attributes in
  `cookies::CookieFields`, which has no value field; neither the card's data nor the state
  can carry one.
- The SSL status flags are read by calling CEF's getters through function pointers typed
  to return `u32` (the enums are `#[repr(u32)]`), never as the enum.
- "Clear site data" names the card, never a site: the browser clears the origin it recorded
  when the card opened, in the tab's own cookie jar and storage partition, and refuses
  when the tab no longer shows that origin. It deletes every cookie that domain-matches the
  host (RFC 6265) and calls `Storage.clearDataForOrigin` with all storage types; a failure
  is shown in the card.
- Permission answers are remembered in memory only, per session and requesting origin,
  bounded, and forgotten when a private session ends.
- `ring` becomes a direct dependency for SHA-256 (already compiled for rustls).

## Consequences

- One look and one behaviour for menus, suggestions and cards; no new process, window or
  overlay.
- The card waits up to 250 ms for the cookie visit and the storage answer so that it opens
  at its final size; what arrives later fills in and resizes it in place.
- Hosts a page talks to, cookie names and storage use reach the UI page's renderer while a
  card is open, and are dropped when it closes. They are never logged or written to disk.
  Cookie values never leave the cookie store. The end-to-end test checks the card's
  document, its data and the state for a fixture cookie's value
  (`docs/security/claims.md`).
- Visiting a jar walks every cookie of the session to find the site's; a profile with very
  many cookies makes the card slower to open (not measured, UNVERIFIED for large jars).
- Toggling the per-site exception reloads the page, which closes the card.
- The certificate status bits are read past the cef crate's enum type; a CEF bump that
  changes `cef_sslstatus_t` needs this checked (`ssl_flags` in `shell.rs`).
- Changes cookie handling and what the UI page receives, so it is security-sensitive and
  needs review by both maintainers.
- Revisit if CEF exposes the subject alternative names or flag sets as plain integers, or
  if cards need to stay open across navigations.
