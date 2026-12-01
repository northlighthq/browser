# 0007. Session isolation through one request context per session

Status: Proposed
Date: 2026-11-30

## Context

Users want to keep some browsing apart from the rest: a private tab whose cookies and
storage vanish when it closes, and named, lasting identities (work, personal, a bank)
whose logins never meet, as Firefox's Multi-Account Containers offer. Both are the same
problem: choosing which cookie jar, storage, cache and permission set a tab uses.

Facts that constrain the design:

- CEF partitions all of this per `CefRequestContext`. A browser is created with one
  (`browser_view_create` takes it) and keeps it for its life; there is no API to move a
  page, or its cookies and storage, to another context. Browsers of different contexts
  never share a renderer process (`include/cef_request_context.h`).
- `cef_request_context_settings_t.cache_path` empty means "incognito mode": cookies,
  storage and caches are kept in memory and "no profile-specific data is persisted to
  disk", while "installation-specific data will still be persisted in root_cache_path"
  (`include/internal/cef_types.h`). A non-empty `cache_path` must be absolute and inside
  `CefSettings.root_cache_path`; two contexts with the same path share storage.
- Pages opened by `window.open` or `target=_blank` would share the opener's context
  in CEF, but this browser turns every popup into a new tab (`on_before_popup`), so the
  opener's context has to be passed on explicitly or the popup lands in the default
  session.
- Alloy-style browsers (ADR 0002) work with any request context; the UI page and the
  split view divider stay in the global context.
- The key vault (`vault`) is built separately. It keeps keyrings, each identified by
  a random `KeyringId` (32 lowercase hex digits) and unlocked with a password; it stores
  no names, so the caller maps its own objects to keyring ids. It is not wired into the
  browser yet, so nothing in the profile can be protected by a passphrase today.
- `docs/security/threat-model.md` does not exist yet; this ADR states its own threat
  assumptions below and must be checked against the threat model once written.

## Decision

Every tab belongs to exactly one **session**, fixed when the tab is created; each
session other than the default one is a CEF request context of its own. Private tabs
and containers are two kinds of session over that one mechanism.

```
Session::Default                 CEF global context, <root>/profile
Session::Private { id }          context with an empty cache_path (memory only)
Session::Container { id }        context with cache_path <root>/containers/<id>
```

The rules are pure functions in `crates/app/src/workspace/session.rs`, unit-tested; `shell/`
keeps a map from session to `RequestContext` and passes the tab's context to every
`browser_view_create`, including when a discarded tab is recreated. A tab of another
session never falls back to the global context: if its context cannot be created, the
tab is not opened.

### Which session a new tab gets

- A new tab from the user (Ctrl+T, the new-tab row, a workspace's first tab, the start
  URL): the default session, or the workspace's container when the workspace is bound
  to one.
- A new private tab (Ctrl+Shift+N, the glasses on the new-tab row, its context menu):
  a new private session of its own.
- A new private group (new-tab row menu), or "Add to new group" on a private tab: a
  group whose tabs all share one private session. "New tab in group" on a private group
  opens a tab in that session.
- A tab opened in a container (new-tab row menu): that container.
- A popup, `target=_blank` link or "Open link in new tab": the opener's session, and the
  opener's group if it has one. The opener is looked up when CEF asks; if it is not a
  known tab, the popup is refused rather than given a guessed session.
- Reopening a closed tab: the session it was closed in. Private tabs are never recorded
  for reopening.

### Fixed sessions

A tab's session never changes. Moving a tab between workspaces keeps its session. A
private group holds only tabs of its own session, and private tabs join no ordinary
group, so a group never mixes a private session with others; ordinary groups may mix
default and container tabs. Moves that break these rules are refused with an error.
"Reopen in another session" (a new tab with the same URL in another session) is not
offered.

### Private sessions

- The context is created with an empty `cache_path` on the session's first tab and
  released when its last tab closes. Discarded tabs count as tabs: the governor's
  discard must not end a session the user still has.
- All contexts are released before the message loop quits, since a CEF object released
  after `CefShutdown` crashes.
- The browser itself writes nothing about private tabs: no address-bar suggestions
  (neither visited pages nor open private tabs), no reopen-closed-tab entries, no session
  restore (none exists), favicons in memory only, downloads listed in memory only (the
  downloaded file itself is saved where the user asked).
