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
# Usage: CEF_PATH=~/.cache/cef packaging/build.sh
#   CEF_PATH   the stock CEF distribution cache the cef crate builds against (mounted
#              read-only; the patched libcef replaces its runtime files in stage.sh)
# Output: target/packaging/build/target/release/{browser,plugin-host,plugin-host-js,sealer}
# and target/packaging/build/build-env with the image and compiler used.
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

out="$repo/target/packaging/build"
mkdir -p "$out"
# The sources are mounted read-only; cargo writes only below /out. RUSTUP_TOOLCHAIN
# selects the image's toolchain without installing rust-toolchain.toml's components.
podman run --rm \
  -v "$repo:/src:ro" -v "$out:/out" -v "$cef_cache:/cef:ro" \
  -e CEF_PATH=/cef -e CARGO_HOME=/out/cargo-home -e CARGO_TARGET_DIR=/out/target \
  -e RUSTUP_TOOLCHAIN="$toolchain" -e IMAGE="$IMAGE" \
  -w /src "$IMAGE" sh -euc '
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends cmake ninja-build g++ make pkg-config libtss2-dev >/dev/null
    cargo build --release --locked -p app -p host -p sealer
    {
      echo "image=$IMAGE"
      echo "rustc=$(rustc -V)"
      echo "glibc=$(ldd --version | head -n1)"
    } > /out/build-env
  '
echo "built into $out/target/release"
