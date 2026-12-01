# 0027. Saving logins while locked, and user-name hints

Status: Proposed
Date: 2026-12-01

This decision is security-sensitive: it adds key material derived from keyring master
secrets, a public-key encryption path, and data that is readable without unlocking. It
needs review by both maintainers before it is accepted or merged. It builds on the vault
(`docs/adr/0008-vault.md`) and saved passwords (`docs/adr/0014-saved-passwords.md`); the
threat model is in `docs/security/threat-model.md`.

## Context

- Saving a login needed an unlock first: the save card turned into the unlock card. A
  user who signs in to a site while the saved passwords are locked either unlocks then
  or loses the login.
- While locked, the login dropdown showed only "Unlock saved passwords", so the user
  cannot tell which of several accounts on a site an unlock would offer.
- The browser cannot encrypt anything to a locked keyring with the vault as it was:
  every key it had came from the master secret, which only an unlock releases.
- Whatever is readable while locked is readable by an infostealer that copies the
  profile. Which sites have saved logins is itself what such a program collects.

## Decision

Two options of the saved passwords' keyring, both sealed under it:

1. **Save new logins while locked** (default on): a login saved while locked is sealed
   to a public key of the keyring and merged at the next unlock.
2. **Show user-name hints while locked** (default off): the dropdown of a locked keyring
   shows rows such as `joh•••••@gmail.com`, read from files that need the site's origin
   and an Argon2id run to find and open.

Only the saved passwords' keyring has these options. Protected containers close their
tabs when their keyring locks, so nothing can be saved or filled in them while locked.

### Inbox key pair (`vault::inbox`)

- Every keyring has an X25519 key pair derived from its master secret through a subkey
  of its own: `subkey = HKDF-SHA256(ikm = the 64-byte master secret, salt = keyring id,
  info = "vault inbox key v1", L = 32)`, then HPKE's `DeriveKeyPair(subkey)` (RFC 9180,
  7.1.3). The private key is never stored; it is derived when needed and zeroed after
  use. Only an unlock can produce it, and a rekey (new master secret) gives a new key
  pair with nothing else to re-encrypt.
- The alternative was a private key stored as a blob sealed under the keyring. Deriving
  it from the sealed master secret gives the same property (only an unlock yields it)
  without a new keyring file version or another blob to rotate. The keyring file format
  is unchanged.
- Neither half of the master secret is used as a key by this derivation: the data key
  keeps its one use (sealing blobs) and the auth key its own (the file tag); the master
  secret enters only as HKDF input keying material. An earlier draft keyed HMAC-SHA256
  with the data key itself; a test checks that the key pair no longer matches that
  derivation, and golden values from an independent implementation (Python's `hmac`,
  `hashlib` and `cryptography`) fix the subkey and the public key.
- Sealing is RFC 9180 HPKE, base mode, single-shot, suite DHKEM(X25519, HKDF-SHA256),
  HKDF-SHA256, ChaCha20-Poly1305 (`vault::hpke`), with
  `info = "vault inbox v1" || keyring id` and the caller's header as AAD. The ephemeral
  key is `DeriveKeyPair` over 32 bytes from the vault's `Random`, which RFC 9180 allows
  for `GenerateKeyPair`; this lets the tests reproduce the RFC's appendix A.2.1 vector
  byte for byte. An all-zero shared secret (a low-order public key) is refused.
- Dependencies: `x25519-dalek` 3.0.0 (BSD-3-Clause, released 2026-07-06), with only the
  `static_secrets` and `zeroize` features, adding `curve25519-dalek` 5.1.0, its derive
  macro 0.1.1, `fiat-crypto` 0.3.0 and a second `rand_core` (0.10.1, not called). `ring`
  (already built for TLS) was preferred, but its agreement API only offers single-use
  ephemeral private keys that cannot be imported, so it cannot hold the recipient's
  key; it provides HMAC-SHA256 for HKDF. `ring::hkdf` is not used because HPKE needs
  the raw output of Extract. The `hpke` crate (0.15.2) was rejected: it pulls the same
  curve code plus generic-array, `hkdf`, `sha2` and an AEAD stack for one suite that is
  80 lines here, checked against the RFC's vectors.

### The public key on disk, and swaps

- `<profile>/passwords/<keyring>.inbox` (58 bytes: magic `NLINBOX\0`, version 1, keyring
  id, public key) is written while the option is on and removed when it is off.