- Verified: the end-to-end test puts a random token in private tabs' URLs, cookies
  and titles, in `localStorage`, `sessionStorage`, IndexedDB and the Cache API, and in a
  cacheable HTTP response; it then closes them, quits, and searches every file of the
  throwaway profile for the token (ASCII and UTF-16). None was found
  (`tools/e2e/smoke.mjs`, "nothing a private tab saw was written to the profile").
  That the session's data is gone once its last tab closes is shown by a new private
  session not seeing it and by that search; the release of the context's memory itself
  is not observed.
  This covers what CEF writes in the profile directory during a normal run; it does not
  cover swap, core dumps, the GPU driver's own caches outside the profile, or a crash
  mid-session. Chromium still writes installation-wide files (`Local State`, component
  data) to the root, which carry no per-page data in that test.
- Chromium logs `NOTREACHED hit. Observers can only be added once!` around the creation
  of in-memory contexts. Observed: once for the first private session of a run, not for
  a second one created after the first had been released, and again for a third created
  while the second was alive. The cause is unknown, and whether container contexts log
  it too was not checked. It is non-fatal and the sessions behave as tested; it is noted
  here so it is not mistaken for a new fault.

### Containers

- A container is a named, coloured, persistent session: `{ id, name, color, keyring }`
  in `settings.json`, validated on load like the rest of that file (ADR 0003): ids are
  positive integers and unique, names are cleaned like workspace names, `keyring` is
  absent or exactly 32 lowercase hex digits, at most 32 containers. Unknown fields are
  rejected.
- Its cookies, storage and cache live in `<root>/containers/<id>/`, the context's
  `cache_path`, inside `root_cache_path` as CEF requires. The directory name is built
  only from the numeric id, never from user text.
- Ids are not reused while a container's data may exist: a new container with the id
  of a deleted one would inherit its cookies. Deleting a container closes its tabs,
  forgets it and records its id in `deleted_containers` in `settings.json`, in the same
  save. At the next start, in the browser process before CEF initializes, when no
  context can be using them, the directories of recorded ids are removed and the ids
  leave the list; an id whose directory cannot be removed stays recorded and reserved
  and is tried again. Only a recorded deletion removes data (`session::leftover`, a pure
  function): a directory that no container defines and no deletion records is kept,
  with a warning, and its id reserved, and a definition wins over a deletion of the
  same id. So when `settings.json` cannot be read, the browser runs on default
  settings (ADR 0003), and the next save writes them without the containers, every
  container's data stays on disk, out of reach of the interface until the file is
  restored. Keeping an unreadable file instead of overwriting it is a change to ADR
  0003's behaviour and is left open. Entries that are not canonical numeric names are
  left alone with a warning; symbolic links are removed, never followed. At most 256
  pending deletions are recorded; beyond that a container's data is kept.
