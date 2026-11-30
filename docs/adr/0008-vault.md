# 0008. Vault: keyrings with several unlock methods

Status: Proposed
Date: 2026-11-30

This decision is security-sensitive: it defines how browser secrets are protected at
rest. It needs review by both maintainers before it is accepted or merged. The
project-wide threat model (`docs/security/threat-model.md`) does not exist yet; the vault's
own threat model is stated below and must be folded into it when it is written. The
vault's security claims and the tests behind them are in `docs/security/claims.md`.

## Context

The browser needs an encrypted store for secrets: saved credentials later, and now keys
for containers (isolated browsing contexts), each of which must be protected by its own
passphrase. Users also want convenient unlock methods: passkeys and FIDO2 security keys,
Windows Hello, fingerprint and face recognition, the operating system's keyring. Until
such a store exists, browsing data stays in memory only
(`docs/adr/0003-interface-settings-and-session-only-browsing-data.md`).

### Adversaries

| Adversary | In scope | Notes |
|---|---|---|
| Infostealer running once as the user, copying the profile and leaving | Yes, main target | It has the files, unlimited offline time and no user interaction. |
| Infostealer running as the user while the browser runs | Partly | It can read the profile, talk to the session bus, use the user's FIDO2 devices (`/dev/hidraw*` carries the session user's ACL) and log keystrokes in an X11 session. We aim to make theft *noisy* (it needs a user action it cannot fake) rather than impossible. |
| Someone with a copy of the disk or a backup | Yes | Same as the first row, without even the OS keyring. |
| Malware running as root or administrator | No | Out of scope (project rule): it can read any process's memory and every key store. |
| Physical attacker with the unlocked, running machine | No | |
| Remote web content | Not here | Chromium's sandbox and site isolation; the vault is never exposed to renderers. |

Facts that shape the design:

- A same-user process on Linux can read every file the browser can, and can read the
  browser's memory through `ptrace` or `/proc/<pid>/mem` unless Yama's `ptrace_scope`
  is at least 1 or the process is not dumpable (`PR_SET_DUMPABLE`). The browser does not
  yet set `PR_SET_DUMPABLE`; that is a separate, security-sensitive change in `guard`.
- An unlocked Secret Service collection (GNOME Keyring, KWallet) answers any process on
  the user's session bus. No per-application access control exists. This is how
  infostealers read Chromium's "Chrome Safe Storage" key on Linux.
- On Windows, user-scope DPAPI decrypts for any process of the same user. Chromium's
  App-Bound Encryption needs an elevated service and has been bypassed by code injection.
- fprintd (Linux fingerprint) only reports "match" or "no match" over D-Bus to the
  caller (`net.reactivated.Fprint.Device.VerifyStatus`). It never releases key material.
  A decision taken in our process can be skipped by anything that can read our files.
- The CTAP2 `hmac-secret` extension (exposed in WebAuthn as `prf`) makes a FIDO2
  authenticator return a 32-byte secret derived from a per-credential key that never
  leaves the device, only after user presence (touch) and optionally user verification
  (on-device PIN or fingerprint). Without the device and a touch, the secret cannot be
  obtained.
- Argon2id is the memory-hard password KDF recommended by RFC 9106. Its section 4 gives
  t=3, p=4, m=64 MiB as the "second recommended option" for memory-constrained use.

## Decision

Secrets are encrypted under random per-keyring keys, and each unlock method only wraps
those keys (an envelope, as LUKS key slots do), in a new pure crate `crates/vault` with
injected storage and randomness. The password method is implemented first; every other
method implements the same `UnlockMethod` trait, which must return key material, never a
yes/no decision.

### Key hierarchy

```
unlock method ──derives──> KEK (32 bytes, per slot)
                              │ XChaCha20-Poly1305, AAD = file header + slot header
                              ▼
                   keyring master secret (64 random bytes)
                      ├── data key  (bytes 0..32): seals caller data
                      └── auth key  (bytes 32..64): authenticates the whole keyring file
```

