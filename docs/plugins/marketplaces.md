# Plugins: marketplaces as signed Git repositories

Status: proposed design, implemented on Linux except where section 8 says otherwise.
Decision records: `docs/adr/0039-marketplaces-as-signed-git-repositories.md` (it
supersedes the marketplace part of ADR 0020) and
`docs/adr/0076-marketplace-packages-as-release-assets.md` (packages as GitHub release
assets, and the redirects their downloads follow). Index format and checks: crate `package`
(`package::index`). The user's list: `plugins::install::marketplaces`. Browser side:
`app::shell::plugin_install::market`. Maintainers' tool: `marketmaker`
(uqlock/marketmaker).

## 1. Model

- A marketplace is a Git repository. The browser reads its files over plain HTTPS from
  a base URL (for GitHub, `https://raw.githubusercontent.com/<owner>/<repo>/HEAD/`); it
  has no Git client and runs no server code. Anyone can host one.
- Two signatures, two roles:
  - the **marketplace key** signs the index: "these plugins, at this serial, until this
    date, are what this marketplace lists";
  - the **publisher key** signs each package ([packages](packages.md), section 3): "this
    is my plugin". The browser checks both; the index alone never makes a package
    trusted.
- The browser lists the official marketplace (section 7) and the ones the user added
  with an address and a key fingerprint.
- No accounts, ratings, install counts or telemetry.

## 2. Repository layout

```
index.json                                  the index (section 3), written by marketmaker
index.json.sig                              64 bytes: its Ed25519 signature
packages/<id>/<id>-<version>.nlplugin       one signed package per listed plugin (tree only)
README.md                                   written by marketmaker: the address and fingerprint
```

The index says where the packages are (`packages`, section 3):

- **`tree`**: in the repository, at `packages/<id>/<id>-<version>.nlplugin` under the
  base URL. Only the current version of each plugin is listed and kept; earlier
  versions remain in the repository's history.
- **`github-releases`** (ADR 0076): as the asset `<id>-<version>.nlplugin` of the
  release tagged `<id>-<version>` of the same GitHub repository, at
  `https://github.com/<owner>/<repo>/releases/download/<id>-<version>/<id>-<version>.nlplugin`.
  Accepted only when the base URL is `https://raw.githubusercontent.com/<owner>/<repo>/<ref>/`;
  an index that says so at any other base is refused when the marketplace is added or
  opened. The repository then holds no `packages/` directory.

A package's address is derived from the base URL the user added, the plugin's id and
its version, never read from the index, so an index cannot send the browser to another
host or repository.

## 3. Index format

`index.json`, UTF-8 JSON of at most 4 MiB, parsed with unknown, duplicate, missing and
`null` fields refused and objects never read from arrays:

```json
{
  "format": 2,
  "packages": "github-releases",
  "name": "Example plugins",
  "key": "<64 lowercase hex: the marketplace's public key>",
  "serial": 7,
  "generated": "2026-12-03T10:00:00Z",
  "expires": "2027-03-03T10:00:00Z",
  "plugins": [
    {
      "id": "org.example.weather",
      "name": "Weather",
      "description": "Current weather for a city you choose.",
      "publisher": "Example Org",
      "key": "<64 lowercase hex: the publisher's public key>",
      "version": "1.2.0",
      "sha256": "<64 lowercase hex: SHA-256 of the package file>",
      "size": 412345
    }
  ]
}
```

