#!/usr/bin/env bash
# Assembles the Windows browser from a cross build:
#
#   cargo xwin build -p winmain --target x86_64-pc-windows-msvc --release
#   tools/windows/bundle.sh [release|debug] [output directory]
#
# The bundle is CEF's bootstrap.exe installed as browser.exe (it sets up Chromium's
# sandbox and loads browser.dll from its own directory), browser.dll and CEF's runtime
# files. See docs/adr/0004-windows-build-through-cef-bootstrap.md.
set -euo pipefail
profile="${1:-release}"
src="target/x86_64-pc-windows-msvc/$profile"
out="${2:-target/windows-bundle-$profile}"

for f in browser.dll bootstrap.exe libcef.dll; do
  [ -f "$src/$f" ] || { echo "error: $src/$f is missing; build first (see the header of $0)" >&2; exit 1; }
done
rm -rf "$out"
mkdir -p "$out"
cp "$src/bootstrap.exe" "$out/browser.exe"
cp "$src/browser.dll" "$out/"
# CEF's runtime files, which the cef-dll-sys build script copies next to the build.
cp "$src"/*.pak "$src"/icudtl.dat "$src"/v8_context_snapshot.bin "$out/"
for f in "$src"/*.dll "$src"/*.json; do
  case "$(basename "$f")" in browser.dll | archive.json) ;; *) cp "$f" "$out/" ;; esac
done
cp -r "$src/locales" "$out/"
echo "$out"
