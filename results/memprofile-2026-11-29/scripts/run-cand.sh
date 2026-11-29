#!/bin/bash
# Candidate reductions on our browser. Usage: run-cand.sh <round>
P=${TMPDIR:-/tmp}/memprofile-prof
OUT=results/memprofile-2026-11-29/raw
OURS=target/debug/browser
SEED=${TMPDIR:-/tmp}/memprofile-lists/engine.dat
NOCOMP="--disable-component-extensions-with-background-pages"
URLS="https://www.youtube.com/,https://github.com/torvalds/linux,https://en.wikipedia.org/wiki/United_States,https://www.nytimes.com/,https://www.theverge.com/"
R=${1:-1}
cd "$P" || exit 1
m() { local name=$1; shift; node profile.mjs --kind ours --binary $OURS --urls $URLS --gap 3000 --settle 40 --seed $SEED --out $OUT/cand-$name-$R.json "$@"; }
b() { local name=$1; shift; node profile.mjs --kind ours --binary $OURS --settle 30 --seed $SEED --out $OUT/candblank-$name-$R.json "$@"; }
m base -- $NOCOMP
m semispace1 -- $NOCOMP --js-flags=--max-semi-space-size=1
m litemode -- $NOCOMP --js-flags=--lite-mode
m jitless -- $NOCOMP --js-flags=--jitless
m arena2 --env "GLIBC_TUNABLES=glibc.malloc.arena_max=2" -- $NOCOMP
m mmapthr --env "GLIBC_TUNABLES=glibc.malloc.mmap_threshold=131072" -- $NOCOMP
m mmaparena --env "GLIBC_TUNABLES=glibc.malloc.mmap_threshold=131072:glibc.malloc.arena_max=2" -- $NOCOMP
m netinproc -- $NOCOMP --enable-features=NetworkServiceInProcess2
m audioinproc -- $NOCOMP --disable-features=AudioServiceOutOfProcess
m rpl1 -- $NOCOMP --renderer-process-limit=1
m disablegpu -- $NOCOMP --disable-gpu
m base2 -- $NOCOMP
b base -- $NOCOMP
b x11 -- $NOCOMP --ozone-platform=x11
b wayland -- $NOCOMP --ozone-platform=wayland
b disablegpu -- $NOCOMP --disable-gpu
b inprocgpu -- $NOCOMP --in-process-gpu
b netinproc -- $NOCOMP --enable-features=NetworkServiceInProcess2
b arena2 --env "GLIBC_TUNABLES=glibc.malloc.arena_max=2" -- $NOCOMP
echo ALLDONE
