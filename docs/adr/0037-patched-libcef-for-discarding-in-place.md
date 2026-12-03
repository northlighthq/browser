# 0037. A patched libcef for discarding pages in place

Status: Proposed
Date: 2026-12-03

## Context

The tab governor discards a background tab by closing its browser and creating a new
one when the user returns. The new browser starts with an empty back/forward list, at
the top of the page, with empty forms: the user loses where they were. That is why
discarding is limited to tabs unused for 12 hours while 100 or more tabs are open, and
why typed input protects a tab. Researchers keep 170-190 tabs on 8 GB machines, where
those limits are reached.

Chromium 158 can discard a page in place. `content::WebContents::Discard`
(`content/browser/web_contents/web_contents_impl.cc`) makes the renderer commit an empty
document in the main frame, then shuts the renderer process down if it hosts no other
page (`RenderFrameHostImpl::DiscardFrame`, `FastShutdownIfPossible`), and marks the
navigation controller as needing a reload (`FrameTree::Discard`). The `WebContents`,
its navigation entries and each entry's page state (scroll position, form contents)
stay in the browser process. When the page becomes visible again,
`NavigationControllerImpl::SetActive` calls `LoadIfNecessary`, which loads the current
entry with its saved state. Chrome uses this on Android and on desktop Android builds
(`chrome_browser_field_trials.cc`); on Linux the `WebContentsDiscard` feature is
disabled by default, and `Discard` reaches `NOTREACHED` without it.

CEF 158 exposes none of this: `CefBrowserHost` has no discard call, and CEF's API is
generated from its C++ headers, so adding a method touches the translator layer, the
API hash and every binding, including cef-rs.

A second gap has the same shape. CEF reports audio streams only to a `CefAudioHandler`,
and a handler that accepts a stream captures it, which mutes the page. The browser
therefore cannot see when a tab starts or stops sounding: the speaker icon and "Mute
tab" never appear, and the governor protects any tab that ever played audio until it
navigates. In `results/lock-probe-research180-2026-12-03`, four of the five YouTube
watch pages stayed awake and their renderers held the most resident memory; the run does
not record whether audio protection or, in the lock probe's arm, their IndexedDB
databases kept them awake. Chromium knows whether a page sounds now
(`WebContents::IsCurrentlyAudible`).

## Decision

The browser can run on a libcef built from source with a small patch, and keeps working
on a stock libcef.

- The patch (`patches/cef/discard-in-place.patch`, against CEF commit `23f1736e`, the
  CEF of the pinned `cef` crate) appends three functions to
  `libcef/browser/browser_host_base.cc`, with C linkage and names starting with `cef_`
  so that `libcef.lst` exports them:
  - `cef_browser_host_discard_contents(browser_id)`: `WebContents::Discard`; refuses
    (returns 0) when `WebContentsDiscard` is disabled, off the UI thread, for an unknown
    browser or a page already discarded.
  - `cef_browser_host_load_if_discarded(browser_id)`: loads a discarded page from its
    entry, also while the browser stays hidden (a tab marked "keep active").
  - `cef_browser_host_is_currently_audible(browser_id)`.

  No Chromium file and no CEF API header changes, so the API hash and the bindings stay
  as they are.
- A second patch (`patches/cef/theme-observer-once.patch`) fixes a CEF bug the browser
  meets whenever a window holds tabs of a private session and of the profile it comes
  from: `CefWidgetImpl` observed the `ThemeService` of each associated profile, and an
  off-the-record profile shares its original profile's service (`ThemeServiceFactory`
  redirects it), so the same observer was added twice. It now observes each service
  once.
- The browser looks the functions up with `dlsym` at run time
  (`crates/app/src/system/contents.rs`). When they exist it enables
  `WebContentsDiscard` in the browser process and discards in place; when they do not,
  it says so once on standard error and closes the browser as before.
- Build: check out CEF `23f1736e` (branch 8127) with `automate-git.py`, apply both
  patches to the `cef` directory, and build `cef` and `chrome_sandbox` with these GN arguments:

  ```
  is_official_build=false is_debug=false is_component_build=false
  symbol_level=0 blink_symbol_level=0 v8_symbol_level=0 use_sysroot=true
  chrome_pgo_phase=0 use_remoteexec=false
  use_partition_alloc_as_malloc=false enable_backup_ref_ptr_support=false
  disable_fieldtrial_testing_config=true dcheck_always_on=false
  ```

  The second line is what CEF's own official Linux build sets
  (`cef/tools/gn_args.py`), and must not be left out: without it libcef routes `malloc`
  to PartitionAlloc (it defines `malloc` and no longer imports `__libc_free`, which
  `system/heap.rs` relies on), enables Chromium's field-trial testing configuration (for
  example `TransientKeepAlivePolicy`, which keeps a discarded page's renderer alive),
  and keeps DCHECKs, which abort on conditions a release build ignores. Then
  `make_distrib.py --minimal --ninja-build --x64-build --no-symbols --no-docs
  --no-archive`, and point `CEF_PATH` at a directory holding
  `158.0.6/cef_linux_x86_64/` with the distribution's `Release/` and `Resources/` files,
  `include/`, `libcef_dll/`, `cmake/` and an `archive.json` naming the version.
