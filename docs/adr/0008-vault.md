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

FIDO2 params (method 2), 38 + rp_id_len + credential_len bytes
  version         1   1
  flags           1   bit 0: the key's PIN was used (user verification); others zero
  salt           32   hmac-secret salt
  rp_id_len       1   1..=64
  rp_id               [a-z0-9.-], ends in ".invalid"; new slots use
                      "vault.northlight-browser.invalid"
  credential_len  2   1..=512
  credential          the key's credential id (non-resident)

TPM params (method 5), 49 + public_len + private_len bytes
  version         1   1
  m_cost_kib      4   Argon2id costs and salt for the PIN, bounded as for passwords
  t_cost          4
  p_cost          4
  salt           32
  public_len      2   1..=256
  public              marshalled TPMT_PUBLIC of the sealed object
  private_len     2   1..=512
  private             TPM2B_PRIVATE buffer of the sealed object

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
  here. Decided: these costs stay for passphrases, recovery codes and TPM PINs; unlock
  time on our machines is UNVERIFIED (not measured yet).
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

### FIDO2 security keys (method 2)

- Enrolment creates a **non-resident** credential with the `hmac-secret` extension for the
  relying-party id `vault.northlight-browser.invalid`, then asks for one assertion with
  `hmac-secret` over a random 32-byte salt. The output is the slot's KEK, wrapped like
  every other KEK. Non-resident: the credential id the key returns is its own encrypted
  handle, so enrolling uses none of the key's limited storage and the key itself does not
  reveal which keyrings it opens. The output is used directly: it is a 256-bit PRF output
  under a key that never leaves the device, and the slot AAD already binds it to the
  keyring, slot and parameters. systemd-cryptenroll uses the output the same way for LUKS.
- The relying-party id is under `.invalid`, which can never be registered (RFC 2606), so
  no website can ask a browser for assertions with it; a slot naming any other id is
  refused, so a modified slot cannot point the method at a website's credential. The id
  is stored in each slot, so renaming the product does not break existing slots. The
  name in it is a working name and needs a decision before release.
- User presence (a touch) is always required. User verification through the key's PIN is
  used when the key has a PIN at enrolment, and the choice is stored in the slot: CTAP
  2.1 derives different secrets with and without user verification, so unlocking does
  exactly what enrolment did, whatever the key's state is now. A key enrolled without a
  PIN keeps working without one after the user sets a PIN. A key that later requires
  verification for every use (`alwaysUv`) cannot open a slot enrolled without it, and
  says so. Enrolling a key without a PIN is allowed and announced to the user
  (`Status::EnrollingWithoutPin`); such a slot falls to anyone who holds the key and a
  copy of the profile.
- Each key is its own slot. Unlocking first asks every connected key, without user
  presence and without the extension, whether it holds the slot's credential (CTAP 2.1
  `up=false`: no touch, no secret). Only the key that holds it is asked for the PIN and a
  touch. A slot whose key is not connected is skipped (`NotEnrolledHere`), so any one of
  several enrolled keys unlocks the keyring. Keys that cannot answer silently (CTAP 2.0)
  are asked with a touch. Enrolment refuses to start while several keys are connected.
- PINs: the retries left are shown with each PIN request, a wrong PIN is asked again,
  three wrong PINs in a row ask the user to reconnect the key, and a blocked PIN is
  reported without asking. The PIN entered for enrolment is reused for the second
  request instead of asked twice.
- Waiting: with no key connected the method shows "connect your key" and checks every
  250 ms for up to 60 s or until the user cancels. A requested touch cannot be withdrawn
  from another thread (libfido2 does not document `fido_dev_cancel` as safe during a
  blocking request on another thread); it ends after 30 s (the device timeout) or when
  the key is unplugged.
- Whether a key releases `hmac-secret` output for an assertion without user presence is
  the authenticator's behaviour, not ours: this method never asks for it, but a resident
  infostealer could. UNVERIFIED for the keys users own.