| Field | Rules |
|---|---|
| `format` | `2`, or `1`, which has no `packages` and keeps them in the tree; others refused |
| `packages` | `tree` or `github-releases` (section 2); required in format 2, refused in format 1. An index with its packages in the tree is written in format 1, so that browsers reading only format 1 still read it |
| `name` | Plain text (the manifest's rules), 1 to 48 characters |
| `key` | A canonical Ed25519 key of large order; must be the pinned key |
| `serial` | 1 to 2^53 - 1; raised by every signing |
| `generated`, `expires` | `YYYY-MM-DDTHH:MM:SSZ` only; `expires` after `generated`, at most 180 days later |
| `plugins` | At most 2,000; ids unique |
| `id` | A plugin id (`manifest::check_id`) |
| `name`, `description`, `publisher` | Plain text, at most 48, 280 and 64 characters, as the package's manifest states them |
| `version` | A plugin version in its canonical form |
| `sha256`, `size` | Of the package file; `size` 1 to 16 MiB |

`index.json.sig` is 64 raw bytes: the Ed25519 signature (strict verification) over
`plugin marketplace index v1`, a zero byte and the exact bytes of `index.json`. The
domain differs from the package and key rotation domains.

## 4. In the browser

Settings › Plugins › Install, under Marketplaces:

- **List**: the official marketplace first, then the ones the user added, each with
  its host and key fingerprint, Browse, and Remove for added ones. Removing a
  marketplace keeps the plugins installed from it.
- **Add**: the user enters the address (a base URL, or a GitHub repository's page,
  which becomes its raw-file URL at the default branch) and the key fingerprint, in
  the short or full form `marketmaker key show` prints. The form says that anyone can run a
  marketplace and that the browser's maintainers have not reviewed its plugins. The
  browser fetches the index and its signature and adds the marketplace only if the
  fingerprint names the index's key and that key signed it (never trust on first use);
  the key is pinned from then on. A key change is refused: the user removes the
  marketplace and adds it with the new fingerprint.
- **Browse**: the marketplace's plugins with name, version, description, publisher and
  key; installed ones say so, and a newer version offers "Update to <version>". The
  index is fetched once per session; Refresh fetches it again.
- **Install**: the browser downloads the package from its derived address (section 2),
  following redirects as section 6 says, checks it is exactly the listed file (size and
  SHA-256), runs every check of a package file,
  and checks that its id and version are the listed ones and that it is signed by the
  listed publisher key. Then the install card, the update decision and the pinned-key
  rules apply as for a package file. The card names the source: "From the official
  marketplace", or "From a third-party marketplace at <host>, which calls itself
  "<name>". The browser's maintainers have not reviewed it.", where the host comes
  from the address the user added.

Checks on every fetched index, on the plugin store's thread, in order: the signature
with the pinned key (or the key the fingerprint names, when adding), the index's key,
every field, `serial` not lower than the last accepted one and equal only with the same
bytes (rollback), and `expires` in the future (freeze). A refused index is reported
where the user acted and not used, and an index accepted earlier in the session is
dropped with it. The user's list, each pinned key and the last accepted serial and
digest are kept in `<profile>/plugins/marketplaces.json` (format in
`plugins::install::marketplaces`), read strictly: a file that does not validate is
reported and the list starts empty.

## 5. Maintaining a marketplace

```sh
marketmaker key new market.key                  # the marketplace's key; keep it offline
marketmaker init <dir> --name "Example plugins" --key market.key [--packages github-releases]
marketmaker add <dir> <signed package> --key market.key
marketmaker sign <dir> --key market.key         # after hand edits, and before it expires
marketmaker check <dir> [--fingerprint <fingerprint>]
```

- `init` writes an empty index signed by the key, valid for `--days` (default 90, at
  most 180), and a README with the address hint and the key's fingerprint, which users
  need to add the marketplace.
- `add` checks the package as an install would (signed, valid layout, digests and
  manifest), refuses a version that is not newer than the listed one and a publisher
  key that is not the listed one or one it rotated to
  ([packages](packages.md), section 3), copies it to its path, removes the previous
  version's file, raises the serial and signs. Publishers usually send the signed
  package in a pull request; a maintainer reviews it and runs `add`.
- With `--packages github-releases`, `add` leaves the package in an upload directory
  outside the tree (`<dir>/upload/<tag>/` unless `--upload` names another), for the
  maintainer to attach to the release of that tag (`gh release create <tag> <file>`);
  it never uploads. `check --remote <url>` downloads every listed package from where
  the browser will and checks it against its entry.
- `sign` checks every listed package and that no unlisted file is in `packages/`,
  raises the serial, renews `expires` and signs. Removing a plugin is a hand edit of
  `index.json` and its file, followed by `sign`.
- `check` verifies the signature (with the fingerprint given, so CI notices a key
  change), the expiry and every package against its entry, and refuses unlisted files.
  It fits a CI job on pull requests.

The marketplace key never needs to be in CI: signing happens on a maintainer's machine
and the signed files are committed. A marketplace must be signed again at least every
180 days, or the browser refuses its index until it is.

## 6. Fetching and privacy

- **When**: only when the user adds a marketplace, opens one (once per session unless
  Refresh is pressed), or installs from one. Never at start-up or in the background;
  the automatic-update switch does not fetch. Updates are discovered when the user
  opens a marketplace.
- **How**: `navigation::fetch`, the request search suggestions use: Chromium's network
  stack in a separate in-memory request context, no cookies, credentials, cache or
  referrer, Chromium's user agent, the system's proxy. Bounded bodies: 4 MiB for the
  index, 64 bytes for the signature, the listed size for a package. One fetch at a time.
- **Redirects**: a redirect ends the request for the index or its signature, and the
  marketplace is refused. Package downloads, and only they, follow redirects (ADR
  0076): each request stops at a redirect, and the browser checks its `Location`
  (`package::index::redirect_target`: an absolute `https://` address with a host and no
  user name, printable ASCII, at most 8 KiB; never `http://`) before requesting it; at
  most 5 are followed, and a relative one, a downgrade and a sixth are refused. A
  redirect cannot change what is installed: the package must still be the listed file.
  Errors name only the scheme, host and port of a redirected address, never its path or
  its query, which on GitHub's asset host is signed.
- **What a host learns**: the user's IP address and the time of each request, and which
  packages were downloaded. For a marketplace whose packages are GitHub release assets,
  `github.com` and GitHub's asset host (`release-assets.githubusercontent.com`, earlier
  `objects.githubusercontent.com`) learn the same of each package download. The browser
  sends nothing else: no identifiers, no list of installed plugins.

