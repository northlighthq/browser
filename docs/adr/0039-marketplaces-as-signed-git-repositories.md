# 0039. Marketplaces as signed Git repositories read over HTTPS

Status: Proposed; package layout and package redirects superseded by 0076
Date: 2026-12-03

Security-sensitive: adds network fetches the user starts, a new signed file format and
a new install source. Needs review by both maintainers.

Supersedes the marketplace part of ADR 0020 (its install-link part is unchanged).

## Context

ADR 0020 proposed marketplaces as static signed indexes that a repository's CI builds,
signs with a key held as a CI secret and deploys to a web host, with packages hosted
anywhere, a daily index fetch for plugins with automatic updates on, and registry
tooling (`devkit registry`). The product owner has since decided that:

- a marketplace is a Git repository; anyone can host one and users can add them;
- the official marketplace is the GitHub repository `northlighthq/plugins`;
- authors and maintainers manage marketplaces with subcommands of `devkit`;
- every package stays signed by its publisher, as installs already require, and a
  plugin from any marketplace other than the official one is installed through the
  existing install card, which then says plainly that it comes from a third-party
  marketplace.

Facts:

- A Git hosting service serves a repository's files over HTTPS without a Git client:
  GitHub serves `https://raw.githubusercontent.com/<owner>/<repo>/<ref>/<path>`, and the
  ref `HEAD` names the default branch (checked 2026-12-03: answered 200 without a
  redirect for a public repository). Other hosts and any static web server serve a
  checkout the same way.
- The browser already makes one-shot requests through CEF that keep nothing: search
  suggestions use a separate in-memory request context with no cookies, credentials,
  cache or referrer, and stop on redirects (`navigation/suggest.rs`). They use
  Chromium's certificate verification and the system's proxy settings, like the tabs.
- The plugin network client (`plugins::net`, ureq) refuses non-public addresses and
  proxies, as plugins need; its own certificate roots ignore the system's.
- Whoever controls a repository's hosting account can change its files; a signature
  made with a key that never leaves a maintainer's machine survives that. A host can
  also serve an older copy (rollback) or keep serving one copy (freeze).
- Packages are already signed by their publishers, verified from their bytes at every
  install and load, and their keys pinned at first install (ADR 0019).
- `tools/privacy/idle-check.mjs` fails on any request the user did not cause.

## Decision

A marketplace is a Git repository whose files the browser reads over plain HTTPS from
a base URL, with an index signed offline by the marketplace's key and pinned when the
user adds it; nothing is fetched unless the user acts.

**Repository layout.** At the base URL:

```
index.json                                  the index (format 1), written by devkit
index.json.sig                              64 bytes: its Ed25519 signature
packages/<id>/<id>-<version>.nlplugin       one signed package per listed plugin
README.md                                   written by devkit: the URL and key to add it
```

A package's path is derived from the plugin's id and version, never read from the
index, so every fetch stays under the base URL and no index can point elsewhere.

**Index** (`package::index`, pure). UTF-8 JSON of at most 4 MiB, unknown, duplicate
and missing fields refused: `format` (1), `name`, `key` (the marketplace's public key,
hex), `serial` (a positive integer, raised by every signing), `generated` and
`expires` (`YYYY-MM-DDTHH:MM:SSZ`; `expires` after `generated`, at most 180 days later),
and `plugins`: at most 2,000 entries with unique ids, each `id`, `name`, `description`,
`publisher`, `key` (the publisher's public key), `version`, `sha256` and `size` of the
current package. Names and descriptions follow the manifest's plain-text rules. The
signature covers `plugin marketplace index v1`, a zero byte and the exact bytes of
`index.json`, so neither a package signature nor a key rotation statement verifies as
an index signature.

**Keys.** A marketplace key is an ordinary key file (`devkit key new`), kept by the
maintainers and used on their own machines; no CI secret. A user adds a marketplace
with its base URL and its key's fingerprint (the short or full form `devkit key show`
prints), which the browser compares with the index's key before accepting anything:
never trust on first use. The key is then pinned; an index signed by another key is
refused until the user removes the marketplace and adds it with the new fingerprint.
The official marketplace is compiled in: its URL
(`https://raw.githubusercontent.com/northlighthq/plugins/HEAD/`) and its key as
constants. Until its key is published, the build has none, and the official entry is
listed as not available and never fetched.

**Fetching.** Through CEF, like suggestions: a separate in-memory request context, no
cookies, credentials, cache or referrer, redirects end the request, Chromium's user
agent, the system's proxy. Base URLs are `https` with a host, no user info, query or
fragment. Only when the user adds a marketplace, opens one (once per session unless
they press Refresh), or installs from one. Never at start-up or in the background, and
the automatic-update switch does not fetch: updates are discovered when the user opens
a marketplace, which marks installed plugins with a newer version there.

**Checks**, on the plugin store's worker thread, in order: the signature with the
pinned key; the index's key is the pinned key; the format and every field; `serial`
not lower than the last accepted one, and equal only with the same bytes (rollback);
`expires` in the future (freeze). A refused index is reported where the user acted and
ignored; the last accepted serial and digest are kept in
`<profile>/plugins/marketplaces.json` with the user's marketplaces. A package is
installed only if its size and SHA-256 are the entry's, it passes every check of a
package file, its manifest's id and version are the entry's and its key is the entry's
publisher key; then the existing install card, update decision and pinned-key rules
apply unchanged.

**Install card.** It names the source. For the official marketplace: "From the
official marketplace". For any other: "From a third-party marketplace: <name>
(<host>)", with "The browser's maintainers have not reviewed it.", where the host comes
from the URL the user added and the name is marked as the marketplace's own.

**Tools.** `devkit marketplace init` (layout, empty signed index, README),
`add` (verifies a signed package, copies it to its path, replaces the entry, removes
the previous version's file, raises the serial and signs), `sign` (checks the index,
raises the serial, renews `expires`, signs: after hand edits such as removing a plugin,
and before the index expires), and `check` (the signature, the index, every listed
package against its entry, and no unlisted package files), which CI can run on pull
requests.

Deferred, each to be decided when needed: icons and categories in the index,
revocations, marketplace key rotation (ADR 0020's `next_key`), `add-marketplace`
install links, admin policy for marketplaces, recording an installed plugin's
marketplace in its install record, update checks without opening the marketplace, and
the official repository's review process (ADR 0020's registry checks can run as
`devkit marketplace check` plus review).

## Consequences

- Anyone can run a marketplace with a Git repository and `devkit`; no web hosting, CI
  or server code is needed, and the browser gains no Git client and no new dependency.
- A compromised hosting account cannot list a plugin, change an entry or hide an
  update without the marketplace key; publisher signatures and pinned keys still decide
  what a package is.
- Maintainers must sign again at least every 180 days (devkit's default is 90), or the
  marketplace stops working until they do; a lost marketplace key means users add the
  marketplace again with a new fingerprint.
- Adding a marketplace needs the fingerprint too, which the marketplace's README states.
- No request happens unless the user acts; revocations and updates are seen only when
  the user opens a marketplace. Hosts learn the user's IP address, the time of each
  fetch and which packages were downloaded; the browser sends nothing else.
- Packages live in Git, which suits small packages (at most 16 MiB each) and keeps
  every published version in the repository's history.
- Until the official key is published, only third-party marketplaces can be used.
- Revisit if hosts need redirects (for example to large-file storage), if signing
  every 180 days proves too heavy, or if users need update checks without opening the
  marketplace.
