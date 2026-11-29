#!/bin/bash
# Five live heavy tabs: ours (with and without blocking) vs stock Chromium, interleaved.
P=${TMPDIR:-/tmp}/memprofile-prof
OUT=results/memprofile-2026-11-29/raw
OURS=target/debug/browser
SEED=${TMPDIR:-/tmp}/memprofile-lists/engine.dat
EMPTY=${TMPDIR:-/tmp}/memprofile-emptylists/engine.dat
MATCH="--disable-extensions --disable-features=SpareRendererForSitePerProcess,BackForwardCache"
NOCOMP="--disable-component-extensions-with-background-pages"
URLS="https://www.youtube.com/,https://github.com/torvalds/linux,https://en.wikipedia.org/wiki/United_States,https://www.nytimes.com/,https://www.theverge.com/"
S=40
cd "$P" || exit 1
for i in 1 2; do
  node profile.mjs --kind ours --binary $OURS --urls $URLS --gap 3000 --settle $S --seed $EMPTY --out $OUT/mixed5-ours-noblock-$i.json -- $NOCOMP
  node profile.mjs --kind chromium --binary /usr/bin/chromium --urls $URLS --gap 3000 --settle $S --out $OUT/mixed5-chromium-matched-$i.json -- $MATCH
  node profile.mjs --kind ours --binary $OURS --urls $URLS --gap 3000 --settle $S --seed $SEED --out $OUT/mixed5-ours-block-$i.json -- $NOCOMP
  node profile.mjs --kind chromium --binary /usr/bin/chromium --urls $URLS --gap 3000 --settle $S --out $OUT/mixed5-chromium-$i.json
done
echo ALLDONE
