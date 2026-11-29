#!/bin/bash
# One YouTube tab: glibc malloc retention in our renderers vs Chromium's PartitionAlloc.
P=${TMPDIR:-/tmp}/memprofile-prof
OUT=results/memprofile-2026-11-29/raw
OURS=target/debug/browser
SEED=${TMPDIR:-/tmp}/memprofile-lists/engine.dat
NOCOMP="--disable-component-extensions-with-background-pages"
MATCH="--disable-extensions --disable-features=SpareRendererForSitePerProcess,BackForwardCache"
U="https://www.youtube.com/"
cd "$P" || exit 1
for i in 1 2; do
  node profile.mjs --kind ours --binary $OURS --urls $U --settle 45 --seed $SEED --out $OUT/yt-ours-base-$i.json -- $NOCOMP
  node profile.mjs --kind ours --binary $OURS --urls $U --settle 45 --seed $SEED --env "GLIBC_TUNABLES=glibc.malloc.mmap_threshold=131072" --out $OUT/yt-ours-mmapthr-$i.json -- $NOCOMP
  node profile.mjs --kind chromium --binary /usr/bin/chromium --urls $U --settle 45 --out $OUT/yt-chromium-matched-$i.json -- $MATCH
  node profile.mjs --kind ours --binary $OURS --urls $U --settle 45 --seed $SEED --env "GLIBC_TUNABLES=glibc.malloc.arena_max=1" --out $OUT/yt-ours-arena1-$i.json -- $NOCOMP
done
echo ALLDONE
