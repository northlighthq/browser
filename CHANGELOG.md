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

### Security

- The Chromium sandbox is always on; `--no-sandbox` and `--single-process` are refused.
- Remote debugging is disabled. Switches that open debugging channels, load extensions,
  weaken site isolation or TLS are refused unless the browser runs on a throwaway profile
  (`--user-data-dir` outside the real profile).
- A warning is printed when `LD_PRELOAD` or `LD_AUDIT` is set.
- The UI's command channel is only exposed to the UI page, never to web content, and the UI
  page cannot be navigated away.
- `javascript:` and `data:` input in the address bar is treated as a search.
- Permission requests from websites are denied until permission prompts exist.
