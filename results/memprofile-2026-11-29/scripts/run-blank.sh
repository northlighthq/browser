#!/bin/bash
# Blank-tab fixed-cost series, interleaved.
P=${TMPDIR:-/tmp}/memprofile-prof
OUT=results/memprofile-2026-11-29/raw
OURS=target/debug/browser
SEED=${TMPDIR:-/tmp}/memprofile-lists/engine.dat
CFT=$HOME/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome
MATCH="--disable-extensions --disable-features=SpareRendererForSitePerProcess,BackForwardCache"
S=30
cd "$P" || exit 1
for i in 1 2; do
  node profile.mjs --kind ours --binary $OURS --settle $S --out $OUT/blank-ours-fresh-$i.json
  node profile.mjs --kind chromium --binary /usr/bin/chromium --settle $S --out $OUT/blank-chromium-$i.json
  node profile.mjs --kind ours --binary $OURS --settle $S --seed $SEED --out $OUT/blank-ours-seed-$i.json
  node profile.mjs --kind chromium --binary /usr/bin/chromium --settle $S --out $OUT/blank-chromium-matched-$i.json -- $MATCH
  node profile.mjs --kind ours --binary $OURS --settle $S --seed $SEED --out $OUT/blank-ours-seed-nocomp-$i.json -- --disable-component-extensions-with-background-pages
done
node profile.mjs --kind chromium --binary $CFT --settle $S --out $OUT/blank-cft156-1.json
node profile.mjs --kind chromium --binary $CFT --settle $S --out $OUT/blank-cft156-matched-1.json -- $MATCH
echo ALLDONE