- A workspace can be bound to a container (`container` in the workspace's saved entry):
  new tabs from the user in that workspace open in it. A binding to an unknown or
  protected container is dropped on load with a warning, and binding to a protected
  container is refused, so a workspace never has a default that cannot be opened.
- The container colour is shown as a small dot on the tab's favicon; it does not replace
  the group colour.

### Protected containers: the seam for the key vault

Update: the vault is wired in (`docs/adr/0008-vault.md`, amendment "Wiring into the
browser"). The gate below now opens a protected container while its keyring is unlocked
and asks for the keyring otherwise; "New protected container" creates the keyring with
the container. The data is still not encrypted at rest. The text below records the
seam as it was decided.

The product owner wants containers protected by their own passphrase. Encryption is not
implemented here; the definition carries the decision and opening is gated:

- A protected container names its vault keyring: `keyring` holds the keyring's id, one
  keyring per container, unlocked with that container's passphrase. The id is not
  secret, and the vault's files do not say which container they belong to. The field is
  set when a container is defined (for now only by editing `settings.json`; wiring the
  vault in adds the command that creates the keyring and the UI) and is never added to
  an existing container, which would label plaintext data already on disk as protected.
- Every path that creates a container's request context goes through one gate,
  `Containers::unlock`, including the recreation of a discarded tab. Today it refuses
  every container with a keyring: no context, no directory and no tab is created, and
  the UI shows "… is protected by a passphrase and cannot be opened until the key vault
  is available". Wiring the vault in replaces the refusal with "unlock that keyring with
  the passphrase the user types, then open the container"; nothing else in the session
  model has to change.
- A workspace cannot open its new tabs in a protected container while the gate refuses
  it, so no workspace has a default that cannot be opened.
- What the vault has to supply is outside this ADR: how the container's cookie and
  storage files are encrypted at rest (CEF writes them itself through Chromium's
  `OSCrypt`, which on Linux uses the desktop secret service or a fixed key), and
  whether a locked container's tabs can be discarded and restored.

## Consequences

- One mechanism for both features: private tabs and containers differ only in the
  context's `cache_path` and lifetime. Adding a kind of session means adding a variant
  and its rules in `session.rs`.
- Each session has its own renderer processes. Many sessions cost memory; the governor
  still freezes and discards their tabs as usual.
- The governor counts same-origin tabs per session, since pages share locks and storage
  only within one. Service workers are followed through DevTools on the UI browser,
  which sees the default session only: workers of a discarded private or container tab
  are left to Chromium's 30-second idle timeout instead of being stopped at once.
- Container names are written in plain text in `settings.json`, like workspace names
  (ADR 0003). A container's cookie jar on disk is as readable as the main profile's;
  containers separate identities from each other, not from an infostealer. That is
  what protected containers and the vault are for.
- Private sessions protect against later inspection of the profile, not against
  malware running during the session, which can read the browser's memory (out of scope
  as for every claim of this browser).
- Revisit if CEF gains a way to move a browser between contexts (sessions could then be
  changed in place), if the disk check finds per-page data written for in-memory
  contexts in a future CEF, or when the vault lands and replaces the protection gate.

## Amendment (2026-12-01): container directories and asynchronous contexts

This amendment changes the profile layout and how containers' cookies are kept, so it is
security-sensitive and needs review by both maintainers.

### What went wrong

`<root>/containers/<id>` never held a container's data. CEF 158's Chrome-runtime
browser context accepts a request context's `cache_path` only when it is
`root_cache_path` itself or a direct child of it. For anything deeper it logs
`Cannot create profile at path …` (`chrome_browser_context.cc:116`) and gives the
context an off-the-record profile instead, without telling the caller. Every
container therefore ran in memory only: its cookies and storage worked while the
browser ran and were gone after a restart, and its directory stayed empty. The
end-to-end check only tested that the directory existed, so it passed.

A context at a direct child of the root works, but CEF creates its profile
asynchronously. A browser created right after `request_context_create_context` fails
("cannot create a tab"), and preferences cannot be set yet ("not modifiable").

### Decision

- A plain container's data lives in `<root>/container-<id>`, a direct child of the
  profile root. The name is still built only from the numeric id.
- Every context other than the global one is created with a
  `CefRequestContextHandler`. Tabs of a session wait (`TabEntry::awaiting`, the address
  to load) until `on_request_context_initialized` has run. The browser then checks
  that the context reports the `cache_path` it was given
  (`session::cache_path_matches`). A difference means CEF fell back to memory: the
  waiting tabs close and the window says why, so a container can never again lose its
  data silently. Only then are the privacy preferences applied and the waiting tabs'
  browsers created. A navigation typed while a tab waits replaces the address it
  will load. If a context is not ready after 10 s, the window says so; the tabs keep
  waiting. Private tabs go through the same path with an empty `cache_path`.
- A new container directory gets the privacy preferences as its first `Preferences`
  file before the context is created, as the default profile does at start (some
  services read their preference only when the profile is created). The file is
  written on a short-lived thread, never on the UI thread.
- Protected containers get a memory-only context (empty `cache_path`), deliberately.
  This is what they had by accident until now. Their cookies and storage must not
  reach the disk unencrypted; how they are kept encrypted is decided separately.
  Update: `docs/adr/0025-protected-container-encryption-levels.md` gives protected
  containers levels; only level `cookies` is memory-only, level `passwords` uses its
  `container-<id>` directory like a plain container.
- Start-up cleanup (`session::remove_leftovers`) now looks at the profile root, which
  Chromium mostly owns. Only canonical `container-<digits>` names are containers;
  other names are not looked at. A name that starts like one but is not canonical
  (`container-07`) is left with a warning. The rules for deletion are unchanged: only
  a recorded deletion removes data, and links are removed, never followed.
- The old layout is emptied first (`session::migrate_legacy`), before the cleanup:
  - empty `containers/<id>` directories (what CEF left) are removed;
  - deleted containers' directories are removed;
  - a directory with data is moved to `container-<id>`, unless the container is
    protected (kept in place with a warning: plaintext is never put where a context
    could use it) or `container-<id>` already exists (kept with a warning);
  - `containers/` goes once it is empty.

### Verified

The end-to-end test sets a cookie with `Max-Age` in a plain container, quits the
browser, starts it again on the same profile and reads the cookie back in that
container and not in the default session ("a plain container's lasting cookies are
there again after a restart"). Before this change the check failed with an empty
cookie header. The seeded profile covers the new names, a non-canonical one and the
old layout.
