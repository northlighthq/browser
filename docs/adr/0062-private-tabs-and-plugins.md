# 0062. Private tabs and plugins

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-06

## Context

A private tab runs in a session of its own that keeps nothing on disk and ends when
its last tab closes. Users open one so that what they do there leaves no trace. Until
now the plugin platform treated private tabs unevenly: content scripts, styles, lists,
rules, menus, shortcuts and the address-bar keyword left them out, and requests named
them with a 404, but events still reported a private tab's opening, closing,
activation and moves with its id (only the location was blanked). A plugin could count
private tabs, time them and link them to the tabs around them.

Some plugins have a real reason to work in private tabs: an ad blocker's lists, a
reader mode's styles, a translator's scripts, a tab manager that sorts every tab. Users
who install such a plugin expect it to keep working when they open a private tab, and
other browsers let them allow an extension there one by one.

Facts that constrain the design:

- Events are emitted where the shell changes, sometimes while the shell state is
  borrowed, so the decision about a tab's privacy cannot read the shell then.
- Some events carry no tab id of their own (a split closing or resizing names the
  window), and others name a neighbour (a move "before" another tab, a tab's opener).
- What a plugin learns it can keep in its own storage or send to the hosts it was
  granted; the browser cannot take it back when the private session ends.
- A pause ("Pause on this site", ADR 0035) is kept in `settings.json` by site.

## Decision

Private tabs and private groups do not exist for a plugin unless the user granted it
`tabs.private`; with that grant they exist for it as other tabs do, within its other
grants.

**Without `tabs.private`** (every plugin by default):

- No event about a private tab or group reaches the plugin, not even its id
  (`plugins::events::public_view`, which decides every event kind with no default
  arm). A move before a private tab names the next tab that is not private; a split
  with a private half is withheld; a private opener is left out of a public tab's
  creation. Whether a tab or group is private is recorded beside the event bus when the
  shell adds it, and an id the record lacks counts as private.
- Requests that name a private tab or group get 404, the same answer as for an id
  that never existed, and lists leave them out. Every request kind says which tabs and
  groups it names, so a new kind does not compile until it does.
- Its content scripts, style sheets, filter lists and request rules do not apply in
  private tabs; its menu entries are not offered there and its shortcuts do nothing
  while one is shown; the lock card and the address bar's mark do not list it there.

**With `tabs.private`**:

- Events about private tabs and groups reach it whole, then redacted by its other
  grants as any event (origins with `tabs.origins`, addresses with `tabs.urls`).
- Requests may name private tabs and groups; `tabs.write` acts on them as on others.
- Its content scripts (with `page.scripts`, and `page.scripts.main`), style sheets,
  filter lists and request rules apply in private tabs; its menu entries are offered
  for them and its shortcuts work while one is shown.
- The lock card and the address bar's mark of a private tab list it. The card offers
  no "Pause on this site" or "Resume" there, because a pause is kept in the settings
  by site and would record a site visited privately.

`tabs.private` is graded Critical: it reads by itself nothing new, but turns every
other reading grant into a reading of what the user does in private. It always asks
with hold-to-confirm, on the install card when the manifest requires it and in the
plugin's settings when it is optional; it is off until granted and can be revoked at
any time there. Revoking it stops events at once (the queued ones are dropped), and
scripts, styles, lists and rules from the next request and the next document; code
already running in a private document keeps running until the document goes, as for
any revoked script grant (ADR 0035).

The hold sheet says plainly what the browser cannot prevent: "What it learns in
private tabs can outlast them: it can keep it in its own storage or send it to the
hosts it may reach, after the private tabs are closed." Plugin storage is not split
per session: a plugin holding the grant has one store, and nothing marks what it wrote
from a private tab. Sessions are never mixed: the plugin acts on a private tab only
through the browser, which keeps the tab in its own session, and the plugin gets no
cookie, no storage of the page and no request context of any session.

These stay out of private tabs even with `tabs.private`, each for a reason of its own:

- `tab_open` never opens a private tab or session: the user starts private sessions.
- The address-bar keyword sends nothing typed in a private tab: typed text is the
  most revealing input there, and keyword mode in a private window is not built.
- Downloads, saved pages and prints from private tabs are neither listed nor
  reported: they are files, not tabs, and their names often say what they are.
- A plugin's new tab page and grid tiles are not shown in private tabs, which keep the
  browser's own page.
- `credentials.fill` never fills in a private tab ([passwords](../plugins/passwords.md)):
  saved logins are not offered there to the browser's own filling either.
- `automation` never acts on a private tab: agent tabs are tabs of their own, and a
  private tab cannot become one ([automation](../plugins/automation.md)).

Requests check the tabs and groups they name centrally, so a holder passes that check
for a private tab; the handlers of `credentials_pick` and of automation (not built yet)
must refuse private tabs themselves. `page_snapshot` (`page.read`, not built yet) is
the user's gesture on the tab and follows `tabs.private` like other requests.

## Consequences

- Private tabs are private from plugins by default, including their existence, which
  closes the counting and timing channel events left open.
- A plugin that needs private tabs asks once with a hold, and the user can take the
  grant back in its settings; the install card names it like other Critical grants.
- Plugins holding the grant can keep what they learn after the private session ends.
  The sheet says so; the browser cannot enforce forgetting.
- The private-tab record beside the bus must see every tab and group the shell adds;
  a path that adds one without recording it makes its events withheld (fail closed),
  which the end-to-end checks would show as a missing event.
- Revisit if plugins need per-session storage (a store that ends with the private
  session), or if users ask to allow private tabs per site rather than per plugin.
