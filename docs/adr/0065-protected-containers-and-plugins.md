# 0065. Protected containers and plugins

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-06

## Context

A protected container (ADR 0025) is where the user keeps what must not leak: its
cookies, tabs and site data are sealed under a keyring of its own, and its tabs exist
only while that keyring is unlocked. Plugins, however, treated its tabs as ordinary
ones: events reported their opening, loading, moves and closing with their ids (and
origins or addresses with `tabs.origins` or `tabs.urls`), requests listed them, the
plugins' menu entries, shortcuts, filter lists, request rules and style sheets applied
there, and every download, saved page and print from them was reported to plugins
holding `downloads.read` with its file name and origin. Only content scripts stayed
out (ADR 0035).

ADR 0062 made private tabs exist for a plugin only while it holds `tabs.private`. That
grant is about private tabs: a user who lets a tab manager sort private tabs has not
said anything about the containers they protected with a passphrase.

Facts that constrain the design:

- Events are emitted while the shell state may be borrowed, so what an event is about
  is recorded beside the event bus when the shell first sees the tab, group or
  download (ADR 0062 does the same for private tabs).
- A container that is not protected never becomes protected (`Container::keyring` is
  set only when the container is defined), and container ids are never reused.
- Download events name a download, not a tab; the tab may be gone, or the download may
  come from a pop-up window whose opener is the tab.
- What a plugin learns it can keep or send to the hosts it was granted.

## Decision

Protected containers do not exist for plugins: no plugin learns of their tabs or their
files, whatever it holds, `tabs.private` included, unless the user granted it
`containers.protected` and allowed it that container.

**By default** (every plugin, every protected container, at every protection level):

- No event about a protected container's tab reaches a plugin, not even its id, and no
  `download.*` event about a download, saved page or print from one. Each tab, group
  and download is recorded with its scope (`plugins::scope::Scope`: open, private,
  protected) when the shell first sees it; an item without a record counts as hidden,
  and a container the browser does not know counts as protected. `events::view` decides
  for every event kind with no default arm; a kind that names a download is withheld
  when the download is hidden, and the tests check that exactly the kinds needing
  `downloads.read` name one.
- Requests that name such a tab get 404, lists leave them out, and `downloads_list`
  leaves out their files.
- Its menu entries are not offered for such a tab, its shortcuts do nothing while one
  is shown, and the address-bar keyword sends nothing typed there.
- Its filter lists, request rules, style sheets and content scripts do not apply there,
  and the lock card and the address bar's mark do not list it.
- Groups belong to no container: a group is open or private; the protected tabs in an
  open group are hidden one by one.
- A pop-up window's downloads take the scope of its opener tab.

**With `containers.protected`**, a plugin sees the protected containers the user
allowed it, and only those:

- The grant is Critical. It always asks with hold-to-confirm, on the install card when
  the manifest requires it and in the plugin's settings category when it is optional,
  is off until granted and can be revoked there at any time. The sheet says what the
  browser cannot prevent: what the plugin learns there can outlast the container's
  lock, in its own storage or at the hosts it may reach.
- Holding the grant allows no container by itself. Each protected container's settings
  (Settings, Privacy & security, Containers) list the plugins holding the grant with a
  switch each, and the plugin's category lists the protected containers with the same
  switches. Both are off until the user turns one on.
- In an allowed container the plugin sees the tabs and their files as it sees other
  tabs and files, within its other grants: events, requests, menu entries, shortcuts,
  lists, rules, style sheets, content scripts with `page.scripts`, and downloads with
  `downloads.read`.
- The address-bar keyword still sends nothing typed in a protected container's tab,
  as in a private tab: typed text is the most revealing input there.
- `tab_open` never opens a tab in a protected container.
- Revoking the grant or turning off a container's switch hides the container at once:
  queued events are dropped, requests answer 404 from the next one, lists and rules
  stop with the next request and scripts and styles with the next document; code
  already running in a document keeps running until the document goes, as for any
  revoked script grant (ADR 0035).
- Revoking the grant also forgets the containers allowed under it, so granting it
  again starts with none; an update that drops the grant drops them too. A record that
  allows containers without the grant opens none (`Installed::dropped` says so).
- Deleting a protected container turns it off for every plugin before its tabs close,
  so its queued events are dropped and no plugin is told those tabs closed.
- In an allowed container's tab the lock card lists the plugin without a pause: a
  pause is kept per site in `settings.json`, which would record a site visited there,
  as for private tabs (ADR 0062).
- Events that name a protected container's tab, group or download count under
  `containers.protected` in the plugin's audit counts.
- The switches are kept with the plugin: an installed plugin's in its install record
  (`containers`, written only when not empty, so a record that allows none keeps the
  bytes and the seal it had before), which the plugin-set seal covers like its grants,
  so a change made outside the browser disables the plugin once the seal is checked;
  an unpacked plugin's (`--load-plugin`, on throwaway profiles only) in memory for the
  run. Turning a switch on for an installed plugin waits for the Passwords keyring to
  be unlocked, when there is one, so the set is sealed again; turning one off never
  waits.
- Not in `settings.json`: it is not sealed, and anything that can write the profile
  could open a container to a plugin. Not in the container's own sealed state
  (ADR 0025): only some protection levels keep one, and it cannot be read while the
  container is locked, when both lists of switches must still show.

## Consequences

- A protected container is private from every plugin by default, including its
  existence; this closes the counting, timing and file-name channels events and the
  download list left open.
- A plugin that needs a protected container asks once with a hold, and the user then
  chooses container by container; either switch takes it back.
- `tabs.private` no longer reveals more than its name says.
- Plugins allowed a container can keep what they learn after it locks; the sheet says
  so, and the browser cannot enforce forgetting.
- The scope record beside the bus must see every tab, group and download the shell
  adds; a path that forgets one makes its events withheld (fail closed), which the
  end-to-end checks show as a missing event.
- The seal is checked only once the Passwords keyring is unlocked, and not at all
  without one: until then a switch added to a record outside the browser takes effect,
  as a grant added there does.
- Revisit if plugins need a container's data while it is locked (they get nothing
  then), or if users ask to allow a container for a plugin per site.
