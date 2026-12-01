# Plugins: marketplaces without servers

Status: proposed design. Decision record: `docs/adr/0020-install-scheme-and-marketplaces.md`.
Index types and verification: crate `package` (`package::index`). Registry tooling:
`devkit registry`.

## 1. Model

- A marketplace is a Git repository whose CI publishes two static files over HTTPS
  (for example on GitHub Pages): `index.json` and `index.json.sig`. Packages live
  wherever their publishers host them (GitHub Releases or any static HTTPS host).
- Two signatures, two roles:
  - the **marketplace key** signs the index: "these entries, at this time, are what this
    marketplace lists";
  - the **publisher key** signs each package ([packages](packages.md), section 3): "this
    is my plugin". The browser checks both; the index alone never makes a package
    trusted.
- Anyone can run a marketplace. The browser ships with one, the official registry, and
  users add others by URL and key after a dialog.
- No server code, accounts, ratings, install counts or telemetry.

## 2. Index format

`index.json`, UTF-8 JSON, at most 8 MiB, parsed with unknown fields refused:

```json
{
  "format": 1,
  "marketplace": {
    "id": "org.example.registry",
    "name": "Example registry",
    "homepage": "https://registry.example.org",
    "key": "<fingerprint of the signing key>"
  },
  "serial": 1842,
  "generated": "2026-11-30T12:00:00Z",
  "expires": "2026-12-14T12:00:00Z",
  "next_key": null,
  "plugins": [
    {
      "id": "org.example.weather",
      "name": "Weather",
      "summary": "Current weather for a city you choose.",
      "categories": ["widgets"],
      "publisher": { "name": "Example Org", "key": "<64 hex public key>" },
      "source": "https://github.com/example/weather",
      "icon": { "url": "https://registry.example.org/icons/org.example.weather.png", "sha256": "<64 hex>" },
      "versions": [
        {
          "version": "1.2.0",
          "api": 1,
          "package_url": "https://github.com/example/weather/releases/download/v1.2.0/org.example.weather-1.2.0.nlplugin",
          "sha256": "<64 hex>",
          "size": 412345,
          "capabilities": ["net:api.example.org", "notify"],
          "sensitive": [],
          "review": "maintainer",
          "released": "2026-11-28"
        }
      ],
      "revoked": []
    }
  ],
  "revoked_keys": []
}
```

| Field | Rules |
|---|---|
| `format` | `1`; others refused |
| `marketplace.key` | Must equal the fingerprint of the key that verifies `index.json.sig` |
| `serial` | Unsigned, strictly increasing with every publication |
| `generated`, `expires` | RFC 3339 UTC; `expires` at most 30 days after `generated` |
| `next_key` | Optional public key of a successor marketplace key; announces a rotation (section 5) |
| `plugins` | At most 5,000; ids unique; fields bounded as in the manifest (name 48, summary 140 characters, plain text) |
| `versions` | At most 20 per plugin, strictly ordered newest first; `package_url` https; `capabilities` and `sensitive` must equal what the package's manifest declares (checked at install, mismatch refuses) |
| `review` | `maintainer` (a maintainer approved it), `sensitive-review` (manual review of a sensitive plugin, section 6.3), or `automated` (CI only, for marketplaces that allow it) |
| `revoked` | `[{ "version": "<version or *>", "reason": "<at most 200 characters>" }]` |
| `revoked_keys` | Publisher key fingerprints the marketplace no longer trusts, with reasons |

`index.json.sig` is 64 raw bytes: the Ed25519 signature over `plugin marketplace index v1`,
a zero byte, and the exact bytes of `index.json`.

## 3. Adding a marketplace

- From the settings ("Plugins", "Marketplaces", "Add") by pasting an index URL and a key
  fingerprint, or from a link `northlight://add-marketplace?index=...&key=...`
  (gesture, frame, rate and block rules as for install links, [packages](packages.md),
  section 4.2).
