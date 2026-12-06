# 0067. Plugin changes while the keyring is locked

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-06

## Context

The plugin-set seal (`docs/plugins/packages.md`, section 9) is the SHA-256 of
`installed.json` and of each plugin's record, sealed under the Passwords keyring. At the
first unlock of a session the browser compares it with the records it read at start-up
and turns off every plugin added or changed since it last sealed: a program running as
the user can write the profile, and the seal is how the browser tells its own changes
from such a program's.

A change that adds something (install, update, a grant, turning a plugin on, allowing a
protected container) waits for the keyring to be unlocked, so the seal follows it. A
change that takes something away applies at once, also while the keyring is locked,
and is sealed at the next unlock: revoking a grant, turning a protected container off
for a plugin, deleting a protected container, turning a plugin off. If the keyring
stayed locked until the browser quit, nothing was sealed. At the next start the record
no longer matched its digest, and at the first unlock the browser turned the plugin off
as "added or changed outside the browser".

Sensitive grants are sealed per plugin under the same keyring (`grants.sealed`,
`docs/plugins/permissions.md`, section 4.4). Revoking one while the keyring was locked
changed only the browser's memory and marked the grants to be sealed at the next unlock.
If the browser quit first, the next start read the old sealed grants back: the revoked
grant came back.

Two user actions widened a record without waiting for the keyring: switching an event
kind on and turning automatic updates on. They led to the same false "changed outside
the browser" after a session without an unlock.

Constraints:

- Anything written unsealed in the profile can be written by such a program too. The
  vault's inbox (sealing to the keyring's public key while it is locked) does not help:
  anyone can seal to a public key, so it proves nothing about who wrote it.
- Asking to unlock before a revocation would leave the access in place when the user
  cancels the prompt, which is the wrong way round for taking access away.

## Decision

Changes that only take access away need no keyring to be accepted, and changes that add
access keep needing it.

- **Narrowing is accepted with proof of the sealed state.** After each successful seal
  the browser keeps the file it sealed beside `installed.json`, unsealed, as
  `plugins/sealed_records.json`. At the check, the seal's digest of the whole file
  proves that copy (a copy whose digest differs is ignored), and a plugin whose record
  only narrows its record there is not taken for changed (`seal::narrows`): the same
  plugin, version, key, package, source, times and rollback version; grants and allowed
  containers a subset; not turned on and automatic updates not turned on where they were
  off; event switches only turned off or added turned off. Every other difference turns
  the plugin off, as before. The plugin-set seal's format does not change.
- **Revoked sensitive grants are kept in a tombstone.** Revoking a sensitive grant while
  the keyring is locked writes `plugins/<id>/grants.revoked`, unsealed, listing the
  revoked capabilities. When the sealed grants are next read, those capabilities are
  removed from them, and the grants are sealed again; the tombstone is removed only
  after that seal succeeded, keeping any capability the new seal still holds. A
  tombstone that does not parse revokes every sensitive grant of the plugin, with a
  notice.
- **Widening waits for the keyring.** Switching an event kind on and turning automatic
  updates on ask to unlock first, as granting and turning a plugin on already did.

## Consequences

- A program running as the user that can write the profile can narrow a plugin's
  record or revoke its sensitive grants without being noticed. That takes nothing from
  the user it could not take by deleting the plugin; it can never add a grant, a
  container, an event or a plugin this way.
- Rolling `seal`, `sealed_records.json` and `installed.json` back together to an older
  authentic state, or a narrowing of it, is not detected, as rolling back `seal` and
  `installed.json` was not before.
- A seal that could not be written leaves a copy that no longer matches it; narrowed
  plugins are then turned off at the next check as before, with the notice.
- Builds that do not know the copy or the tombstone ignore them: they turn narrowed
  plugins off as before, and bring a revoked sensitive grant back. This change therefore
  raises the profile's format generation to 2 (ADR 0066), so the builds with the stamp
  that predate it refuse such a profile; builds before the stamp are not protected.
- The copy and the tombstones are part of a backup like the seal and the sealed grants,
  so a backup restores them together.
- Revisit if a change that takes access away ever needs to change a field that also
  grants something (for example a version), or if the vault gains an authenticated way
  to record changes while locked.