- **Keyring**: an independent unit with a random 16-byte id, a random master secret and
  1 to 16 key slots. Each container gets its own keyring with its own passphrase; a
  keyring for saved credentials will be another one. Keyrings share nothing.
- **Key slot**: a method id, the method's public parameters (for a password: Argon2id
  costs and a salt) and the master secret wrapped under the slot's KEK. Adding or
  removing a slot rewrites only the small keyring file; data sealed with the keyring is
  never re-encrypted.
- **Sealing**: callers store their own data as sealed blobs (XChaCha20-Poly1305 with a
  random 24-byte nonce under the data key). The AAD binds the blob header, including the
  keyring id, and a caller-supplied context string (for example a container id and a
  purpose), so a blob cannot be moved to another keyring or another purpose.
- **Whole-file authentication**: after any slot unwraps the master secret, an AEAD tag
  under the auth key over every byte of the file (all slots, the generation counter) is
  verified. Adding, removing, reordering or editing any slot, including unused ones, is
  detected at the first unlock. Before that, a modified slot can only fail to unlock.
- XChaCha20-Poly1305 is chosen for its 192-bit nonce: nonces are random, so no counter
  has to be stored, and collisions are negligible at any realistic volume.

### On-disk format, version 1

All integers are little-endian. Parsing is strict: exact lengths, no trailing bytes,
every length prefix and count bounded, unique slot ids. An unknown version is refused.

```
keyring file
  magic        8   "VAULTKR\0"
  version      2   1
  keyring_id  16
  generation   8   incremented on every rewrite
  slot_count   2   1..=16
  slot × slot_count
    slot_id     16
    method       2   non-zero; 1 = password
    params_len   2   1..=1024
    params       params_len
    nonce       24
    wrapped     80   master secret (64) + Poly1305 tag (16)
  header_nonce 24
  header_tag   16   AEAD tag of an empty message, key = auth key,
                    AAD = every byte before header_nonce

slot AAD = magic | version | keyring_id | slot_id | method | params_len | params

password params (method 1), exactly 45 bytes
  algorithm    1   1 = Argon2id v1.3, passphrase as raw UTF-8, 32-byte output
                   2 = Argon2id v1.3, passphrase in Unicode NFC as UTF-8, 32-byte output
  m_cost_kib   4
  t_cost       4
  p_cost       4
  salt        32

sealed blob
  magic        8   "VAULTSL\0"
  version      2   1
  keyring_id  16
  nonce       24
  ciphertext   n + 16
  AAD = magic | version | keyring_id | caller context
```

A fixture written by an independent implementation (Python `argon2-cffi` and PyNaCl,
`crates/vault/tests/fixtures/make_golden.py`) is unlocked and re-serialized byte for byte
by the tests, so the format description and the code cannot drift apart unnoticed.

### Password method

- KEK = Argon2id(NFC(passphrase), salt, m, t, p), 32 bytes, with a random 32-byte salt
  per slot.
- New slots use RFC 9106's second recommended option: m = 64 MiB, t = 3, p = 4. The
  `argon2` crate computes the lanes sequentially, so p does not change the unlock time
  here. Unlock time on our machines is UNVERIFIED (not measured yet).
- Parameters read from a file are checked before Argon2 runs: below the floor
  (m < 64 MiB, t < 3) is refused as a downgrade, above the ceiling (m > 1 GiB, t > 16,
  p > 8) is refused so a hostile file cannot make the browser allocate or spin without
  bound. The worst a hostile file can still cause per unlock attempt is one Argon2 run
  at 1 GiB and t = 16 for each of its up to 16 password slots, since a wrong or refused
  passphrase is tried against every password slot. The parameters are also part of the
  slot's AAD, so changing them breaks the unwrap even within the bounds.
- Raising the floor would lock out existing slots, so it only happens with a format
  migration. Stronger defaults are rolled out by re-wrapping a slot with new parameters
  at the next successful unlock (`replace_slot`), when the passphrase is at hand.
