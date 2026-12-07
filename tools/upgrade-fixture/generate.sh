#!/bin/sh
# Writes the profile fixture of the upgrade test with an older build's own code.
#
#   tools/upgrade-fixture/generate.sh [commit]
#
# Checks the commit (default: the one the fixture is named after) out in a temporary
# worktree, builds its UI page (its build script refuses to build without it), its
# `devkit` (if it still has one) and its `app` unit tests, signs a copy of the
# end-to-end event fixture plugin with a throwaway key, and runs `generator.rs` there, which writes
# crates/app/tests/fixtures/profile-<commit>/{profile,storage}. The worktree is removed
# afterwards. See crates/app/tests/fixtures/README.md.
#
# Builds share this checkout's target directory (or CARGO_TARGET_DIR), so dependencies
# and the CEF runtime are not built or copied twice. Set CEF_PATH to reuse a CEF
# download. Every job runs at nice 19 with CARGO_BUILD_JOBS (default 4).
set -eu

COMMIT=${1:-8ca9e486}
repo=$(cd "$(dirname "$0")/../.." && pwd)
full=$(git -C "$repo" rev-parse --verify "$COMMIT^{commit}")
short=$(git -C "$repo" rev-parse --short=8 "$full")
fixture="$repo/crates/app/tests/fixtures/profile-$short"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$repo/target}
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}

work=$(mktemp -d "${TMPDIR:-/tmp}/upgrade-fixture-XXXXXX")
old="$work/tree"
cleanup() {
    git -C "$repo" worktree remove --force "$old" 2>/dev/null || true
    git -C "$repo" worktree prune
    rm -rf "$work"
}
trap cleanup EXIT

git -C "$repo" worktree add --detach "$old" "$full"
nice -n 19 npm --prefix "$old/crates/app/ui" ci --no-audit --no-fund
nice -n 19 npm --prefix "$old/crates/app/ui" run build
# Commits from before the plugin tools moved to uqlock/devkit build their own `devkit`;
# later ones use DEVKIT or the `devkit` on PATH.
if [ -d "$old/crates/devkit" ]; then
    (cd "$old" && nice -n 19 cargo build -p devkit)
    devkit="$CARGO_TARGET_DIR/debug/devkit"
else
    devkit=${DEVKIT:-devkit}
fi

# The event fixture plugin of that commit (a newer one may ask for capabilities it
# does not know) under its own id, signed as a publisher would.
plugin="$work/plugin"
cp -r "$old/tools/e2e/fixtures/plugin" "$plugin"
rm -f "$plugin/logic.wat"
node -e '
const fs = require("fs");
const file = process.argv[1];
const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
manifest.id = "org.example.e2e.upgrade";
manifest.name = "Upgrade fixture";
fs.writeFileSync(file, JSON.stringify(manifest, null, 2) + "\n");
' "$plugin/plugin.json"
printf 'a throwaway passphrase for the upgrade fixture\n' > "$work/passphrase"
(cd "$work" && "$devkit" key new publisher.key --passphrase-file passphrase)
(cd "$work" && "$devkit" pack "$plugin")
package=$(ls "$work"/org.example.e2e.upgrade-*.nlplugin)
(cd "$work" && "$devkit" sign --key publisher.key "$package" --passphrase-file passphrase)

cp "$repo/tools/upgrade-fixture/generator.rs" "$old/crates/app/src/upgrade_fixture.rs"
printf '\n#[cfg(test)]\nmod upgrade_fixture;\n' >> "$old/crates/app/src/lib.rs"
rm -rf "$fixture"
mkdir -p "$fixture"
(cd "$old" && UPGRADE_FIXTURE_OUT="$fixture" UPGRADE_FIXTURE_PACKAGE="$package" \
    nice -n 19 cargo test -p app --lib upgrade_fixture::write_upgrade_fixture -- \
    --exact --ignored --nocapture)
echo "wrote $fixture"
