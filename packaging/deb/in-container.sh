#!/bin/sh
# Runs inside ubuntu:24.04 (packaging/deb/build.sh): /packaging is packaging/ of the
# repository, /out stage.sh's output.
set -eu
. /out/version.env
. /packaging/name.env
export SOURCE_DATE_EPOCH DEBIAN_FRONTEND=noninteractive

apt-get update -qq
apt-get install -y -qq --no-install-recommends dpkg-dev apt-file >/dev/null
apt-file update >/dev/null

pkg=/build/pkg
rm -rf /build
mkdir -p /build
# Modes as stage.sh fixed them; no ownership or extended attributes are carried over
# (dpkg-deb records root:root).
cp -R --preserve=mode,timestamps /out/root "$pkg"
chmod 4755 "$pkg/opt/$NAME/chrome-sandbox"

# The libraries the executables need that the tree does not carry itself, mapped to the
# packages that hold them, installed so that dpkg-shlibdeps can read their symbol
# versions and shlibs files.
elfs=$(find "$pkg/opt/$NAME" -maxdepth 1 -type f \( -name '*.so*' -o -perm -u+x \) \
  -exec sh -c 'head -c4 "$1" | grep -q ELF && echo "$1"' _ {} \;)
private=$(cd "$pkg/opt/$NAME" && ls ./*.so* | sed 's|^\./||')
sonames=$(for f in $elfs; do
  objdump -p "$f" | sed -n 's/^ *NEEDED *//p'
done | sort -u)
packages=""
for so in $sonames; do
  case " $(echo $private) " in *" $so "*) continue ;; esac
  case "$so" in ld-linux-x86-64.so.2) continue ;; esac
  p=$(apt-file search -x "^/(usr/)?lib/x86_64-linux-gnu/$so\$" | cut -d: -f1 | grep -v -- '-dev$' | sort -u | head -n1)
  [ -n "$p" ] || { echo "error: no Debian package holds $so" >&2; exit 1; }
  packages="$packages $p"
done
packages=$(echo $packages | tr ' ' '\n' | sort -u | tr '\n' ' ')
echo "libraries come from: $packages"
apt-get install -y -qq --no-install-recommends $packages >/dev/null

# dpkg-shlibdeps reads the package name from debian/control; the private libraries in
# the tree (-S) produce no dependency.
mkdir -p /build/src/debian "$pkg/DEBIAN"
printf 'Source: %s\n\nPackage: %s\nArchitecture: amd64\n' "$NAME" "$NAME" > /build/src/debian/control
depends=$(cd /build/src && dpkg-shlibdeps -O -S"$pkg" -l"$pkg/opt/$NAME" $elfs 2>/build/shlibdeps.log |
  sed -n 's/^shlibs:Depends=//p') || { cat /build/shlibdeps.log >&2; exit 1; }
[ -n "$depends" ] || { cat /build/shlibdeps.log >&2; echo "error: dpkg-shlibdeps found no dependencies" >&2; exit 1; }
# Expected: the executables are analysed in the staged tree rather than an installed
# package, and libcef.so carries no version in its name.
grep -v -e 'should already be installed' -e "can't extract name and version from library name 'libcef.so'" \
  /build/shlibdeps.log >&2 || true

installed_size=$(du -sk --apparent-size --exclude=DEBIAN "$pkg" | cut -f1)
# Recommends: libraries Chromium and the vault load with dlopen when present (security
# keys, PulseAudio/PipeWire audio, hardware OpenGL) and a font for pages that name none.
cat > "$pkg/DEBIAN/control" <<EOF
Package: $NAME
Version: $DEB_VERSION
Architecture: amd64
Maintainer: $MAINTAINER
Installed-Size: $installed_size
Depends: $depends
Conflicts: $REPLACES
Replaces: $REPLACES
Provides: $REPLACES
Recommends: libfido2-1, libpulse0, libegl1, libgl1, fonts-liberation
Section: web
Priority: optional
Homepage: $HOMEPAGE
Description: $SUMMARY
 $DISPLAY_NAME is a Chromium-based web browser for Linux. Its goals are low
 resident memory with many open tabs and resistance to automated infostealers.
 This package is a development snapshot.
EOF
# No maintainer scripts: the desktop database, icon cache and AppStream cache are
# refreshed by the triggers of desktop-file-utils, the icon theme and appstream.
deb="/out/${NAME}_${DEB_VERSION}_amd64.deb"
dpkg-deb --root-owner-group -Zxz --build "$pkg" "$deb" >/dev/null
dpkg-deb --info "$deb"
echo "built $deb"
