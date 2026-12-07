#!/bin/sh
# Builds the AppImage of a staged release (ADR 0056, ADR 0058): the install tree under
# opt/ and usr/share/ of an AppDir, exactly as packaging/stage.sh staged it (minus the
# /usr/bin symlink, which the installer makes), with AppRun, the desktop file and the
# icon at the top, packed by appimagetool behind the AppImage type 2 runtime.
#
# Usage: packaging/appimage/build.sh [OUT]
#   OUT  stage.sh's output (default target/packaging/out); the AppImage is written
#        there as $NAME-$VERSION-x86_64.AppImage
#
# The result carries no release manifest yet: `maintainer release add` lists it (its size
# and SHA-256) in the release manifest, and `maintainer release embed` appends the signed
# manifest, which the root-owned installer checks before it reads anything else.
#
# Tools: appimagetool 1.9.1 and the type 2 runtime of 2025-11-08, from the AppImage
# project's GitHub releases (MIT), each pinned by SHA-256 and downloaded into a
# directory of their own under target/packaging/appimage-tools/. They run only inside
# a container (debian:bookworm-slim, by digest), never on the host, and appimagetool
# gets the runtime as a file instead of downloading one itself. The image is compressed
# with gzip, the one compression the installer's squashfs reader accepts, without
# extended attributes and owned by root.
set -eu
repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="${1:-$repo/target/packaging/out}"
fail() { echo "error: $*" >&2; exit 1; }

APPIMAGETOOL_URL="https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage"
APPIMAGETOOL_SHA256="ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0"
RUNTIME_URL="https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64"
RUNTIME_SHA256="2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"
# debian:bookworm-slim
IMAGE="docker.io/library/debian@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e"

[ -f "$out/version.env" ] || fail "$out/version.env is missing; run packaging/stage.sh first"
[ -d "$out/root/opt" ] || fail "$out/root is missing; run packaging/stage.sh first"
command -v podman >/dev/null || fail "podman is needed to build the AppImage in a container"
command -v curl >/dev/null || fail "curl is needed to download appimagetool"
# shellcheck source=../name.env
. "$repo/packaging/name.env"
# shellcheck disable=SC1091
. "$out/version.env"

tools="$repo/target/packaging/appimage-tools"
mkdir -p "$tools"
# Downloads $1 into $tools/$3 unless a file with SHA-256 $2 is there already. The
# download goes to a new empty directory and is moved into place only once its hash
# matches.
fetch() {
  if [ -f "$tools/$3" ] && echo "$2  $tools/$3" | sha256sum -c --quiet >/dev/null 2>&1; then
    return 0
  fi
  dl="$(mktemp -d "$tools/download.XXXXXX")"
  curl -fsSL --proto '=https' --tlsv1.2 -o "$dl/file" "$1" || { rm -rf "$dl"; fail "cannot download $1"; }
  if ! echo "$2  $dl/file" | sha256sum -c --quiet >/dev/null 2>&1; then
    rm -rf "$dl"
    fail "$1 does not have the pinned SHA-256 $2"
  fi
  mv "$dl/file" "$tools/$3"
  rmdir "$dl"
}
fetch "$APPIMAGETOOL_URL" "$APPIMAGETOOL_SHA256" appimagetool
fetch "$RUNTIME_URL" "$RUNTIME_SHA256" runtime-x86_64
chmod 0755 "$tools/appimagetool"

appimage="$NAME-$VERSION-x86_64.AppImage"
rm -f "$out/$appimage"
sed "s|@NAME@|$NAME|g" "$repo/packaging/appimage/AppRun.in" > "$tools/AppRun"
# The tree is copied into the AppDir inside the container; appimagetool runs from its
# own extraction there (no FUSE in containers). appimagetool's bundled mksquashfs
# compresses with zstd only, so it is replaced by Debian's (squashfs-tools), which
# writes the gzip the installer reads; appimagetool also needs file(1). Both come from
# Debian's signed archive; nothing else is downloaded in the container.
podman run --rm \
  -v "$out:/out" -v "$tools:/tools:ro" -e NAME="$NAME" -e APP_ID="$APP_ID" -e APPIMAGE_NAME="$appimage" \
  -e SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" -w /tmp "$IMAGE" sh -euc '
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends file squashfs-tools >/dev/null
    app=/tmp/AppDir
    mkdir -p "$app/usr"
    cp -a /out/root/opt "$app/"
    cp -a /out/root/usr/share "$app/usr/"
    install -m 0755 /tools/AppRun "$app/AppRun"
    install -m 0644 "$app/usr/share/applications/$APP_ID.desktop" "$app/$APP_ID.desktop"
    install -m 0644 "$app/usr/share/icons/hicolor/256x256/apps/$APP_ID.png" "$app/$APP_ID.png"
    # A file, not the link appimagetool would make: the installer refuses links.
    install -m 0644 "$app/$APP_ID.png" "$app/.DirIcon"
    cp /tools/appimagetool /tmp/appimagetool
    (cd /tmp && ./appimagetool --appimage-extract >/dev/null)
    ln -sf /usr/bin/mksquashfs /tmp/squashfs-root/usr/bin/mksquashfs
    ARCH=x86_64 /tmp/squashfs-root/AppRun --no-appstream \
      --runtime-file /tools/runtime-x86_64 --comp gzip \
      --mksquashfs-opt -no-xattrs --mksquashfs-opt -all-root \
      "$app" "/out/$APPIMAGE_NAME"
  '
[ -f "$out/$appimage" ] || fail "appimagetool wrote no $out/$appimage"
echo "appimage $out/$appimage ($(du -h "$out/$appimage" | cut -f1))"
