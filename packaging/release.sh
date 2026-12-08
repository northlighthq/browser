#!/usr/bin/env bash
# Prepares a release from the staged and built packages (ADR 0056, ADR 0058, ADR 0068)
# without publishing anything: it signs the release manifest and writes, under
# target/packaging/release/<version>/, the GitHub release's files and the manifest
# site's files, then prints the commands that publish them.
#
# Usage: packaging/release.sh --root-key FILE --release-key FILE --manifest-dir DIR
#                             --minimum VERSION [--channel NAME] [--notes URL]
#                             [--date YYYY-MM-DD]
#                             [--delegation-days N] [--days N] [--out DIR]
#                             [--root-passphrase-file FILE] [--release-passphrase-file FILE]
#   --root-key FILE      the offline release root key (devkit key new): its public half
#                        is read on every run, to check the build and the delegation;
#                        it is unsealed only when a new delegation is signed
#   --release-key FILE   the online release key, which signs the manifest
#   --manifest-dir DIR   the maintainers' manifest directory, kept between releases:
#                        delegation.json, releases.json and releases.json.sig as the
#                        last release left them (empty or missing for the first one).
#                        It is copied, never changed: the script prints the command
#                        that brings the new files back once the release is published.
#   --minimum VERSION    copies older than this are told they must update
#   --channel NAME       the release channel (ADR 0077): stable (default), beta or
#                        nightly. The staged browser and updater must have been built
#                        for it (NYZURI_CHANNEL when stage.sh ran), and --manifest-dir
#                        must be that channel's: each channel has a manifest of its own
#   --notes URL          release notes (default: the GitHub release's page)
#   --date YYYY-MM-DD    the release's day (default: today, UTC)
#   --delegation-days N  lifetime of a new delegation (default 365, at most 400)
#   --days N             lifetime of the signed manifest (default 7, at most 14)
#   --out DIR            stage.sh's output (default target/packaging/out)
#   --*-passphrase-file  the key's passphrase from a file (maintainer's
#                        --passphrase-file); without one, maintainer asks on the terminal
#
# Needs: stage.sh, deb/build.sh, rpm/build.sh and appimage/build.sh run on a clean
# commit whose browser and updater have the release root key and the manifest's
# address compiled in, and `devkit` (uqlock/devkit) on PATH or named by DEVKIT, which
# shows the keys' public halves. Key files are never read from inside the repository.
# Set MAINTAINER_BIN to a built maintainer to skip `cargo run` (MAINTAINER is the
# packages' maintainer, from name.env).
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=packaging/name.env
. "$repo/packaging/name.env"
fail() { echo "error: $*" >&2; exit 1; }

GITHUB_REPO="uqlock/browser"
ARCH="x86_64"

root_key="" release_key="" manifest_dir="" minimum="" notes="" date="" channel="stable"
delegation_days=365 days=7 out="$repo/target/packaging/out"
root_pass=() release_pass=()
while [ $# -gt 0 ]; do
  case "$1" in
    --root-key) root_key="${2:?}"; shift 2 ;;
    --release-key) release_key="${2:?}"; shift 2 ;;
    --manifest-dir) manifest_dir="${2:?}"; shift 2 ;;
    --minimum) minimum="${2:?}"; shift 2 ;;
    --channel) channel="${2:?}"; shift 2 ;;
    --notes) notes="${2:?}"; shift 2 ;;
    --date) date="${2:?}"; shift 2 ;;
    --delegation-days) delegation_days="${2:?}"; shift 2 ;;
    --days) days="${2:?}"; shift 2 ;;
    --out) out="${2:?}"; shift 2 ;;
    --root-passphrase-file) root_pass=(--passphrase-file "${2:?}"); shift 2 ;;
    --release-passphrase-file) release_pass=(--passphrase-file "${2:?}"); shift 2 ;;
    *) fail "unknown argument $1 (see the usage at the top of $0)" ;;
  esac
done
[ -n "$root_key" ] || fail "--root-key FILE is required"
[ -n "$release_key" ] || fail "--release-key FILE is required"
[ -n "$manifest_dir" ] || fail "--manifest-dir DIR is required"
[ -n "$minimum" ] || fail "--minimum VERSION is required"
[ -n "$date" ] || date="$(date -u +%Y-%m-%d)"
case "$channel" in
  stable|beta|nightly) ;;
  *) fail "--channel must be one of stable, beta, nightly" ;;
