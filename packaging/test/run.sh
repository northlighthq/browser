#!/bin/sh
# Installs a package in a fresh container, starts the browser on a throwaway profile
# under Xvfb, checks that it loads pages with Chromium's setuid sandbox, uninstalls it
# and checks that nothing of it is left (ADR 0056). Never touches the host's system.
#
# Usage: packaging/test/run.sh debian|ubuntu|fedora|arch [OUT]
#   debian, ubuntu  install the .deb (debian:stable, ubuntu:24.04)
#   fedora          install the .rpm (fedora:latest)
#   arch            build the AUR package with makepkg from the local tarball, as a
#                   non-root user, and install it (archlinux:latest)
#   OUT             stage.sh's output with the packages (default target/packaging/out)
#
# The container gets CAP_SYS_ADMIN, which the setuid chrome-sandbox needs to create
# its PID and network namespaces, and a seccomp profile that forbids user namespaces
# (no-userns.json), so that Chromium cannot pick its namespace sandbox instead. It also
# gets CAP_SYS_PTRACE, without which the test, as the container's root, could not read
# the executable and namespaces of the browser's processes (they are not dumpable).
# All of this applies to the test container only; the browser's own sandbox is
# unchanged.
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
[ -f "$out/version.env" ] || { echo "error: $out/version.env is missing; run packaging/stage.sh first" >&2; exit 1; }
command -v podman >/dev/null || { echo "error: podman is needed" >&2; exit 1; }
podman run --rm --shm-size=1g --cap-add=SYS_ADMIN --cap-add=SYS_PTRACE \
  --security-opt seccomp="$repo/packaging/test/no-userns.json" \
  -v "$repo/packaging:/packaging:ro" -v "$out:/out:ro" -e DISTRO="$distro" \
  "$image" sh /packaging/test/in-container.sh
