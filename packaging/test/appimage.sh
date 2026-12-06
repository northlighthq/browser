#!/bin/sh
# Tests the self-installing AppImage and the root-owned updater in a fresh container
# (ADR 0056, ADR 0058): installs the AppImage the way the browser does (the updater it
# carries, run as root, with the AppImage on standard input; polkit is replaced by
# running that step directly as root in the container), checks the installed tree,
# starts the browser with the setuid sandbox, refuses a tampered release, a wrong
# signature, an expired manifest, a lower serial and a release that is not newer, each
# leaving the installation unchanged, installs a newer release from a local release
# host while the browser runs, and uninstalls. Never touches the host's system.
#
# Usage: packaging/test/appimage.sh debian|ubuntu|fedora|arch [OUT]
#   OUT  stage.sh's output (default target/packaging/out)
#
# Needs packaging/build.sh --test-updater (the updater built with its `test-source`
# feature, which takes the release root key and the manifest's address from a
# root-owned file; release builds lack that code) and packaging/stage.sh. The test
# releases are the staged tree with that updater, as 0.0.1 and as 0.0.2 (the same
# executables, build-info.json saying 0.0.2), packed by packaging/appimage/build.sh
# and signed with throwaway keys by `cargo run -p updater --example test_releases`.
# They are kept in target/packaging/appimage-test/; REBUILD=1 makes them again.
#
# The container gets the same capabilities and seccomp profile as packaging/test/run.sh
# (no user namespaces, so that Chromium has to use the setuid sandbox), which is also
# what makes a copy run without installing say that it must be installed.
set -eu
repo="$(cd "$(dirname "$0")/../.." && pwd)"
distro="${1:-}"
out="${2:-$repo/target/packaging/out}"
case "$distro" in
  debian) image=docker.io/library/debian:stable ;;
  ubuntu) image=docker.io/library/ubuntu:24.04 ;;
  fedora) image=docker.io/library/fedora:latest ;;
  arch) image=docker.io/library/archlinux:latest ;;
  *) echo "error: unknown distribution '$distro'; use debian, ubuntu, fedora or arch" >&2; exit 2 ;;
esac
fail() { echo "error: $*" >&2; exit 1; }
[ -f "$out/version.env" ] || fail "$out/version.env is missing; run packaging/stage.sh first"
test_updater="$repo/target/packaging/build/target-test/release/updater"
[ -x "$test_updater" ] || fail "$test_updater is missing; run packaging/build.sh --test-updater"
command -v podman >/dev/null || fail "podman is needed"
# shellcheck source=../name.env
. "$repo/packaging/name.env"

work="$repo/target/packaging/appimage-test"
if [ "${REBUILD:-0}" = 1 ] || [ ! -f "$work/fixtures/old.AppImage" ]; then
  rm -rf "$work"
  mkdir -p "$work"
  for v in 0.0.1 0.0.2; do
    mkdir -p "$work/$v"
    cp -a "$out/root" "$work/$v/root"
    opt="$work/$v/root/opt/$NAME"
    install -m 0755 "$test_updater" "$opt/updater"
    python3 - "$opt/build-info.json" "$v" <<'PY'
import json, sys
path, version = sys.argv[1:]
info = json.load(open(path))
info["base_version"] = version
info["version"] = version + "+test"
info["test_release"] = "the updater reads its release key from /etc/<name>/test-source"
json.dump(info, open(path, "w"), indent=2, sort_keys=True)
open(path, "a").write("\n")
PY
    (cd "$work/$v/root" && find . -type f ! -path "./opt/$NAME/MANIFEST.sha256" -printf '%P\n' | LC_ALL=C sort |
      xargs -d '\n' sha256sum) > "$opt/MANIFEST.sha256"
    sed "s/^VERSION=.*/VERSION=\"$v+test\"/" "$out/version.env" > "$work/$v/version.env"
    "$repo/packaging/appimage/build.sh" "$work/$v"
  done
  (cd "$repo" && cargo run --quiet -p updater --example test_releases -- \
    "$work/0.0.1/$NAME-0.0.1+test-x86_64.AppImage" "$work/0.0.2/$NAME-0.0.2+test-x86_64.AppImage" \
    "$work/fixtures")
fi
podman run --rm --shm-size=1g --cap-add=SYS_ADMIN --cap-add=SYS_PTRACE \
  --security-opt seccomp="$repo/packaging/test/no-userns.json" \
  -v "$repo/packaging:/packaging:ro" -v "$work/fixtures:/fixtures:ro" -e DISTRO="$distro" \
  "$image" sh /packaging/test/appimage-in-container.sh