esac
# Where the browser and the updater of this channel fetch the manifest; the site's path
# below it.
SITE_PATH="$channel/$ARCH"
MANIFEST_URL="https://updates.uqlock.com/$SITE_PATH/manifest.json"

absolute() { (cd "$(dirname "$1")" && echo "$(pwd -P)/$(basename "$1")"); }
for key in "$root_key" "$release_key"; do
  [ -f "$key" ] || fail "$key is not a file"
  case "$(absolute "$key")" in
    "$(cd "$repo" && pwd -P)"/*) fail "$key is inside the repository; keep key files outside it" ;;
  esac
done
root_key="$(absolute "$root_key")"
release_key="$(absolute "$release_key")"
mkdir -p "$manifest_dir"
manifest_dir="$(cd "$manifest_dir" && pwd -P)"
case "$manifest_dir" in
  "$(cd "$repo" && pwd -P)"/*) fail "--manifest-dir is inside the repository (cargo clean or git clean would lose it)" ;;
esac

if [ -n "${MAINTAINER_BIN:-}" ]; then
  maintainer() { "$MAINTAINER_BIN" "$@"; }
else
  maintainer() { cargo run -q --manifest-path "$repo/Cargo.toml" -p maintainer -- "$@"; }
fi
devkit="${DEVKIT:-devkit}"
command -v "$devkit" >/dev/null || fail "$devkit not found: install devkit (uqlock/devkit) or set DEVKIT to a built one"
public_hex() { "$devkit" key show "$1" | sed -n 's/^public key: *//p'; }

# ------------------------------------------------------------------ what was built
[ -f "$out/version.env" ] || fail "$out/version.env is missing; run packaging/stage.sh first"
# shellcheck disable=SC1091
. "$out/version.env"
[ -n "${BASE_VERSION:-}" ] || fail "$out/version.env has no BASE_VERSION; stage again with this stage.sh"
case "$VERSION" in *.dirty) fail "the staged tree is from a dirty working tree ($VERSION)" ;; esac
version="$BASE_VERSION"
tree="$out/root/opt/$NAME"
commit="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["commit"])' "$tree/build-info.json")"

