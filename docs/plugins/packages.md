# Plugins: manifest, packages, signing, install, update and uninstall

Status: section 1 (the manifest) is implemented as section 1.1 describes, sections 2
and 3 (the package container, signing and key rotation) as sections 2.1 and 3.3
describe; the rest is proposed design. Decision records: `docs/adr/0019-plugin-signing-and-trust.md`,
`docs/adr/0020-install-scheme-and-marketplaces.md`. Types and parsers: crate `package`.
Sections 1 to 3 (manifest, package format, signing) are part of the protocol and
manifest specification, licensed MIT or Apache-2.0 at the user's choice.

Names in this document that contain the product's name (`nyzuri://`, the package
extension, which keeps the earlier working name's `nl`) come from constants in `package::names` (`URL_SCHEME`,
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
    "menus": [{ "context": "sidebar_empty", "command": "refresh", "title": "Refresh weather", "when": "always" }],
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
| `logic` | optional: `module` (path to the one `.wasm` file, or one `.js` module built by the JavaScript SDK, ADR 0030), `memory_mib` (1 to 64, default 16) | Without `logic` the plugin is declarative only and never loads in a plugin host |
| `capabilities.required`, `.optional` | lists of capability names, at most 64 in total, no duplicates across both | `net:<host>`: a lowercase ASCII DNS name (IDN in punycode), no wildcard, no IP address, no port other than 443 |
| `scopes` | object keyed by capability: `automation`, `page.rules`, `page.redirect`, each `{ "sites": [...] }` | Sites: exact hosts or `*.` suffixes, at most 64; "all sites" is `["*"]`, refused for `page.redirect` |
| `events` | list of `{kind, wake}`, kinds from the catalog | Unknown kinds refused |
| `replaces` | list of piece names from the catalog of ADR 0032, each once | Pieces of the interface the plugin draws instead of the browser; each is replaced only once the user accepted it |
| `contributes` | see the linked documents | Every referenced file must exist in the package |
| `contributes.filter_lists` | list of `{id, title, file}`, at most 8, each a `.txt` filter list | Needs `shield.lists` and logic; each list is off until the user turns it on; checked line by line (`plugins::blocking`, ADR 0035) |
| `contributes.content_scripts` | list of `{matches, exclude_matches?, css?, js?, run_at?, world?, all_frames?}`, at most 16, as Chrome's `content_scripts` | `matches`: 1 to 64 match patterns (`http`, `https` or `*` schemes; host `*`, a DNS name or `*.` before one; a path), `exclude_matches` the same; `css`: up to 8 `.css` files, needs `page.styles`; `js`: up to 8 `.js` files of at most 1 MiB, needs `page.scripts`, run in the plugin's isolated world (a `.js` file is the logic module or a content script, never both); `run_at` (`document_start`, `document_end`, `document_idle`) and `world` (`ISOLATED`, `MAIN`, the latter needing `page.scripts.main`) only with `js`; needs logic in this version (ADR 0035) |
| `contributes.rule_resources` | list of `{id, title, file, enabled}`, at most 8, each a `.json` rule file in a subset of Chrome's `declarativeNetRequest` shape, at most 5,000 rules | Needs `page.rules` (and its scope) and logic; on as `enabled` says until the user switches it (ADR 0035, tier 2) |
| `contributes.omnibox` | `{keyword?, prefix?}`, at least one | The address-bar keyword: 1 to 32 lowercase ASCII letters, digits and `-`, starting and ending with a letter or digit (no `.`, so that it never reads as a host name); needs `omnibox.keyword`, and `omnibox.keyword` needs it; `omnibox.suggest` needs it too. A keyword one of the user's search engines has is not used, and between plugins the lowest id keeps it; the plugin that loses it is told once with a notice. `prefix` is one of `! = > # ; ~` ([ADR 0075](../adr/0075-live-address-bar-suggestions-from-plugins.md)): input that starts with it goes to the plugin without it, no space needed; between plugins the lowest id keeps a prefix and the plugin that loses it is told once with a notice, and input that starts with one of the user's search engine keywords and a space stays the engine's |
| `contributes.themes` | list of `{id, file}`, at most 8, each a `theme.json` (ADR 0029) | A package that contributes only themes needs no capability and never loads in a plugin host (a theme package); plugins may contribute themes too, and apply them at run time with `theme.apply` (ADR 0031) |
| `kind` | optional: `"plugin"` (default) or `"library"` | A library carries data only (section 1.2) |
| `programs` | list of program declarations, at most 16 | Programs the plugin may run, each needing `program:<id>` (section 1.2, ADR 0034) |
| `dbus` | list of interface declarations, at most 8 | D-Bus methods and signals the plugin may use, each needing `dbus:<id>` (section 1.2, ADR 0034) |
| `exports`, `uses` | lists of interfaces, at most 16 each | Services offered to and used from other plugins (section 1.2, ADR 0036) |
| `libraries` | list of `{id, version}` ranges, at most 16 | Library packages whose data the plugin references (section 1.2, ADR 0036) |
| `contributes.page` | `styles`, `rules`, `scripts`, each a list of `{id, sites, file}` | Page modification (section 1.2, ADR 0035) |
| `update.release_url` | optional, `https` | For plugins not installed from a marketplace (section 7) |

