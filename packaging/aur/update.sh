#!/bin/sh
# Points the AUR package at a staged release: rewrites _release, _version, pkgver,
# depends and sha256sums in nyzuri-browser-bin/PKGBUILD and regenerates its .SRCINFO,
# in an archlinux container. Usage: packaging/aur/update.sh [OUT]
#   OUT  stage.sh's output directory (default target/packaging/out)
# depends lists the Arch packages holding every library the tree's executables need
# (pacman -F) that the tree does not carry itself.
set -eu
repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="${1:-$repo/target/packaging/out}"
[ -f "$out/version.env" ] || { echo "error: $out/version.env is missing; run packaging/stage.sh first" >&2; exit 1; }
command -v podman >/dev/null || { echo "error: podman is needed" >&2; exit 1; }
podman run --rm -v "$repo/packaging:/packaging" -v "$out:/out:ro" docker.io/library/archlinux:latest sh -euc '
  . /out/version.env
  pkgbuild=/packaging/aur/nyzuri-browser-bin/PKGBUILD
  pacman -Syu --noconfirm -q binutils >/dev/null
  pacman -Fy >/dev/null
  dir="/out/root/opt/$NAME"
  private=$(cd "$dir" && ls ./*.so* | sed "s|^\./||" | tr "\n" " ")
  sonames=$(find "$dir" -maxdepth 1 -type f -exec sh -c "head -c4 \"\$1\" | grep -q ELF && objdump -p \"\$1\"" _ {} \; |
    sed -n "s/^ *NEEDED *//p" | sort -u)
  depends=""
  for so in $sonames; do
    case " $private ld-linux-x86-64.so.2 " in *" $so "*) continue ;; esac
    p=$(pacman -Fq "usr/lib/$so" | head -n1 | cut -d/ -f2)
    [ -n "$p" ] || { echo "error: no Arch package holds $so" >&2; exit 1; }
    depends="$depends $p"
  done
  depends=$(for p in $depends; do echo "$p"; done | sort -u | sed "s/.*/'"'"'&'"'"'/" | tr "\n" " " | sed "s/ $//")
  sha=$(sha256sum "/out/$TARBALL" | cut -d" " -f1)
  sed -i -e "s|^_release=.*|_release=$BASE_VERSION|" -e "s|^_version=.*|_version=$VERSION|" -e "s|^pkgver=.*|pkgver=$ARCH_PKGVER|" \
    -e "s|^pkgrel=.*|pkgrel=1|" -e "s|^depends=.*|depends=($depends)|" \
    -e "s|^sha256sums=.*|sha256sums=('"'"'$sha'"'"')|" "$pkgbuild"
  # makepkg refuses to run as root.
  useradd -m builder
  cp "$pkgbuild" /home/builder/
  su builder -c "cd /home/builder && makepkg --printsrcinfo" > /packaging/aur/nyzuri-browser-bin/.SRCINFO
  echo "depends: $depends"
'
echo "updated $repo/packaging/aur/nyzuri-browser-bin/PKGBUILD and .SRCINFO"