one() {
  # The one file matching the pattern given, or a failure naming what is missing.
  local found=()
  for f in "$@"; do [ -f "$f" ] && found+=("$f"); done
  [ ${#found[@]} -eq 1 ] || fail "expected one file matching $*, found ${#found[@]}; build the packages first"
  echo "${found[0]}"
}
tarball="$(one "$out/$TARBALL")"
deb="$(one "$out/${NAME}_${DEB_VERSION}_amd64.deb")"
rpm="$(one "$out/$NAME-$RPM_VERSION"-*.rpm)"
appimage="$(one "$out/$NAME-$VERSION-$ARCH.AppImage")"

# The release root key and the manifest's address must be compiled into what ships:
# a build without them installs and checks nothing, and a build for another channel
# has another channel's address.
root_hex="$(public_hex "$root_key")"
[ ${#root_hex} -eq 64 ] || fail "cannot read the public key of $root_key"
for exe in "$tree/$NAME" "$tree/updater"; do
  grep -qaF "$root_hex" "$exe" || fail "$exe does not have the release root key $root_hex compiled in"
  grep -qaF "$MANIFEST_URL" "$exe" || fail "$exe does not have the manifest address $MANIFEST_URL compiled in"
done

# ------------------------------------------------------------------ output
release="$repo/target/packaging/release/$version"
[ ! -e "$release" ] || fail "$release exists; remove it to prepare $version again"
github="$release/github"
site="$release/site"
work="$release/work"
mkdir -p "$github" "$site/$SITE_PATH" "$work/manifest" "$work/plain"

# GitHub renames assets whose names hold special characters (the staged names carry
# "+git..." and "~"), and the updater fetches the name the manifest lists, so every
# file gets one plain name. Package managers read the version from the package itself.
base="$NAME-$version-$ARCH"
cp "$tarball" "$github/$base.tar.zst"
cp "$deb" "$github/$base.deb"
cp "$rpm" "$github/$base.rpm"
cp "$appimage" "$work/plain/$base.AppImage"

for f in delegation.json releases.json releases.json.sig; do
  [ ! -f "$manifest_dir/$f" ] || cp "$manifest_dir/$f" "$work/manifest/$f"
done

# ------------------------------------------------------------------ delegation
release_hex="$(public_hex "$release_key")"
need_delegation=yes
if [ -f "$work/manifest/delegation.json" ]; then
  read -r d_root d_key d_expires < <(python3 - "$work/manifest/delegation.json" <<'EOF'
import json, sys, datetime
d = json.load(open(sys.argv[1]))
expires = datetime.datetime.strptime(d["delegation"]["expires"], "%Y-%m-%dT%H:%M:%SZ")
print(d["root"], d["delegation"]["key"], int(expires.replace(tzinfo=datetime.timezone.utc).timestamp()))
EOF
  )
  [ "$d_root" = "$root_hex" ] || fail "$manifest_dir/delegation.json was signed by another root key ($d_root)"
  # Reused while it delegates to this release key for at least 30 more days.
  if [ "$d_key" = "$release_hex" ] && [ "$d_expires" -gt $(($(date +%s) + 30 * 86400)) ]; then
    need_delegation=no
    echo "reusing the delegation in $manifest_dir (until $(date -u -d "@$d_expires" +%Y-%m-%d))"
  fi
fi
if [ "$need_delegation" = yes ]; then
  echo "delegating to the release key $release_hex for $delegation_days days (root key's passphrase)"
  maintainer release delegate "$work/manifest" --root "$root_key" --to "$release_key" --days "$delegation_days" \
    ${root_pass[@]+"${root_pass[@]}"}
fi

# ------------------------------------------------------------------ manifest
[ -n "$notes" ] || notes="https://github.com/$GITHUB_REPO/releases/tag/v$version"
echo "adding $version to the manifest (release key's passphrase)"
maintainer release add "$work/manifest" "$github/$base.tar.zst" "$github/$base.deb" \
  "$github/$base.rpm" "$work/plain/$base.AppImage" --version "$version" --date "$date" \
  --notes "$notes" --minimum "$minimum" --key "$release_key" --channel "$channel" --arch "$ARCH" \
  --days "$days" \
  ${release_pass[@]+"${release_pass[@]}"}
maintainer release embed "$work/manifest" "$work/plain/$base.AppImage" --out "$github/$base.AppImage"
cp "$work/manifest/releases.json" "$site/$SITE_PATH/manifest.json"
cp "$work/manifest/releases.json.sig" "$site/$SITE_PATH/manifest.json.sig"
(cd "$github" && sha256sum -- * > SHA256SUMS)

cat <<EOF

Prepared $NAME $version ($channel channel) from commit $commit in $release:
  github/   the release's files: $(cd "$github" && echo *)
  site/     $SITE_PATH/manifest.json and manifest.json.sig for $MANIFEST_URL
  work/manifest/  the manifest directory after this release
Nothing was published. To publish, in this order:

1. The files, before any manifest names them:
   git -C "$repo" tag -a "v$version" "$commit" -m "$DISPLAY_NAME $version"
   git -C "$repo" push origin "v$version"
   gh release create "v$version" --repo "$GITHUB_REPO" --verify-tag --prerelease \\
     --title "$DISPLAY_NAME $version" --notes-file <release notes file> \\
     "$github"/*

2. The manifest, in a checkout of the updates site:
   mkdir -p <updates checkout>/$SITE_PATH
   cp "$site/$SITE_PATH/manifest.json" "$site/$SITE_PATH/manifest.json.sig" <updates checkout>/$SITE_PATH/
   git -C <updates checkout> add $SITE_PATH/manifest.json $SITE_PATH/manifest.json.sig
   git -C <updates checkout> commit -m "release $version"
   git -C <updates checkout> push

3. Once both are live, keep the manifest directory for the next release and for
   re-signing (maintainer release sign, before the manifest expires in $days days):
   cp "$work/manifest/delegation.json" "$work/manifest/releases.json" "$work/manifest/releases.json.sig" "$manifest_dir/"

Check: curl -sSI $MANIFEST_URL answers 200 without a redirect, and
curl -sSL -o /dev/null -w '%{http_code} %{url_effective}\\n' \\
  https://github.com/$GITHUB_REPO/releases/download/v$version/$base.AppImage
ends at 200 on GitHub's asset host.
EOF