- Before using a build, check `nm -D --undefined-only libcef.so | grep __libc_free`
  (present), `nm -D --defined-only libcef.so | grep -E ' T (malloc|free)$'` (absent) and
  `nm -D libcef.so | grep cef_browser_host_discard_contents` (present).

## Consequences

- A discarded tab comes back where the user left it, and its renderer process exits.
  Checked on a build made with the arguments above (the three `nm` checks pass,
  `cargo test` passes including `system::heap`'s libcef test, and every check of
  `tools/e2e/governor.mjs` passes, among them "a tab discarded in place comes back with
  its history, scroll position and form contents" and the speaker icon following a
  tab's sound). A development build without the second line of arguments kept the
  discarded page's renderer alive (`TransientKeepAlivePolicy`, from the field-trial
  testing configuration) until the feature was disabled by hand, and failed the heap
  test.
- Outside official builds Chromium makes its dump-without-crash checks
  (`DUMP_WILL_BE_CHECK`, `DUMP_WILL_BE_NOTREACHED`) fatal (`GetDumpSeverity` in
  `base/check.cc`); a stock libcef logs them as errors and goes on. Built with the
  discard patch alone, the browser aborted at its first private tab (the duplicate theme
  observer above; `tools/e2e/smoke.mjs` passed 32 of 150 checks), and with both patches
  when a protected container at level "everything" locked: the site-data job sent its
  next DevTools command from inside CEF's DevTools observer, re-entering CEF's observer
  list (the stock libcef logged it 52 times per smoke run). The job now handles answers
  in a posted task. With both patches and that fix, `tools/e2e/smoke.mjs` passes 150 of
  150 checks and `tools/e2e/governor.mjs` every check. A check of this kind on a path
  the tests do not cover still aborts a non-official build; an official build only
  logs it.
- An official build was made too: the arguments above with `is_official_build=true`
  (ThinLTO; still `chrome_pgo_phase=0`, so without PGO), 3 h 43 min on 8 cores of a
  shared machine at low priority. ThinLTO refuses an explicit `concurrent_links`. It
  does not produce `chrome-sandbox`; the one from the non-official build of the same
  checkout was used. The three `nm` checks pass, `tools/e2e/smoke.mjs` passes 204 of
  204 checks and `tools/e2e/governor.mjs` every check, discarding in place and the
  speaker icon included. In one of three governor runs, on a loaded machine (load
  average 7), the first check timed out waiting for a background tab to freeze within
  30 s; the other two runs passed it.
- What changes for the browser: none of its load, address or title handlers runs when a
  page is discarded in place; the tab keeps its browser and view; its DevTools target
  stays, and DevTools calls to it wait until the page loads again, so the governor sends
  it none.
- Discarding earlier than after 12 hours, and dropping the typed-input protection,
  become possible; the limits stay until a measurement shows what that saves and costs.
- Enabling `WebContentsDiscard` makes `Discard` reachable and resets a main frame's
  discarded state when its frame host is deleted. On Linux the other users of the
  feature are Android-only code and Chrome's tab discarding, which works through
  `TabLifecycleUnit` and has no lifecycle unit for the browser's Alloy views. No
  sandbox, site isolation or process-model setting changes.
- Security assumptions (`docs/security/threat-model.md` does not cover the process
  model yet): the exports live in the browser process, which renderers cannot call; a
  page can only make its tab a candidate for discarding by being in the background, as
  before. A program that runs as the user and preloads a library with symbols of these
  names already controls the browser process (out of scope, as malware running as the
  user that injects code is). This is a security-sensitive change: it needs both
  maintainers' review.
- Every CEF update needs a source build: a full Chromium checkout, and about 4 hours
  for the first build on 8 cores of a shared machine at low priority. The patch only adds code and should apply across versions; if Chromium changes
  `Discard`, the build fails rather than the browser.
- Performance comparisons must use libcef builds made the same way, never a source
  build against the released distribution (an official build with LTO and PGO).
- Distributing the browser with this libcef means distributing its build recipe and the
  patch, under CEF's BSD licence.
- Revisit if CEF gains a discard API (the patch could be offered upstream), if Chromium
  enables `WebContentsDiscard` on desktop, or if the source build becomes too costly to
  keep up with security updates.
