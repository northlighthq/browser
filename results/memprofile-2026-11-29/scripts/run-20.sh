#!/bin/bash
# Twenty live heavy tabs, no discarding: where browser, network and GPU growth goes.
P=${TMPDIR:-/tmp}/memprofile-prof
OUT=results/memprofile-2026-11-29/raw
OURS=target/debug/browser
SEED=${TMPDIR:-/tmp}/memprofile-lists/engine.dat
EMPTY=${TMPDIR:-/tmp}/memprofile-emptylists/engine.dat
MATCH="--disable-extensions --disable-features=SpareRendererForSitePerProcess,BackForwardCache"
NOCOMP="--disable-component-extensions-with-background-pages"
URLS=$(grep -v "^#" tools/bench/tabsets/mixed-20.txt | paste -sd,)
cd "$P" || exit 1
node profile.mjs --kind ours --binary $OURS --urls "$URLS" --gap 2500 --settle 60 --seed $SEED --out $OUT/mixed20-ours-block-1.json -- $NOCOMP
node profile.mjs --kind chromium --binary /usr/bin/chromium --urls "$URLS" --gap 2500 --settle 60 --out $OUT/mixed20-chromium-matched-1.json -- $MATCH
node profile.mjs --kind ours --binary $OURS --urls "$URLS" --gap 2500 --settle 60 --seed $EMPTY --out $OUT/mixed20-ours-noblock-1.json -- $NOCOMP
echo ALLDONE
