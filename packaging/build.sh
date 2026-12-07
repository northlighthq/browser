#!/bin/sh
# Release build of the executables that packages ship, inside a container with an old
# glibc (ADR 0056).
#
# An executable linked on a recent distribution asks for the newest glibc symbol
# versions it was linked against (for example `sinh@GLIBC_2.44` in plugin-host-js when
# built on Arch in 2026-12) and does not start on older distributions. Building on
# Debian 12 (glibc 2.36) gives executables that run on Debian 12 and later, Ubuntu
# 24.04 and later, current Fedora and Arch. stage.sh refuses executables that need a
# newer glibc than GLIBC_FLOOR.
#
# Usage: CEF_PATH=~/.cache/cef [NYZURI_CHANNEL=<channel>] packaging/build.sh [--test-updater]
#   CEF_PATH        the stock CEF distribution cache the cef crate builds against
#                   (mounted read-only; the patched libcef replaces its runtime files in
#                   stage.sh)
#   NYZURI_CHANNEL  the release channel the browser and the updater follow (ADR 0077):
#                   stable (default), beta or nightly; the build fails on any other
#   --test-updater  also builds the updater with its `test-source` feature, which takes
#                   the release root key and manifest address from a root-owned file,
#                   into target/packaging/build/target-test/release/updater; only the
#                   container tests use it (packaging/test/appimage.sh), and stage.sh
#                   refuses to stage it
# Output: target/packaging/build/target/release/{browser,plugin-host,plugin-host-js,
# sealer,updater} and target/packaging/build/build-env with the image and compiler used.
# The UI page must be built first (npm --prefix crates/app/ui run build); the build
# script refuses a stale one.
set -eu

repo="$(cd "$(dirname "$0")/.." && pwd)"
# rust:1.99.1-slim-bookworm, by digest so that every build uses the same image.
IMAGE="docker.io/library/rust@sha256:392f221964669402bf4ae133d2a46c3ae270f64734133f4b2703d40019235c1a"
toolchain="$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$repo/rust-toolchain.toml")"
[ -n "$toolchain" ] || { echo "error: no channel in $repo/rust-toolchain.toml" >&2; exit 1; }
cef_cache="${CEF_PATH:-}"
if [ -z "$cef_cache" ] || [ ! -d "$cef_cache" ]; then
  echo "error: set CEF_PATH to the directory holding the CEF distribution (e.g. ~/.cache/cef)" >&2
  exit 1
fi
command -v podman >/dev/null || { echo "error: podman is needed to build in a container" >&2; exit 1; }
test_updater=0
case "${1:-}" in
  "") ;;
  --test-updater) test_updater=1 ;;
  *) echo "error: unknown argument '$1'; see the header of $0" >&2; exit 2 ;;
esac

out="$repo/target/packaging/build"
mkdir -p "$out"
# The sources are mounted read-only; cargo writes only below /out. RUSTUP_TOOLCHAIN
# selects the image's toolchain without installing rust-toolchain.toml's components.
# BROWSER_COMMIT is the commit the diagnostics report names: git cannot always read
# the mounted sources (a worktree's .git names a directory outside them).
podman run --rm \
  -v "$repo:/src:ro" -v "$out:/out" -v "$cef_cache:/cef:ro" \
  -e CEF_PATH=/cef -e CARGO_HOME=/out/cargo-home -e CARGO_TARGET_DIR=/out/target \
  -e RUSTUP_TOOLCHAIN="$toolchain" -e IMAGE="$IMAGE" -e TEST_UPDATER="$test_updater" \
  -e BROWSER_COMMIT="$(git -C "$repo" rev-parse HEAD)" \
  -e NYZURI_CHANNEL="${NYZURI_CHANNEL:-stable}" \
  -w /src "$IMAGE" sh -euc '
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends cmake ninja-build g++ make pkg-config libtss2-dev >/dev/null
    cargo build --release --locked -p app -p host -p sealer -p updater
    if [ "$TEST_UPDATER" = 1 ]; then
      # A target directory of its own, so that the release updater above is never
      # replaced by the test build.
      CARGO_TARGET_DIR=/out/target-test cargo build --release --locked -p updater --features test-source
    fi
    {
      echo "image=$IMAGE"
      echo "channel=$NYZURI_CHANNEL"
      echo "rustc=$(rustc -V)"
      echo "glibc=$(ldd --version | head -n1)"
    } > /out/build-env
  '
echo "built into $out/target/release"
