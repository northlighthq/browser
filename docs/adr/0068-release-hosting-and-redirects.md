# 0068. Release hosting, release file addresses and redirects

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-07

## Context

ADR 0056 and ADR 0058 left the release host to the maintainers. Their choice:

- The signed release manifest and its signature are served by Cloudflare Pages (the
  `uqlock/updates` repository, custom domain `updates.uqlock.com`), at
  `https://updates.uqlock.com/stable/x86_64/manifest.json` and the same address with
  `.sig` added. That host serves both without a redirect, at the same address for every
  copy.
- The release files (the AppImage, `.deb`, `.rpm` and tarball) are attached to the
  GitHub releases of `uqlock/browser`. Cloudflare Pages refuses files over 25 MiB, and
  the AppImage is over 200 MB, so the files cannot sit next to the manifest.
- Every GitHub release download redirects: `github.com/<owner>/<repo>/releases/download/
  <tag>/<file>` answers 302 to an address on GitHub's asset host
  (`release-assets.githubusercontent.com` or `objects.githubusercontent.com`)
  carrying a signed, expiring query.

Until now the root-owned updater (ADR 0058) took each release file from next to the
manifest and followed no redirect, for the manifest or the files. The browser itself
downloads no release file: its update check fetches only the manifest and its signature
(`crates/app/src/updates`).

Two ways to name a release file's address were open:

- **A field in the signed manifest** (an address per release or per file). It would let
  the files move without a new build. It changes the signed format, which refuses
  unknown fields and is read by every copy, and lets whoever holds the release key point
  root's updater at any HTTPS host.
- **An address compiled in** with the release's version and the file's name filled in,
  both from the signed manifest. Moving the files needs a new build, but the hosts root
  contacts are fixed and can be named in the privacy documentation, and the signed
  format stays as it is.

The first releases are pre-releases (`0.1.0-alpha.1`), and the manifest's parser refused
pre-release versions. No copy has had a release root key compiled in, so no copy has
read a manifest yet: a change to what the parser accepts breaks no copy now, and gets
harder with every copy that ships.

## Decision

Release files come from an address compiled into the updater, and only their
downloads follow redirects, a bounded number and only to HTTPS.

- `updater::source::RELEASE_FILES_URL` is
  `https://github.com/uqlock/browser/releases/download/v{version}/{file}`: the GitHub
  release tag is `v` followed by the version the manifest lists, and the file name is
  the one it lists. The manifest's parser allows only `[0-9A-Za-z.-]` in a version and
  `[0-9A-Za-z._+~-]` in a file name, so neither needs escaping. The address must be
  HTTPS, with `{file}` once and `{version}` at most once before it; the test source of
  the packaging tests names its own (`files =`), with no fallback.
- The manifest and its signature never follow a redirect, and a redirect's target is
  never fetched: the updater refuses a 3xx answer with a message saying so, and the
  browser's update check, which follows no redirect either, takes the answer's body
  for the manifest, which then fails its signature check. The host chosen at build time
  is the only one that can serve them.
- A release file's download follows at most 5 redirects (GitHub takes one). Each
  `Location` must be an absolute `https://` address with a host and no user name, of
  printable ASCII and at most 8 KiB; a relative one, a downgrade to `http://` and a
  sixth redirect are refused. Plain `http://` is allowed only from a plain `http://`
  address of a test source. Messages name only the scheme, host and port of a
  redirected address, since the rest carries GitHub's signed query.
- This is safe because a release file is trusted for nothing but matching the size and
  SHA-256 that the signed manifest lists; the updater checks both before it reads
  anything else of the file (ADR 0058). A redirect can make a download fail, never
  change what is installed.
- Release versions may carry a Semantic Versioning pre-release (`0.1.0-alpha.1`), in
  the manifest, in `devkit release add` and in the tree's `build-info.json`; they sort
  before the release they precede. The one channel, `stable`, lists them: the channel
  names the manifest's address, not the release's maturity. Build metadata (`+...`) is
  still refused.
- The browser's update check and the updater read the manifest from
  `https://updates.uqlock.com/stable/x86_64/manifest.json` once the release root key
  exists; until then both stay off (ADR 0056, ADR 0058).

This number was the next free one when written; work on another branch may take nearby
numbers.

## Consequences

- The hosts the updater contacts are fixed: `updates.uqlock.com` for the manifest,
  `github.com` and GitHub's asset host for an AppImage. `docs/privacy.md` names them.
- GitHub sees the address of every AppImage download, as any download from it would.
  Cloudflare sees every manifest request. Neither request carries anything about the
  copy beyond its address and the release it fetches.
- Moving the release files off GitHub, or renaming its tags, needs a new build of the
  updater; copies built before keep the old address. Deleting a GitHub release breaks
  updates to it for every copy that has not updated past it.
- Asset names must reach GitHub unchanged: `packaging/release.sh` names every file
  `<name>-<version>-x86_64.<ending>`, with no `+` or `~`, since GitHub renames assets
  whose names contain special characters.
- A host that answers the manifest with a redirect makes every check fail until it
  stops; the browser says so after 14 days without an accepted manifest.
- Revisit if the files move to a host that serves them without redirects, if the
  release key should be able to move them (an address in the manifest, with a new
  format), or if a separate pre-release channel is wanted.
