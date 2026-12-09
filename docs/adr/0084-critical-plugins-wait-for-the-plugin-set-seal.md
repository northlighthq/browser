# 0084. Plugins holding Critical or Sensitive grants wait for the plugin-set seal

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-09

## Context

Any program running as the user can write the profile
(`docs/security/threat-model.md`, "Infostealer resident as the user"). It can plant a
plugin package signed with a key of its own and a record in
`<profile>/plugins/installed.json` that pins that key and grants it whatever it wants.
Every check made at load (`plugins::install::verify_installed`) passes, because the
package is consistent with the record.

The plugin-set seal (`docs/plugins/packages.md`, section 9) is what finds such a
plugin: the browser seals the SHA-256 of every records file it writes under the
Passwords keyring, and compares the seal with the file read at start when that keyring
is first unlocked in a session. Until then, the plugins ran on the unverified records
with every grant except the Sensitive grade, whose grants are sealed apart
(`docs/plugins/permissions.md`, section 4.4). That included the Critical grade:
`page.scripts` and `page.scripts.main` on every site (JavaScript in every page the user
visits, in the page's own world for the latter), `omnibox.suggest` (everything typed in
the address bar), `tabs.private`, `containers.protected`, `page.read` and
`clipboard.read`. A session in which the user never unlocks Passwords never ran the
check at all, and a profile without a Passwords keyring had no seal to check: such a
plugin ran for good. On a keyring-less profile the first keyring the user created
sealed whatever the records said at the time, planted plugins included.

## Decision

An installed plugin that holds a capability of the Critical or Sensitive grade does not
start until the plugin-set seal has been checked in the session, and only if the check
did not turn it off. Without a Passwords keyring it never starts, and those grades
cannot be granted.

- The rule is pure and tested in `plugins::install::start`. `guarded` is "grade at
  least Critical", read from the catalog (`Capability::grade`), so a capability added to
  either grade later is covered without a list to keep.
- What a plugin holds is what its record grants (every catalog name in it, a sensitive
  name written there by another program included) and its sensitive grants once read.
  A plugin whose manifest lists a Sensitive capability also waits while a keyring
  exists or the browser does not know yet: its grant is sealed and unknown until the
  check. Without a keyring no such grant can exist, so it starts at once, as a plugin
  with an optional `credentials.fill` did before.
- An optional Critical capability the user has not granted does not hold a plugin back;
  a plugin that holds one waits as a whole. Starting it at once with the Critical grant
  stripped was rejected: every later hand-over of grants to the hosts (a grant, a
  container allowed, sensitive grants read after the check) would need the same filter,
  and each is a path that could leak. With the rule on the whole plugin there is one
  place that starts plugins (`activate`) and one that hands grants over
  (`refresh_grants`); both apply it, and a running plugin given a Critical grant before
  the check is stopped and held instead.
- Until the keyring list of the session arrives, presence is unknown and counts as
  "may have one": guarded plugins wait. When the list says there is no keyring, they
  stay held with that reason, and the plugins that waited only for a sealed grant start.
- A first seal made without a keyring at start (the user creates Passwords in the
  session) no longer vouches for every record: the plugins whose records hold a
  Critical or Sensitive grant are turned off, with the reason, and the user turns them
  on again if they installed them (`start::unproved`). Nothing could have sealed those
  grants when they were written.
- Granting a Critical capability, and installing a package that requires one, are
  refused without a Passwords keyring with "set up Passwords & keys first", as for
  sensitive grants. Revoking is never refused.
- A plugin held back shows `waiting` in Settings, Plugins and in its category, with
  why. When any plugin waits for the check, one notice in the tray names them and
  offers Unlock, which opens the Passwords keyring's vault card; the plugins start once
  the check passes, without a restart. "Not now" hides the notice for the session.
- Unpacked plugins (`--load-plugin`) are unaffected: the switch is refused on the real
  profile (`guard::DANGEROUS_SWITCHES`).

## Consequences

- A plugin planted with a Critical grant runs nothing before the first unlock of a
  session, and nothing at all on a profile without a Passwords keyring.
- Users with such plugins unlock Passwords once per session before those plugins
  start; plugins holding nothing above High start at once as before.
- On a profile that had no keyring, plugins holding Critical grants from before this
  change stop, and are turned off when the user sets up Passwords; they are turned on
  again by hand once.
- The catalog in `docs/plugins/permissions.md` lists Critical and Sensitive capabilities
  that `Capability::ALL` does not have yet (`files.write`, `device.hid`, `capture.*`,
  `program:`, `dbus:` and others). They are covered by the rule once they join the
  catalog with their grade; nothing about them is tested now.
- Rolling `installed.json` and `seal` back together to an older authentic pair is still
  not detected.
- Revisit if the seal can be checked without the user (a key that needs no unlock),
  which would remove the wait.
