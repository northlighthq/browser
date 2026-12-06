# 0060. Site data manager

Status: Proposed
Date: 2026-12-06

## Context

Until now a site's data could only be seen and cleared from its lock card, one page at a
time (`shell/site_cards/site_data.rs`): the cookies of the tab's jar for the page's host,
`Storage.getUsageAndQuota` for the page's origin, and the permission answers remembered
for the origin (ADR 0038). Nothing listed which sites keep data in a session, and there
was no way to delete one cookie of a site that is not open, to clear everything, or to
deny a permission to every site.

What CEF 158 offers, observed on throwaway profiles with the end-to-end harness:

- **Cookies.** `CookieManager::visit_all_cookies` visits every cookie of a request
  context on the UI thread. `CefCookie` has the name, domain, path, flags, creation,
  last access and expiry, but no partition key: whether a cookie is partitioned (CHIPS)
  cannot be shown, and whether the visitor reaches partitioned cookies at all is
  UNVERIFIED.
- **Storage.** DevTools `Storage.getUsageAndQuota` answers for any origin, from any
  browser of the request context, without a frame of that origin. Its breakdown covers
  IndexedDB, Cache Storage, service workers and file systems; local and session storage
  are not reported. No DevTools method enumerates the origins or storage keys that keep
  data. `Storage.clearDataForOrigin` and `Storage.clearDataForStorageKey` clear one
  origin or one partitioned key.
- **What is on disk.** Chromium's quota database (`<context>/WebStorage/QuotaManager`,
  SQLite, table `buckets`) names every storage key with a bucket, partitioned ones as
  `origin/^0https://top-level-site`, with its last access in microseconds since 1601.
  IndexedDB keeps one directory per origin (`http_host_port.indexeddb.leveldb`). Neither
  holds a stored value. While Chromium runs the database has a journal, so it is read
  into memory and opened read only (`import::db`).
- **Containers.** A container's context has no DevTools endpoint of its own unless one of
  its tabs is open: the UI page's browser belongs to the default context. A hidden
  browser per container only to measure storage would cost a renderer per container.

## Decision

A "Sites" category in the settings lists, per request context, every site (registrable
domain) that keeps cookies, measured storage or remembered permissions, and shows one
site in detail with its cookies, its storage per origin and its permissions per origin.
Deleting one cookie, a site's data, a site's data and permissions, and every site's data
are offered there; the lock card has a "Site settings" button that opens its site.

- **Contexts.** The default profile and each container are listed; a plain container
  that is not open is opened to read it (its data is on disk in plain form already). A
  protected container is listed only while its keyring is unlocked and its context
  ready, and its listing is dropped the moment it locks (ADR 0026). Private sessions are
  never listed: the command type cannot name one, and their lock card shows their data.
- **What makes the list.** The origins measured are those named by remembered answers,
  open tabs, the history (when it is kept), a protected container's visited origins, the
  quota database's first-party buckets and the IndexedDB directories, then the hosts of
  the cookies, at most 2,000 origins; each is measured with `Storage.getUsageAndQuota`
  through the UI page's browser (default context) or an open tab of the container. A
  site whose only data is local storage under an origin nothing names is not listed;
  local storage is cleared with its site but never measured. A container without an
  open tab is listed without storage, and says so.
- **Values.** Cookies cross to the UI page as `cookies::CookieInfo` (name, domain, path,
  expiry, flags), which has no field for a value. A cookie is deleted by its position in
  the detail the browser showed, never by a name or domain the page sends.
- **Permissions.** Each origin shows every permission as Ask, Allow or Block; Ask forgets
  the remembered answer, Allow and Block remember one (ADR 0038). Permissions that are
  never kept (screen, system audio, pointer lock) or never available (location) show why
  and cannot be chosen. Blocking a camera or microphone that Chromium does not record
  resets its content setting, which ends a stream the site runs.
- **Defaults.** A permission can be blocked for every site (`blocked_permissions` in
  `settings.json`): a request that nothing remembered for the site is denied without
  asking and noted on the lock card. A default can only deny; nothing is allowed without
  an answer the user gave for the site.
- **Threads.** Cookies are visited by CEF on the UI thread with a bounded count (20,000
  read); the quota database and the directories are read on a thread of its own; every
  DevTools answer is handled in a posted task; a listing that has not finished after
  20 s ends with what it has and says how many origins were left out.

## Consequences

- One place shows what every site keeps, including sites that are not open, and deletes
  it per cookie, per site or all at once, in each container apart.
- The list is an approximation where Chromium gives no enumeration: local storage is
  not measured, partitioned storage is cleared by key but not measured, and cookies are
  not marked partitioned. The settings say so.
- Opening a plain container to list it starts its network context. A protected one is
  never opened for this.
- Revisit when CEF exposes a cookie's partition key or a way to enumerate storage keys,
  or if users report sites missing from the list.
