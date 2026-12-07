#!/usr/bin/env bash
# Stages the install tree every Linux package is built from (ADR 0056), and the
# release tarball of that tree.
#
# Usage: packaging/stage.sh --libcef DIR --cef-dist DIR [--build DIR] [--out DIR]
#   --libcef DIR    the patched libcef package (ci/libcef/build.sh): libcef.so and its
#                   runtime files with manifest.json
#   --cef-dist DIR  the stock CEF distribution of the same CEF commit, as the cef crate
#                   downloads it ($CEF_PATH/<version>): its CREDITS.html and LICENSE.txt
#                   are shipped, since the patched package carries no notices
#   --build DIR     output of packaging/build.sh (default target/packaging/build)
#   --out DIR       where the tree and tarball go (default target/packaging/out)
#
# Output: $out/root/ (the tree, owned by the user running this; packages make it
# root-owned and chrome-sandbox setuid), $out/$NAME-$VERSION-x86_64.tar.zst and
# $out/version.env (the version in each package format's syntax).
#
# Refuses: a dirty working tree (ALLOW_DIRTY=1 stages it with a ".dirty" version), a
# libcef package whose manifest does not match patches/cef/ or its own libcef.so, a CEF
# distribution of another commit, an executable without RUNPATH $ORIGIN or with libc
# before libcef, any executable needing a glibc newer than GLIBC_FLOOR, and a desktop or
# AppStream file that does not validate.
set -euo pipefail
umask 022

# Debian 12's glibc, which packaging/build.sh builds against.
GLIBC_FLOOR=2.36
repo="$(cd "$(dirname "$0")/.." && pwd)"
build="$repo/target/packaging/build"
out="$repo/target/packaging/out"
libcef=""
cef_dist=""

fail() { echo "error: $*" >&2; exit 1; }
while [ $# -gt 0 ]; do
  case "$1" in
    --libcef) libcef="${2:?}"; shift 2 ;;
    --cef-dist) cef_dist="${2:?}"; shift 2 ;;
    --build) build="${2:?}"; shift 2 ;;
    --out) out="${2:?}"; shift 2 ;;
    *) fail "unknown argument '$1'; see the header of $0" ;;
  esac
done
[ -n "$libcef" ] || fail "--libcef DIR is required (the patched libcef package)"
[ -n "$cef_dist" ] || fail "--cef-dist DIR is required (the stock CEF distribution, \$CEF_PATH/<version>)"
for tool in python3 readelf objdump nm sha256sum zstd tar desktop-file-validate appstreamcli; do
  command -v "$tool" >/dev/null || fail "$tool is needed to stage the tree"
done

# shellcheck source=name.env
. "$repo/packaging/name.env"
compiled_name="$(sed -n 's/^pub const APP_DIR_NAME: &str = "\(.*\)";$/\1/p' "$repo/crates/app/src/system/profile.rs")"
[ "$compiled_name" = "$NAME" ] ||
  fail "packaging/name.env says NAME=$NAME but the browser's APP_DIR_NAME is '$compiled_name'; change both"
# The root-owned updater (crates/updater) and the browser's install card compile the
# names in too: the install directory, the polkit policy, the AppStream file's name.
compiled() { sed -n "s/^pub const $2: &str = \"\(.*\)\";\$/\1/p" "$repo/$1"; }
for check in "crates/updater/src/lib.rs NAME $NAME" "crates/updater/src/lib.rs DISPLAY_NAME $DISPLAY_NAME" \
  "crates/updater/src/lib.rs APP_ID $APP_ID" "crates/app/src/updates/install.rs DISPLAY_NAME $DISPLAY_NAME" \
  "crates/app/src/updates/install.rs APP_ID $APP_ID"; do
  set -- $check
  file="$1" const="$2"
  shift 2
  [ "$(compiled "$file" "$const")" = "$*" ] ||
    fail "packaging/name.env says '$*' but $file's $const is '$(compiled "$file" "$const")'; change both"
done

# ------------------------------------------------------------------ version
commit="$(git -C "$repo" rev-parse HEAD)"
dirty=false
if [ -n "$(git -C "$repo" status --porcelain --untracked-files=normal)" ]; then
  [ "${ALLOW_DIRTY:-0}" = 1 ] || fail "the working tree has uncommitted changes; commit them or set ALLOW_DIRTY=1"
  dirty=true
