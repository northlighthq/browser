#!/bin/sh
# Builds the .rpm from the staged tree with rpmbuild, in a fedora:latest container
# (ADR 0056). Usage: packaging/rpm/build.sh [OUT]
#   OUT  stage.sh's output directory (default target/packaging/out); the package is
#        written there. rpm's own dependency generator derives the requirements from
#        the executables' NEEDED entries and symbol versions.
set -eu
repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="${1:-$repo/target/packaging/out}"
[ -f "$out/version.env" ] || { echo "error: $out/version.env is missing; run packaging/stage.sh first" >&2; exit 1; }
command -v podman >/dev/null || { echo "error: podman is needed to build the package" >&2; exit 1; }
podman run --rm -v "$repo/packaging:/packaging:ro" -v "$out:/out" docker.io/library/fedora:latest sh -euc '
  . /out/version.env
  . /packaging/name.env
  export SOURCE_DATE_EPOCH
  dnf install -y -q rpm-build >/dev/null 2>&1
  # The tree'"'"'s paths for the files section: directories of the package itself, every
  # file and symlink, chrome-sandbox setuid root.
  cd /out/root
  {
    echo "%defattr(-,root,root,-)"
    echo "%dir /opt/$NAME"
    find "opt/$NAME" -mindepth 1 -type d -printf "%%dir /%p\n"
    find . \( -type f -o -type l \) -printf "/%P\n" | LC_ALL=C sort |
      sed "s|^/opt/$NAME/chrome-sandbox\$|%attr(4755,root,root) &|"
  } > /tmp/files.list
  rpmbuild -bb --quiet /packaging/rpm/browser.spec \
    --define "_topdir /tmp/rpm" --define "pkg_name $NAME" --define "pkg_version $RPM_VERSION" \
    --define "pkg_tree /out/root" --define "pkg_files /tmp/files.list" \
    --define "pkg_summary $SUMMARY" --define "pkg_homepage $HOMEPAGE" --define "pkg_displayname $DISPLAY_NAME" --define "pkg_replaces $REPLACES"
  rpm=$(find /tmp/rpm/RPMS -name "*.rpm")
  cp "$rpm" /out/
  echo "--- requires"; rpm -qp --requires "$rpm"
  echo "--- recommends"; rpm -qp --recommends "$rpm"
  echo "--- provides"; rpm -qp --provides "$rpm"
  echo "built /out/$(basename "$rpm")"
'