Parsing rules (security-relevant; hostile-input tests in section 11):

- Size at most 64 KiB; UTF-8; `serde_json` into types with `deny_unknown_fields`;
  duplicate fields refused; string lengths checked against the table.
- Every path in the manifest is a package path (section 2) and must name a file in the
  package with the expected type.
- Contributions are validated with the same code that validates them at run time
  (components, menus' `when` predicates, settings schemas, data sources); a manifest the
  browser cannot validate is refused as a whole, with the first error named.

### 1.1 Implementation

`package::manifest::parse(bytes, vocabulary)` returns a `Manifest` or the first error,
naming the field (`contributes.menus[2].when`) with untrusted text escaped to printable
ASCII. Checks that need the browser's catalogs go through the `Vocabulary` the caller
passes, since `package` cannot depend on `plugins` or `app` (process-model, section 8.1):
capability names other than `net:<host>`, event kinds, menu contexts, `when` predicates
and hotkeys. The browser's vocabulary (`app::manifests`) calls the run-time code for
each: the capability catalog and event kinds of `plugins`, the contexts and predicate
parser of `menus`, `keymap`'s chord parser and `plugin_may_bind`. Product-name strings are
in `package::names`. A fuzz target for the parser is in uqlock/commons'
`crates/package/fuzz/` (its own Cargo workspace; `cargo +nightly fuzz run manifest` there).

Where the table above is silent or ambiguous, the stricter reading was taken:

- **Presence**: `description` (1 to 280 characters) and `icon` are required; `homepage`,
  `publisher.url`, `logic`, `capabilities`, `scopes`, `storage`, `events`, `replaces`,
  `contributes` and `update` are optional. An explicit `null` is refused for every field, and so is
  an array anywhere but as the value of a list field (serde would otherwise read an
  object written as an array of its values).
- **Plain text** (`name`, `description`, `publisher.name`, command and menu titles):
  lengths in Unicode scalar values; refused, besides control, bidi and zero-width
  characters: line and paragraph separators, the soft hyphen, Hangul fillers, tag
  characters, private-use characters, noncharacters, leading or trailing white space,
  and text not in Normalization Form C. This is a superset of the characters
  `plugins::components` refuses in component text; the two sets should become one.
- **`id`**: reserved are ids starting with `browser` (the reading of
  [components](components.md), section 5, which also covers `browserx.*`) and ids with a
  label starting with one of `names::PRODUCT_ID_LABELS`, the product's name and its
  earlier working name (`org.nyzuri.x`, `io.northlighthq.x`).
- **`version`**: no build metadata (`+...`); pre-release identifiers as semver defines
  them (none empty, numeric ones without leading zeros).
- **`api`**: the supported range is `package::manifest::API_VERSIONS` (1 to 1) until the
  protocol crate `ipc` defines it.
- **URLs**: `https://` in lowercase, a host under the `net:` rules, port 443 or none, only
  RFC 3986 URL characters (non-ASCII must be percent-encoded); `update.release_url` may
  not have a fragment.
- **`net:<host>`**: `:443` is accepted and is the same capability as no port (listing
  both is a duplicate). At least two labels, no trailing dot, labels of at most 63 bytes,
  a last label that is not all digits (no IPv4 in any spelling), `--` at the third and
  fourth byte only in `xn--` labels, and no local-only name (`localhost`, `.localhost`,
  `.local`, `.internal`, `.home.arpa`), as for install links. Punycode labels are checked
  as ASCII; whether they decode is not checked.
- **Capabilities**: `net:user` and every other name must be in the browser's catalog.
  Today's catalog (`plugins::capabilities`) holds only the capabilities events and shield
  sections use, so a manifest naming `notify`, `tabs.write`, `automation` or another
  capability of [permissions](permissions.md) section 2 is refused until the catalog has
  it (the example above uses `notify`).
- **`logic.module`**: a `.wasm` or a `.js` path (`FileKind::Wasm`, `FileKind::Js`),
  lowercase like every package path, so `.mjs`, `.ts` and `.JS` are refused. Its
  extension decides the plugin host (`supervisor::Program::for_module`): `plugin-host`
  for WebAssembly, `plugin-host-js` for JavaScript. The container does not accept `.js`
  files yet (section 2), so a `.js` module loads only unpacked (`--load-plugin`).
- **`scopes`**: `automation`, `page.rules` and `page.redirect`, each present exactly
  when its capability is listed (required or optional); 1 to 64 sites; `"*"` only
  alone, and never for `page.redirect`; `*.example.org` means hosts under
  `example.org`. `page.redirect` also needs `page.rules`.
- **`storage`** ([storage-and-network](storage-and-network.md), section 1.2, not in the
  table above): `{ "mode": "session" | "local" | "sealed", "quota_mib": 1..=16 }`, default
  `session` and 1 MiB. `local` is refused with any capability the vocabulary says
  reveals browsing data (the browser's: High grade and above, and `omnibox.keyword`,
  which receives what is typed after its keyword; `omnibox.suggest` is refused whatever
  the vocabulary says) or a menu entry that `receives` fields. Gestures, controls and
  `page_snapshot` cannot be declared in a manifest yet, so they are not checked.
- **`replaces`**: a top-level list, not a contribution: it takes something away from
  the browser rather than adding to it. It needs `logic` (a replaced piece shows the
  browser's data, and actions on it reach the module); each piece once; at most 32,
  more than the catalog has. Names are those of `plugins::pieces` written exactly
  (`tab_list`, `omnibox`), checked through `Vocabulary::is_piece`; the grade of each
  (ordinary or trust) is the browser's to apply when it asks for consent, not the
  manifest's. Consent per plugin and piece is kept in the settings
  (`replaced_pieces`), and `Consent::replaced` is the only answer to which pieces a
  plugin draws.
- **`events`**: need `logic` (events are deliveries to the module); each kind once; at
  most 128. The browser refuses kinds a plugin gets without subscribing
  (`contribution.hotkey_pressed`, `plugin.events_dropped`). Whether the manifest lists
  the capability an event needs is not checked; the bus delivers nothing without it.
- **`contributes`**: at most 64 commands, 32 widgets, 8 data sources (the data-source
  budget, [widgets](widgets.md) section 5), 64 menu entries and 64 hotkeys. Command,
  widget and data source ids follow the widget id rule (`[a-z0-9_-]`, 1 to 32) and are
  unique per list; titles are plain text of 1 to 64 characters. A JSON file is named by
  one contribution only; `plugin.json` and `key-rotation.json` cannot be named.
- **Menu entries**: `when` is required; contexts are those of `menus::Context` except
  `developer`, `profile` and `container_picker`; `receives` lists fields of
  `package::manifest::MENU_FIELDS`, each once; a command appears once per context. The
  earlier example `link.scheme in [https, http]`
  ([events-and-contributions](events-and-contributions.md), section 2.2) is refused:
  `link.scheme` is not one of `menus::FACT_KEYS`.
- **Hotkeys**: one per command, each chord once, written as the browser writes it
  (`Ctrl+Alt+W`, not `ctrl+alt+w`), and a chord `keymap::plugin_may_bind` allows.

### 1.2 System, page and service fields (proposed)

Proposed by ADRs 0034, 0035 and 0036; none is parsed yet, so `manifest::parse` refuses
them as unknown fields until their work packages add them.

```json
{
  "programs": [{
    "id": "beets-import",
    "binary": "/usr/bin/beet",
    "args": ["import", "-q", "--", { "placeholder": "folder", "type": "file", "grant": "music" }],
    "reads": ["~/Music"],
    "writes": ["~/.config/beets", "~/.local/share/beets"],
    "sockets": [],
    "network": false,
    "stdin": false,
    "timeout_s": 600
  }],
  "dbus": [{
    "id": "player",
    "bus": "session",
    "destination": "org.example.Player",
    "path": "/org/example/Player",
    "interface": "org.example.Player1",
    "methods": [{ "name": "Play", "in": "", "out": "" }, { "name": "Seek", "in": "x", "out": "" }],
    "signals": ["StateChanged"]
  }],
  "exports": [{ "interface": "com.example.llm/chat", "version": "1.2.0", "schema": "interfaces/chat.json" }],
  "uses": [{ "interface": "com.example.llm/chat", "version": "^1.2", "required": false }],
  "libraries": [{ "id": "com.example.icons", "version": "^2.0" }],
  "contributes": {
    "page": {
      "styles": [{ "id": "dark", "sites": ["news.example"], "file": "page/dark.css" }],
      "rules": [{ "id": "trackers", "sites": ["*"], "file": "page/rules.json" }],
      "scripts": [{ "id": "notes", "sites": ["*.wiki.example"], "file": "page/notes.js", "frames": "top" }]
    }
  }
}
```

| Field | Rules |
|---|---|
| `programs[].id` | The widget id rule (`[a-z0-9_-]`, 1 to 32); the capability is `program:<id>` and must be listed in `capabilities` |
| `programs[].binary` | Absolute path, no `..`, at most 256 bytes; at approval and before each run the browser checks that it and every directory above it are owned by root and not writable by group or others |
| `programs[].args` | At most 64 items: literal strings (no NUL, at most 256 bytes) and placeholders `{placeholder, type}` with `type` one of `string` (with `max_len` and `chars`: `alnum`, `text`), `integer` (with `min`, `max`), `enum` (with `values`), `file` (with `grant`, a granted folder); a placeholder before a literal `--` needs `option`, the option it is the value of; values never start with `-` |
| `programs[].reads`, `.writes` | Paths under the home directory (`~/...`) or absolute; each shown on the sheet; refused: the folders ADR 0034 refuses as file grants, and the browser's profile |
| `programs[].sockets` | Absolute paths of pathname UNIX sockets the program may connect to, each shown on the sheet |
| `programs[].network`, `.stdin` | Booleans, default `false`; `stdin: true` lets the plugin pass at most 1 MiB |
| `programs[].timeout_s` | 1 to 3,600, default 60 |
| `dbus[].bus` | `session` or `system` |
| `dbus[].destination`, `.path`, `.interface` | Exact names, no wildcards; destinations on the refused list of ADR 0034 are refused |
| `dbus[].methods`, `.signals` | Exact member names; method signatures in D-Bus type notation, checked by the bus helper on every call and reply |
| `exports[].interface` | `<reverse-dns prefix>/<name>`; the prefix must be the plugin id or a prefix of it, so publishers cannot claim each other's names |
| `exports[].version`, `uses[].version` | A semver version; a range of `^`, `~` or an exact version |
| `exports[].schema` | A JSON file in the package in the schema subset of ADR 0036 |
| `libraries[]` | A library id and a version range; the library must be installed or installed with the plugin |
| `contributes.page.*[].sites` | As `scopes.automation.sites`; `"*"` is allowed in `styles` and `rules`, refused for redirects (`page.redirect`), and in `scripts` only as a wish the user still chooses on the grant |
| `contributes.page.styles[].file` | Superseded by `contributes.content_scripts[].css` (section 1.1), checked by `plugins::styles` |
| `contributes.page.rules[].file` | Superseded by `contributes.rule_resources` (section 1.1), whose sites are `scopes["page.rules"]` |
| `contributes.page.scripts[].file`, `.frames` | A `.js` file; `frames` is `top` (default) or `all` |
| `kind: "library"` | Allowed fields: identity, `description`, `icon`, `publisher`, `contributes.themes`, `contributes.components`, `contributes.icons`; refused: `logic`, `capabilities`, `events`, `replaces`, `exports`, `uses`, `programs`, `dbus`, `storage` |

Not implemented here:

- Whether each named file exists in the package is checked against the container by
  `package::container::Package::check_manifest` (section 2.1). The contents of widget
  files, data source files and settings schemas are checked by their own validators
  (U3, U6, U8), which installing a package must call before it is accepted.
- No field declares gesture binding suggestions or shield card sections yet; until one
  is specified, a manifest containing them is refused for an unknown field.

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
  most one, the one `logic.module` names), `.js` (JavaScript logic, ADR 0030),
  `.txt` (licences, filter lists) and `.css` (content scripts' style sheets,
  ADR 0035). Others are refused.
- Contents are checked against their digests when the package is installed and when it
  is loaded; the browser reads files only through the verified container.

### 2.1 Implementation

`package::container` reads and writes the container: `read` checks the layout,
`Container::verify` the signature, every digest and the key rotation chain (in the
order of section 4.3), and `Package::check_manifest` the files against the parsed
manifest. `write` makes an unsigned package and `sign` signs it; both run the reader's
checks on what they produce. Fuzz targets for the reader and the rotation file are in
`crates/package/fuzz/` in uqlock/commons (`cargo +nightly fuzz run container`,
`... run rotation`).

Where the format above is silent or ambiguous, the stricter reading was taken:

- **One encoding**: the entries after `plugin.json` are sorted by the bytes of their
  paths; the writer sorts them and the reader refuses any other order (which also
  refuses a path listed twice). With the other rules, every accepted package has exactly
  one layout, and writing the files that were read gives back the same bytes (the fuzz
  target checks this).
- **Size**: the 16 MiB limit is on the whole file, header included.
- **Paths**: container paths follow the same rules as the manifest's paths
  (`package::path`). Only lowercase ASCII is allowed, so two paths cannot be equal after
  case folding; no separate check exists. A path may not also be the directory of
  another path (`a.json` beside `a.json/b.json`), so a package can always be unpacked
  into a directory.
- **Extensions**: `container::EXTENSIONS` lists them in one place. Files the manifest
  does not name are allowed (licences, a key rotation chain, files a widget refers to).
  "At most one `.wasm`" is a layout rule; that it is the module `logic.module` names is
  checked against the parsed manifest, and a declarative plugin may not carry one.
- **Unsigned packages**: `devkit pack` writes the key and signature as zeros and
  `devkit sign` fills them in. Verification refuses such a package as unsigned before it
  looks at anything else.
- **Against the manifest** (`check_manifest`): every file the manifest names
  (`Manifest::files`) must be in the package; the manifest's path rules already fix
  each file's extension. The icon is at most 256 KiB; its contents are not inspected
  here (the browser decodes and re-encodes it). The manifest's own 64 KiB limit is
  applied by `manifest::parse`. A key rotation chain must be about the manifest's id.
- **Errors** name the entry and quote paths escaped to printable ASCII.

## 3. Signing

- Algorithm: Ed25519 (RFC 8032), through `ed25519-dalek` with strict verification
  (section 3.3).
- Signed message: the domain string `plugin package v1` followed by a zero byte, then
  every byte of the package from `magic` up to and including `key`. Since each entry
  carries its file's SHA-256, the signature covers every file, the manifest included.
  The signature is over raw bytes; nothing is re-serialized before verifying.
- Key fingerprint: SHA-256 of the 32-byte public key, shown as the first 20 characters
  of its base32 encoding in groups of four (`K7QF-2M4D-...`), and in full on the
  plugin's page.
- Publisher keys are generated and kept by authors (`devkit key new`,
  [developer-experience](developer-experience.md)). The key file is the key's PKCS#8
  document sealed with a passphrase the way the vault seals data: Argon2id (the vault's
  password costs) and XChaCha20-Poly1305, with the `argon2` and `chacha20poly1305`
  crates the workspace already uses. The unencrypted document exists only in memory
  while signing.

### 3.1 Key pinning (trust on first use)

- At the first install of a plugin id, its package key is pinned in the install record.
  The install card says whether this key is new to the browser or already signs other
  installed plugins.
- Every later package for that id must be signed by the pinned key, or carry a valid
  rotation chain from it (section 3.2). Anything else is refused as an update; the
  user can only uninstall and install it as a new plugin, with a warning that the
  publisher's identity changed.
- A marketplace index states each entry's key fingerprint, but it never overrides a
  pinned key ([marketplaces](marketplaces.md), section 4).

### 3.2 Key rotation

Rotation refines the rule that updates are signed by the same key: without it, a
publisher who must replace a key loses every user's pin.

A package may contain `key-rotation.json`, a chain of statements, oldest first: a JSON
array of `{ "id", "old_key", "new_key", "signature" }`, where `signature` is the old
key's Ed25519 signature over `plugin key rotation v1`, a zero byte, the id's bytes, a
zero byte, the old key and the new key. Each statement starts at the key the previous
one ends at, and the last ends at the key that signs the package. An update whose chain
passes through the pinned key replaces the pin with the package's key; the browser
shows "the publisher of Weather changed its signing key". A chain lets a user who
skipped the versions signed by an intermediate key follow the publisher. A lost key
cannot be rotated; that is a new identity.

### 3.3 Implementation

`package::key` holds public keys, signing keys and fingerprints; `package::rotation` the
chain (`Rotation`) and the pinning decision (`accept_key`); `package::keyfile` the
sealed key file. `devkit key new`, `key show`, `key rotate`, `pack` and `sign` use them
and do only the file and terminal I/O.

- **Library**: `ed25519-dalek` 3 rather than `ring`, which this section named before
  it was implemented. Its `verify_strict` refuses signatures whose scalar is not
  canonical (S at or above the group order) or whose commitment R has small order, and
  `VerifyingKey::is_weak` refuses small-order public keys, which would verify forged
  signatures; with `ring` these checks would have to be written by hand. It is pure
  Rust, so the MIT or Apache-2.0 crate stays free of C and assembly, and it shares
  `curve25519-dalek` with the `x25519-dalek` the vault already uses. New crates in the
  build: `ed25519-dalek` (BSD-3-Clause), `ed25519`, `signature` and `sha2` (MIT or
  Apache-2.0); SHA-256 comes from `sha2`.
- **Public keys** are refused when their encoding is not canonical (a y coordinate at
  or above 2^255 - 19, a second spelling of a valid point), when they are not a curve
  point, or when the point has small order. A key is pinned and fingerprinted by its
  32 bytes, so each key has one spelling.
- **Fingerprint**: base32 as RFC 4648 defines it (uppercase, no padding). The short
  form is the first 20 characters in groups of four (`EH7D-DX5B-KSRG-CYTL-7BKA`), the
  full one all 52 characters in groups of four.
- **Key file** (`keyfile`, 158 bytes): magic `PLUGKEY\0`, version 1, the Argon2id
  costs, salt (16 bytes), XChaCha20-Poly1305 nonce (24), the public key in the clear
  (so `key show` needs no passphrase) and the sealed 48-byte PKCS#8 document with its
  tag; everything before the sealed document is associated data. New files use the
  vault's costs (64 MiB, 3 passes, 4 lanes); costs below the vault's minimum or above
  its maximum are refused before Argon2id runs. Passphrases are normalized to NFC, as
  the vault does. The PKCS#8 document is the RFC 8410 version 1 form OpenSSL writes;
  other forms are refused.
- **Rotation chain**: section 3.2 described one statement; the file holds a chain so
  that a user two rotations behind is not stranded. At most 16 statements and 16 KiB.
  Keys and signatures are lowercase hex (uppercase is a second spelling and is
  refused); unknown, duplicate, missing and `null` fields are refused, and so is a
  statement written as an array. Every statement must be signed by its old key, name a
  valid plugin id (the same in every statement), and hand over to a different key; no
  key may appear twice in a chain (no cycles). The chain is checked whenever a package
  carries one, whatever is pinned, and must end at the package's key; it must be about
  the manifest's id. A package signed by the pinned key is accepted whatever its chain
  says, so publishers can keep shipping the chain for users who have not updated.
- **Pinning decision** (`accept_key(pinned, id, package)`): `Same` when the pinned key
  signed the package; `Rotated` when the pinned key is the old key of a statement in the
  package's chain; refused otherwise. Version and permission checks of updates are not
  part of it (work package D3).

## 4. Install sources

## 4. Install sources

| Source | Starts with |
|---|---|
| A website | A link to `nyzuri://install?...` (section 4.1) |
| A marketplace | The user chooses Install in the marketplace view ([marketplaces](marketplaces.md)) |
| A file | "Install from file" on the plugins page, choosing a package |
| Development | `--load-plugin=<dir>`, refused by `guard` on the real profile ([developer-experience](developer-experience.md)) |

Packages copied into the profile without one of these flows are never loaded.

### 4.1 The install link

```
nyzuri://install?package=<percent-encoded https URL>[&sha256=<64 hex>]
nyzuri://add-marketplace?index=<percent-encoded https URL>&key=<fingerprint>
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
  settings, address-bar keyword; more than three names of one kind (commands, widgets)
  show as a count that opens to list them, while menu entries are always listed, each
  with the page data it gets;
- what it reaches outside the browser (ADR 0034): each declared program with its
  binary, folders, sockets and network access; each D-Bus interface with its methods;
  the kinds of folders, devices and hosts it will ask for (the resources themselves are
  chosen later, one by one);
- the sites each page tier applies to (ADR 0035);
- each service it exports and uses, with the provider's name and whether it is
  installed, and each library it needs (ADR 0036);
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

### 6.3 Implementation

Pure decisions in `plugins::install` (records, update decisions, the seal's plaintext
and comparison, when a plugin may start, `check` and `verify_installed`); files and sealing in the browser
(`app::installed`, `shell/plugin_install/`, sealing through the vault's worker thread).
Every file is read without following links and with a size bound, and written through
a temporary file and a rename.

| File | Format | Contents |
|---|---|---|
| `installed.json` | `{"format": 1, "plugins": [...]}` | One record per plugin: `id`, `version`, `key` (64 hex), `package_sha256`, `source` (`{"file": true}` only so far), `installed`, `updated` (ms since the epoch), `enabled`, `auto_update`, `grants` (non-sensitive only), `event_switches` (kind to on/off), `previous` (`version`, `package_sha256`) |
| `seal` | vault-sealed `{"format": 1, "records": <SHA-256 of installed.json>, "plugins": {<id>: <SHA-256 of its canonical record>}}`, context `plugin set v1` | What the browser last wrote |
| `<id>/grants.sealed` | vault-sealed `{"format": 1, "id", "key", "grants": [...]}`, context naming the plugin and its key | Sensitive grants |
| `<id>/<version>.package` | the signed package as installed | The current and the previous version only |

Deviations from section 6: the previous version is kept under its own version's name
rather than as `previous.package`, so a rollback is the same load as any other; only
file installs are recorded (`source` `{"file": true}`), and a plugin installed from a
marketplace is recorded the same way (ADR 0039); `placements` are not recorded yet.
A version change of a format is a new `format` number, and a file of an unknown format
disables what it describes rather than being guessed at.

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
  from, or `update.release_url` (ADR 0039 drops the daily marketplace fetch: updates
  from a marketplace are found when the user opens it). A release descriptor:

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

Implemented: the update decision (`plugins::install::update`: version, key pinning and
rotation chains, added capabilities, hosts, sites, pieces or memory need the card, the
rest applies and revokes silently, one rollback) and rollback from the plugin's page.
The `auto_update` switch is stored per plugin but nothing checks for updates yet (no
release descriptor fetch); installing a file of a newer version goes through the same
decision and card.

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
- Between start-up and that unlock, only plugins that hold nothing of the Critical or
  Sensitive grade run, on the unverified records. A plugin holding a Critical or
  Sensitive grant (or whose manifest lists a Sensitive capability, whose grant is sealed
  and unknown until then) does not start until the seal was checked in the session and
  did not turn it off ([ADR 0084](../adr/0084-critical-plugins-wait-for-the-plugin-set-seal.md)).
  At start, one notice names the plugins that wait and offers to unlock Passwords; they
  start once the check passes, without a restart, and their page in Settings, Plugins
  says "waiting" and why.
- Without any keyring, the plugins page says "Changes made to your plugins by other
  programs cannot be detected. Set up a keyring to detect them." A plugin holding a
  Critical grant never starts there, Critical grants cannot be granted, and a package
  that requires one is not installed ("set up Passwords & keys first"). The first seal
  made after the user sets up Passwords in such a session turns off the plugins whose
  records hold a Critical or Sensitive grant, since nothing sealed those grants; the
  user turns them on again if they installed them.
- Rolling `installed.json` and `seal` back together to an older authentic pair is not
  detected (the vault's known limit for rollback).

Implemented with these choices: a change that adds something (install, update, a
grant, turning a plugin, an event kind or automatic updates on, allowing a protected
container) waits for the Passwords keyring to be unlocked, so the seal can follow it; a
change that removes something (revoking, turning off, uninstalling, a protected
container turned off or deleted) applies at once and is sealed at the next unlock. So
that a session that never unlocks does not make such a change look like tampering,
each successful seal keeps the file it sealed as `plugins/sealed_records.json`
(unsealed), and the check accepts a record that only narrows its record in that copy
when the seal's digest of the whole file proves the copy (ADR 0067,
`seal::narrows`). The seal is compared once per
session, at the first unlock, with the records read at start-up. A missing seal counts
as "everything changed" only when a keyring existed at start-up; plugins found changed
are turned off (not deleted) and the notice names them. When to start a plugin is
`plugins::install::start` (pure, tested over every capability of the catalog): every
start and every hand-over of grants to the hosts goes through it, so a Critical grant
given to a running plugin before the check stops it until the check instead.
`--load-plugin` plugins are not affected: the switch is refused on the real profile
(section 10).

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