- Passphrases are normalized to Unicode Normalization Form C before Argon2 (algorithm 2),
  as RFC 8265's OpaqueString profile does, so the same passphrase typed through input
  methods that produce composed ("é") or decomposed ("e" + U+0301) characters unlocks the
  same slot. Only NFC is applied: no width mapping, no NFKC (the "ﬁ" ligature stays a
  different character), no case folding, no trimming, and OpaqueString's mapping of
  non-ASCII spaces and its disallowed characters are not applied, so every passphrase a
  user could type stays valid. Slots with algorithm 1 (raw UTF-8, written before this
  change) are still read and hash the bytes as given; new slots always use algorithm 2.
  Golden tests compare the normalization and the key with Python's `unicodedata` and
  `argon2-cffi`, and a fixture written by the independent implementation opens with
  composed and decomposed input.
- Argon2's working memory (64 MiB) is allocated by the vault, zeroed after use, and
  allocation failure is an error instead of an abort.

### Recovery codes

- A recovery code is 28 characters of Crockford's base32 (140 bits from the system's
  CSPRNG, one random byte's low five bits per character), shown once as seven groups of
  four (`0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV`) and never stored by the vault.
- It is an ordinary password slot (method 1, algorithm 2) whose passphrase is the code in
  canonical form: uppercase, without separators. Input is canonicalized before hashing:
  case is ignored, hyphens and ASCII whitespace are dropped, and I and L read as 1, O as
  0, as Crockford's base32 specifies. Any other character, or a length other than 28, is
  refused before Argon2 runs; the error names the position, never the characters.
- Argon2id runs at the same cost as for passphrases. The code would not need it, but one
  code path is easier to review than two.
- Slots do not record whether they hold a passphrase or a recovery code; the UI keeps that
  label if it needs one.

### Unlock method matrix

"Protects against a same-user infostealer" means: an infostealer that copies the profile
and leaves cannot unlock the keyring, and one that stays resident needs an action by the
user (touch, biometric, typed secret) that it cannot perform itself.

| Method | Platform | Releases a key? | Same-user infostealer | Offline copy of the profile | Rate limiting | Status |
|---|---|---|---|---|---|---|
| Password (Argon2id) | all | yes (KDF) | copy-and-leave: only by guessing, at Argon2 cost; resident: keylogger or memory read defeats it | guessing at Argon2 cost | none real (offline) | implemented |
| Recovery code (generated, 140 bits, shown once) | all | yes (password slot) | same as password, but unguessable | unguessable | not needed | implemented |
| FIDO2 security key, `hmac-secret`/PRF | Linux, Windows, macOS | yes (from the device) | needs the device and a physical touch per unlock; malware can only ask the user to touch (noisy) | useless without the device | on the device (PIN retries) | designed, first next step |
| Passkey on a phone (hybrid transport + PRF) | all, needs CTAP 2.2 hybrid | yes | as FIDO2 | as FIDO2 | on the phone | designed, later; large implementation |
| TPM 2.0 sealed key with PIN (authValue) | Linux, Windows | yes | needs the PIN; TPM dictionary-attack lockout limits guessing; access to `/dev/tpmrm0` varies by distribution | bound to this machine's TPM | yes, in hardware | designed, later |
| Windows Hello (`KeyCredentialManager`, NGC key, TPM-backed when present) | Windows | yes: a deterministic RSA signature over a fixed challenge, hashed into the KEK | each use shows a Hello prompt; malware can trigger the prompt and hope the user accepts | bound to this machine's Hello container | in Windows | designed |
| macOS Keychain item with access control (Touch ID / Face ID, Secure Enclave) | macOS | yes, after biometric | biometric prompt per release | bound to the machine | in macOS | designed; macOS is not a supported platform |
| OS keyring: Secret Service (Linux) | Linux | yes, a stored random KEK | **no**: any process on the session bus reads it while the collection is unlocked | yes, if the copy excludes the login keyring | no | designed only (see below) |
| DPAPI user scope | Windows | yes | **no**: any same-user process can call `CryptUnprotectData` | yes, if the copy excludes the user's DPAPI master keys | no | designed only |
| Fingerprint via fprintd | Linux | **no**, decision only | **no** | **no** | in fprintd | not offered as an unlock method |