- The dialog, before any download, shows who asks, the index host in large type and the
  full URL, and the fingerprint. The fingerprint is required: a marketplace is pinned to
  its key from the first fetch, never by trust on first use of whatever the server
  sends.
- After Continue the browser fetches the index, verifies it with that key and shows the
  marketplace's name, its plugin count and: "Anyone can run a marketplace. Plugins from
  it are signed by their publishers; the browser's maintainers have not reviewed them."
  Add or Cancel.
- Removing a marketplace keeps the plugins installed from it; their updates then come
  only through "Check for updates" with `update.release_url`, if they declare one.
- The official registry is compiled in (URL and key as constants) and can be hidden but
  not edited; admin policy can restrict marketplaces ([permissions](permissions.md),
  section 8).

## 4. Fetching, caching and privacy

- **When**: only when the user opens the marketplace view or presses Refresh, when the
  user presses "Check for updates", and once a day for plugins from that marketplace
  that have automatic updates on. Never at start-up, never in the background otherwise.
  The daily fetch for automatic updates goes beyond "fetch only when the marketplace is
  opened"; it is this design's reading of the two decisions together, since an update
  cannot be found without the index, and it happens only for users who turned
  automatic updates on for a plugin.
- **How**: the plugin network client on a worker thread: `https` only, no cookies, no
  referrer, a generic user agent, no `ETag`/`If-None-Match` (an ETag can be a
  per-client identifier); `If-Modified-Since` with the server's last `Last-Modified` is
  sent. At most once per 10 minutes per marketplace unless the user presses Refresh.
  Size limit 8 MiB, 30 s timeout, at most 3 redirects, each `https`.
- **Checks**, in order: signature with the pinned key; `marketplace.key` matches;
  `serial` greater than the last accepted one (equal is accepted only for identical
  bytes); `expires` in the future, with one day of tolerance for clock skew. An older
  serial is refused as a rollback and shown. An expired index is shown with "This
  marketplace's list is out of date; it may be withheld from you", and installs and
  updates from it are disabled until a fresh one arrives (freeze protection).
- **Cache**: the last accepted `index.json` and signature in
  `<profile>/plugins/marketplaces/<marketplace id>/`, and the last serial in the
  marketplace record. They list public information; the fact that a marketplace was
  added is a preference, like the others in the settings file.
- **Icons**: fetched only for entries on screen, from the URL in the index, checked
  against the digest, re-encoded, cached in memory for the session. This tells the icon
  host which entries were looked at; marketplaces are advised to host icons next to the
  index.
- **Search, filtering and sorting** happen locally over the cached index.
- **What a host learns**: the user's IP address and the time of each fetch, and which
  packages were downloaded (static hosts such as GitHub count release downloads). The
  browser sends nothing else: no identifiers, no list of installed plugins, no counters.
- **Pinned keys win**: if an index entry names a publisher key different from the key
  pinned for an installed plugin, the entry is shown as "signed by a different key" and
  cannot update or replace the plugin.
- **Revocations**: a revoked version or key disables matching installed plugins with
  "Weather 1.2.0 was withdrawn by Example registry: <reason>"; the user may re-enable it.
  Revocations are seen only when the index is fetched (section 4, "When"); see
  [open-questions](open-questions.md) on a revocation check without opening the view.

## 5. Marketplace key rotation

An index signed by the current key may carry `next_key`. Once the browser has accepted
such an index, it also accepts indexes signed by `next_key` (and then pins it, dropping
the old key) when their serial is higher. Without a prior `next_key`, a key change
needs the user to add the marketplace again. The official registry's key is also
compiled in; rotating it ships in a browser release as well.

## 6. The official registry

### 6.1 Repository layout

```
registry/
  publishers/<fingerprint>.toml   publisher name, public key, GitHub accounts allowed to submit,
                                  optional previous keys with rotation statements
  plugins/<id>.toml               id, publisher fingerprint, categories, source repository,
                                  versions: [{ version, package_url, sha256 }], revocations
  icons/<id>.png                  64 px PNG
  .github/workflows/check.yml     runs on pull requests
  .github/workflows/publish.yml   runs on main; builds, signs and deploys the index
  CODEOWNERS                      maintainers own plugins/, publishers/ and the workflows
```

