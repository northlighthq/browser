#!/bin/bash
# Does glibc retain freed memory? Periodic malloc_trim(0) in renderers and browser (experiment build).
P=${TMPDIR:-/tmp}/memprofile-prof
OUT=results/memprofile-2026-11-29/raw
EXP=target/exp/debug/browser
SEED=${TMPDIR:-/tmp}/memprofile-lists/engine.dat
NOCOMP="--disable-component-extensions-with-background-pages"
MATCH="--disable-extensions --disable-features=SpareRendererForSitePerProcess,BackForwardCache"
URLS="https://www.youtube.com/,https://github.com/torvalds/linux,https://en.wikipedia.org/wiki/United_States,https://www.nytimes.com/,https://www.theverge.com/"
cd "$P" || exit 1
for i in 1 2; do
  node profile.mjs --kind ours --binary $EXP --urls $URLS --gap 3000 --settle 40 --seed $SEED --out $OUT/trim-base-$i.json -- $NOCOMP
  node profile.mjs --kind ours --binary $EXP --urls $URLS --gap 3000 --settle 40 --seed $SEED --env "BROWSER_EXP_TRIM_MS=5000" --out $OUT/trim-trim-$i.json -- $NOCOMP
  node profile.mjs --kind ours --binary $EXP --urls $URLS --gap 3000 --settle 40 --seed $SEED --env "BROWSER_EXP_TRIM_MS=5000;GLIBC_TUNABLES=glibc.malloc.mmap_threshold=131072" --out $OUT/trim-trimmmap-$i.json -- $NOCOMP
  node profile.mjs --kind ours --binary $EXP --urls $URLS --gap 3000 --settle 40 --seed $SEED --env "GLIBC_TUNABLES=glibc.malloc.mmap_threshold=131072" --out $OUT/trim-mmap-$i.json -- $NOCOMP
done
echo ALLDONE