- Access on Linux: systemd's udev rules give the logged-in local user access to FIDO
  devices (`60-fido-id.rules` tags them `ID_SECURITY_TOKEN`, `70-uaccess.rules` adds
  `uaccess`, which grants the active seat session an ACL on the hidraw node). No group
  membership is needed. A key whose node the user cannot open is reported with that
  explanation. The same ACL lets any process of that user use the key, which is why
  presence (a touch) matters.

### TPM 2.0 with a PIN (method 5)

- Enrolment asks for a new PIN, draws a random 32-byte secret (the slot's KEK) and has
  the TPM seal it as a keyed-hash data object under the storage hierarchy. The object is
  `fixedTPM` and `fixedParent` (only this TPM's storage key loads it), `userWithAuth`
  (its authorization value unseals it) and subject to dictionary-attack protection
  (`noDA` clear). The slot stores the public and private areas the TPM returns.
- The authorization value is Argon2id over the PIN in NFC, with the slot's own salt and
  the password method's costs and bounds, so it reveals nothing practical about the PIN
  to anyone who records TPM traffic or tpm2-tss logs. The TPM checks it; the vault never
  compares PINs itself.
- Storage key: an ECC NIST P-256 restricted decryption key (AES-128-CFB for children,
  SHA-256 names, empty unique field) recreated under the owner hierarchy for every
  operation. The TPM derives it from the hierarchy's seed, so the same key comes back
  until the TPM is cleared. A persistent handle was rejected: making one needs
  `EvictControl` with owner authorization, a well-known handle such as `0x81000001` is
  shared with other software (systemd, Windows), and a stray persisted key would outlive
  the browser. The cost is one primary key creation per operation. If the owner
  hierarchy has a password, the method says so and cannot be used.
- Every command runs in an HMAC session salted with the storage key and with parameter
  encryption (AES-128-CFB) both ways, so the secret at sealing, the authorization HMAC
  and the unsealed secret do not cross the bus in the clear.
- No PCR policy: PCR values change with firmware, boot loader and kernel updates, which
  would lock users out after an update, and the vault's adversary (malware running as
  the user on the booted system) sees the PCRs in their expected state anyway.
- Retries: the TPM's dictionary-attack protection is the only limit, and it is real. The
  PIN request shows `TPM_PT_MAX_AUTH_FAIL − TPM_PT_LOCKOUT_COUNTER` as the retries left;
  that counter is shared by everything on the TPM that uses DA-protected authorization,
  so failures of other software count too, and it recovers one failure per
  `TPM_PT_LOCKOUT_INTERVAL` rather than on success. In lockout the method reports it
  without asking for a PIN. A wrong PIN is asked again.
- Binding to the machine is the point and the risk: clearing the TPM (`tpm2_clear`, a
  firmware "clear TPM" option, some firmware updates), replacing the motherboard or
  moving the profile to another machine loses the slot. Such a slot fails to load
  (`TPM_RC_INTEGRITY` or `TPM_RC_BINDING`) and is reported as `NotEnrolledHere` before any
  PIN is asked, and the keyring tries its other slots. Any other load failure
  (connection, TPM memory) is an error, so a good slot is never reported as foreign. A keyring with a TPM slot needs another slot (a recovery code or a security key);
  the UI must insist on it.
- Access: `/dev/tpmrm0` (the kernel's resource manager) is `root:tss 0660` on Arch, so the
  user must be in group `tss` (`sudo usermod -aG tss $USER`, then log in again). Without
  access, or without a TPM, the method fails before asking for a PIN, with that
  instruction. Group `tss` lets every process of the user use the TPM; the PIN and the DA
  limit are what protect the slot.
- tpm2-tss writes its own warnings and errors to stderr (for example when it cannot
  connect); the browser must decide whether to silence them with `TSS2_LOG` when it wires
  the vault in.

### Prompts and threading

Hardware methods block: they wait for a device, a touch (up to 30 s), a PIN, or the TPM.
Every vault call that takes an unlock method runs on a worker thread, never on CEF's UI
or IO thread. Methods report to a `Prompter` on that same thread: `status` (connect the
key, touch the key, enrolling without a PIN) returns at once, `canceled` is polled while
waiting for a device, and `pin` blocks the worker until the user answers or cancels, with
the PIN kind (security key, TPM, new TPM PIN), the retries left and whether the last PIN
was wrong. Errors name the situation the UI must show: `NoDevice` (device not present),
`NotEnrolledHere` (another key or another machine's TPM), `PinBlocked`, `ReconnectKey`,
`LockedOut`, `Timeout`, `Unavailable` (library missing, no access, unsupported device)
and `Canceled`.

### Unlock method matrix

"Protects against a same-user infostealer" means: an infostealer that copies the profile
and leaves cannot unlock the keyring, and one that stays resident needs an action by the
user (touch, biometric, typed secret) that it cannot perform itself.

| Method | Platform | Releases a key? | Same-user infostealer | Offline copy of the profile | Rate limiting | Status |
|---|---|---|---|---|---|---|
| Password (Argon2id) | all | yes (KDF) | copy-and-leave: only by guessing, at Argon2 cost; resident: keylogger or memory read defeats it | guessing at Argon2 cost | none real (offline) | implemented |
| Recovery code (generated, 140 bits, shown once) | all | yes (password slot) | same as password, but unguessable | unguessable | not needed | implemented |
| FIDO2 security key, `hmac-secret`/PRF | Linux (Windows, macOS later) | yes (from the device) | needs the device and a physical touch per unlock; malware can only ask the user to touch (noisy) | useless without the device | on the device (PIN retries) | implemented (Linux); real-device test UNVERIFIED |
| Passkey on a phone (hybrid transport + PRF) | all, needs CTAP 2.2 hybrid | yes | as FIDO2 | as FIDO2 | on the phone | designed, later; large implementation |
| TPM 2.0 sealed key with PIN (authValue) | Linux (Windows later) | yes | needs the PIN; TPM dictionary-attack lockout limits guessing; a keylogger defeats it like a password, but only on this machine; access to `/dev/tpmrm0` needs group `tss` on Arch | bound to this machine's TPM | yes, in hardware | implemented (Linux); real-TPM test UNVERIFIED |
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
- The long-lived master secrets live on pages of their own, locked with `mlock`, marked
  `MADV_DONTDUMP` and `MADV_WIPEONFORK`, and the browser process is non-dumpable; see
  "Wiring into the browser" below. Argon2's working memory cannot reasonably be locked.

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

FIDO2: **libfido2** (Yubico, BSD-2-Clause), through a minimal hand-written binding of the
46 functions the method calls, loaded with `dlopen("libfido2.so.1")` on first use. Evidence
(2026-11-30): libfido2 1.17.0 is the latest tag, commits land weekly (last 2026-11-30),
Arch packages it (built 2026-04-17); OpenSSH's FIDO support and systemd-cryptenroll's
`hmac-secret` unlock of LUKS volumes are built on it; it handles CTAP2 framing, the PIN
protocols, `hmac-secret` encryption and hidraw access, and its API is opaque pointers and
integers, so a binding needs no struct layouts. Not linked at build time: every process of
the browser runs the same executable, so linking would map libfido2, libcbor, OpenSSL's
libcrypto, libudev and zlib into every renderer, and the browser would not start where
libfido2 is missing. Loaded on demand it lives only in the process that unlocks, and its
absence disables the method with a message (install `libfido2`). No new crate: `dlopen`
and `dlsym` are declared directly (glibc provides them). `unsafe` is allowed only in that
module (`#![deny(unsafe_code)]` elsewhere), and each block states its invariant.
TPM: **`tss-esapi` 7.7.0** (Parsec project, Apache-2.0; released 2026-04-24, 8.0 alphas in
2026-02 to 2026-10, last push 2026-11-24, 60 open issues and answered), the maintained Rust
wrapper of tpm2-tss's ESYS API. It links the system's tpm2-tss (BSD-2-Clause; 4.2.0 on
Arch, upstream 4.1.7 released 2026-11-30) at build time through pkg-config, with
pre-generated bindings, and adds 17 crates to `Cargo.lock`: bitfield and
bitfield-macros, enumflags2 and enumflags2_derive, num-derive, num-traits, oid,
picky-asn1, picky-asn1-der, picky-asn1-x509, serde_bytes, tss-esapi-sys, zeroize_derive,
the build helpers pkg-config and target-lexicon (all MIT and/or Apache-2.0,
target-lexicon with the LLVM exception), and hostname-validator (MIT, last release 2022)
and mbox (MIT, last release 2024), which are old but small. The stable 7.7 is used, not
the 8.0 alphas.
A hand-written binding was rejected: unlike libfido2, ESYS takes TPM structures by value
and pointer (`TPM2B_PUBLIC`, `TPM2B_SENSITIVE_CREATE`, unions of algorithm parameters),
whose layouts would have to be copied by hand. A pure-Rust TPM client was rejected: it
would need its own command marshalling and session cryptography (salted sessions with
ECDH and KDFa, parameter encryption).

Because tss-esapi cannot be loaded on demand, it is linked only by the TPM helper
process (`crates/sealer`), never by the vault or the browser; see "Wiring into the
browser" below. Building the workspace still needs tpm2-tss installed, since the helper is
a workspace member.

Rejected for FIDO2:

- `ctap-hid-fido2` 3.6.1 (MIT, released 2026-11-02, one maintainer): a pure Rust CTAP
  client with `hmac-secret`, but it compiles C hidapi in statically and pulls `aes`,
  `cbc`, `ciborium`, `x509-parser`, `anyhow`, `num`, `strum` and more, which is more code
  to review than the binding, for a less proven implementation of the same protocol.
- `authenticator` 0.5.0 (Mozilla, MPL-2.0): last release 2025-10-22, outside the
  12-month maintenance window, and it needs NSS or OpenSSL as its crypto backend.
- `webauthn-authenticator-rs` 0.6.2 (kanidm, MPL-2.0, 2026-10-31): a WebAuthn client
  stack built on the `openssl` crate with far more scope than one extension needs.
- `fido2-rs` 0.6.0 / `libfido2-sys` 0.5.1 (MIT): bindings to the same library, but about
  6000 downloads in total and linked at build time, which is what is avoided above.

`unicode-normalization` 0.1.26 (unicode-rs; MIT or Apache-2.0, with Unicode-3.0 for the
Unicode data tables; released 2026-10-16, the de facto standard NFC implementation in
Rust) normalizes passphrases. Its only dependency is `tinyvec` 1.13 (Zlib, Apache-2.0 or
MIT, released 2026-09). The standard library has no Unicode normalization.

### Roadmap

1. This change: format, key hierarchy, password method, `UnlockMethod` trait, `Store`,
   `DirStore`, tests.
2. Wiring for containers: keyrings created and unlocked from the UI, passphrase prompt,
   in-memory throttling; `mlock`/`MADV_DONTDUMP` for master secrets; `PR_SET_DUMPABLE=0`
   (in `guard`, needs its own review). Done, see the amendment; containers are gated,
   not encrypted at rest.
3. FIDO2 `hmac-secret` method: implemented (libfido2 through `dlopen`); verification
   against real keys with the manual tool (`crates/vault/examples/fido2_check.rs`) is
   pending.
4. Saved credentials in a keyring (done: `docs/adr/0014-saved-passwords.md`); session
   restore and history moved out of memory-only (supersedes parts of ADR 0003).
5. Windows Hello; the TPM method on Windows; rollback anchor; Secret Service as a clearly
   labelled convenience if users still want it. The TPM method on Linux is implemented
   (tpm2-tss through `tss-esapi`, in the `sealer` helper); verification against a real
   TPM with the manual tool (`crates/sealer/examples/tpm_check.rs`) is pending.
6. Passkeys over hybrid transport; macOS methods if macOS becomes a supported platform.

## Amendment (2026-11-30): wiring into the browser

This amendment covers roadmap phase 2 and the storage side of phase 4 (saved
credentials, decided in `docs/adr/0014-saved-passwords.md`). It is security-sensitive
like the rest of this ADR.

### One worker thread

The browser's `keys` module runs every vault call on one thread ("vault") that owns the
`Vault` over a `DirStore` in `<profile>/vault/` and every unlocked keyring; nothing else
holds a master secret, so no lock guards one. The UI thread sends jobs (unlock, verify,
create, add or remove a method, change a password, rotate, lock, saved-login work) and
reads events in a posted task. Methods ask the user through a `Prompter` that turns each
status and PIN request into an event and blocks the worker on a channel until the UI
answers or the user cancels; nothing waits on CEF's UI or IO thread.

The UI page draws the prompts as cards on the surface over the window ("Touch your
security key", "Connect your security key", PIN entry with the retries left, the TPM PIN
and a new TPM PIN typed twice, passwords, recovery codes shown once). A typed secret
goes from the UI page to the browser in one command, as a type that is zeroed on drop
and prints `[redacted]`, and the page clears its field at once. The UI page is a
renderer: the text is in its memory while it is typed and in CEF's message buffers on
the way, which no code of ours can zero. That exposure is limited to the browser's own
sandboxed UI renderer and to the moment of typing.

### Method rules kept by the browser

- Every keyring keeps a password or a recovery code. A keyring created with a security
  key or the TPM gets a recovery code in the same operation (or is deleted if that
  fails), and the last password-like slot cannot be removed while only hardware would
  be left. Which password slots hold recovery codes is a label kept beside the keyring
  file (`<id>.labels`); it decides nothing, since both are password slots.
- Wrong passwords and recovery codes are throttled in memory per keyring: three free
  attempts, then 1 s doubling up to 5 min; the right password also waits, so the delay
  cannot be probed. This stops nobody guessing offline against a copy of the file.
- Unlocked keyrings lock after an idle time from the settings (1 to 720 minutes; no
  "never"); "Lock now" locks all.
- Rotating the keys enrolls a new password (asked for when the keyring had one), the
  security key and the TPM again when it had them, and adds a new recovery code after
  the commit; other slots are gone. Protected containers' keyrings use the same flows.

### TPM helper process

The `app` crate uses `vault` without tss-esapi; cargo unifies features across a workspace
build, so a feature flag could not keep tpm2-tss out of the browser while a helper
enables it, and the backend moved into its own crate. `crates/sealer` builds the `sealer`
executable, the only one that links tpm2-tss. The browser runs the vault's TPM method
itself (PIN prompt, Argon2id, retries, lockout, slots of another TPM) and hands each of
its four TPM calls (seal, check that an object loads, unseal, read the
dictionary-attack counters) to a fresh helper process:

- found next to the browser's executable (`current_exe()`), never through `PATH`;
  started only for a TPM operation, with an empty environment and `TSS2_LOG=all+NONE`;
  killed if it does not answer in 30 s; always reaped;
- one length-prefixed request on stdin, one response on stdout
  (`vault::tpm_wire`): versioned, bounded lengths, the response read for the operation
  that was asked, no trailing bytes; malformed requests get no answer and a non-zero
  exit (hostile-input tests on both sides, and on the real executable);
- **deviation from the plan:** the PIN does not cross the pipe at all. The browser turns
  it into the authorization value with Argon2id first, so what crosses is that value,
  the secret being sealed and the unsealed secret, in zeroing buffers;
- the helper makes itself non-dumpable before it reads anything. Any process of the
  user can run the helper, as it can open `/dev/tpmrm0` with group `tss`; the PIN and
  the TPM's lockout protect the slot, not the helper.

### Memory hardening

- Master secrets: each half on an anonymous page of its own, `mlock`ed, `MADV_DONTDUMP`
  and `MADV_WIPEONFORK`, zeroed and unmapped on drop. When locking fails (the
  `RLIMIT_MEMLOCK` limit), the keyring works and the browser says its key is less
  protected; the `vault` test reads `VmFlags` from `/proc/self/smaps` to check `lo` and
  `dd`.
- The browser process makes itself non-dumpable (`PR_SET_DUMPABLE` 0, `guard`). What
  it changes, as observed on Arch (kernel 7.1, Yama `ptrace_scope` 1,
  `fs.suid_dumpable` 2):
  - other processes of the user can no longer read `/proc/<pid>/mem`, `environ`,
    `maps` or `smaps` of the browser process or attach with `ptrace`, also when they are
    its ancestors (which Yama scope 1 would allow); tested in `guard` and in the e2e;
  - **it broke Chromium's sandbox when set at startup:** the zygote's user namespace is
    set up in a child forked from the browser process, which cannot write its own
    `uid_map` while non-dumpable, and Chromium then aborted with the SUID-sandbox error
    rather than run unsandboxed. It is therefore set in `on_context_initialized`, after
    the zygotes started and before the vault starts; renderers, GPU and utility
    processes are exec'd and stay dumpable, so `scope.rs`, `memstat` and renderer
    discovery are unaffected;
  - no core dump of the browser process for its user: with `fs.suid_dumpable` 2 the
    kernel hands systemd-coredump a dump readable only by root, so `coredumpctl` as the
    user may not show browser-process crashes (renderer crashes are unaffected);
  - profilers and debuggers (`perf`, `gdb`, `PR_SET_PTRACER` sampling) cannot attach;
    `--allow-ptrace` keeps the process dumpable for that, and is refused on the real
    profile like the other debugging switches. The memory benchmark passes it, since it
    reads the browser process's `smaps_rollup`, and now stops when it cannot;
  - fail closed: on Linux the vault does not start when the process could not be made
    non-dumpable, except on a throwaway profile with `--allow-ptrace`, where it starts
    with a warning.
- What it does not do: root reads everything; synthetic input to the user's session
  (X11) can still drive the browser's UI; the UI renderer and the clipboard see what
  the user reveals or copies.

### Protected containers

The gate `Containers::unlock` now opens a protected container while its keyring is
unlocked and otherwise asks for it (a new tab in it opens once the keyring is
unlocked). "New protected container" creates the keyring and the container together, so
no data of the container exists before it is protected. This was a gate, not encryption
at rest, and the data was not on disk at all: CEF refused every container's directory
and kept the container in memory (ADR 0007's amendment of 2026-12-01), so a protected
container lost its cookies at every exit. Locking the keyring kept open tabs open and only
stopped new ones. What a protected container keeps, and in which form, is decided in
`docs/adr/0025-protected-container-encryption-levels.md`.

## Amendment (2026-11-30): Windows

The vault and the browser's keyrings also build for Windows (see
`docs/adr/0004-windows-build-through-cef-bootstrap.md`). This amendment records what each
part does there. It is security-sensitive like the rest of this ADR, and nothing in it
has run on a Windows machine yet: every Windows statement below is UNVERIFIED until it
has.

### What works as on Linux

Passwords and recovery codes, the format, sealing, rekeying and the saved-logins store
are pure Rust and behave the same.

### Storage permissions

The open decision "Windows `DirStore` permissions are a no-op" is closed: Windows gets
the equivalent of 0700/0600 (`vault::acl`), for the keyring directory and for the
saved-logins directory alike.

- A missing directory is created with a protected access control list (it inherits
  nothing from its parent) that grants full control to the user and to SYSTEM, and that
  files and directories created inside inherit. `%LOCALAPPDATA%` is private to the user
  already, but a `--user-data-dir` under `C:\` would otherwise let every user of the
  machine read the files.
- Keyring and saved-logins files get the same list of their own when they are created,
  before anything is written to them, as Unix creates them with mode 0600 rather than
  relying on the directory alone.
- An existing directory, and each keyring or saved-logins file when it is read, is
  refused when its owner or any entry that grants access names another account. SYSTEM,
  Administrators and `CREATOR OWNER` are accepted: the first two can read every file
  anyway (administrators are out of scope), and the last is replaced by the creator in
  what is created inside. Entries that deny access are ignored; entries of a type that
  cannot be checked are refused.

### Memory

- Master secrets live on pages of their own from `VirtualAlloc`, locked with
  `VirtualLock` (kept out of the page file). Locking fails beyond the process's minimum
  working set (about 200 KiB by default, a few dozen secrets); the keyring then works
  and the browser says its key is less protected. Windows has no `MADV_DONTDUMP` for every
  kind of dump and no `fork`, so on Windows "protected" means locked. Writing a dump of
  the browser process needs the same access that reads the secret directly (below), and
  Windows Error Reporting keeps full local dumps only where an administrator configured
  them.
- `guard::deny_ptrace` replaces the browser process's access control list (after CEF
  started, at the same point as on Linux) with a protected one: the process's owner,
  through an `OWNER RIGHTS` entry, may only query limited information, wait for and end
  the process and read the list; SYSTEM keeps full access. Other programs of the user can
  then no longer open the process to read or write its memory (`ReadProcessMemory`,
  `MiniDumpWriteDump`), start a thread in it, duplicate its handles (which would yield a
  full-access handle) or rewrite the list (the `OWNER RIGHTS` entry removes the owner's
  implicit `WRITE_DAC`). Processes Chromium starts get the default list of the user's
  token and are not affected. `--allow-ptrace` skips it, as on Linux.
- The vault runs only when that succeeded, as on Linux (fail closed); otherwise saved
  passwords are off and the passwords view says why. On Windows the browser's standard
  error goes nowhere for a normal launch (`bootstrap.exe` is a GUI program), so the
  view's message is the only visible report.
- What a same-user program can still do on Windows, and Linux's non-dumpable flag
  partly prevents: keep the full-access handle `CreateProcess` returned if it started the
  browser itself; inject a DLL through a window hook (`SetWindowsHookEx`) into the
  browser's UI thread; read the screen and drive the window through UI Automation or
  synthetic input; log keystrokes; replace `browser.dll` or `libcef.dll` where the
  browser is installed in a directory the user can write. Chromium's sandbox protects
  renderers, not the browser process, which is its broker. Administrators and
  `SeDebugPrivilege` bypass the list.
- Like the Linux non-dumpable flag, the list may keep crash reporting out: a Windows
  Error Reporting process running as the user would be refused the access it needs to
  dump the browser process (UNVERIFIED; renderer crashes are unaffected).

### Hardware methods

- **FIDO2: unavailable on Windows**, with a message that says so. Since Windows 10 1903,
  programs that are not elevated cannot open FIDO devices directly, so libfido2 cannot
  reach them; the only path is Windows' WebAuthn API (`webauthn.dll`). It does not fit
  the method's device layer (`Authenticators`): Windows shows its own dialogs for choosing
  the key, the PIN and the touch, offers no silent check of whether a key holds a
  credential (CTAP `up=false`), and reports no PIN retries. A Windows FIDO2 method would
  be its own backend with a different prompt flow. Facts for it, from `webauthn.h` in the
  Windows SDK: `WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS` version 6 (WebAuthn API
  version 4) carries `pHmacSecretSaltValues`; with `WEBAUTHN_AUTHENTICATOR_HMAC_SECRET_VALUES_FLAG`
  the salts are raw `hmac-secret` salts rather than PRF inputs (hashed with
  `"WebAuthn PRF"`), which is what lets a slot enrolled through libfido2 open on Windows
  and the reverse; `bEnablePrf` in the make-credential options asks for the extension at
  enrolment. Open: whether `dwUserVerificationRequirement` "discouraged" reliably
  avoids user verification on a key with a PIN, since the slot's PIN flag selects a
  different secret (UNVERIFIED), and that `webauthn.dll` accepts the `.invalid`
  relying-party id. Loaded with `LoadLibraryW` on first use, as libfido2 is with
  `dlopen`.
- **TPM: unavailable on Windows**, with a message that says so; no helper is started.
  tpm2-tss and the kernel's resource manager are Linux-only. A Windows method would seal
  through TBS or NCrypt's Microsoft Platform Crypto Provider (a TPM-bound key with a PIN
  and the TPM's own lockout), which is a different object format from the slot's
  `TPMT_PUBLIC`/`TPM2B_PRIVATE` pair; it would be a new method id or a new parameters
  version. The `sealer` helper still compiles on Windows and refuses to run there.
- **Windows Hello: still designed only.** `KeyCredentialManager` is a WinRT API (COM
  activation, `IAsyncOperation` results); a hand-written binding is far larger than the
  libfido2 one, and the `windows` crate would be a large new dependency. Both are left
  for a decision.

## Amendment (2026-12-01): the saved passwords' recovery code and typed secrets

Status of this amendment: Proposed (security-sensitive; needs both maintainers).

- The keyring of saved passwords gets a recovery code in the operation that creates it,
  whatever its first method (`keys::policy::needs_recovery_code`). A forgotten password
  otherwise lost every saved login with no way back. The card that creates the keyring
  shows the code once; its Copy button has the browser copy the code it holds and clear
  the clipboard after 30 s, as for a copied saved password. Protected containers'
  keyrings keep the earlier rule (a code at once only when created with hardware).
- A password, PIN or recovery code typed into a card now stays in its field while the
  browser checks it, so that a wrong one can be corrected in place (it is selected, not
  cleared); the field is cleared when the card moves on to its next step or closes. It
  is still sent once, in one command, and no copy is kept in the UI page's script. The
  exposure stays within the browser's own UI renderer, as before, and lasts until the
  answer instead of until the send.
- Cards change in place between steps (the save card asking to protect or unlock the
  saved passwords, the dropdown's unlock row opening into the unlock card and back) and
  keep one surface use. The dropdown's rows still take a choice only 350 ms after they
  are shown or move; a change of size below their top edge does not move them and does
  not arm them again.

## Amendment (2026-12-01): an inbox key pair and lookup keys

Status of this amendment: Proposed (security-sensitive; needs both maintainers).
Decided in `docs/adr/0027-locked-saves-and-user-name-hints.md`; summarized here because it
changes what the vault derives from a master secret.

- Every keyring has an X25519 key pair derived from its master secret
  (an HKDF-SHA256 subkey of the whole master secret, salted with the keyring id, with
  the label `vault inbox key v1`, then RFC 9180's `DeriveKeyPair`), never stored. The
  data and auth keys keep their single uses. Anyone can seal to the public key with RFC 9180 HPKE
  (`InboxKey::seal`); only the unlocked keyring opens it (`UnlockedKeyring::open_inbox`).
  A rekey gives a new pair; `PendingRekey::inbox_key` names it before the commit. The
  keyring file format is unchanged.
- `LookupKey` derives a record name and an XChaCha20-Poly1305 key from a name the caller
  knows and a salt, with Argon2id under its own bounds (32 MiB, t = 6 at least).
- New dependency `x25519-dalek` 3.0.0, and `ring` for HMAC-SHA256 (see ADR 0027).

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
