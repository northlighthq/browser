# Surface latency, 2026-12-01

How long menus, the address-bar suggestions, the password dropdown and the shield and
lock site cards (everything drawn on the surface over the window) take to appear after
the input that opens them, measured with `tools/bench/surface-latency.mjs`.

## Runs

| directory | browser built from | what it is |
|---|---|---|
| `main-x11`, `main-wayland` | main `0252278` plus the probe (the content of `e3dfb49`; its `run.json` records the commit it was made from, which was not kept) | main before the project-layout merge: the surface waited for every snapshot and for two frames before the veil went |
| `port-x11`, `port-wayland` | that, plus `09e5636` ("show menus without waiting for snapshots") ported to the old layout with what `cd6d61e` later did (sizes rounded up, no overshoot); superseded by the merge and not kept | `09e5636` on main before the merge |
| `before-x11`, `before-wayland` | `fe1d91e` (main `e4c78bf` plus the probe) | main after the project-layout merge, which includes `09e5636` and `cd6d61e`: the baseline of the change |
| `after1-x11`, `after1-wayland` | `4711b47` | `e4c78bf` with the first version of this change: the veil draws the panels' boxes, boxes no longer fade in, animations wait for the veil to go, stale veils and overtaken messages are dropped |
| `after-x11`, `after-wayland` | `d1c91a2` | the same, with the veil drawn on one canvas kept in memory: the change as proposed |

`main-wayland` records `dirty: true`: tracked sources were edited while it ran, after its
binary had been built, so the browser measured is the one described above.

## Method

- Each kind is opened ten times warm (in one browser, after two opens that are not
  timed) and ten times cold (the first use of the surface after a launch, one launch per
  sample, on the same throwaway profile, 3 s after the page loaded).
  - menu: right-click on the active tab in the sidebar;
  - omnibox: the key `f` typed in the empty address field of the top bar (the
    suggestions are drawn on the surface only from the top bar);
  - password: a click in the new-password field of a sign-up page (the dropdown offers
    a generated password, which needs no saved passwords);
  - shield and lock: a click on the icon in the sidebar's address field of a local http
    page.
