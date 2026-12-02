# 0019. Plugin signing: Ed25519 publisher keys pinned on first install

Status: Proposed
Date: 2026-11-30

Security-sensitive: decides what makes a plugin package trusted and how updates are
accepted. Needs review by both maintainers.

## Context

Plugins are installed from websites, marketplaces and files
(`docs/plugins/packages.md`). The product owner decided that manifests are signed by
their publishers, that the key is pinned at the first install, that updates must be
signed by the same key, that nothing updates automatically unless the user enables it
per plugin, and that the install card lists every permission.

Facts:

- `ring` 0.17.14 is already a direct dependency (SHA-256 for certificate fingerprints,
  ADR 0012) and provides Ed25519 signing and verification, but leaves refusing
  small-order public keys to the caller. `x25519-dalek` (ADR 0027) brings
  `curve25519-dalek` into the build; `ed25519-dalek` 3.0.0 (BSD-3-Clause, released
  2026-07, pure Rust) builds on it and adds only `ed25519`, `signature` and `sha2`. Its
  `verify_strict` refuses non-canonical scalars and small-order commitments, and
  `VerifyingKey::is_weak` small-order keys.
- Ed25519 (RFC 8032) signatures are deterministic (no per-signature randomness to get
  wrong), 64 bytes, with 32-byte public keys, and strict verification makes them not
  malleable. ECDSA P-256 needs a good nonce per signature and has malleable signatures;
  RSA keys and signatures are large. Minisign and signify use Ed25519 too, but their
  file formats would add a parser for little gain.
- There is no project-run certificate authority, and the decisions rule out a server.
- Same-user malware can write the profile, so anything stored there in plain form can
  be rewritten consistently (ADR 0008's adversary table).

## Decision

Every distributed package is a single container whose header lists each file with its
SHA-256 and ends with the publisher's Ed25519 public key and a signature over the header
(domain-separated, raw bytes, never re-serialized). The browser pins the key per plugin
id at the first install and accepts an update only when it is signed by that key, or by
a successor key the pinned key handed the plugin to through a chain of signed rotation
statements. Signatures are made and verified with `ed25519-dalek`, strictly: public keys
of small order or in a non-canonical encoding are refused.

- Fingerprint shown to users: SHA-256 of the public key, base32, grouped.
- No project key and no certificate authority for packages. Marketplace review is a
  separate signature on the marketplace index (`docs/adr/0020-install-scheme-and-marketplaces.md`).
- Updates are off by default; when on, a version must be strictly higher, and any added
  capability, host, scope or sensitive capability, or a higher memory limit, waits for
  the user's consent. One previous version is kept for rollback.
- A lost key cannot be rotated; that publisher's plugin then installs as a new identity
  with a warning.
- Unpacked, unsigned plugins load only on throwaway profiles (`--load-plugin`, refused
  by `guard` on the real profile).
- Tamper detection: when a vault keyring exists, the browser seals the digest of its
  install records after every change it makes and compares at the next unlock; sensitive
  grants are valid only when sealed. Without a keyring, the browser says that outside
  changes cannot be detected.

## Consequences

- One new cryptographic crate, `ed25519-dalek`, from the family the vault already uses
  for X25519; `devkit` signs with the same code the browser verifies with (`package`),
  and protects key files with the Argon2id and XChaCha20-Poly1305 crates the vault
  already uses.
- Trust on first use: the first install trusts whatever key the package carries. The
  install card shows the fingerprint and whether the key is known; marketplace indexes
  give a second opinion but never override a pin.
- A stolen publisher key can sign a malicious update; it reaches users who enabled
  automatic updates (or who update by hand) unless the update needs new permissions.
  Marketplaces can revoke the key, which users see when the index is fetched.
- Installing, updating and granting ask to unlock a keyring when one exists, to keep
  the seal current: some friction for detectable changes.
- Rollback of the install records together with their seal is not detected (the
  vault's documented limit).
- Revisit if a key-transparency log or a hardware-backed publisher key scheme becomes
  practical without a server, or if users lose keys often enough that rotation needs a
  recovery path.
