#!/usr/bin/env bash
# Builds the patched libcef (ADR 0037, ADR 0040, ADR 0052, ADR 0073, ADR 0078) from the Chromium checkout in /build,
# inside the CI build agent (docs/libcef-builds.md). Usage: build.sh official|dev.
#
# Skips the build when nothing it depends on changed since the last successful build
# of the variant: the CEF commit, the patches, the GN arguments and this script. Set
# FORCE=1 to build anyway. Leaves the package and its manifest in ci-out/ of the
# repository checkout, or nothing when it skipped.
set -euo pipefail

variant="${1:-}"
repo="$(cd "$(dirname "$0")/../.." && pwd)"
src=/build/cef/chromium/src
state=/build/ci-state
dist="$repo/ci-out"

case "$variant" in
  # The official build (ThinLTO) gives no chrome-sandbox of its own (ADR 0037): the
  # package takes the one the dev variant built from the same checkout.
  official) out=Official_GN_x64; targets=(cef) ;;
  dev) out=Release_GN_x64; targets=(cef chrome_sandbox) ;;
  *) echo "error: unknown variant '$variant'; use official or dev" >&2; exit 2 ;;
esac

# One writer: anything that builds in /build takes this lock (docs/libcef-builds.md).
exec 9>/build/.build.lock
if ! flock -n 9; then
  echo "error: another libcef build holds /build/.build.lock; try again when it ends" >&2
  exit 1
fi

want="$(cat "$repo/patches/cef/cef-commit")"
have="$(git -C "$src/cef" rev-parse HEAD)"
if [ "$want" != "$have" ]; then
  echo "error: the checkout holds CEF $have but the repository wants $want; moving the Chromium checkout to another CEF is done by hand (docs/libcef-builds.md)" >&2
  exit 1
fi