Fingerprint on Linux can only gate: it decides whether our own code continues, and our
code and files are readable by the adversary. It is not offered as a method, because a
user would reasonably believe it protects the keyring. It may later be offered only as
user verification *on* a FIDO2 key with a built-in sensor, where the key releases the
secret. Face ID and Windows Hello are acceptable because the platform releases (or
signs with) a key, not only a decision.

Secret Service is left designed only: its protection against the main adversary is nil,
the D-Bus client (`zbus`) is a large dependency, and its real use (an "unlock with my
login" convenience that defends only against offline copies of the profile) must be
presented to users as exactly that. Planned method ids: 2 FIDO2 `hmac-secret`, 3 Secret
Service, 4 Windows Hello, 5 TPM 2.0, 6 macOS Keychain, 7 DPAPI.

### Memory hygiene

- Every secret type (`Kek`, the master secret, passphrases, opened plaintext) zeroes its
  memory on drop (`zeroize`), has a `Debug` implementation that prints `[redacted]`, and
  is not `Clone`. The zeroing itself is UNVERIFIED: no test inspects freed memory, and
  copies made by the caller (a passphrase string from the UI) are outside the vault's
  control.
- AEAD decryption verifies the tag before decrypting, into zeroing buffers.
- No secret, passphrase, key or plaintext is logged or put in an error message; errors
  name the failing field and the keyring or slot id only.
- Not done yet (phase 2): `mlock` and `MADV_DONTDUMP` for the long-lived master secrets
  (page-aligned, one page per secret, since `mlock` does not nest), and
  `PR_SET_DUMPABLE=0` for the browser process in `guard`, which also blocks same-user
  `ptrace` and `/proc/<pid>/mem`. Argon2's working memory cannot reasonably be locked.

### Rate limiting and lockout

An attacker with a copy of the file guesses offline, where no counter in our code or our
files applies; a counter in a user-writable file can be reset by the same adversary.
Argon2id's cost is the only real limit for passwords. The UI should still throttle
repeated failures (exponential delay, in memory) against someone at the keyboard, and
say honestly that it does not stop offline guessing. Real lockout comes from hardware
methods: FIDO2 PIN retry counters, TPM dictionary-attack protection, Windows Hello.

### Revocation, rollback and recovery

- Removing a slot or changing a passphrase does **not** revoke a copy of the file taken
  before: the master secret is unchanged, so the old file still opens with the old
  secret. A test documents this. Rotating the master secret (`rekey`) is what the UI
  must offer after a suspected compromise.
- `rekey` writes a new file with the same keyring id, the next generation, a fresh master
  secret and one freshly enrolled slot per method the caller passes (fresh salts, a new
  TPM seal, a new hmac-secret salt). Slots that are not re-enrolled are removed: a slot
  wraps only the old secret, and re-deriving its key would reuse whatever the compromise
  exposed. A rekey with no method is refused. Every blob the caller lists is opened under
  the old secret first (any failure aborts with nothing changed) and sealed again under
  the new one.
- After a rekey, the old master secret opens none of the new blobs, and the new file does
  not unlock with credentials that were not re-enrolled. Re-enrolling the same passphrase
  keeps it working, so a leaked passphrase must be replaced, not re-enrolled. Copies of
  the old file and old blobs taken before still open together with the old credentials.
- The keyring file and the caller's blobs cannot be replaced atomically together, so the
  rekey has two phases: `prepare_rekey` returns the new blobs without changing anything;
  the caller stores them beside the old ones, then `commit_rekey` writes the keyring file
  (refused if the file changed since the rekey was prepared), then the caller replaces
  the old blobs. A crash before the commit leaves the old pair valid; a crash after it
  leaves the new file with the new blobs already stored.
- The file carries a generation counter, covered by the file tag. Detecting a rollback to
  an older, authentic file needs a counter stored elsewhere (TPM NV index, OS keyring, a
  FIDO2 large blob); until then rollback is undetected.
- There is no backdoor and no escrow. Recovery is another slot: a generated recovery code,
  or a second security key. Losing every method loses the keyring's data, by design, and
  the UI must say so before the user removes a method. Deleting a keyring file destroys
  the master secret and with it every blob sealed under it, though copies of the file
  made earlier (backups) keep working with their old credentials.

### Storage

- The core works on byte slices; a `Store` trait provides persistence. `DirStore` keeps
  one `<keyring id>.keyring` file per keyring in a directory created with mode 0700,
  files with mode 0600, written to a temporary file, synced and renamed. A directory or
  file that other users can access is refused, and files larger than the format's maximum
  are refused before reading.
- Updates through `Vault` refuse to overwrite a keyring file that changed since it was
  unlocked (lost-update protection between two handles), not concurrent writers in
  different processes; the browser has one browser process per profile.
- Keyring files reveal how many keyrings exist and which unlock methods each has. They
  carry no names; mapping a container to its keyring id is the caller's job.

### Dependencies

`argon2` 0.6, `chacha20poly1305` 0.11 and `zeroize` 1.9 (RustCrypto, MIT or Apache-2.0,
released 2026), and `getrandom` 0.4 for the operating system's CSPRNG. No new C code. The
`argon2` crate's own Blake2b is used only inside Argon2.

`unicode-normalization` 0.1.26 (unicode-rs; MIT or Apache-2.0, with Unicode-3.0 for the
Unicode data tables; released 2026-10-16, the de facto standard NFC implementation in
Rust) normalizes passphrases. Its only dependency is `tinyvec` 1.13 (Zlib, Apache-2.0 or
MIT, released 2026-09). The standard library has no Unicode normalization.

### Roadmap

1. This change: format, key hierarchy, password method, `UnlockMethod` trait, `Store`,
   `DirStore`, tests. Not used by the browser yet.
2. Wiring for containers: keyrings created and unlocked from the UI, passphrase prompt,
   in-memory throttling; `mlock`/`MADV_DONTDUMP` for master secrets; `PR_SET_DUMPABLE=0`
   (in `guard`, needs its own review). Recovery codes and `rekey` are implemented in the
   crate.
3. FIDO2 `hmac-secret` method (dependency decision between `libfido2` through FFI and a
   Rust CTAP crate, its own ADR or an amendment), tested against real devices.
4. Saved credentials in a keyring; session restore and history moved out of memory-only
   (supersedes parts of ADR 0003).
5. Windows Hello and TPM methods; rollback anchor; Secret Service as a clearly labelled
   convenience if users still want it.
6. Passkeys over hybrid transport; macOS methods if macOS becomes a supported platform.

## Consequences

- Unlock methods can be added and removed without touching stored data, and keyrings are
  independent, so a container's passphrase opens only that container's keys.
- Password-only keyrings are as strong as the passphrase and the Argon2 cost against an
  offline attacker; against a resident same-user infostealer with a keylogger they are
  not. Only hardware-backed, presence-gated methods change that, which makes the FIDO2
  method the most valuable next step.
- Each password unlock briefly allocates 64 MiB; acceptable for a rare, user-initiated
  action, but it should be measured on low-memory machines.
- The strict format means any change needs a new version and a migration; old versions
  are read and rewritten in the new one after a successful unlock, never silently
  accepted with weaker rules.
- Revisit if: Argon2 unlock time on target machines exceeds about one second, a Secret
  Service or DPAPI variant appears that binds secrets to an application, a review finds a
  weakness in the format, or a CEF change offers an encrypted profile store that
  containers could use directly.
