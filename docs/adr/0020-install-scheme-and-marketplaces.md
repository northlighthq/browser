# 0020. Install links through the browser's URL scheme, and static signed marketplaces

Status: Proposed; the marketplace part is superseded by 0039
Date: 2026-11-30

Security-sensitive: lets websites start an installation and adds network fetches.
Needs review by both maintainers.

## Context

The product owner decided that:

- websites can offer one-click installs through the browser's own URL scheme
  (`northlight://install?...`; the name is provisional and must live in one constant),
  with an authorization dialog before anything is downloaded, designed against abuse;
- marketplaces need no servers: a Git repository publishes a static signed index over
  HTTPS, packages are hosted anywhere static, anyone can run one, users add one by URL
  after a dialog, and one official registry ships by default with entries arriving by
  pull request, checked by CI and approved by a maintainer, with manual review for
  sensitive permissions;
- marketplaces are fetched only when opened, with no telemetry.

Facts:

- Any page can navigate to any URL, from script and without the user's involvement,
  unless the browser requires a user gesture; CEF reports whether a navigation had one.
  Which callback sees an unknown scheme first in Alloy style is UNVERIFIED.
- Pages can be framed by others; a cross-origin frame or a lured click can make a
  request look like the top page's.
- A static host sees the requester's IP address and can count downloads; it can also
  serve a stale file to hide updates or revocations (freeze), or an older signed file
  (rollback).
- An HTTP `ETag` chosen per client can work like a cookie.

## Decision

**Install links.** The browser intercepts its scheme before any navigation or
operating-system handling. Only two actions exist, `install?package=<https URL>[&sha256=]`
and `add-marketplace?index=<https URL>&key=<fingerprint>`, parsed strictly. A link
starts the flow only with a user gesture, from the main frame or a same-origin frame,
outside the browser's own pages and agent-controlled tabs, at most one dialog per window,
3 per origin per 10 minutes, with a per-origin block. The first dialog shows who asks and
the package or index URL with its host emphasised, and nothing is downloaded until the
user continues (armed after 500 ms). The install card then shows the verified package's
every permission.

**Marketplaces.** A marketplace publishes `index.json` and a detached Ed25519
signature. The index carries a strictly increasing `serial` and an `expires` at most
30 days ahead; the browser refuses older serials and disables installs from an expired
index. Each entry pins the package SHA-256, size and the publisher key, but a key pinned
by an earlier install always wins. Marketplaces are added with their key fingerprint
(never trust on first fetch), and fetched only when the user opens the marketplace view,
asks for updates, or for plugins with automatic updates on, once a day; requests carry no
cookies, referrer or `ETag`.

**Official registry.** A repository of TOML entries; CI (`devkit registry check`, using
the browser's own parsers) checks download, digest, size, container, publisher signature,
manifest, version order, confusable names, module imports and the permission difference,
and labels the pull request. One maintainer approves every entry; sensitive plugins need
a source review, a reproducible build matching the package, and both maintainers. A
workflow on `main` builds, signs and publishes the index, and re-signs it weekly. The
signing key is a GitHub Actions secret in a protected environment; every run, the
weekly re-signing included, waits for a maintainer's approval.

Details: `docs/plugins/packages.md` (sections 4 and 5), `docs/plugins/marketplaces.md`.

## Consequences

- Websites can offer plugins without a store, and spam is bounded by the gesture,
  frame, concurrency and rate rules; a determined site can still show one dialog per
  user click.
- Anyone can publish a marketplace; the dialog says the browser's maintainers did not
  review it.
- No traffic happens unless the user looks; revocations are therefore seen late by
  users who never open a marketplace and have no automatic updates (open question).
- The registry's signing key in CI can sign a malicious index once a run is approved;
  it cannot sign packages or override pinned keys, and serial and expiry stop replays.
- A maintainer must approve a run at least every 14 days (the index's lifetime), or
  installs from the registry stop until one does.
- Hosts learn IP addresses and download counts; the browser adds no identifiers.
- Registering the scheme with the desktop (a `.desktop` `MimeType` entry) is packaging
  work; how a running browser receives a link from another application is UNVERIFIED.
- Revisit if gesture requirements prove insufficient against spam, if CEF changes how
  unknown schemes reach the browser, or if a server becomes acceptable.
