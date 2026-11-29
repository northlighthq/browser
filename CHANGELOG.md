# Changelog

All notable changes to this project are documented in this file. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Browser window with its own UI: one bar with back, forward, reload/stop, address bar and
  tabs. No Chrome or Google interface.
- Tabs: open, close, switch and cycle; popups and `target=_blank` links open as tabs.
- Address bar resolution for URLs, bare host names and search queries.
- Error page for failed navigations that keeps the failed address visible.
- Keyboard shortcuts for tabs, navigation and the address bar.
- Profile stored under the XDG data directory.
- Tab governor: background tabs are frozen after 30 seconds (no CPU use, state kept)
  and, when the browser's memory exceeds its budget, the least recently used
  background tab is discarded and reloaded when the user returns to it. Tabs that
  played audio, are loading or have typed input are protected; tabs whose site is open
  in several tabs are discarded rather than frozen, since a frozen page keeps its
  locks. Sleeping tabs are shown dimmed.
- `--memory-budget-mb=<MiB>` sets the memory budget (default 1024).
- Memory compression (Linux, zram swap only): over budget, the browser asks the
  kernel to compress its coldest memory, in practice that of frozen tabs, into zram
  through cgroup v2 `memory.reclaim`, before discarding anything. Compressed tabs keep
  their state. It acts only on cgroups that contain nothing but browser processes and
  is disabled when any swap device is not zram, so tab memory never reaches a disk.
- Over budget, background tabs are frozen after 10 seconds instead of 30.
- The governor acts from 95 % of the memory budget, so the browser stays under the
  budget rather than oscillating around it.
- Ad and tracker blocking at the network level with Brave's adblock engine and the
  EasyList and EasyPrivacy lists. The lists are downloaded in the background, compiled
  once and cached in the profile, and refreshed daily. Page navigations are never
  blocked. Cosmetic filtering (hiding empty ad slots) is not implemented yet.
- Tabs can be pinned, which lists them above the others, and reordered by dragging
  them within their group.
- Tabs show the site's favicon, and a spinner while loading.
- Downloads sheet at the bottom of the sidebar with each download's progress, size and
  state.
- Home button that opens the search engine's start page.

### Changed

- The browser UI is a sidebar on the left (navigation, address bar, tabs, downloads)
  instead of a bar on top, and the page sits on the window background with a margin
  and rounded corners.
- The address bar shows a lock for HTTPS pages, a warning sign for other pages, and a
  search icon while typing or on an empty tab.

- The memory budget counts anonymous and shared memory plus the compressed size of
  swapped-out memory, and no longer counts clean file cache (the mapped CEF library),
  which the kernel can drop at any time.
- A discard waits at least 4 seconds after the previous one, so freed memory is
  measured before discarding more.
- The extension system is disabled (`--disable-extensions`); the built-in PDF viewer
  keeps working. This removes a background service worker process.
- The spare pre-launched renderer and the back/forward cache are disabled.
- Freed memory goes back to the system: CEF's processes use glibc malloc, which kept
  it. Large allocations get mappings of their own, and the browser and renderer
  processes trim their heaps every 5 seconds. Five heavy tabs use about a quarter less
  memory.
- Chromium's built-in "Gemini in Chrome" component extension no longer starts. It ran
  a background worker in its own process that google.com pages could message.
- On Linux with a systemd user session, the browser runs in a systemd scope of its own
  with one cgroup per renderer. Memory compression takes memory only from the renderers
  of tabs that have been in the background for at least 10 seconds and are not loading
  or playing audio, never from the visible tab, the browser or the GPU process. It now
  also works when the browser is started from a terminal, where renderer memory was
  never compressed before. Chromium logs a `UnitExists` error at startup, because the
  browser creates the scope Chromium would otherwise create; this is expected.
- Memory compression pauses while zram swap is full, and the browser says so; over
  budget, tabs are discarded instead.
- Process listings (`ps`, `top`) show each browser process's type, as in Chrome.
- Memory measurement uses less CPU: inside its own scope the browser lists its processes
  from its cgroups and skips walking their page tables while its memory does not change.
- The browser UI is written in TypeScript with SolidJS and built into one self-contained
  HTML page. Only the parts of the bar that change are updated, instead of rebuilding
  every tab on each state change. The commands and state it exchanges with the browser
  are typed from the Rust definitions.

### Fixed

- A page using federated sign-in (FedCM) could crash the browser, because Alloy lacks
  the dialog it opens. FedCM is disabled.
- Downloads were cancelled: the cef crate's default download handler refuses every
  download. Files are now saved to the XDG download directory (`XDG_DOWNLOAD_DIR`,
  `user-dirs.dirs`, or `~/Downloads`) under a sanitized, unique name.

### Security

- The UI page's Content-Security-Policy allows only its own inlined script and styles,
  by hash, instead of any inline code.
- The Chromium sandbox is always on; `--no-sandbox` and `--single-process` are refused.
- Remote debugging is disabled. Switches that open debugging channels, load extensions,
  weaken site isolation or TLS are refused unless the browser runs on a throwaway profile
  (`--user-data-dir` outside the real profile).
- A warning is printed when `LD_PRELOAD` or `LD_AUDIT` is set.
- The UI's command channel is only exposed to the UI page, never to web content, and the UI
  page cannot be navigated away.
- `javascript:` and `data:` input in the address bar is treated as a search.
- Permission requests from websites are denied until permission prompts exist.