### 6.2 Submitting

A publisher opens a pull request that adds or changes one `plugins/<id>.toml` (and, the
first time, its `publishers/<fingerprint>.toml`). One plugin per pull request. A
maintainer approves and merges; CI cannot merge.

### 6.3 CI checks (`devkit registry check`)

Every check uses the same `package` code the browser uses.

| Check | Fails when |
|---|---|
| Layout | More than one plugin changed; files outside `plugins/`, `publishers/`, `icons/` changed by a non-maintainer |
| Submitter | The pull request's author is not listed in the publisher file (first submissions: flagged for a maintainer to confirm the publisher) |
| Download | Package missing, over 16 MiB, size or SHA-256 differs from the entry |
| Container and signature | Layout invalid, signature invalid, key differs from the publisher's and no valid rotation statement links them |
| Manifest | Invalid; `id` differs from the file name; `api` unsupported by the current browser release |
| Version | Not strictly higher than the last listed version |
| Identity | Name equal or confusable with another plugin's (lowercased, letters and digits only, plus Unicode confusable skeletons); id prefix reserved |
| Module | Not valid WebAssembly; imports anything other than the `nl` functions; over 8 MiB |
| Permissions | Computes the difference with the previous version and labels the pull request: `capabilities-added`, `new-host`, `high-grade`, `sensitive` |
| Icon | Not a PNG, not 64 px, over 32 KiB |

Labels decide the review:

- every pull request: one maintainer approval;
- `sensitive` (automation or credential use): manual review of the source at the tagged
  commit, and a reproducible build: the reviewer runs `devkit build --reproducible` on
  the tag with the pinned toolchain and the module's digest must equal the package's.
  Both maintainers approve;
- `capabilities-added` and `new-host` on an update: the reviewer confirms the reason in
  the pull request description.

CI cannot detect malicious behaviour in a module; review and the browser's
capabilities are the defences. The registry says so on its homepage.

### 6.4 Publishing

On a merge to `main`, `publish.yml` builds `index.json` from the TOML files (serial =
previous serial + 1, `expires` = now + 14 days, `review` from the labels), signs it with
`devkit registry sign`, and deploys it with the signature to GitHub Pages. A scheduled
run re-signs an unchanged index every 7 days.

The signing key is a GitHub Actions secret in a protected environment that only the
publish workflow on `main` can use, and every run, the scheduled re-signing included,
waits for a maintainer's approval in that environment. Holding it in CI is a risk:
whoever controls the workflow and gets a run approved can sign an index. Its reach is
limited: it cannot sign packages, cannot change pinned publisher keys, and serials and
expiry stop replay.

Because the re-signing waits for approval too, an index signed on day 0 expires on day
14 unless a maintainer approves a run by then: the scheduled run on day 7 leaves a week
to approve it. An index that expires anyway is shown as out of date and installs and
updates from the registry are disabled until a fresh one arrives (section 4); installed
plugins keep working.

### 6.5 Withdrawing

A maintainer adds a revocation entry by pull request (with the reason), which the next
index carries. Publishers can ask for their own versions to be withdrawn.

## 7. Tests

- unit (`package::index`): signature with any byte changed, wrong key, valid signature
  of another index; serial lower, equal with different bytes, equal with same bytes;
  expired, expiring beyond 30 days, clock skew at the tolerance; `next_key` rotation
  accepted once and only with a higher serial; every field limit; duplicate ids;
  versions out of order; capabilities in the index differing from the manifest;
- unit: the confusable-name check with look-alike letters, case and punctuation;
- integration (`devkit registry check`): each failing row of the table with a fixture
  pull request;
- e2e: opening the marketplace view makes exactly one index request (fixture server)
  and none happen at start-up or while the view is closed; an index request carries no
  cookie, referrer or `If-None-Match`; a rolled-back index is refused with a notice.