- Xvfb (X11, `--ozone-platform=x11`, 1400x900, the e2e harness's display): the input is
  real (XTEST, from `tools/bench/xgrab.py`), which then reads the panel's rectangle of
  the composed screen every 5 ms (median read interval, recorded per sample). Times are
  from the input:
  - first change: the first read whose difference from the screen before the input,
    inside the panel 12 px in from its edges, is at least 2 % of the settled difference;
  - visible: at least 20 % of it, with less than 1 % of the whole rectangle showing the
    plain window colour where neither the screen before nor the settled panel did (a
    plain box is not the panel);
  - animation end: the first read from which the rectangle no longer changes;
  - max flash: the largest fraction of the rectangle showing that plain colour in one
    read.
- Headless Weston 15.0.1 (Wayland, GL renderer on the integrated AMD GPU, selected with
  `__EGL_VENDOR_LIBRARY_FILENAMES`, 1920x1080 at 60 Hz): it has no input seat and no
  fast way to read the screen, so the input is DevTools input and only traced times
  exist. "veil off (trace)" is the end of the first frame the window's compositor drew
  (viz `Display::DrawAndSwap`) for the first BeginFrame after the UI page sent
  `surface_drawn`, which uncovers the surface. On Xvfb it agrees with the screen reads
  within a frame for the main and port runs, whose veil showed only the backdrop; with
  this change the veil already shows the panel's box, so "visible" comes before it.
- Every open is traced (`devtools.timeline`, `viz`, `benchmark`) over the browser's
  DevTools endpoint; the UI page and the surface mark the steps with
  `console.timeStamp`, installed over DevTools by wrapping `JSON.stringify` and
  `JSON.parse` in the UI page, so the browser is not changed for the measurement.
  Trace, Node and Python times are all CLOCK_MONOTONIC.
- Tables: median and, in brackets, the 90th percentile (nearest rank) of the ten
  samples, in ms. No confidence intervals: ten samples per cell, and the per-sample
  values are in each `run.json` (`samples`).
- Debug build (`target/debug`), CEF 158.0.6 (Chromium 158.0.8127.89), switches of the
  e2e harness (`--log-events`, a throwaway `--user-data-dir`, a DevTools port, the
  harness's own test switches). Rust work is slower than in a release build.

## Environment

Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350 (16 threads), 30 GiB RAM, AMD
Radeon 860M (integrated) and NVIDIA RTX 5060 Max-Q (idle), zram swap 15.2 GiB (zstd),
zswap off, MGLRU enabled (0x0007), CPU governor `performance`, on AC power, Node
v26.8.0. Load averages before and after are in each `run.json`. Other agents ran memory
benchmarks on the machine; every launch waited until none was running. A process
manager on the machine (`procmgrd`) moved every process whose executable is named
`browser` to nice 7 a second or two after launch, in every run alike.

## Results

Median (90th percentile) in ms from the input, ten samples per cell. On Xvfb "visible"
is what the screen showed; until this change the veil showed only the backdrop, so
"visible" was when the veil went ("veil off", from the trace). With it, the veil already
shows the panel's box, so "visible" is the box and "veil off" is when the rows show.
"animation end" is when the rectangle stops changing; the cards' icons and meters spring
in for about 500 ms, the menus' and cards' boxes did before. Headless Weston gives traced
times only: "shown" is the surface at its size on the window and "surface_drawn sent"
the UI page lifting the veil.

### Xvfb (X11)

| kind | build | first change | visible | veil off (trace) | animation end | max flash |
|---|---|---:|---:|---:|---:|---:|
| menu warm | main | 100 (108) | 100 (108) | 96 (105) | 249 (256) | 0 % |
| menu warm | port | 72 (79) | 72 (79) | 71 (79) | 120 (128) | 0 % |
| menu warm | before | 53 (60) | 53 (60) | 52 (60) | 102 (109) | 0 % |
| menu warm | after1 | 24 (29) | 24 (29) | 54 (59) | 121 (127) | 0 % |
| menu warm | after | 20 (29) | 20 (29) | 54 (62) | 121 (129) | 0 % |
| menu cold | main | 105 (111) | 105 (111) | 105 (117) | 259 (268) | 0 % |
| menu cold | port | 79 (81) | 79 (81) | 78 (81) | 128 (130) | 0 % |
| menu cold | before | 60 (65) | 60 (65) | 60 (63) | 111 (128) | 0 % |
| menu cold | after1 | 34 (47) | 34 (47) | 59 (62) | 126 (132) | 0 % |
| menu cold | after | 37 (45) | 37 (45) | 59 (65) | 127 (132) | 0 % |
| omnibox warm | main | 83 (94) | 83 (105) | 76 (93) | 212 (241) | 0 % |
| omnibox warm | port | 27 (30) | 64 (71) | 71 (75) | 195 (201) | 100 % |
| omnibox warm | before | 27 (33) | 58 (64) | 57 (62) | 192 (198) | 100 % |
| omnibox warm | after1 | 25 (33) | 25 (33) | 58 (66) | 56 (65) | 0 % |
| omnibox warm | after | 28 (33) | 28 (33) | 55 (61) | 58 (79) | 0 % |
| omnibox cold | main | 122 (150) | 122 (150) | 118 (146) | 255 (269) | 0 % |
| omnibox cold | port | 36 (37) | 71 (84) | 80 (83) | 206 (215) | 100 % |
| omnibox cold | before | 38 (59) | 68 (74) | 59 (67) | 203 (208) | 100 % |
| omnibox cold | after1 | 41 (44) | 41 (44) | 58 (63) | 61 (64) | 0 % |
| omnibox cold | after | 43 (55) | 43 (55) | 58 (69) | 59 (71) | 0 % |
| password warm | main | 114 (123) | 114 (123) | 114 (122) | 697 (715) | 0 % |
| password warm | port | 17 (29) | 63 (74) | 66 (74) | 655 (673) | 100 % |
| password warm | before | 21 (27) | 52 (58) | 51 (58) | 653 (664) | 100 % |
| password warm | after1 | 19 (43) | 19 (43) | 50 (57) | 651 (675) | 0 % |
| password warm | after | 19 (30) | 19 (30) | 50 (58) | 662 (673) | 0 % |
| password cold | main | 127 (156) | 127 (156) | 126 (155) | 717 (751) | 0 % |
| password cold | port | 35 (42) | 71 (77) | 71 (77) | 665 (673) | 100 % |
| password cold | before | 35 (40) | 53 (63) | 52 (63) | 660 (666) | 100 % |
| password cold | after1 | 38 (48) | 38 (48) | 54 (61) | 663 (678) | 0 % |
| password cold | after | 38 (50) | 38 (50) | 55 (63) | 668 (681) | 0 % |
| shield warm | main | 123 (128) | 123 (128) | 117 (125) | 608 (618) | 0 % |
| shield warm | port | 37 (38) | 74 (86) | 77 (80) | 564 (572) | 90 % |
| shield warm | before | 37 (37) | 61 (74) | 59 (62) | 563 (566) | 90 % |
| shield warm | after1 | 37 (39) | 37 (39) | 61 (66) | 583 (587) | 0 % |
| shield warm | after | 37 (49) | 37 (49) | 58 (64) | 580 (586) | 0 % |
| shield cold | main | 145 (163) | 145 (163) | 137 (150) | 635 (654) | 0 % |
| shield cold | port | 63 (63) | 100 (103) | 92 (99) | 583 (591) | 90 % |
| shield cold | before | 55 (63) | 86 (86) | 78 (80) | 589 (595) | 90 % |
| shield cold | after1 | 62 (62) | 62 (62) | 75 (83) | 596 (615) | 0 % |
| shield cold | after | 62 (63) | 62 (63) | 73 (81) | 597 (604) | 0 % |
| lock warm | main | 121 (134) | 121 (134) | 117 (141) | 610 (633) | 0 % |
| lock warm | port | 32 (32) | 78 (84) | 76 (81) | 564 (569) | 40 % |
| lock warm | before | 32 (42) | 61 (63) | 53 (61) | 559 (569) | 40 % |
| lock warm | after1 | 31 (41) | 31 (41) | 56 (62) | 579 (583) | 0 % |
| lock warm | after | 41 (52) | 41 (52) | 57 (63) | 581 (587) | 0 % |
| lock cold | main | 127 (142) | 127 (142) | 125 (140) | 621 (632) | 0 % |
| lock cold | port | 58 (62) | 92 (95) | 88 (94) | 579 (582) | 40 % |
| lock cold | before | 61 (64) | 77 (85) | 72 (76) | 579 (594) | 40 % |
| lock cold | after1 | 54 (63) | 54 (63) | 75 (83) | 600 (609) | 0 % |
| lock cold | after | 62 (63) | 62 (63) | 74 (81) | 599 (603) | 0 % |

### headless Weston (Wayland)

| kind | build | veil off (trace) | shown | surface_drawn sent | animation end (trace) |
|---|---|---:|---:|---:|---:|
| menu warm | main | 122 (124) | 73 (76) | 105 (108) | 282 (290) |
| menu warm | port | 74 (75) | 22 (25) | 57 (58) | 225 (239) |
| menu warm | before | 41 (53) | 20 (23) | 36 (39) | 91 (93) |
| menu warm | after1 | 41 (52) | 20 (23) | 36 (38) | 108 (124) |
| menu warm | after | 41 (52) | 20 (24) | 36 (40) | 108 (124) |
| menu cold | main | 137 (140) | 91 (97) | 120 (125) | 313 (323) |
| menu cold | port | 76 (84) | 29 (35) | 57 (59) | 240 (243) |
| menu cold | before | 57 (62) | 24 (33) | 40 (49) | 106 (110) |
| menu cold | after1 | 67 (78) | 37 (42) | 55 (57) | 139 (143) |
| menu cold | after | 57 (62) | 24 (33) | 40 (48) | 123 (127) |
| omnibox warm | main | 116 (125) | 66 (75) | 99 (108) | 232 (241) |
| omnibox warm | port | 73 (76) | 18 (22) | 56 (58) | 191 (192) |
| omnibox warm | before | 50 (59) | 16 (31) | 33 (48) | 190 (192) |
| omnibox warm | after1 | 53 (67) | 19 (32) | 35 (49) | 36 (50) |
| omnibox warm | after | 58 (65) | 24 (31) | 41 (47) | 42 (48) |
| omnibox cold | main | 128 (130) | 82 (85) | 111 (113) | 259 (263) |
| omnibox cold | port | 80 (83) | 34 (35) | 62 (65) | 195 (198) |
| omnibox cold | before | 62 (67) | 33 (35) | 49 (52) | 195 (199) |
| omnibox cold | after1 | 79 (80) | 47 (53) | 60 (64) | 60 (65) |
| omnibox cold | after | 67 (69) | 34 (34) | 50 (51) | 51 (52) |
| password warm | main | 140 (157) | 91 (107) | 123 (139) | 306 (322) |
| password warm | port | 74 (77) | 21 (23) | 57 (58) | 224 (238) |
| password warm | before | 40 (41) | 20 (21) | 37 (38) | 224 (224) |
| password warm | after1 | 41 (56) | 20 (24) | 37 (40) | 38 (40) |
| password warm | after | 40 (51) | 20 (22) | 37 (39) | 37 (39) |
| password cold | main | 155 (174) | 110 (129) | 138 (157) | 327 (356) |
| password cold | port | 73 (76) | 25 (30) | 56 (58) | 239 (242) |
| password cold | before | 57 (59) | 27 (29) | 44 (45) | 240 (242) |
| password cold | after1 | 64 (74) | 30 (39) | 47 (57) | 48 (58) |
| password cold | after | 61 (66) | 28 (33) | 44 (50) | 45 (51) |
| shield warm | main | 151 (160) | 102 (111) | 134 (142) | 641 (657) |
| shield warm | port | 27 (77) | 22 (24) | 60 (61) | 542 (556) |
| shield warm | before | 42 (54) | 22 (24) | 38 (40) | 543 (559) |
| shield warm | after1 | 42 (59) | 23 (25) | 39 (42) | 559 (575) |
| shield warm | after | 43 (61) | 23 (33) | 38 (49) | 559 (575) |
| shield cold | main | 170 (180) | 129 (143) | 153 (166) | 666 (687) |
| shield cold | port | 92 (99) | 41 (46) | 74 (82) | 574 (581) |
| shield cold | before | 77 (82) | 39 (51) | 57 (63) | 572 (579) |
| shield cold | after1 | 80 (99) | 53 (57) | 64 (77) | 596 (609) |
| shield cold | after | 65 (81) | 38 (39) | 54 (57) | 579 (588) |
| lock warm | main | 143 (166) | 94 (110) | 125 (141) | 626 (641) |
| lock warm | port | 75 (77) | 22 (23) | 60 (60) | 543 (558) |
| lock warm | before | 48 (69) | 23 (36) | 39 (51) | 550 (560) |
| lock warm | after1 | 43 (53) | 22 (24) | 37 (39) | 560 (560) |
| lock warm | after | 43 (59) | 22 (24) | 38 (40) | 560 (574) |
| lock cold | main | 157 (170) | 113 (128) | 140 (154) | 655 (664) |
| lock cold | port | 96 (99) | 43 (50) | 75 (79) | 574 (580) |
| lock cold | before | 77 (81) | 47 (51) | 58 (63) | 574 (579) |
| lock cold | after1 | 80 (90) | 53 (56) | 63 (73) | 595 (605) |
| lock cold | after | 72 (80) | 40 (50) | 55 (62) | 588 (595) |

## Where the time went

Warm menu on Xvfb, median ms from the input (`run.json`, `stages`):

| step | main | port | before | after |
|---|---:|---:|---:|---:|
| input in the UI page | 0.8 | 0.8 | 1.2 | 1.3 |
| open command sent | 1.8 | 2.0 | 2.6 | 2.7 |
| state with the menu received | 3.9 | 4.0 | 5.3 | 4.9 |
| sizes sent (layout) | 5.5 | 5.6 | 7.0 | 6.9 |
| surface message received | 32.0 | 6.9 | 8.0 | 8.1 |
| show_surface sent (veil drawn) | 35.6 | 7.7 | 8.6 | 9.6 |
| surface at its size, shown | 46.0 | 21.0 | 17.2 | 20.3 |
| surface_drawn sent | 77.6 | 52.7 | 32.3 | 36.6 |
| veil off, frame drawn (trace) | 96.3 | 71.2 | 51.6 | 53.9 |

- **main (`0252278`)**: the UI page received the surface only after every snapshot of
  the views under the menu had arrived (whole-view PNGs, 25 ms on Xvfb, more on
  Wayland, where an idle window draws no frame to complete them), then waited for its
  size on the window and two fixed frames before telling the browser to lift the veil;
  the browser's next frame showed the menu about 20 ms later. The menu's 200 ms spring
  had started under the veil. The fixed 400 ms snapshot deadline fired three times in a
  full smoke run.
- **port / before**: `09e5636` sends the surface at once and the snapshots after it
  (the surface message now arrives 1-2 ms after the sizes); the port still waited two
  frames before `surface_drawn`, main after the merge (before) waits one. What remains
  is the move and resize of the surface by CEF Views (`show_surface` to `shown`: 6-20
  ms), one frame, and the browser frame that lifts the veil (about 20 ms). The 400 ms
  snapshot deadline still fires a few times in a full smoke run, but nothing waits for
  it any more. Until the snapshots arrive the veil was a plain
  rectangle of the window colour, and the suggestions, the password dropdown and the
  cards showed it for two or three frames before their contents ("max flash" 40-100 %).
  The suggestions' veil was also drawn for a size the surface no longer had (it grows
  as rows arrive) on every open: "cannot show the menu surface's veil", and the surface
  moved without one.
- **after**: the veil draws each panel's box, so the box is on screen with the veil's
  first frame, and the boxes no longer fade in, so the surface's first frame matches
  the veil. A stale veil no longer moves the surface. Rows arrive when the veil goes, at
  the same time as before.
- `after1-*` are the first runs of this change, before `d1c91a2`: a new canvas per veil
  cost the first opening after a launch 5-10 ms more on Wayland. They are kept as
  measured.

Not found: no window is created per use (the surface is opened once and kept), no
synchronous layout read or long task in the path took more than 1-2 ms, and the input
reaches the UI page within 1-2 ms.

## Not measured

- Windows; a real Wayland session (Hyprland), where an idle window draws no frames and
  the snapshots take 170-200 ms (now off the path, but they still fill the panels'
  corners and the room beside a submenu late); the time to the screen on Wayland, which
  headless Weston cannot report; a release build.
- The address suggestions are frosted glass: their tint changes when the snapshots
  under them arrive, one to three frames after they show (the "step back" in the after
  runs). Corners of the cards (radius 14-16 px) show the window colour until then.
