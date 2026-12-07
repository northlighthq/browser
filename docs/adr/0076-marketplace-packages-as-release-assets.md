# 0076. Marketplace packages as GitHub release assets

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-07

## Context

ADR 0039 keeps a marketplace's packages in its Git tree
(`packages/<id>/<id>-<version>.nlplugin`) and has the browser follow no redirect for
anything it fetches from a marketplace. That has two costs for the official
marketplace, `uqlock/registry` on GitHub:

- Every version of every package stays in the repository's history: a clone grows with
  each release, although only the current version is listed.
- GitHub counts downloads of release assets (`download_count` in its API) and not of
  files read through `raw.githubusercontent.com`. The project's website shows the most
  downloaded plugins, which needs those counts.

GitHub serves a release asset at
`https://github.com/<owner>/<repo>/releases/download/<tag>/<file>`, which answers 302 to
GitHub's asset host (`release-assets.githubusercontent.com`, earlier
`objects.githubusercontent.com`) with a signed query that expires within the hour
(checked on 2026-12-07 with `curl -sI` against this project's own `v0.1.0-alpha.1`
release). ADR 0068 already lets the updater follow such redirects for release files,
because each file is trusted for nothing but matching a size and SHA-256 from a signed
manifest. A marketplace's index lists the same two values for every package.

ADR 0039 derives a package's address from the base URL, the plugin's id and its
version, and never reads an address from the index, so a compromised index cannot
point the browser at another host. That property is worth keeping.

## Decision

A marketplace's signed index says where its packages live, choosing between the Git
tree (ADR 0039) and the GitHub releases of the same repository; the address of each
package is still derived, never read. Package downloads, and only they, follow
redirects under ADR 0068's rules.

- **Index format 2** adds one required field, `packages`: `"tree"` or
  `"github-releases"`. Format 1 is still read, as `"tree"`. Everything else in the
  format, its signature domain and its checks stay as ADR 0039 has them.
- **`"github-releases"`** is accepted only when the marketplace's base URL is
  `https://raw.githubusercontent.com/<owner>/<repo>/<ref>/`. Each package's address is
  then `https://github.com/<owner>/<repo>/releases/download/<id>-<version>/<id>-<version>.nlplugin`,
  with `<owner>` and `<repo>` taken from the base URL the user added (or the one compiled
  in). An id is `[a-z0-9.-]` and a version `[0-9A-Za-z.-]`, so neither needs escaping,
  and the release tag is a valid Git tag. The index cannot name another repository,
  host or file.
- **Redirects.** A package download follows at most 5 redirects; each `Location` must
  be an absolute `https://` address with a host and no user name, printable ASCII, at
  most 8 KiB. A relative one, a downgrade to `http://` and a sixth are refused, as in
  ADR 0068. Requests are made with redirects stopped and each `Location` checked and
  requested by the browser, so no redirect is followed unchecked. The index and its
  signature still follow none. Messages name only the scheme, host and port of a
  redirected address.
- **Why it is safe.** A package is installed only if its size and SHA-256 are the
  signed entry's, before anything else of it is read, and it passes every package check
  of ADR 0039 (publisher signature, id, version, pinned publisher key). A redirect can
  make an install fail, never change what is installed. What it adds is a host that
  sees the user's IP address and the package fetched: GitHub's asset host. The privacy
  document names it.
- **The official marketplace** is `https://raw.githubusercontent.com/uqlock/registry/HEAD/`
  with format 2 and `"github-releases"`, its key compiled in as ADR 0039 has it.
- **marketmaker.** `init` takes the package location (default `tree`). With
  `github-releases`, `add` verifies and lists the package as before, but puts the file in
  an upload directory outside the tree, named by its tag, for the maintainer to attach
  to a release of that tag (`gh release create <tag> <file>`); it never uploads. `check`
  checks the tree as before and, with `--remote`, downloads every listed package by the
  derived address (with these redirect rules) and checks it against its entry.

This supersedes ADR 0039's package layout and its "redirects end the request" for
package downloads only; the rest of ADR 0039 stands.

## Consequences

- The official marketplace's repository holds only its index, signature and README;
  packages live in releases, which keep GitHub's download counts for the website.
- A package listed but not attached to its release fails to install with a message
  naming the derived address's host and the HTTP status. `marketmaker check --remote`
  in the registry's CI catches it after each push.
- Third-party marketplaces on GitHub may use releases too; elsewhere they keep the tree.
- One more host (GitHub's asset host) sees installs. Every install already contacted
  GitHub through `raw.githubusercontent.com`.
- A version cannot be replaced in place: the tag and file names are derived from the
  version, so a fix needs a new version, as package signatures already require.
- Revisit if GitHub changes the release download address or stops redirecting to an
  HTTPS host, or if a marketplace needs packages on a host other than its own
  repository's.
