# Servo as a replacement for CEF: spike evaluation

- Date: 2026-12-01. Branch `spike/servo-engine` (from origin/main `d4fbae9`); not for merging.
- Servo evaluated: the `servo` crate 0.8.0 from crates.io (published 2026-11-07, tag v0.8.0),
  features `default_web_features` + `media-gstreamer`, embedded in the prototype
  `spike/servo-shell/` (its own `[workspace]`; the browser's workspace is unaffected).
- Our browser: `cef` =158.0.0, `target/release/browser` from the main checkout (built
  2026-11-29 23:48; its exact commit was not recorded: "main as of 2026-11-29").
- Machine: Arch Linux, kernel 7.1.9, 16 threads, 31 GB RAM, 15.5 GB zram (zstd); Xvfb at
  1280x800 with Mesa llvmpipe (no GPU). Other agents were building and testing on the same
  machine throughout, so every number here is an **observation, not a result** under the
  protocol in `results/README.md`.
- Evidence (screenshots, logs, JSON, scripts) is in `spike/servo-shell/evidence/` (not
  committed; copied next to this file's scratchpad copy).

## 1. Verdict: **No** (do not switch); revisit as "not yet" only when the security items in section 9 close

Switching today would weaken Chromium protections that the project rules forbid weakening. That alone decides
it. Compatibility, memory and effort point the same way.

Deciding factors, in order of weight:

1. **There is no working content-process sandbox on our platform and none at all on
   Windows.** Servo runs in one process by default (`Opts::default()`: `multiprocess: false`,
   `sandbox: false`,
   [opts.rs](https://github.com/servo/servo/blob/v0.8.0/components/config/opts.rs#L248-L254)).
   With `--multiprocess --sandbox` in the prototype on this machine, **every sandboxed content
   process was killed by seccomp (SIGSYS) on a `prlimit64` call before it loaded anything; the
   tab stayed blank and the embedder got no crash notification** (section 5.2; reproduced after
   a reboot; kernel audit records `sig=31 syscall=302`). The kill happens inside Servo's
   `run_content_process` (`create_sandbox()` runs before `script::init()`), so it is not caused
   by the embedder. Cause: Servo v0.8.0 (the crate and Servo's own workspace lockfile) uses
   `gaol` 0.2.1 from crates.io, released 2019-10-16, whose seccomp allowlist predates
   `openat`, `newfstatat`, `prlimit64`, `clone3` and `rseq`. gaol's master branch (last
   commit 2024-11-30) has those syscalls but was never released
   ([servo/gaol](https://github.com/servo/gaol)). A Servo maintainer calls gaol "basically
   unmaintained" ([#12868](https://github.com/servo/servo/issues/12868), comment of
   2026-03-23; the issue "Enable sandboxing and multiprocess by default" is open since 2016).
   Servo has no sandbox code for Windows, Linux on ARM or RISC-V
   ([sandboxing.rs](https://github.com/servo/servo/blob/v0.8.0/components/constellation/sandboxing.rs)).
   By contrast, our CEF renderers on the same machine run with seccomp-bpf (`Seccomp: 2`),
   `NoNewPrivs`, their own user/PID/network namespaces (section 5.2).
2. **Site isolation exists only in multiprocess mode, and its enforcement is unproven.**
   Content processes are per registrable domain per browsing-context group
   ([constellation.rs L246-L256](https://github.com/servo/servo/blob/v0.8.0/components/constellation/constellation.rs#L246-L256));
   we observed three content processes for a page with two cross-site iframes. But network,
   storage, compositing and WebGPU stay in the main process
   ([architecture](https://book.servo.org/design-documentation/architecture.html)); a
   maintainer is "not confident we enforce origin checks at the IPC layer for messages that
   should be origin-bound" ([#20567](https://github.com/servo/servo/issues/20567), the open
   process-isolation/Spectre metabug); CORB/ORB
   ([#25657](https://github.com/servo/servo/issues/25657)) and COOP
   ([#49580](https://github.com/servo/servo/issues/49580)) are not implemented; multiprocess
   is not tested in CI ([#33057](https://github.com/servo/servo/issues/33057)).
3. **The project does not claim fitness for general browsing.** "Servo is provided AS IS and
   no specific guarantees are given, including security guarantees"; "The risk profile of
   using Servo in an app to render known, trusted content is very different from using Servo
   as a browser to render arbitrary content"
   ([LTS page](https://book.servo.org/embedding/lts-release.html)). The README calls it a
   "prototype web browser engine". Five high-severity advisories were published on
   2026-11-04: two iframe-sandbox bypasses (CVE-2026-61713, CVE-2026-61715), two
   AddressSanitizer findings (a heap-use-after-free and a SEGV in SpiderMonkey's GC code) and
   a privileged prefs API exposed to web content
   ([advisories](https://github.com/servo/servo/security/advisories)).
4. **Our two product pillars have no engine support.** Memory: no freeze, discard or purge
   API, no per-tab process or PID; the governor/cgroup/zram design would be switched off, not
   ported. Anti-infostealer: no per-container storage partitions (internally one public and
   one private partition; web views created by the embedder are always public,
   `constellation.rs`: `let is_private = false;`) and no isolated worlds for the login
   autofill injection.
5. **Compatibility is far behind** (section 4): of 32 sites, 17 work in Servo against 29 in
   CEF; MSE, EME and WebRTC are missing; Servo's own WPT score is 67 %.
6. **Memory is not better** (section 6): single-process Servo held about 2.9 times the
   resident anonymous memory of our browser on the same 20 tabs (observation).
7. **API churn.** Monthly releases with expected breaking changes; LTS is best effort,
   about 9 months, security fixes only.

## 2. What a switch would lose (security, stated plainly)

| Protection | CEF 158 today | Servo 0.8 |
|---|---|---|
| Renderer sandbox on Linux (observed here) | seccomp-bpf, NoNewPrivs, user/PID/net namespaces, on by default | off by default; when enabled, kills every content process (gaol 0.2.1) |
| Sandbox on Windows (from code/docs) | CEF bootstrap sandbox (`crates/winmain`) | none |
| Process per site (observed here) | always | only with opt-in multiprocess (not tested in CI) |
| Network/GPU/storage out of the renderer (observed here / docs) | separate network, storage, GPU processes | all in the main process |
| CORB/ORB, COOP (from code/docs) | yes | missing |
| Security response | Chromium's process and release cadence | `SECURITY.md` is one line; first CVEs published 2026-11-04; LTS "no specific guarantees" |
| Memory safety | C++ (mitigated by sandbox) | Rust for most of the engine, but SpiderMonkey (C++) runs in the content process, and ASan findings exist |

Rust memory safety does not compensate: the JavaScript engine (V8 in CEF, SpiderMonkey in
Servo), the largest attack surface, is C++ in both, and without a sandbox a renderer exploit is a full user-level compromise,
which is exactly what our infostealer threat model must contain.

## 3. Facts from primary sources (status in 0.8.0)

API facts were read from the crate source at 0.8.0 (docs.rs failed to build 0.8.0:
[builds](https://docs.rs/crate/servo/0.8.0/builds)).

| Area | Status | Key fact and source |
|---|---|---|
| Latest version | 0.8.0 | 2026-11-07 on [crates.io](https://crates.io/crates/servo); [release v0.8.0](https://github.com/servo/servo/releases/tag/v0.8.0). Also an LTS line 0.1.x (0.1.4, 2026-10-02) |
| Release policy | monthly, breaking | "breaking changes in the regular monthly releases are expected" ([0.1.0 post](https://servo.org/blog/2026/04/13/servo-0.1.0-release/)). 0.6: `MouseButton` variants renamed, `toggle_sampling_profiler` removed, web features moved behind Cargo features; 0.7: `WebView::set_throttled` removed, multiprocess became a Cargo feature; 0.8: prefs renamed/removed ([September](https://servo.org/blog/2026/11/05/september-in-servo/), [October](https://servo.org/blog/2026/11/25/october-in-servo/)). "If you use a preference that doesn't exist servo will panic" ([LTS](https://book.servo.org/embedding/lts-release.html)) |
| LTS | partial | new branch every 6 months, ~9 months, security fixes only, best effort ([LTS](https://book.servo.org/embedding/lts-release.html)) |
| Window / views | supported (no toolkit) | several `WebView`s share one `RenderingContext`; the embedder shows/hides/paints them and owns the window (winit in the example, winit + egui in servoshell); [webview.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview.rs), [winit_minimal.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/examples/winit_minimal.rs) |
| Multiple webviews (tabs) | supported | verified in the prototype (section 5.1) |
| Input | supported | `WebView::notify_input_event` (keyboard, mouse, wheel, touch, IME, editing); [webview.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview.rs) |
| Navigation delegates | supported | `request_navigation`, `request_unload`, `notify_url_changed`, `notify_history_changed`, `notify_load_status_changed`; [webview_delegate.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview_delegate.rs) |
| Downloads | **missing** | no type or callback in the crate ([webview_delegate.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview_delegate.rs), [webview.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview.rs)); [#43936](https://github.com/servo/servo/issues/43936) closed as duplicate; PRs [#50284](https://github.com/servo/servo/pull/50284), [#50286](https://github.com/servo/servo/pull/50286) closed unmerged |
| Permission prompts | supported | `request_permission`, 13 `PermissionFeature`s; [webview_delegate.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview_delegate.rs) |
| Dialogs | supported | `EmbedderControl::SimpleDialog` (alert, confirm, prompt), select/color/file pickers, `request_authentication`; [webview_delegate.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview_delegate.rs) |
| Popups | supported | `request_create_new` (the prototype opens them as tabs); [webview_delegate.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview_delegate.rs) |
| Context menus | partial | `EmbedderControl::ContextMenu` with a fixed set of 11 actions; no custom items, no spell-check; [embedder_controls.rs](https://github.com/servo/servo/blob/v0.8.0/components/shared/embedder/embedder_controls.rs) |
| Find in page | **missing** | [#49921](https://github.com/servo/servo/issues/49921) open |
| Zoom | supported | `set_page_zoom`, `adjust_pinch_zoom`; [webview.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview.rs) |
| DevTools | partial | subset of the **Firefox** protocol, server off by default ([book](https://book.servo.org/contributing/devtools.html)); no CDP |
| Cookies / site data | supported (per instance) | `SiteDataManager`: list/clear site data, get/set/clear cookies; [site_data_manager.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/site_data_manager.rs) |
| Storage partitions per container | **missing** | only public + private resource/storage threads ([event_loop.rs](https://github.com/servo/servo/blob/v0.8.0/components/constellation/event_loop.rs)); web views created by the embedder are always public (`let is_private = false;` in [constellation.rs](https://github.com/servo/servo/blob/v0.8.0/components/constellation/constellation.rs)); no issue found |
| Request interception (ad blocker) | supported | `load_web_resource`: URL, method, headers, destination, main-frame flag; `intercept()` + `cancel()`; [webview_delegate.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/webview_delegate.rs) |
| Custom schemes | supported | `ServoBuilder::protocol_registry`; [servo.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/servo.rs) |
| User agent, proxy | supported (prefs) | `user_agent`, `network_http_proxy_uri`, `network_https_proxy_uri`; [prefs.rs](https://github.com/servo/servo/blob/v0.8.0/components/config/prefs.rs) |
| User scripts / styles | supported (main world) | `UserContentManager`; no isolated worlds; [user_content_manager.rs](https://github.com/servo/servo/blob/v0.8.0/components/servo/user_content_manager.rs) |
| Process model | single process by default | content processes per site only with opt-in multiprocess; network, storage, compositor, WebGPU in the main process ([architecture](https://book.servo.org/design-documentation/architecture.html)) |
| Sandbox | **off; broken on current Linux; none on Windows/ARM** | section 1; [#36907](https://github.com/servo/servo/issues/36907) (ARM macOS), [#12791](https://github.com/servo/servo/issues/12791), [#12840](https://github.com/servo/servo/issues/12840) |
| Site isolation | partial | per-site processes in multiprocess mode; CORB/COOP missing; [#20567](https://github.com/servo/servo/issues/20567) |
| Memory APIs | partial | `create_memory_report`, `about:memory`; hidden web views are throttled ([#39923](https://github.com/servo/servo/pull/39923)); no purge/discard/freeze; zygote/forkserver not implemented ([#48185](https://github.com/servo/servo/issues/48185)) |
| Media / codecs | partial | GStreamer via the opt-in `media-gstreamer` feature; codecs are whatever GStreamer plugins the system has ([embedding overview](https://book.servo.org/embedding/overview.html)) |
| MSE | **missing** | [#22416](https://github.com/servo/servo/issues/22416) (open roadmap issue) |
| EME / Widevine | **missing** | [#27623](https://github.com/servo/servo/issues/27623); nothing found on Widevine |
| WebRTC | **missing** (pref off) | [#41396](https://github.com/servo/servo/issues/41396) |
| WebGL / WebGPU | partial | WebGL 1 on; WebGL 2 and WebGPU behind prefs; wgpu in the main process ([WebGPU design](https://book.servo.org/design-documentation/webgpu.html)) |
| Accessibility | partial (pref off) | AccessKit; `accessibility_enabled` defaults to false; Orca support open ([#47799](https://github.com/servo/servo/issues/47799)); [embedder docs](https://book.servo.org/design-documentation/accessibility/for-embedders.html) |
| IME / Wayland | partial | winit-based; open IME bugs ([#37191](https://github.com/servo/servo/issues/37191), [#42061](https://github.com/servo/servo/issues/42061)); Wayland HiDPI panic ([#30826](https://github.com/servo/servo/issues/30826)) |
| Windows | partial | supported platform per the README; no sandbox ([sandboxing.rs](https://github.com/servo/servo/blob/v0.8.0/components/constellation/sandboxing.rs)) |
| WebExtensions | **missing** | [#49799](https://github.com/servo/servo/issues/49799) closed without implementation |
| Web platform tests | 67.24 % | Servo's dashboard, run of 2026-11-28 ([servo.org/wpt](https://servo.org/wpt/)); service workers, IndexedDB, WebGL 2, WebGPU, WebRTC, notifications, accessibility are off by default ([prefs.rs](https://github.com/servo/servo/blob/v0.8.0/components/config/prefs.rs)) |
| Governance | — | Linux Foundation Europe project; funded by donations and NLnet grants ([governance](https://github.com/servo/project/blob/main/governance/README.md)) |

Two practical findings from building against the crate:

- `default_web_features` (WebCrypto, WebGL, WebGPU, WebXR) is **not** in the crate's default
  features. Built with the defaults, `crypto.subtle` is missing and Outlook, LinkedIn and
  Netflix showed error pages (first screenshot round; Outlook's error was
  `BrowserAuthError: crypto_nonexistent`). The evaluation uses a build with the feature on.
- `Opts::hard_fail` defaults to true: a panic in any engine thread exits the whole program
  (servoshell turns it off; [opts.rs](https://github.com/servo/servo/blob/v0.8.0/components/config/opts.rs#L33-L35)).

## 4. Compatibility (observations)

Method: each site was loaded once per engine in a fresh process (CEF on a fresh throwaway
profile), on a private Xvfb, screenshot after 25 s, no interaction, no login. Grades:
**works** = main content renders and looks usable; **degraded** = main content present but
visibly wrong or a key component missing; **broken** = main content not usable (error page,
blank, or blocked). "Server block" marks a bot/firewall wall served by the site, which is not
a rendering failure but still stops a user. Viewports differ: CEF's page area is about
1020 px wide (our sidebar takes the rest), Servo's is 1280 px. Servo prefs were defaults
(service workers, IndexedDB off). Consent dialogs appear for both engines (EU IP) and are
graded as part of the page. Screenshots: `evidence/shots/{cef,servo}/NN.png`, side by side in
`evidence/pairs/NN.png`.

| # | Site | CEF 158 | Servo 0.8 | What breaks in Servo |
|---|---|---|---|---|
| 01 | youtube.com | works | **broken** | network error page: HTTP/2 stream reset (`PROTOCOL_ERROR`, raised by Servo's hyper/h2 client) |
| 02 | github.com/torvalds/linux | works | degraded | file list without commit messages, releases/contributors stay skeletons, logo missing |
| 03 | en.wikipedia.org | works | works | icons drawn as black squares (CSS masks) |
| 04 | nytimes.com | works | **broken** | server block: "confirm that you are human" |
| 05 | theverge.com | works | works | — |
| 06 | edition.cnn.com | works | degraded | logo missing, media boxes black |
| 07 | amazon.com | works | works | — |
| 08 | stackoverflow.com/questions | works | works | — |
| 09 | developer.mozilla.org | works | degraded | icons as black squares; visually-hidden "(external)" labels drawn over text |
| 10 | google.com/maps | consent page | consent page | inconclusive: the map was not reached in either |
| 11 | vscode.dev | works | **broken** | server block: "The request is blocked." |
| 12 | excalidraw.com | works | degraded | hand-drawn web font not applied to most text (canvas not exercised) |
| 13 | app.diagrams.net | works | **broken** | shape library and toolbar icons missing; editor unusable |
| 14 | twitch.tv | degraded | degraded | CEF: "not supported in this browser (Error #4000)", our CEF build has no proprietary codecs; Servo: player stays black (no MSE) |
| 15 | imdb.com | works | degraded | hero carousel image missing, layout gaps |
| 16 | bbc.com/news | works | works | — |
| 17 | figma.com | works | **broken** | site error page "temporary technical issue" |
| 18 | discord.com | works | works | — |
| 19 | medium.com | works | works | — |
| 20 | reddit.com/r/programming | **broken** (server block: "Prove your humanity") | works | — (single sample; bot walls vary by run) |
| 21 | google.com | works | works | — |
| 22 | accounts.google.com | works | works | rendering only; sign-in not attempted |
| 23 | docs.google.com (sign-in) | works | works | rendering only |
| 24 | x.com | works | works | one button icon missing |
| 25 | paypal.com/signin | works | **broken** | server block: "Confirm you're human" |
| 26 | facebook.com | works | works | — |
| 27 | linkedin.com | works | works | (broken without WebCrypto) |
| 28 | netflix.com | works | works | (broken without WebCrypto) |
| 29 | outlook.live.com | works | **broken** | only banner and footer render |
| 30 | duckduckgo.com | works | works | — |
| 31 | elpais.com | works | works | — |
| 32 | bing.com | works | degraded | news carousel and logo missing |
| UI | our UI page (`crates/app/ui/dist/index.html`) | works (real UI) | degraded | see below |

Totals over the 32 sites: **CEF 29 works, 1 degraded, 1 broken (server block),
1 inconclusive; Servo 17 works, 7 degraded, 7 broken (3 of them server blocks),
1 inconclusive.** Bot walls are not deterministic; the Servo-only blocks (NYT, PayPal,
vscode.dev) appeared in all three Servo runs (two before a machine reboot, whose files were lost with `/tmp`, and the stored one), which suggests fingerprinting of the
unknown engine/user agent (not verified, e.g. with a Firefox user agent).

**Our UI page in Servo.** Without the CEF message router the page renders nothing in either
engine, so a real state captured from our browser over DevTools was replayed by a stub
`cefQuery`, allowed by hash in the page's own Content-Security-Policy (CSP kept, stub placed
after it; `dist` is the main checkout's build of 2026-11-29 22:33). Servo honoured the CSP
hashes, ran the SolidJS code, and laid out the sidebar correctly (cards, address field, tab
row, workspace bar). Defects: SVG icons drawn black instead of in the text colour, the
progress ring drawn as a filled black disc, and the "open … min" duration computed as
"498 922 h" (cause not investigated). Pairs: `evidence/test/ui-pair.png`,
`evidence/test/cef-ui-stub-in-tab.png`, `evidence/test/servo-ui-stub.png`.

## 5. Prototype

### 5.1 What it does (verified)

`spike/servo-shell/src/main.rs` (549 lines): winit window, one `WindowRenderingContext`,
several `WebView`s of which only the active one is shown and painted; URL(s) or local paths
from argv or `--urls-file`; keys Ctrl+Tab / Ctrl+Shift+Tab / Ctrl+1..9 / Ctrl+T / Ctrl+W /
Ctrl+R / Alt+Left/Right; keyboard, mouse and wheel forwarded to the active tab; popups open as
tabs; permission requests denied (fail closed); `--multiprocess`, `--sandbox`, `--profile`.
Release build: 13 m 42 s cold (870 crates) without `default_web_features` (161 MB binary);
adding that feature took another 6 m 38 s and gives a 190 MB binary (no debug info) that
links GStreamer.

Keyboard tab switching on Xvfb (xdotool), window titles after each key
(`evidence/keys-observation.txt`):

```
start: servo-shell [1/3] Example Domain
after ctrl+Tab: servo-shell [2/3] Servo (software) - Wikipedia
after ctrl+3: servo-shell [3/3] Wikipedia
after ctrl+w: servo-shell [2/2] Servo (software) - Wikipedia
after ctrl+shift+Tab: servo-shell [1/2] Example Domain
```

### 5.2 Process and sandbox state (observation, `evidence/sandbox-observation.txt`)

Page with two cross-site iframes (example.org, wikipedia.org) in a `file://` top document:

```
servo-shell --multiprocess            main + 3 content processes; Seccomp 0, no namespaces
servo-shell --multiprocess --sandbox  content process State=Z (killed), blank window;
                                      kernel audit: sig=31 (SIGSYS) syscall=302 (prlimit64)
CEF browser                           4 renderers + storage service: Seccomp 2, NoNewPrivs 1,
                                      own user/pid/net namespaces; GPU and network processes
                                      NoNewPrivs 1
```

## 6. Memory (observation, not a result)

Same 20-tab set (`tools/bench/tabsets/mixed-20.txt`), same accounting as
`tools/bench/memory.mjs`: PSS from `/proc/<pid>/smaps_rollup` summed over every descendant
of the launched process after the tabs loaded, a 45 s settle and a 30 s idle window. Our
browser was measured with `memory.mjs` itself; Servo with a script that mirrors it
(`evidence/scripts/measure-servo.mjs`). Runs back to back, right after a reboot, Xvfb +
llvmpipe; other agents' builds raised the load average from 7.6 (CEF run) to 13 and 19
(Servo runs), and the system started swapping during the multiprocess Servo run.

| Engine, mode | Processes | PSS total | Pss_Anon + Pss_Shmem | SwapPss (uncompressed) | anon + shmem + SwapPss | Pss_File |
|---|---|---|---|---|---|---|
| CEF 158, our browser (20 live tabs, 19 frozen by the governor, 0 discarded, 0 swapped) | 36 | 2253 MB | 2004 MB | 0 MB | **2004 MB** | ~250 MB |
| Servo 0.8, single process (default; no sandbox) | 1 | 7316 MB | 5787 MB | 103 MB | **5890 MB** | 1529 MB |
| Servo 0.8, multiprocess (no sandbox) | 33 | 3135 MB | 1815 MB | 5048 MB | **6863 MB** | 1321 MB |

- **The configuration that would be shipped, multiprocess with a sandbox, could not be
  measured: it does not run** (section 5.2). Neither measured Servo mode has the
  protection our CEF numbers include.
- The last column adds swapped memory back uncompressed, so runs with and without swap
  compare; on these observations Servo held about 2.9x (single process) to 3.4x
  (multiprocess) the anonymous memory of our browser.
- Caveats: with llvmpipe, WebRender's textures live in Servo's process memory, where a GPU
  would hold some of them; CEF's GPU process also renders in software here. Our numbers
  include the governor freezing 19 background tabs (no discard, no reclaim happened); Servo
  only throttles hidden web views. One run each, noisy machine.
- Files: `evidence/memory-cef/results/cef-mixed20-observation-2026-12-01/run.json`,
  `evidence/memory/servo-*-mixed20-observation.json` (the single-process file's totals were
  recomputed after fixing a double count of the root process; per-process values are as
  measured).

## 7. Engine boundary inventory (our code)

Counted over `crates/` at `d4fbae9`. Line counts are exact (`wc -l`); "coupled" counts are
estimates: **L** = non-comment, non-test lines naming a CEF identifier; **U** = L plus every
line inside a `wrap_*!` handler body. `shell.rs` does `use cef::*` and every `shell/**`
module `use super::*`, so a plain grep for `cef::` misses files. Spot-checked with `wc -l`:
`shell/window.rs` 382, `shell/handlers/download.rs` 319, `scope.rs` 491, `shell/overlay.rs`
756, `logins/inject.rs` 415 (all match).

**Totals: 71 files, 19,486 lines in the CEF namespace; 1,623 (L) to 3,819 (U) lines touch
CEF directly; about 3,000 more lines import nothing from CEF but depend on Chromium**
(cgroups per renderer, `/proc` renderer discovery, the libcef allocator hook,
switches/features/prefs, CDP, the DevTools frontend, the Windows bootstrap). For scale:
`crates/app/src` is 46,331 lines; the engine-independent crates (ipc, package, plugins,
vault) are 21,905; the modules marked "pure, tested" in `crates/app` are 14,229 (5,982 of
them tests).

| # | Concern | Files (lines / L / U) | CEF APIs used | Servo 0.8 equivalent |
|---|---|---|---|---|
| 1 | Startup, switches, subprocess entry | main.rs 40, lib.rs 404 (~40 real), app.rs 123/17/93, argv.rs 40; Chromium-only: tuning.rs 79, privacy.rs 829, guard.rs 900 | `api_hash`, `execute_process`, `Settings{root_cache_path, cache_path}`, `initialize`, `run_message_loop`, `App::on_before_command_line_processing`, `BrowserProcessHandler` | `ServoBuilder`, `Opts`, `Preferences`; `run_content_process` on `--content-process`. Switch/feature/pref lists have no Servo meaning; guard's dangerous-switch list would be replaced. |
| 2 | Window and views (CEF Views) | shell.rs, window.rs, layout.rs, split_view.rs, top_bar.rs, corner_masks.rs, state.rs, appearance.rs, preferences.rs — 2,099 / 305 / 542 | `window_create_top_level`, `WindowDelegate`, panels and box layout, `browser_view_create` (Alloy), `BrowserViewDelegate`, draggable regions, `OverlayController`, `post_task` (~35 uses) | **None.** No view toolkit: winit window + `RenderingContext`, the embedder composites web views. Layout, split view, drag regions, corners: our own compositor or a toolkit (servoshell uses egui). |
| 3 | Overlays and surface | overlay.rs 756, snapshots.rs 409, veil.rs 162, dropdown.rs 109 — 1,436 / 158 / 309; pure surface.rs 561 | `add_overlay_view`, label buttons, CDP `Page.captureScreenshot` | more web views or own drawing; `WebView::take_screenshot` exists |
| 4 | Tab client handlers | handlers/*.rs — 1,413 / 221 / 930 | LifeSpan, Load (error pages), Display, Keyboard, ContextMenu, JSDialog, Find, Download, Permission, Request/ResourceRequest, Audio | `WebViewDelegate` covers title/URL/favicon/status/load/popups/dialogs/permissions/auth/crash. **Missing: downloads, find, load-error codes (Servo serves its own error pages; replaceable as resources), audio start/stop, mute.** |
| 5 | Tabs | tab_views.rs 578, workspaces.rs 257 — 835 / 25 / 32 | browser views per tab | `WebView` per tab |
| 6 | UI ↔ Rust bridge | ui_page.rs, ui_page/browser.rs, renderer.rs, ui_state.rs, dispatch/** — 2,633 / 155 / 484 | `cefQuery` message router, persistent subscription, `extra_info`, `window.open` popups adopted as views, CDP `Runtime.evaluate(userGesture)` | no message router: custom scheme (`ProtocolRegistry`) for page → Rust, `evaluate_javascript` for Rust → page; isolation from web content must be re-proved. ~8k lines of UI TypeScript are engine-neutral apart from `cefQuery` and `window.open`. |
| 7 | Inspector dock | inspector/*.rs — 2,090 / 310 / 692; pure dock.rs 271, devtools.rs 392 | DevTools browser view, `CefServer` WebSocket relay, `execute_dev_tools_method`, Chromium's bundled frontend | Firefox protocol subset over TCP, no bundled frontend: drop the dock or rewrite |
| 8 | Process, cgroup, memory | tab_governor.rs 328 / 15 / 20; Chromium-only: scope.rs 491, memstat.rs 628, heap.rs 262, governor.rs 521, workers.rs 246 | `Page.setWebLifecycleState`, `ServiceWorker.stopWorker`, `on_before_child_process_launch`, libcef `__libc_free` | **None**: no lifecycle or PID API; per-site processes only in multiprocess mode, spawned by the constellation without an embedder hook |
| 9 | Request contexts, containers, cookies, certificates | privacy.rs 191, site_cards.rs 525, site_data.rs 412, lock.rs 148, `request_context()` ~45 — ~1,320 / ~130 / ~225 | `request_context_create_context(cache_path)` per container, per-context prefs, cookie visitor, `sslstatus()`/X509, CDP `Storage.*` | **Partial/missing**: one profile per `Servo` instance (`Opts::config_dir`), no per-container partition, `SiteDataManager` per instance, no TLS/certificate API for the lock card |
| 10 | Downloads | handlers/download.rs 319; pure downloads.rs 305 | `DownloadHandler` | **missing** |
| 11 | Permissions, prompts | permission.rs, jsdialog.rs, prompt_queue.rs 147; pure prompts.rs 231 | `on_show_permission_prompt`, media access, `on_jsdialog`, before-unload | `request_permission`, `SimpleDialog`, `request_unload`: supported |
| 12 | Find in page | find.rs 39, dispatch ~35 | `BrowserHost::find`, `on_find_result` | **missing** |
| 13 | Zoom | dispatch ~20; pure zoom.rs 85 | `set_zoom_level` | `set_page_zoom`: supported |
| 14 | Ad blocking | shield/inject.rs 275/58/58, shield.rs ~15 coupled; neutral lists.rs 410, cosmetic.rs 324 | `on_before_resource_load` + `ResourceType`; renderer messages + V8 for cosmetic CSS | `load_web_resource` + `cancel()`; `UserContentManager::add_stylesheet`; `adblock` crate unchanged |
| 15 | Logins autofill | logins/inject.rs 415, passwords/** ~3,000 (L 130, U 250) | renderer `on_context_created`, `wrap_v8_handler!`, process messages | user scripts in the main world only, no native binding or per-frame channel; needs a custom-scheme back-channel and a new security review |
| 16 | Context menus | menu.rs 465, menu/page.rs 160, menu/perform.rs 373 | `on_before_context_menu`, `run_context_menu`, `MenuModel` | fixed 11-action `ContextMenu`: partial |
| 17 | Suggestions | suggest.rs 572, shell/suggestions.rs 221 | `urlrequest_create` on a dedicated context | plain Rust HTTP client |
| 18 | Windows | winmain/src/lib.rs 139 | CEF `bootstrap.exe` sandbox entry | no Servo sandbox on Windows |

Test harnesses: `tools/e2e` (~5.3k lines) and `tools/bench` drive the browser over CDP;
Servo offers WebDriver and the Firefox protocol instead, so both would be rewritten.

## 8. Engine abstraction and work estimate

A swap needs two separations, not one: **engine** (web content) and **toolkit** (window,
views, overlays, compositing), because CEF Views is also our toolkit. Trait boundaries sized
to what our code uses (names illustrative):

```rust
trait Engine {                       // CEF: execute_process/initialize; Servo: ServoBuilder
    fn subprocess_entry(args: &[OsString]) -> Option<i32>;   // `--type=` / `--content-process`
    fn start(profile: &ProfilePaths, cfg: EngineConfig) -> Result<Self, EngineError>;
    fn create_partition(&self, kind: PartitionKind) -> Result<PartitionId, EngineError>;
    fn create_tab(&self, p: PartitionId, url: &Url, ev: Rc<dyn TabEvents>) -> Result<TabHandle, EngineError>;
    fn site_data(&self, p: PartitionId) -> &dyn SiteData;
    fn set_request_filter(&self, f: Arc<dyn RequestFilter>);
    fn register_scheme(&self, scheme: &str, h: Arc<dyn SchemeHandler>);
}
trait Tab {                          // CEF: Browser/BrowserHost; Servo: WebView
    fn load(&self, url: &Url); fn reload(&self); fn stop(&self); fn go_back(&self); fn go_forward(&self);
    fn set_zoom(&self, z: ZoomStep); fn set_muted(&self, m: bool); fn set_visible(&self, v: bool);
    fn find(&self, q: &FindQuery) -> Result<(), Unsupported>;          // Servo 0.8: Unsupported
    fn lifecycle(&self, s: Lifecycle) -> Result<(), Unsupported>;      // freeze/resume/discard
    fn processes(&self) -> Result<Vec<Pid>, Unsupported>;              // cgroup placement
    fn snapshot(&self) -> Result<Image, EngineError>;
    fn run_script(&self, s: &str) -> Result<(), EngineError>;
}
trait TabEvents { /* url, title, favicon, loading, load_failed, popup, permission, dialog,
                     context_menu, download (never called on Servo 0.8), crashed */ }
trait PageAgent { /* logins autofill and cosmetic filtering: install per frame + channel */ }
trait Toolkit   { /* window, view tree, overlays, input routing, IME, accessibility */ }
```

With Servo, `lifecycle` and `processes` return `Unsupported`, so the memory governor would be
disabled (failing visibly, as the project rules require), not ported.

Work packages (relative size S < M < L < XL; no calendar). "Upstream" = work in Servo that
is not under our control.

| WP | Content | Size | Upstream? |
|---|---|---|---|
| 0 | Extract the traits above while still on CEF; no behaviour change; e2e green | L | no |
| 1 | Toolkit replacing CEF Views: window, compositing web views and overlays, corners, split view, drag regions, focus/input, IME, AccessKit | XL | partly |
| 2 | Tab handlers onto `WebViewDelegate` | M | no |
| 3 | UI bridge on a custom scheme + `evaluate_javascript`; isolation tests | M | no |
| 4 | Per-container storage partitions | XL | **yes** (no issue found) |
| 5 | Downloads | L | **yes** |
| 6 | Find in page | M–L | **yes** (#49921) |
| 7 | Ad blocking via interception and user stylesheets | M | no |
| 8 | Logins autofill via user scripts + back-channel; security review | M | partly (no isolated worlds) |
| 9 | Memory governor: lifecycle, PIDs, cgroup placement | XL | **yes** |
| 10 | Inspector dock: drop (S) or rewrite for the Firefox protocol (L) | S–L | no |
| 11 | Security baseline: working default-on sandbox, multiprocess by default, CORB/ORB, COOP, IPC origin checks, a security response process | XL | **yes, not ours to do** |
| 12 | Windows (no Servo sandbox) | XL | **yes** |
| 13 | e2e and bench harnesses from CDP to WebDriver or own hooks | L | no |
| 14 | MSE, EME/Widevine, WebRTC | XL | **yes** |
| 15 | Tracking monthly breaking API changes, or pinning an LTS (~9 months) | ongoing M | — |

The packages that decide the verdict (4, 9, 11, 12, 14) are all upstream. Our own share
(0, 1, 2, 3, 7, 8, 13) is itself large: WP1 alone replaces about 3,500 lines of CEF Views
code with a compositor we would own.

## 9. What to watch to revisit

Revisit when **all of the first three** have happened:

1. Sandbox and multiprocess on by default, with a maintained sandbox implementation:
   [#12868](https://github.com/servo/servo/issues/12868); gaol release or replacement
   ([servo/gaol](https://github.com/servo/gaol), [gaol#30](https://github.com/servo/gaol/issues/30)
   "gaol hard codes syscall numbers"); Linux sandbox crash bugs
   [#12791](https://github.com/servo/servo/issues/12791),
   [#12840](https://github.com/servo/servo/issues/12840).
2. Multiprocess tested in CI: [#33057](https://github.com/servo/servo/issues/33057); process
   isolation metabug [#20567](https://github.com/servo/servo/issues/20567); CORB
   [#25657](https://github.com/servo/servo/issues/25657); COOP
   [#49580](https://github.com/servo/servo/issues/49580).
3. A Windows sandbox (no issue found) and multiple storage partitions selectable per web view
   (no issue found; would need to be filed).
4. Then: downloads (NLnet grant "Servo-Navigation_Downloads"), find in page
   [#49921](https://github.com/servo/servo/issues/49921), MSE
   [#22416](https://github.com/servo/servo/issues/22416), EME
   [#27623](https://github.com/servo/servo/issues/27623), WebRTC
   [#41396](https://github.com/servo/servo/issues/41396), accessibility on by default and
   Orca [#47799](https://github.com/servo/servo/issues/47799), a lifecycle/discard API (no
   issue found), zygote/forkserver [#48185](https://github.com/servo/servo/issues/48185).
5. Signals: the security advisories page, the WPT dashboard trend, and whether the LTS page
   drops "no specific guarantees, including security guarantees".

## 10. Side notes

- Our own CEF build plays no Twitch video ("Error #4000"): the CEF minimal distribution has no
  proprietary codecs (H.264/AAC). This is independent of the engine question.
- Building the prototype on this machine hit a stale cargo sparse-index cache (versions newer
  than March 2026 missing for `wgpu-core`, `aes-kw`, `naga` and others); the stale entries
  were renamed to `*.stale-backup` under `~/.cargo/registry/index/.../.cache/`. This was a
  local problem, not Servo's.
