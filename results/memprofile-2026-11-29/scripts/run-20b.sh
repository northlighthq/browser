#!/bin/bash
# Twenty live tabs again (the first Chromium run was swapped out under system pressure).
P=${TMPDIR:-/tmp}/memprofile-prof
OUT=results/memprofile-2026-11-29/raw
EXP=target/exp/debug/browser
EMPTY=${TMPDIR:-/tmp}/memprofile-emptylists/engine.dat
MATCH="--disable-extensions --disable-features=SpareRendererForSitePerProcess,BackForwardCache"
NOCOMP="--disable-component-extensions-with-background-pages"
URLS=$(grep -v "^#" tools/bench/tabsets/mixed-20.txt | paste -sd,)
cd "$P" || exit 1
node profile.mjs --kind chromium --binary /usr/bin/chromium --urls "$URLS" --gap 2500 --settle 60 --out $OUT/mixed20-chromium-matched-2.json -- $MATCH
node profile.mjs --kind ours --binary $EXP --urls "$URLS" --gap 2500 --settle 60 --seed $EMPTY --out $OUT/mixed20-ours-noblock-2.json -- $NOCOMP
node profile.mjs --kind ours --binary $EXP --urls "$URLS" --gap 2500 --settle 60 --seed $EMPTY --env "BROWSER_EXP_TRIM_MS=5000;GLIBC_TUNABLES=glibc.malloc.mmap_threshold=131072" --out $OUT/mixed20-ours-noblock-trimmmap-1.json -- $NOCOMP
echo ALLDONE