fi
base_version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/crates/app/Cargo.toml" | head -n1)"
[ -n "$base_version" ] || fail "no version in crates/app/Cargo.toml"
# A pre-release (0.1.0-alpha.1) must sort before its release in every package format:
# Debian and RPM write it 0.1.0~alpha.1, pacman 0.1.0alpha.1 (vercmp sorts letters
# right after the number before the number alone, and a dot after it). So pre-release
# identifiers start with a letter and hold no hyphen, which pacman's pkgver forbids.
core_version="${base_version%%-*}"
pre_release=""
case "$base_version" in
  *-*)
    pre_release="${base_version#*-}"
    case "$pre_release" in
      [A-Za-z]*) ;;
      *) fail "the pre-release of $base_version must start with a letter" ;;
    esac
    case "$pre_release" in
      *-*) fail "the pre-release of $base_version must not contain a hyphen" ;;
    esac
    ;;
esac
# The commit's time, not the build's: the same commit stages the same version and
# timestamps.
SOURCE_DATE_EPOCH="$(git -C "$repo" show -s --format=%ct HEAD)"
stamp="$(TZ=UTC date -d "@$SOURCE_DATE_EPOCH" +%Y%m%d%H%M)"
snapshot="git$stamp.g${commit:0:9}"
$dirty && snapshot="$snapshot.dirty"
version="$base_version+$snapshot"

# ------------------------------------------------------------------ inputs
release="$build/target/release"
for exe in browser plugin-host plugin-host-js sealer updater; do
  [ -x "$release/$exe" ] || fail "$release/$exe is missing; run packaging/build.sh first"
done
# The updater built for the container tests reads its release key from a file
# (`--features test-source`); a release never carries it.
if grep -aqF "/test-source" "$release/updater"; then
  fail "$release/updater was built with the test-source feature; build the release with packaging/build.sh"
fi
[ -f "$build/build-env" ] || fail "$build/build-env is missing; run packaging/build.sh first"

manifest="$libcef/manifest.json"
[ -f "$manifest" ] || fail "$manifest is missing; --libcef must be an extracted libcef package"
libcef_files=(libcef.so chrome_100_percent.pak chrome_200_percent.pak resources.pak icudtl.dat
  v8_context_snapshot.bin libvk_swiftshader.so libvulkan.so.1 vk_swiftshader_icd.json chrome-sandbox)
for f in "${libcef_files[@]}" locales/en-US.pak; do
  [ -f "$libcef/$f" ] || fail "$libcef/$f is missing"
done
# The package must be built from this repository's CEF commit and patches, and the
# manifest must describe the libcef.so beside it.
python3 - "$manifest" "$repo/patches/cef" "$repo/patches/chromium" "$libcef/libcef.so" <<'EOF' || exit 1
import hashlib, json, os, subprocess, sys
manifest_path, patches_dir, chromium_dir, lib = sys.argv[1:]
m = json.load(open(manifest_path))
def fail(message):
    print(f"error: {manifest_path}: {message}", file=sys.stderr)
    sys.exit(1)
want_commit = open(os.path.join(patches_dir, "cef-commit")).read().strip()
if m.get("cef_commit") != want_commit:
    fail(f"built from CEF {m.get('cef_commit')} but patches/cef/cef-commit is {want_commit}")
# CEF's patches by file name, Chromium's as chromium/<name> (ci/libcef/build.sh).
want = {}
for directory, prefix in ((patches_dir, ""), (chromium_dir, "chromium/")):
    if os.path.isdir(directory):
        for p in sorted(os.listdir(directory)):
            if p.endswith(".patch"):
                want[prefix + p] = hashlib.sha256(open(os.path.join(directory, p), "rb").read()).hexdigest()
have = m.get("patches", {})
if have != want:
    missing = sorted(set(want) - set(have))
    extra = sorted(set(have) - set(want))
    changed = sorted(p for p in set(want) & set(have) if want[p] != have[p])
    fail(f"patches differ from patches/cef/ and patches/chromium/ (missing {missing}, extra {extra}, changed {changed})")
notes = subprocess.run(["readelf", "-n", lib], check=True, capture_output=True, text=True).stdout
build_id = next((l.split("Build ID:")[1].strip() for l in notes.splitlines() if "Build ID:" in l), None)
if build_id != m.get("libcef_build_id"):
    fail(f"libcef.so has Build ID {build_id} but the manifest names {m.get('libcef_build_id')}")
EOF
cef_commit="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["cef_commit"])' "$manifest")"
chromium="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["chromium"])' "$manifest")"

