#!/bin/sh
# Builds the .deb from the staged tree with Debian's own tools, in a debian:stable
# container (ADR 0056). Usage: packaging/deb/build.sh [OUT]
#   OUT  stage.sh's output directory (default target/packaging/out); the package is
#        written there as $NAME_$DEB_VERSION_amd64.deb
set -eu
repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="${1:-$repo/target/packaging/out}"
[ -f "$out/version.env" ] || { echo "error: $out/version.env is missing; run packaging/stage.sh first" >&2; exit 1; }
command -v podman >/dev/null || { echo "error: podman is needed to build the package" >&2; exit 1; }
podman run --rm -v "$repo/packaging:/packaging:ro" -v "$out:/out" docker.io/library/debian:stable \
  sh /packaging/deb/in-container.sh