- Nothing can authenticate it while locked. It is checked instead:
  - at every unlock, against the key derived from the master secret;
  - during a session, against the key used first (derived at an unlock or read at the
    first locked save): a file that changes in a running session is refused at once,
    with a message, and nothing is sealed to it.
- A difference at unlock means the file was replaced: the browser says so ("whoever
  replaced it may have read the logins saved since"), writes the real key back, and
  merges nothing from the queue. Items it can still open go to the review list as
  "Not added" for the user to keep or discard; items sealed to the other key cannot be
  opened and are kept as unreadable files until discarded.
- Detection is after the fact by design. Someone who can replace the file while the
  browser is not running can read every login saved while locked until the next unlock.
  That program can also log keystrokes on X11 and read the files; the option trades
  that exposure (logins typed while locked) for not losing them.

### Queue format

`<profile>/passwords/<keyring>.queue/<32 random hex digits>.item`, one file per login,
each exactly 6 202 bytes:

```
magic      8   "NLQUEUE\0"
version    2   1
sealed     48 + 6144   HPKE enc (32), ciphertext, tag (16)
AAD        = magic | version | the item's id (its file name)

plaintext, 6144 bytes
  scope      1 + 4   0 = default tabs (then 0), 1 = container (then its id)
  saved_at   8       i64, seconds since the Unix epoch
  origin     2 + n   canonical origin, 1..=300
  username   2 + n   0..=1024
  password   2 + n   1..=4096
  padding          zero bytes
```

- The largest login fits (a compile-time assertion), so the size never depends on it.
- **The origin is hidden** with the rest. Showing it would let the browser skip offering
  logins it already has, but it cannot tell that while locked anyway (the store is
  sealed), and an infostealer would learn which sites the user signs in to while
  locked. The cost: every login submitted while locked is offered again, even a saved
  one; the merge drops exact duplicates silently.
- What leaks: the number of items, their times (file times), and that the user saved
  while locked. At most 200 items wait; more are refused with a message.
- Parsing is strict (exact sizes, version, canonical origin, scope, zero padding, an id
  that must match the name), tested with truncated, oversized, renamed, wrong-version,
  wrong-key and modified items.

### Merging and review

- At unlock (before anything else uses the stores): the queue is opened, each login
  merged into its store without replacing anything (`logins::review::merge`): a new
  site and user name is added; the same login again is dropped; the same site and user
  name with another password is a conflict and changes nothing; a full store rejects it.
- Every merged, conflicting, rejected or unreadable item becomes an entry of the review
  list, `<keyring>.review`, sealed under the keyring (context `locked saves review v1`,
  padded to 4 KiB, strict format in `logins/review.rs`). Order of writes: stores, then
  the list, then the queue files are deleted; a crash in between leaves items that merge
  as duplicates or are found listed by id.
- An item that does not open is renamed `<id>.unreadable` and listed; it is deleted only
  when the user discards it. Nothing from the queue is ever dropped without the user.
- The window shows a notice ("1 login saved while locked was added", "… needs your
  decision") with Dismiss and Manage; Manage opens "Saved while locked" in the settings,
  where each entry can be kept (a conflict then replaces the saved password), edited and
  kept, or discarded (an added login is deleted again).
- Anyone who can write the profile can seal items to the public key: senders are not
  authenticated, and cannot be without a secret available while locked. Such an item
  could plant a login (for example the attacker's own account on a site, so that the
  user signs in to it). Merging never replaces a saved password, and every added login
  is listed with a note to discard what the user does not recognize; the user's
  decision (accepted by default) is kept.

### Filling

A queued login cannot be filled before the unlock: the store does not have it. The save
card says so while locked, and its confirmation says "Encrypted until you unlock saved
passwords; it can be filled after that".

### Rotation

Rotating the keys merges the queue first (it is sealed to the old key) and refuses to
rotate while items still wait. The review list and the options are re-sealed with the
stores (staged as `.next`, committed with the keyring file, renamed after). The next
inbox key is staged as `<keyring>.inbox.next` and renamed after the commit; an unlock
that finds a staged key equal to the derived one finishes the rename, and while one is
staged no login is sealed (the browser cannot tell which key is current).

### User-name hints

- Per keyring, `<profile>/passwords/<keyring>.hints/`:
  - `salt` (54 bytes: magic `NLHSALT\0`, version, Argon2id m, t, p, 32-byte random salt);
  - one file per site, named by the first 16 bytes of
    `Argon2id(input = "<scope>|<origin>", salt)` (48-byte output), sealed with
    XChaCha20-Poly1305 under the other 32 bytes, AAD = magic `NLHINT\0\0` | version |
    name; plaintext padded to 1 KiB buckets: up to 16 hints of login id, prefix, mask
    length and domain (`logins/hints.rs`).
- **Masking rule.** For an email address (split at the last `@`, both sides non-empty, the
  domain at most 253 bytes without control characters) the first three characters of
  the part before `@`, a mask, `@` and the domain in full. Otherwise the first three
  characters and the mask. A name (or part before `@`) of three characters or fewer shows
  only the mask: three characters of a three-character name are the name. Characters are
  Unicode scalar values. Only these parts are stored; the full user name and its length
  never are.
- **Mask length**: drawn uniformly from 4 to 8 when the hint is written (rejection
  sampling), independent of the real length, so it carries no information; the range is
  wide enough not to suggest a length and short enough for a dropdown row. It is redrawn
  whenever the site's hints are rewritten.
- **KDF parameters**: Argon2id m = 32 MiB, t = 6, p = 1, measured at 75 ms median and
  82 ms at the 95th percentile (`results/lookup-kdf-2026-12-01`), the only measured set
  inside the 50 to 100 ms a lookup on focusing a field may cost. The parameters are
  stored with the salt and bounded before Argon2 runs: the floor is the default (a
  written file cannot downgrade the hints written next), the ceiling 64 MiB, t = 16,
  p = 4. The vault's existing `argon2` crate is reused (`vault::LookupKey`); password
  slots keep their own, higher floor.
- **Thread**: lookups and writes run on a thread of their own ("hints"), never on CEF's
  threads and not behind the vault's thread (which can wait minutes for a PIN or a
  touch). Derived keys are cached per keyring, salt and site for the session. A lookup
  for a site without hints costs one derivation once per session; a keyring without a
  salt file costs nothing.
- **Lifecycle**: written by the vault's thread after a store changed (only the sites
  whose ids or user names changed) while the keyring is unlocked and the option is on;
  all sites when the option is turned on. A site whose last login is deleted loses its
  file. Turning the option off deletes the directory, salt included, so turning it on
  again uses a new salt. Hint files found at an unlock while the option is off (planted
  while locked, or left by a deletion that did not finish) are deleted and reported. A
  key rotation does not change the salt.