# The stock distribution's archive is named after its CEF commit and Chromium version.
archive="$(find "$cef_dist" -maxdepth 1 -name 'cef_binary_*_linux64_minimal.tar.bz2' | head -n1)"
[ -n "$archive" ] || fail "no cef_binary_*_linux64_minimal.tar.bz2 in $cef_dist"
case "$(basename "$archive")" in
  *"+g${cef_commit:0:7}+chromium-${chromium}_linux64_minimal.tar.bz2") ;;
  *) fail "$archive is not CEF ${cef_commit:0:7} with Chromium $chromium, which the libcef package was built from" ;;
esac
credits="$cef_dist/cef_linux_x86_64/CREDITS.html"
[ -f "$credits" ] || fail "$credits is missing"

# Link order and library search path of the executable (CLAUDE.md, "Link order").
dynamic="$(readelf -d "$release/browser")"
grep -q '(RUNPATH).*\[\$ORIGIN\]' <<<"$dynamic" || fail "$release/browser has no RUNPATH \$ORIGIN"
needed="$(sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' <<<"$dynamic")"
cef_line="$(grep -n '^libcef\.so$' <<<"$needed" | cut -d: -f1)"
libc_line="$(grep -n '^libc\.so\.6$' <<<"$needed" | cut -d: -f1)"
[ -n "$cef_line" ] && [ -n "$libc_line" ] && [ "$cef_line" -lt "$libc_line" ] ||
  fail "$release/browser must list libcef.so before libc.so.6 in NEEDED"
# Only the browser executable searches its own directory: chrome-sandbox runs setuid
# root and must take its libraries from the system's paths alone.
if readelf -d "$libcef/chrome-sandbox" | grep -q '(RUNPATH)\|(RPATH)'; then
  fail "$libcef/chrome-sandbox has a RUNPATH or RPATH"
fi

# A stock libcef must never be staged: the same checks as ci/libcef/build.sh. The
# browser's heap tuning needs glibc malloc (system/heap.rs), and each patch that adds
# an entry point must have it (system/contents.rs). theme-observer-once.patch adds
# none; the manifest's patch hashes and Build ID above cover it.
imports="$(nm -D --undefined-only "$libcef/libcef.so")"
exports="$(nm -D --defined-only "$libcef/libcef.so")"
grep -q ' __libc_free' <<<"$imports" || fail "$libcef/libcef.so does not import __libc_free"
if grep -qE ' T (malloc|free)$' <<<"$exports"; then fail "$libcef/libcef.so defines malloc or free"; fi
for symbol in cef_browser_host_discard_contents cef_browser_host_load_if_discarded \
  cef_browser_host_is_currently_audible cef_keyboard_lock_refused \
  cef_set_webauthn_dialog_reporter cef_webauthn_dialog_act; do
  grep -q " T $symbol$" <<<"$exports" ||
    fail "$libcef/libcef.so does not export $symbol: not the patched libcef (patches/cef/)"
done
# The pop-up patch in either version. The browser uses only the current one
# (cef_set_blocked_popup_reporter); with the first, whose call trapped in official
# builds, pop-ups stay blocked without a notice (docs/known-issues.md).
grep -qE " T cef_set_blocked_popup_(reporter|callback)$" <<<"$exports" ||
  fail "$libcef/libcef.so does not export cef_set_blocked_popup_reporter: not the patched libcef (patches/cef/)"

# Every executable and library must run on glibc $GLIBC_FLOOR (weak references too:
# the dynamic loader checks their versions as well).
for f in "$release"/{browser,plugin-host,plugin-host-js,sealer,updater} "$libcef"/{libcef.so,libvk_swiftshader.so,libvulkan.so.1,chrome-sandbox}; do
  newest="$(objdump -T "$f" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n1)"
  if [ -n "$newest" ] && [ "$(printf '%s\n%s\n' "$newest" "$GLIBC_FLOOR" | sort -V | tail -n1)" != "$GLIBC_FLOOR" ]; then
    fail "$f needs GLIBC_$newest, newer than the supported floor $GLIBC_FLOOR; build with packaging/build.sh"
  fi
  if objdump -T "$f" | grep -q 'GLIBCXX_\|CXXABI_'; then
    fail "$f links the system's libstdc++, which packages do not depend on"
  fi
done

# ------------------------------------------------------------------ tree
root="$out/root"
rm -rf "$out"
mkdir -p "$root"
opt="$root/opt/$NAME"
install -d "$opt" "$opt/locales"
# The executable carries the product's name, which process lists, systemd and tools
# that group processes by executable name show; the user's command is the symlink.
install -m 0755 "$release/browser" "$opt/$NAME"
# updater: the root step of AppImage installs (crates/updater, ADR 0058). Packages
# carry it too, so that every format has the same files; it refuses to touch an
# installation it did not make.
for exe in plugin-host plugin-host-js sealer updater; do
  install -m 0755 "$release/$exe" "$opt/$exe"