# What the build depends on, by content (paths differ between workspaces).
fingerprint="$(
  {
    echo "$want"
    for f in "$repo"/patches/cef/*.patch "$repo"/patches/chromium/*.patch "$repo/ci/libcef/args-$variant.gn" "$repo/ci/libcef/build.sh"; do
      [ -e "$f" ] || continue
      echo "$(basename "$(dirname "$f")")/$(basename "$f") $(sha256sum < "$f" | cut -d' ' -f1)"
    done
  } | sha256sum | cut -d' ' -f1
)"
rm -rf "$dist"
mkdir -p "$state" "$dist"
if [ "${FORCE:-0}" != 1 ] && [ "$(cat "$state/$variant.fingerprint" 2>/dev/null)" = "$fingerprint" ]; then
  echo "nothing changed since the last $variant build ($fingerprint); skipped"
  exit 0
fi

# The patches apply to a clean CEF tree: earlier ones are dropped first. A patch adds
# files only under libcef/browser/embedder/, which is removed with them.
git -C "$src/cef" checkout -- .
rm -rf "$src/cef/libcef/browser/embedder"
for patch in "$repo"/patches/cef/*.patch; do
  if ! git -C "$src/cef" apply --check "$patch"; then
    echo "error: $(basename "$patch") does not apply to CEF $want" >&2
    exit 1
  fi
  git -C "$src/cef" apply "$patch"
  echo "applied $(basename "$patch")"
done

# The patches to Chromium itself (patches/chromium/) change only files that CEF's own
# patches leave alone, so git can put each back. The files the last build changed are
# listed in the state directory and put back first, so a patch that was changed or
# removed leaves nothing behind. A patch never adds a file.
touched="$state/chromium-files"
if [ -s "$touched" ]; then
  xargs -a "$touched" git -C "$src" checkout --
fi
: > "$touched"
for patch in "$repo"/patches/chromium/*.patch; do
  [ -e "$patch" ] || continue
  files="$(git -C "$src" apply --numstat "$patch" | cut -f3)"
  for f in $files; do
    if [ ! -f "$src/$f" ] || ! git -C "$src" diff --quiet -- "$f"; then
      echo "error: $(basename "$patch") changes $f, which is missing or already changed (by CEF's patches?)" >&2
      exit 1
    fi
  done
  if ! git -C "$src" apply --check "$patch"; then
    echo "error: chromium/$(basename "$patch") does not apply to Chromium $(sed -n 's/^\([A-Z]*\)=\(.*\)/\2/p' "$src/chrome/VERSION" | paste -sd.)" >&2
    exit 1
  fi
  printf '%s\n' $files >> "$touched"
  git -C "$src" apply "$patch"
  echo "applied chromium/$(basename "$patch")"
done

export PATH="/build/cef/depot_tools:$PATH"
export DEPOT_TOOLS_UPDATE=0
mkdir -p "$src/out/$out"
if ! cmp -s "$repo/ci/libcef/args-$variant.gn" "$src/out/$out/args.gn"; then
  cp "$repo/ci/libcef/args-$variant.gn" "$src/out/$out/args.gn"
fi
cd "$src"
gn gen "out/$out"
# autoninja reads the host's 16 cores, not the container's CPU quota: more jobs than
# CPUs only fill the memory limit.
nice -n 19 autoninja -j 8 -C "out/$out" "${targets[@]}"

lib="$src/out/$out/libcef.so"
fail() { echo "error: $lib: $1" >&2; exit 1; }
# system/heap.rs needs glibc malloc: libcef must import __libc_free and define no
# malloc or free of its own (ADR 0037).
# The symbol lists are read once into variables: with pipefail, `nm | grep -q` fails
# when grep exits at its first match and nm then dies of SIGPIPE, which reported a
# present import as missing and would hide a malloc that libcef defines.
imports=$(nm -D --undefined-only "$lib")
exports=$(nm -D --defined-only "$lib")
grep -q ' __libc_free' <<<"$imports" || fail "does not import __libc_free"
if grep -qE ' T (malloc|free)$' <<<"$exports"; then fail "defines malloc or free"; fi
# The exports the browser looks up (system/contents.rs).
for symbol in cef_browser_host_discard_contents cef_browser_host_load_if_discarded \
  cef_browser_host_is_currently_audible cef_set_blocked_popup_reporter \
  cef_keyboard_lock_refused cef_set_webauthn_dialog_reporter cef_webauthn_dialog_act \
  cef_component_allowlist_supported cef_widevine_cdm_verdict; do
  grep -q " T $symbol$" <<<"$exports" || fail "does not export $symbol"
done

sandbox="$src/out/Release_GN_x64/chrome_sandbox"
[ -x "$sandbox" ] || fail "no chrome_sandbox in out/Release_GN_x64: build the dev variant first"
build_id="$(readelf -n "$lib" | sed -n 's/.*Build ID: //p')"
package="libcef-$variant-$(date -u +%Y%m%d-%H%M)-${build_id:0:12}"
mkdir -p "$dist/$package"
for f in libcef.so chrome_100_percent.pak chrome_200_percent.pak resources.pak icudtl.dat \
  v8_context_snapshot.bin libvk_swiftshader.so libvulkan.so.1 vk_swiftshader_icd.json; do
  cp "$src/out/$out/$f" "$dist/$package/"
done
cp -r "$src/out/$out/locales" "$dist/$package/"
cp "$sandbox" "$dist/$package/chrome-sandbox"

python3 - "$dist/$package/manifest.json" "$variant" "$want" "$build_id" "$(git -C "$repo" rev-parse HEAD)" \
  "$(sed -n 's/^\([A-Z]*\)=\(.*\)/\2/p' chrome/VERSION | paste -sd.)" "$repo/ci/libcef/args-$variant.gn" \
  "$repo"/patches/cef/*.patch "$repo"/patches/chromium/*.patch <<'EOF'
import hashlib, json, sys, datetime, os
out, variant, cef, build_id, commit, chromium, args, *patches = sys.argv[1:]
# CEF's patches by file name, Chromium's as chromium/<name> (packaging/stage.sh).
def key(p):
    return ("chromium/" if os.path.basename(os.path.dirname(p)) == "chromium" else "") + os.path.basename(p)
digest = lambda p: hashlib.sha256(open(p, "rb").read()).hexdigest()
json.dump({
    "variant": variant,
    "cef_commit": cef,
    "chromium": chromium,
    "libcef_build_id": build_id,
    "repository_commit": commit,
    "built_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    "gn_args": open(args).read().split("\n"),
    "patches": {key(p): digest(p) for p in patches if os.path.exists(p)},
}, open(out, "w"), indent=2)
EOF
cp "$dist/$package/manifest.json" "$dist/manifest.json"
tar -C "$dist" -cf - "$package" | zstd -q -T4 -10 -o "$dist/$package.tar.zst"
rm -rf "${dist:?}/$package"
echo "$fingerprint" > "$state/$variant.fingerprint"
echo "built $package"