- **Choosing a hint** opens the unlock card in the dropdown's place; after the unlock,
  exactly that login (by id) is filled, through the same checks as any fill, and the
  vault's thread first checks that the login belongs to the field's origin. A hint file
  proves nothing: anyone who knows the salt and an origin can write one.
- **What it protects and what it does not.** A copy of the profile does not list the
  sites; finding whether a given site has logins costs one Argon2id run (75 ms on the
  measured machine, 32 MiB; an attacker with more hardware runs guesses in parallel) per
  site and scope. That only slows a
  dictionary attack over popular sites; it does not stop one, and the attacker who
  guesses a site learns the hints' prefixes and domains. The number of hint files says
  how many sites have logins. This is why the option is off by default and its
  description says so.

### Options

`<keyring>.options`, sealed under the keyring (context `saved passwords options v1`): magic
`NLKROPT\0`, version, one flag byte (bit 0 save while locked, bit 1 hints). Missing means
the defaults. A program that can write the profile cannot turn hints on; while locked
the browser goes by what is on disk (the inbox key file, the hints' salt file), and
neither is written while its option is off. Options that cannot be read are reported
and the defaults apply until they are changed.

## Consequences

- Logins saved while locked are kept without an unlock and reviewed at the next one.
  The price: a replaced public key, detected only at the next unlock, exposes the logins
  saved meanwhile, and anyone who can write the profile can queue logins for review.
- With hints on, the user sees which account an unlock would fill; a copy of the
  profile then allows a dictionary attack on the user's sites at Argon2id cost.
- Login forms submitted while locked always offer to save, even for saved logins.
- New formats: each is versioned, strict, and tested with hostile input; a change needs a
  new version.
- Revisit if: the vault gains a hardware-backed key usable while locked (a sender could
  then be authenticated), Argon2id at these costs falls well below 50 ms on target
  machines (raise t), or users need more than 16 hints per site.