## 7. The official marketplace

The GitHub repository `uqlock/registry`, read at
`https://raw.githubusercontent.com/uqlock/registry/HEAD/`, with index format 2 and its
packages as assets of its releases (ADR 0076). Its URL and key are compiled in
(`plugins::install::marketplaces::OFFICIAL_URL`, `OFFICIAL_KEY`; key fingerprint
`ZTBU-TPCC-L37L-BJUP-SSIR`), so it needs no fingerprint and cannot be removed; its
plugins' cards say "From the official marketplace". A build without the key lists the
entry as not available and never fetches it. Rotating its key ships in a browser
release. A user who added the same address by hand before finds it listed once, as the
official marketplace: with what was last accepted from it when it was added with the
official key, and otherwise with a notice saying the key it was added with was
dropped.

It uses the layout of section 2 and the commands of section 5. How entries are reviewed
before a maintainer runs `marketmaker add` (for example the checks ADR 0020
proposed for the registry: confusable names, permission differences, reproducible
builds for sensitive plugins) is open.

## 8. Not implemented yet

Each is decided when it is needed: icons and categories in the index; revocations of
versions and publisher keys; marketplace key rotation (ADR 0020's `next_key`);
`add-marketplace` install links ([packages](packages.md), section 4.1); admin policy
for marketplaces ([permissions](permissions.md), section 8); recording an installed
plugin's marketplace in its install record; checking installed plugins for updates
without opening their marketplace; search and filters over a marketplace's list.

## 9. Tests

- unit (`package::index`): a hand-written index read and written back byte for byte;
  any byte of the index or signature changed, signatures of other lengths, another key,
  a valid signature of another index, package and rotation signatures replayed; the
  fingerprint in every form and near misses; unknown, duplicate, missing and `null`
  fields, arrays for objects, other formats; every limit; times in one form only; base
  URLs, including GitHub pages and hostile ones; expiry and rollback. A fuzz target
  (`cargo +nightly fuzz run index` in uqlock/commons `crates/package`).
- unit (`package::index`, in uqlock/commons): format 1 read as `tree`, format 2's
  `packages`, package addresses for both locations and the GitHub base they need,
  redirect targets (relative, downgrades, user names, length, a sixth hop).
- unit (`plugins::install::marketplaces`): the list file read strictly, adding and
  removing, the official URL refused as an added one and merged into the official entry
  when a list has it, the compiled-in key's fingerprint, the published official index
  verified with it and its release addresses, downloads that differ from the
  listed size or digest, packages of another id, version or publisher, an index with
  release assets at a base that is not GitHub's, package redirects (HTTPS only, at most
  5, messages naming only hosts).
- integration (uqlock/marketmaker): init, add, replace, refusals (older or equal versions,
  another publisher key, unsigned packages, the wrong marketplace key), a changed
  package, unlisted files, hand edits, an expired index, usage errors.
- e2e (`tools/e2e/checks/marketplaces.mjs`, against a marketplace built with marketmaker and
  served by the HTTPS fixture): nothing fetched before the user acts or at start-up;
  a wrong fingerprint refused; adding, browsing without a second fetch, installing
  through the card with the third-party notice; no cookie or referrer on any request;
  an older index and a forged signature refused on Refresh, and a redirect of the index
  not followed; a marketplace whose packages are release assets, with GitHub's hosts
  mapped to the fixture: added by its repository's page, a package download following
  GitHub's redirect and four more to the asset host, a downgrade to http and a sixth
  redirect refused without asking for their targets, errors naming only hosts.
