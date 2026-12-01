# Plugins: manifest, packages, signing, install, update and uninstall

Status: proposed design. Decision records: `docs/adr/0019-plugin-signing-and-trust.md`,
`docs/adr/0020-install-scheme-and-marketplaces.md`. Types and parsers: crate `package`.
Sections 1 to 3 (manifest, package format, signing) are part of the protocol and
manifest specification, licensed MIT or Apache-2.0 at the user's choice.

Names in this document that contain the product's working name (`northlight://`, the
package extension) come from constants in `package::names` (`URL_SCHEME`,
`PACKAGE_EXTENSION`). Nothing else spells them, so renaming the product changes one
file. Signature domain strings are product-independent and never change with a rename.

## 1. Manifest (`plugin.json`)

```json
{
  "manifest_version": 1,
  "id": "org.example.weather",
  "name": "Weather",
  "version": "1.2.0",
  "api": 1,
  "description": "Current weather for a city you choose.",
  "publisher": { "name": "Example Org", "url": "https://example.org" },
  "homepage": "https://example.org/weather",
  "icon": "icon.png",
  "logic": { "module": "weather.wasm", "memory_mib": 8 },
  "capabilities": {
    "required": ["net:api.example.org"],
    "optional": ["notify"]
  },
  "scopes": {},
  "events": [{ "kind": "window.theme_changed", "wake": false }],
  "contributes": {
    "commands": [{ "id": "refresh", "title": "Refresh weather" }],
    "widgets": [{ "id": "now", "file": "widgets/now.json" }],
    "data_sources": [{ "id": "current", "file": "sources/current.json" }],
    "menus": [{ "context": "sidebar", "command": "refresh", "title": "Refresh weather", "when": "always" }],
    "hotkeys": [{ "command": "refresh", "suggested": "Ctrl+Alt+W" }],
    "settings": { "schema": "settings.schema.json", "version": 1 }
  },
  "update": { "release_url": "https://example.org/weather/release.json" }
}
```

| Field | Type and limits | Notes |
|---|---|---|
| `manifest_version` | integer, `1` | Others refused, with the supported value named |
| `id` | 3 to 64 bytes, lowercase reverse-DNS: at least two labels of `[a-z0-9-]`, separated by `.`, no label starting or ending with `-` | Identity together with the publisher key. Prefixes `browser.` and the product's own reverse-DNS prefix are reserved for first-party contributions |
| `name` | 1 to 48 characters | Plain text: no control, bidi or zero-width characters (refused, not cleaned) |
| `version` | `MAJOR.MINOR.PATCH`, each 0 to 2^31-1, no leading zeros, optional `-` pre-release of `[0-9A-Za-z.-]`, at most 32 bytes | Semver ordering |
| `api` | integer | Must be in the browser's supported range |
| `description` | at most 280 characters, plain text | |
| `publisher.name` | 1 to 64 characters, plain text | Self-declared; the interface shows it as such next to the key fingerprint |
| `publisher.url`, `homepage` | optional, `https`, at most 2,048 bytes | Shown, never fetched by the browser |
| `icon` | path to a PNG in the package, at most 256 KiB | Decoded and re-encoded by the browser at 64 and 128 px |
| `logic` | optional: `module` (path to the one `.wasm` file), `memory_mib` (1 to 64, default 16) | Without `logic` the plugin is declarative only and never loads in a plugin host |
| `capabilities.required`, `.optional` | lists of capability names, at most 64 in total, no duplicates across both | `net:<host>`: a lowercase ASCII DNS name (IDN in punycode), no wildcard, no IP address, no port other than 443 |
| `scopes` | object keyed by capability: `automation: { "sites": [...] }` | Sites: exact hosts or `*.` suffixes, at most 64; "all sites" is `["*"]` |
| `events` | list of `{kind, wake}`, kinds from the catalog | Unknown kinds refused |
| `contributes` | see the linked documents | Every referenced file must exist in the package |
| `update.release_url` | optional, `https` | For plugins not installed from a marketplace (section 7) |

Parsing rules (security-relevant; hostile-input tests in section 11):

- Size at most 64 KiB; UTF-8; `serde_json` into types with `deny_unknown_fields`;
  duplicate fields refused; string lengths checked against the table.
- Every path in the manifest is a package path (section 2) and must name a file in the
  package with the expected type.