done
for f in libcef.so libvk_swiftshader.so libvulkan.so.1; do
  install -m 0755 "$libcef/$f" "$opt/$f"
done
for f in chrome_100_percent.pak chrome_200_percent.pak resources.pak icudtl.dat \
  v8_context_snapshot.bin vk_swiftshader_icd.json; do
  install -m 0644 "$libcef/$f" "$opt/$f"
done
# Only the .pak files, as in CEF's own distribution: the build's .pak.info files list
# resource ids for the build tools and are never read at run time.
for f in "$libcef"/locales/*.pak; do
  install -m 0644 "$f" "$opt/locales/"
done
# Mode 0755 here; every package installs it root:root 4755 (Chromium's setuid sandbox).
install -m 0755 "$libcef/chrome-sandbox" "$opt/chrome-sandbox"
install -m 0644 "$libcef/manifest.json" "$opt/libcef-manifest.json"
# License texts: the browser's (GPL-3.0-or-later), the plugin kit's (plugin hosts:
# MIT OR Apache-2.0), CEF's and Chromium's notices.
install -m 0644 "$repo/LICENSE" "$repo/LICENSE-MIT" "$repo/LICENSE-APACHE" "$opt/"
install -m 0644 "$credits" "$opt/CREDITS.html"
tar --occurrence=1 -xjOf "$archive" "$(basename "$archive" .tar.bz2)/LICENSE.txt" > "$opt/LICENSE-CEF.txt"
chmod 0644 "$opt/LICENSE-CEF.txt"

install -d "$root/usr/bin"
ln -s "/opt/$NAME/$NAME" "$root/usr/bin/$NAME"

substitute() {
  sed -e "s|@NAME@|$NAME|g" -e "s|@DISPLAY_NAME@|$DISPLAY_NAME|g" -e "s|@APP_ID@|$APP_ID|g" \
    -e "s|@SUMMARY@|$SUMMARY|g" -e "s|@HOMEPAGE@|$HOMEPAGE|g" -e "s|@VERSION@|$version|g" \
    -e "s|@DATE@|$(TZ=UTC date -d "@$SOURCE_DATE_EPOCH" +%Y-%m-%d)|g" "$1"
}
install -d "$root/usr/share/applications" "$root/usr/share/metainfo"
substitute "$repo/packaging/linux/desktop.in" > "$root/usr/share/applications/$APP_ID.desktop"
substitute "$repo/packaging/linux/metainfo.xml.in" > "$root/usr/share/metainfo/$APP_ID.metainfo.xml"
chmod 0644 "$root/usr/share/applications/$APP_ID.desktop" "$root/usr/share/metainfo/$APP_ID.metainfo.xml"
for size in 16 24 32 48 64 128 256 512; do
  install -D -m 0644 "$repo/packaging/icons/icon-$size.png" \
    "$root/usr/share/icons/hicolor/${size}x${size}/apps/$APP_ID.png"
done
install -D -m 0644 "$repo/packaging/icons/icon.svg" "$root/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"

desktop-file-validate "$root/usr/share/applications/$APP_ID.desktop" ||
  fail "the desktop file does not validate"
appstreamcli validate --no-net --explain "$root/usr/share/metainfo/$APP_ID.metainfo.xml" ||
  fail "the AppStream metainfo does not validate"

# What was built from what.
python3 - "$opt/build-info.json" "$NAME" "$APP_ID" "$version" "$base_version" "$snapshot" \
  "$commit" "$dirty" "$SOURCE_DATE_EPOCH" "$manifest" "$opt/libcef.so" "$(basename "$archive")" \
  "$build/build-env" "$GLIBC_FLOOR" <<'EOF'
import hashlib, json, sys
(out, name, app_id, version, base, snapshot, commit, dirty, epoch, manifest, lib, cef_archive,
 build_env, glibc_floor) = sys.argv[1:]
digest = hashlib.sha256()
with open(lib, "rb") as f:
    for chunk in iter(lambda: f.read(1 << 20), b""):
        digest.update(chunk)
env = dict(line.rstrip("\n").split("=", 1) for line in open(build_env) if "=" in line)
json.dump({
    "name": name,
    "app_id": app_id,
    "version": version,
    "base_version": base,
    "snapshot": snapshot,
    "commit": commit,
    "dirty": dirty == "true",
    "source_date_epoch": int(epoch),
    "glibc_floor": glibc_floor,
    "build_environment": env,
    "libcef": {"sha256": digest.hexdigest(), "manifest": json.load(open(manifest))},
    "cef_distribution": cef_archive,
    "symlinks": {f"usr/bin/{name}": f"/opt/{name}/{name}"},
}, open(out, "w"), indent=2, sort_keys=True)
open(out, "a").write("\n")
EOF
chmod 0644 "$opt/build-info.json"

# Every regular file of the tree with its SHA-256, paths relative to /, so that
# `cd / && sha256sum -c /opt/$NAME/MANIFEST.sha256` checks an installed copy.
(cd "$root" && find . -type f ! -path "./opt/$NAME/MANIFEST.sha256" -printf '%P\n' | LC_ALL=C sort |
  xargs -d '\n' sha256sum) > "$opt/MANIFEST.sha256"
chmod 0644 "$opt/MANIFEST.sha256"
find "$root" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +

# Modes come from this fixed list, never from the source files: directories and the
# executables and libraries below 0755, every other file 0644, chrome-sandbox 0755 here
# and 4755 root:root in the packages. Nothing else may be a symlink, a hard link or
# carry extended attributes (ACLs, file capabilities); SELinux labels are the target
# system's to assign.
python3 - "$root" "$NAME" <<'EOF' || exit 1
import os, stat, sys
root, name = sys.argv[1:]
opt = f"opt/{name}"
executables = {f"{opt}/{f}" for f in (name, "plugin-host", "plugin-host-js", "sealer", "updater",
                                      "chrome-sandbox", "libcef.so", "libvk_swiftshader.so",
                                      "libvulkan.so.1")}
symlinks = {f"usr/bin/{name}": f"/opt/{name}/{name}"}
problems = []
for directory, dirs, files in os.walk(root):
    for entry in dirs + files:
        path = os.path.join(directory, entry)
        rel = os.path.relpath(path, root)
        st = os.lstat(path)
        xattrs = [x for x in os.listxattr(path, follow_symlinks=False) if x != "security.selinux"]
        if xattrs:
            problems.append(f"{rel} has extended attributes {xattrs}")
        if stat.S_ISLNK(st.st_mode):
            if symlinks.get(rel) != os.readlink(path):
                problems.append(f"{rel} is an unexpected symlink to {os.readlink(path)}")
            continue
        mode = stat.S_IMODE(st.st_mode)
        if stat.S_ISDIR(st.st_mode):
            want = 0o755
        elif stat.S_ISREG(st.st_mode):
            want = 0o755 if rel in executables else 0o644
            if st.st_nlink != 1:
                problems.append(f"{rel} has {st.st_nlink} hard links")
        else:
            problems.append(f"{rel} is neither a file, a directory nor the expected symlink")
            continue
        if mode != want:
            problems.append(f"{rel} has mode {mode:o}, not {want:o}")
missing = sorted(e for e in executables if not os.path.isfile(os.path.join(root, e)))
problems += [f"{e} is missing" for e in missing]
for p in problems:
    print(f"error: staged tree: {p}", file=sys.stderr)
sys.exit(1 if problems else 0)
EOF

# ------------------------------------------------------------------ outputs
tarball="$out/$NAME-$version-x86_64.tar.zst"
top="$NAME-$version-x86_64"
tar -C "$root" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" \
  --no-xattrs --no-acls --no-selinux \
  --transform "s|^\./|$top/|" -cf - ./opt ./usr | zstd -q -19 -T0 -o "$tarball"

# The same version in each format's syntax: Debian and RPM sort "+" and "^" after the
# base version (a snapshot after it) and "~" before it (a pre-release before its
# release); pacman's pkgver allows no "+" or "-".
if [ -n "$pre_release" ]; then
  deb_rpm_base="$core_version~$pre_release"
  pacman_base="$core_version$pre_release"
else
  deb_rpm_base="$base_version"
  pacman_base="$base_version"
fi
cat > "$out/version.env" <<EOF
NAME="$NAME"
VERSION="$version"
BASE_VERSION="$base_version"
SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH"
DEB_VERSION="$deb_rpm_base+$snapshot-1"
RPM_VERSION="$deb_rpm_base^$snapshot"
ARCH_PKGVER="$pacman_base.$snapshot"
TARBALL="$(basename "$tarball")"
EOF
echo "staged $NAME $version into $root"
echo "tarball $tarball ($(du -h "$tarball" | cut -f1))"
