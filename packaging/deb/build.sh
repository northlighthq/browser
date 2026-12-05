#!/bin/sh
# Builds the .deb from the staged tree with Debian's own tools, in an ubuntu:24.04
# container (ADR 0056). Usage: packaging/deb/build.sh [OUT]
#   OUT  stage.sh's output directory (default target/packaging/out); the package is
#        written there as $NAME_$DEB_VERSION_amd64.deb
set -eu
repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="${1:-$repo/target/packaging/out}"
[ -f "$out/version.env" ] || { echo "error: $out/version.env is missing; run packaging/stage.sh first" >&2; exit 1; }
command -v podman >/dev/null || { echo "error: podman is needed to build the package" >&2; exit 1; }
# dpkg-shlibdeps takes the minimum versions from the build system's libraries, so the
# package is built on the oldest system it supports: built on Debian 13 it asked for
# libxcomposite1 (>= 1:0.4.6), which Ubuntu 24.04 (0.4.5) cannot satisfy. Ubuntu 24.04
# and Debian 13 share the library package names (both have the t64 transition).
podman run --rm -v "$repo/packaging:/packaging:ro" -v "$out:/out" docker.io/library/ubuntu:24.04 \
  sh /packaging/deb/in-container.sh