- Contributions are validated with the same code that validates them at run time
  (components, menus' `when` predicates, settings schemas, data sources); a manifest the
  browser cannot validate is refused as a whole, with the first error named.

## 2. Package format

A package is one file, `<id>-<version>.<PACKAGE_EXTENSION>` (provisionally `.nlplugin`),
built by `devkit pack`.
It is a simple container instead of zip or tar, so the reader has one layout to check
and no ambiguity between directories, links and duplicate names.

```
package
  magic          8   "PLUGPKG\0"
  version        2   1
  entry_count    2   1..=256
  entry × entry_count
    path_len     1   1..=128
    path             UTF-8
    size         4   0..=8 MiB
    sha256      32
  key           32   Ed25519 public key of the publisher
  signature     64   Ed25519 signature (section 3)
  contents           the files' bytes, in entry order, no padding
```

- All integers little-endian. The total size is at most 16 MiB; the sum of `size`
  values must equal the bytes after `signature` exactly (no trailing bytes).
- Paths: `[a-z0-9._-]` segments separated by `/`, at most 4 segments, no empty, `.` or
  `..` segment, no leading `/`; unique byte for byte and also after ASCII case folding.
  There are no directories, links or permissions.
- The first entry is `plugin.json`. Allowed extensions: `.json`, `.png`, `.wasm` (at
  most one, the one `logic.module` names), `.txt` (licences). Others are refused.
- Contents are checked against their digests when the package is installed and when it
  is loaded; the browser reads files only through the verified container.

## 3. Signing

- Algorithm: Ed25519 (RFC 8032), through `ring` (already a dependency of the browser:
  `ring::signature::ED25519` to verify, `Ed25519KeyPair` to sign in `devkit`). No new
  cryptographic dependency.
- Signed message: the domain string `plugin package v1` followed by a zero byte, then
  every byte of the package from `magic` up to and including `key`. Since each entry
  carries its file's SHA-256, the signature covers every file, the manifest included.
  The signature is over raw bytes; nothing is re-serialized before verifying.
- Key fingerprint: SHA-256 of the 32-byte public key, shown as the first 20 characters
  of its base32 encoding in groups of four (`K7QF-2M4D-...`), and in full on the
  plugin's page.
- Publisher keys are generated and kept by authors (`devkit key new`,
  [developer-experience](developer-experience.md)). `ring` reads only unencrypted
  PKCS#8, so the key file is the PKCS#8 document sealed with a passphrase the way the
  vault seals data: Argon2id (the vault's password costs) and XChaCha20-Poly1305, with
  the `argon2` and `chacha20poly1305` crates the workspace already uses. The unencrypted
  document exists only in memory while signing.

### 3.1 Key pinning (trust on first use)

- At the first install of a plugin id, its package key is pinned in the install record.
  The install card says whether this key is new to the browser or already signs other
  installed plugins.
- Every later package for that id must be signed by the pinned key, or carry a valid
  rotation statement from it (section 3.2). Anything else is refused as an update; the
  user can only uninstall and install it as a new plugin, with a warning that the
  publisher's identity changed.
- A marketplace index states each entry's key fingerprint, but it never overrides a
  pinned key ([marketplaces](marketplaces.md), section 4).

### 3.2 Key rotation

Rotation refines the rule that updates are signed by the same key: without it, a
publisher who must replace a key loses every user's pin.

A package may contain `key-rotation.json`:
`{ "id", "old_key", "new_key", "signature" }`, where `signature` is the old key's
Ed25519 signature over `plugin key rotation v1`, a zero byte, the id's bytes, a zero
byte, the old key and the new key. An update signed by the new key with a valid
statement from the pinned key replaces the pin; the browser shows "the publisher of
Weather changed its signing key". A lost key cannot be rotated; that is a new identity.

## 4. Install sources

| Source | Starts with |
|---|---|
| A website | A link to `northlight://install?...` (section 4.1) |
| A marketplace | The user chooses Install in the marketplace view ([marketplaces](marketplaces.md)) |
| A file | "Install from file" on the plugins page, choosing a package |
| Development | `--load-plugin=<dir>`, refused by `guard` on the real profile ([developer-experience](developer-experience.md)) |

Packages copied into the profile without one of these flows are never loaded.

### 4.1 The install link

```
northlight://install?package=<percent-encoded https URL>[&sha256=<64 hex>]
northlight://add-marketplace?index=<percent-encoded https URL>&key=<fingerprint>
```

Parsing (`package::install_link`, pure, tested with hostile input):

- The whole link at most 4,096 bytes; scheme compared ASCII case-insensitively; no user
  info, port, fragment or path other than the action; parameters exactly as listed,
  each at most once, no others.
- `package` and `index`: absolute `https` URLs without user info, with a DNS host
  (no IP literals) that is not `localhost` or under `.localhost`, `.local`,
  `.internal`, `.home.arpa`, at most 2,048 bytes. On throwaway profiles loopback hosts
  are allowed for development.
- `sha256`: 64 lowercase hex characters; if present, the downloaded package must match.

### 4.2 Abuse limits

How a page reaches the flow: navigating a tab to the scheme (link, form, script,
`window.open`). The browser intercepts it before any navigation or external-protocol
handling and never passes the scheme to the operating system. Which CEF callback sees
an unknown scheme first in Alloy style (`on_before_browse`, `on_open_url_from_tab`,
`on_protocol_execution`) is UNVERIFIED; the work package checks it and the end-to-end
test covers each way a page can navigate.

| Rule | Value |
|---|---|
| User gesture | Required: the navigation must carry CEF's user-gesture flag. Without it: dropped and counted, no dialog |
| Frames | Main frame, or a frame of the same origin as the main frame. Cross-origin and sandboxed frames: dropped |
| Tabs | Any tab except the browser's own pages and tabs controlled by an agent session |
| Concurrency | One install or add-marketplace dialog per window; others while it is open are dropped and counted |
| Rate | Per requesting origin: 3 dialogs per 10 minutes; after the user cancels twice in a row from one origin, that origin cannot ask again this session |
| Block | "Don't let example.org ask again" on the dialog, stored in the settings, listed and removable on the plugins page |
| Policy | `install_scheme: off` disables the scheme ([permissions](permissions.md), section 8) |
| From outside | A link opened by another application (command-line argument or desktop scheme handler) shows "Another application asks to install"; same dialog, same limits keyed by "other applications" |

The dialog shows, before anything is downloaded:

- who asks: the requesting tab's origin, or "another application";
- the package URL's host in large type and the full URL below it;
- the `sha256` if one was given;
- Continue, Cancel, and the block link. Continue is armed 500 ms after the dialog is
  on screen, so a click the page lured the user into cannot land on it.

Nothing is fetched until Continue. The dialog never shows names, icons or text from the
link other than the URL itself, since none of it is verified.

### 4.3 Download and verification

On a worker thread, through the browser's plugin network client
([storage-and-network](storage-and-network.md), section 2): no cookies, no referrer, a
generic user agent, `https` only, at most 3 redirects each checked like the original
URL, at most 16 MiB (checked against `Content-Length` and while reading), 60 s overall.
Then, in order: the container layout, the signature, every digest, the manifest, the
pinned key if the id is installed, the policy. Any failure ends the flow with the
reason; nothing is written to the profile before the user confirms the install card.

## 5. The install card

Drawn by the browser on the surface, from the verified package only:

- icon (re-encoded), name, version, description;
- publisher name, marked "as stated by the publisher", and the key fingerprint, with
  "new publisher key" or "also signs: Tab counter, Notes";
- source: the requesting origin and the package host, or the marketplace's name and
  whether its maintainers reviewed this version;
- **every capability**, grouped by grade, with each host, keyword and scope listed;
  sensitive capabilities marked "asks separately", and the read-plus-network sentence;
- the memory limit when it is above the default;
- what it adds: widgets and their placements, menu entries, suggested hotkeys,
  settings, address-bar keyword;
- download size;
- Install and Cancel; Install is armed 500 ms after the card is shown.

After Install, each sensitive capability gets its hold-to-confirm sheet
([permissions](permissions.md), section 4). If a vault keyring exists, the install
asks to unlock it so the plugin seal stays current (section 9).

## 6. On disk

```
<profile>/plugins/
  installed.json            install records (section 6.1), written like settings.json
  seal                      vault-sealed digest of installed.json (section 9)
  <id>/<version>.package    the verified package, kept as downloaded
  <id>/previous.package     the version before the last update, for rollback
  <id>/grants.sealed        sensitive grants, vault-sealed (permissions, section 4.4)
  <id>/store.sealed         plugin storage (storage-and-network, section 1)
```

### 6.1 Install record

| Field | Meaning |
|---|---|
| `id`, `version` | Installed version |
| `key` | Pinned publisher key (hex) |
| `source` | `{ "marketplace": <index URL>, "marketplace_key": <fingerprint> }`, `{ "link": <origin or "app">, "package_url": ... }` or `{ "file": true }` |
| `installed`, `updated` | Times |
| `enabled` | Boolean |
| `auto_update` | Boolean, default `false` |
| `grants` | Non-sensitive grants with options |
| `events_off` | Event kinds the user switched off |
| `placements` | Placed widget copies ([widgets](widgets.md), section 4) |

`installed.json` is parsed strictly (unknown fields refused, bounded counts); a record
that does not validate disables that plugin with a warning and leaves the others.

### 6.2 Loading at start-up

For each enabled record: read the package, check layout, signature with the pinned key
and every digest; on any mismatch the plugin is disabled and the start-up notice says
"Weather was changed outside the browser and has been disabled". Declarative
contributions are registered at once; logic loads only on a wake-up.

## 7. Updates

- **Off by default.** With `auto_update` off the browser never checks on its own. The
  plugin's page has "Check for updates", and the marketplace view, when the user opens
  it, shows updates for plugins installed from it.
- With `auto_update` on (per plugin, user's choice), the browser checks at most once a
  day, on a worker thread, through the plugin's source: the marketplace index it came
  from, or `update.release_url`:

  ```json
  { "id": "org.example.weather", "version": "1.3.0",
    "package_url": "https://example.org/weather/weather-1.3.0.nlplugin",
    "sha256": "<64 hex>", "size": 412345 }
  ```

  A release descriptor is not signed; it only points at a package, which must be signed
  by the pinned key (or rotate it) and match the digest and size.
- An update is applied only if its version is strictly higher and its key checks pass.
  If it adds capabilities, hosts, scopes, sensitive capabilities or raises
  `memory_mib`, it is not applied: the plugin's page and the status area show "Weather
  1.3.0 needs new permissions" with the difference, and the user decides through the
  install card (and the hold-to-confirm sheet for sensitive additions). Removed
  capabilities are revoked silently.
- The new version replaces the old when the instance is next unloaded; the old package
  is kept as `previous.package`, and "Roll back" reinstalls it (the version check is waived
  for that one step, and the key check is not).
- Downgrades from any source other than "Roll back" are refused.

## 8. Uninstall

From the plugin's page or the plugins list, with a confirmation that says its data is
deleted. The browser unloads the instance, ends any agent session it owns, removes its
contributions (widgets, menu entries, hotkey suggestions and confirmed bindings,
settings category, keyword), forgets its login handles, deletes `<profile>/plugins/<id>/`
and its record, and updates the seal. In-memory audit entries stay until the session
ends.

## 9. Tamper detection

Same-user malware can write the profile. What the design does about it:

- Without the install flow nothing loads: a package must be in `installed.json` and
  verify against the key pinned there.
- That alone stops nothing determined: malware can write a consistent record with a
  package signed by its own key. So, when the user has a vault keyring, every change of
  `installed.json` made by the browser is followed by sealing its SHA-256 under that
  keyring (`seal`, context `plugin set v1`); installing, updating, granting and
  uninstalling ask to unlock it. When the keyring is next unlocked, the browser compares
  the seal with the file; a mismatch disables every plugin added or changed since and
  says so.
- Between start-up and that unlock, non-sensitive plugins run on the unverified records.
  Sensitive grants are not usable before the unlock anyway (permissions, section 4.4).
- Without any keyring, the plugins page says "Changes made to your plugins by other
  programs cannot be detected. Set up a keyring to detect them."
- Rolling `installed.json` and `seal` back together to an older authentic pair is not
  detected (the vault's known limit for rollback).

## 10. Development install

`--load-plugin=<dir>` loads an unpacked plugin directory (manifest and files, no
signature) on throwaway profiles only; `guard` refuses it on the real profile in every
spelling it already tests for switches. See [developer-experience](developer-experience.md).

## 11. Tests

- unit (`package`): manifest with unknown and duplicate fields, odd casing of keys and
  values, every limit at and past its bound, control/bidi/zero-width characters in
  every text field, reserved id prefixes, `net:` hosts with wildcards, IPs, ports,
  uppercase, IDN not in punycode;
- unit: package container truncated at every byte, trailing bytes, sizes that do not
  add up, paths with `..`, `/`, empty segments, backslashes, NUL, non-ASCII, case-folded
  duplicates, more than one `.wasm`, missing `plugin.json` first, disallowed extensions;
- unit: signature over a package with any byte changed fails (every byte of the header,
  sampled bytes of contents); wrong key; swapped entries; a valid signature from another
  package; rotation statements with wrong id, wrong order of keys, signed by the new key;
- unit: install link parsing: every rule of section 4.1 with hostile input (mixed-case
  scheme, repeated parameters, encoded `@` and `#`, IP literals, `localhost.`,
  over-long URLs, `http`);
- unit: update decisions: higher version with same permissions applies; added
  capability, host, scope or memory blocks; lower version refused; rollback allowed once;
- e2e: a page without a user gesture cannot open the dialog; with one it can, and
  nothing is requested from the package host before Continue (the fixture server
  records requests); a cross-origin frame cannot; the fourth request in 10 minutes is
  dropped; a package modified on disk after install is disabled with a notice at the next
  start; a package copied into the profile without a record is not loaded.
