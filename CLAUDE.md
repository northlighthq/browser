# CLAUDE.md

Guidelines for AI coding agents working in this repository. Humans are welcome to read
them too; they describe how the project is built, tested and documented.

Reply to the user in the user's language. Everything that goes into the repository
(code, identifiers, comments, logs, error messages, docs, commits) is in English.

## Project overview

- Open-source, Linux-first desktop web browser with two goals: very low resident memory
  with many open tabs, and resistance to automated infostealers.
- Engine: Chromium through CEF, using the `cef` crate (tauri-apps/cef-rs), pinned exactly in
  the workspace `Cargo.toml`. No Chrome or Google UI: the window is built with CEF Views, the
  browser UI is our own page (SolidJS and TypeScript in `crates/app/ui/`, built into one HTML
  file) in one browser view, and each
  tab is another browser view. All views use CEF's Alloy style (minimal runtime, none of
  Chrome's UI).
- One executable runs the browser process and every CEF subprocess (renderer, GPU,
  utility); the `--type=` switch tells them apart.
- Memory strategy: freeze background tabs and reclaim their renderer memory through per-tab
  cgroups (`memory.reclaim`) into zram/swap. Reclaimed memory is moved, not freed; claims are
  about resident memory only.
- Security strategy: never weaken Chromium's protections, harden startup, make stolen data
  worthless and theft noisy. Defending against root/admin malware is out of scope.
- Team: two developers, with most implementation done by agents under their review.

## Repository map

```
Cargo.toml            workspace; exact pin for `cef`; shared dependency versions
rust-toolchain.toml   pinned toolchain (1.99.1) with rustfmt and clippy
crates/app/           binary `browser` (package `app`); every folder has a `mod.rs`
  src/main.rs         Linux entry point; src/argv.rs original argv handed to CEF, so
                      process titles name each process
  src/lib.rs          browser-process preflight, CEF init and message loop
  src/settings.rs     preferences in settings.json, validated on load (tested)
  src/importing.rs    what data imported from another browser becomes here: bookmarks,
                      logins, cookies, tabs and settings, with what was left out (pure,
                      tested)
  src/installed/      installed plugins' files in <profile>/plugins: records, kept
                      packages, verification at load, update and rollback candidates
                      (tested)
  src/backup/         snapshots and encrypted backups of the profile's state (ADR 0049):
                      format.rs the backup file and archive (pure, hostile input),
                      inventory.rs which files and how each is checked, snapshots.rs
                      local snapshots and restore at start, transfer/ export, import,
                      staging and applying at the next start (tested)
  src/shell/          the browser window: mod.rs holds the module tree and `open`; the
                      submodules share one namespace (each starts with `use super::*`).
                      state.rs (thread-local `Shell` with one `WindowState` per
                      window, `with_shell`), windows.rs (more windows: opening,
                      moving tabs between them, tab drags across windows, closing
                      one), dispatch/ (the
                      `Command` routing table in mod.rs, one file of handlers per domain),
                      event_bus.rs; window.rs, layout.rs, split_view.rs, top_bar.rs,
                      corner_masks.rs, startup_cover.rs (the window's cover until the
                      UI page has drawn); ui_page/ (bridge to the UI page; browser.rs its
                      browser), ui_state.rs (`UiState` pushed to the page), renderer.rs;
                      tab_views.rs (create, activate, close tabs), landing_page.rs
                      (the new tab page's calls, notes writer, background image
                      import), handlers/ (tab client
                      in mod.rs, one file per CEF handler family), workspaces.rs,
                      tab_governor.rs (freeze, compress, discard), lock_probe.rs (asks
                      a page about its locks before freezing); search_skin.rs
                      (Search's skin in an isolated world through a DevTools
                      session, the veil), search_card.rs (Search's sources card: a
                      popup of the UI page beside the pages, its requests);
                      overlay/ (the surface; snapshots, veil, dropdown), menu/, site_cards/, prompt_queue.rs,
                      program_links.rs (links a second start hands over: the question,
                      the marked tab, the "From other apps" group, refusals),
                      passwords/ (cards, autofill, vault card, settings section, sealed
                      containers); inspector/ (DevTools; dock, bridge, theme),
                      pdf_viewer.rs (Chromium's PDF viewer in the theme, ADR 0042),
                      fullscreen.rs (a page's fullscreen takes the window, ADR 0047),
                      suggestions.rs, shortcuts.rs, preferences.rs, privacy.rs,
                      backups.rs (Settings › Backups and its worker thread),
                      bookmark_files.rs (bookmark file import and export),
                      dispatch/bookmarking.rs (bookmark and folder commands),
                      upload_menu.rs (the menu a page's file chooser shows: link
                      fetches, recent downloads, its worker thread, ADR 0061),
                      upload_remote.rs (its "From <storage>…" file browser),
                      update_check.rs (when the update check runs, its setting and
                      notice), installation.rs (the AppImage's install card, the
                      installation in Settings, the restart sheet, ADR 0058);
                      link_hints.rs, vim_mode.rs, focus_regions.rs (F6), caret.rs (F7)
                      (keyboard navigation, docs/keyboard-navigation.md); sites.rs
                      (Settings › Sites), sponsorblock.rs (lookups, segments, reports;
                      ADR 0055), syncing.rs (Settings › Sync, rounds' triggers, applying
                      synced records; ADR 0057), page_scripts.rs (plugins' content
                      scripts' DevTools sessions, ADR 0035), plugin_omnibox.rs (plugins'
                      address-bar keywords), devtools_ids.rs (each feature's range of
                      DevTools message ids; a test keeps them apart);
                      plugin_hosts.rs (Linux: unpacked and installed plugins, their
                      grants, event batches to and from `plugins::hosts`, kept settings
                      and stores, notices), dispatch/plugin.rs (Linux: the plugin
                      requests only the browser carries out), plugin_ui.rs (plugins as
                      the UI page shows them: settings categories, notices),
                      plugin_widgets.rs (plugins' widgets, placements, modals and menus
                      in the interface); plugin_install/ (Linux: installing, updating,
                      uninstalling, the install card and hold sheets, the plugin-set
                      seal)
                      importer.rs (Linux: importing from other browsers, step by step
                      from the settings; reading on its own thread)
  src/system/         process setup: app.rs (CEF App shared by all processes; hands off
                      to `shell`), profile.rs (XDG profile location, pure, tested),
                      scope.rs (own systemd scope, one cgroup per renderer, Linux),
                      contents.rs (what a patched libcef adds: discarding a page in
                      place, whether it sounds; looked up at run time; ADR 0037),
                      heap.rs (glibc malloc tuning), tuning.rs (Chromium switches),
                      generation/ (the profile's format stamp, checked first in the
                      preflight; formats.golden records the formats per generation;
                      ADR 0066), portal/ (file choosers through the XDG desktop portal, Linux,
                      ADR 0041: mod.rs the browser's side, which starts a helper
                      process per request and checks its answer; helper.rs the
                      helper, the browser's executable run with
                      `--portal-file-chooser`, which asks over D-Bus with `zbus`;
                      wire.rs their messages; ADR 0064)
  src/security/       guard.rs (startup hardening: switch and environment checks),
                      privacy.rs (privacy defaults: switches, features and per-context
                      Chromium preferences; tracking-parameter removal; applied by
                      system/app.rs and shell/privacy.rs, docs/privacy.md), shield/ (ad and
                      tracker blocking with Brave's `adblock`; lists.rs filter list catalog
                      and updates, cosmetic.rs and inject.rs element hiding), sitecard.rs
                      (what the shield and lock cards show; gathered in shell/site_cards/),
                      certificate.rs (DER facts, fingerprint; hostile input), cookies.rs
                      (names and attributes, never values), prompts.rs (words for
                      permission requests; unknown ones are denied), web_store.rs (keeps
                      the Chrome Web Store from Chromium's installer, ADR 0059),
                      relaunch.rs (a second start's command line: hostile input, the
                      "Links from other programs" setting, its rate; ADR 0063),
                      site_data.rs and site_data/ (the sites a context keeps data for, as
                      Settings › Sites shows them), scam.rs and its checks (lookalike.rs,
                      confusables.rs, disguise.rs, clickfix/, flood.rs, reuse.rs; ADR
                      0033); all pure
                      and tested except the shield's I/O and the renderer scripts
  src/passwords/      keys/ (the vault's worker thread: keyrings, unlock methods,
                      saved-login jobs; policy.rs method rules, throttle.rs, hints.rs,
                      tpm.rs client of the TPM helper, sync_keyring.rs the sync key's
                      keyring), logins/ (origin.rs exact-origin
                      rules, record.rs sealed format, store.rs files, capture.rs renderer
                      reports judged in the browser, generate.rs strong passwords,
                      queue.rs and review.rs logins saved while locked, hints.rs user-name
                      hints, options.rs per-keyring options, inject.rs the login script),
                      tpm_access.rs (TPM device access and the guided fix through polkit,
                      kdesu, askpass or a terminal)
  src/workspace/      tabs.rs (order and selection), spaces.rs (workspaces and groups),
                      session.rs (private tabs and containers: one request context each,
                      container definitions, leftover container data), container_state.rs
                      and container_site_data/ (protected containers' sealed cookies, tabs
                      and site data; codec.js exports and imports site data), zoom.rs
                      (zoom steps); pure, tested; saved_session/ (open tabs kept across
                      restarts, sealed to the Passwords keyring, ADR 0048)
  src/syncing/        the browser's side of sync (ADR 0057, docs/sync.md): records.rs
                      what syncs out of the settings, tabs.rs open tabs as a record,
                      storage.rs, folder.rs and webdav.rs the storage connections,
                      remote.rs the user's files there for the upload menu, worker.rs
                      the `sync` thread (storage I/O and rounds; it never holds a key)
  src/media/          SponsorBlock (ADR 0055): sponsorblock.rs segments and decisions,
                      lookup.rs the lookup from the browser process, skipper.rs and
                      player.js the page script, playback.rs skip, mute and offer
  src/memory/         governor.rs (which background tabs to freeze or discard),
                      locks.rs (the question about a page's locks, its answers),
                      memstat.rs (Linux), workers.rs (service workers of discarded tabs)
  src/navigation/     omnibox.rs (input to URL), search.rs (custom engines, templates,
                      keywords), suggest.rs (remote suggestions), history.rs (session
                      history, memory only), bookmarks/ (bookmarks, folders and their
                      checks; tree.rs moves and repair, order.rs position keys,
                      smart.rs smart folders, netscape.rs bookmark files),
                      error_page.rs (error and new
                      tab pages), downloads.rs, printing.rs (paper and file name of
                      print jobs, which are saved as PDFs), uploads.rs (the upload
                      menu's rules: accept lists, recent downloads, links; pure, tested),
                      keyword.rs (plugins' address-bar keywords), search_skin/
                      (Search, ADR 0070: which pages are its results, the skin's
                      stylesheet and script for the isolated world, veil.rs the
                      skeleton veil's image; pure, tested)
  src/input/          actions.rs (bindable actions by stable name), keymap.rs (hotkeys in
                      layers, gestures, the escape chord), menus.rs (context menus of
                      every surface, `when` predicates), menu_actions.rs (menu actions
                      by stable id), hints.rs and hints_page.js (link hints), vim.rs (Vim
                      mode's keys), regions.rs (the regions F6 moves between)
  src/ui/             commands.rs (browser commands from the UI and the events each
                      emits), surface.rs (menu and card placement), corners.rs (rounded
                      page corners), icon.rs (window icon), manifests.rs (the catalogs
                      plugin manifests are checked against), theme.rs (the user's theme
                      overrides, their settings migration, a look as CSS custom
                      properties, DevTools' and the PDF viewer's sheets), pdf_viewer.rs
                      (which frame is the PDF viewer), fullscreen.rs (the fullscreen
                      hint's text and place), startup.rs (the startup cover's timing
                      and mark); pure, tested
  src/developer/      devtools.rs (DevTools' connection rules), dock.rs (dock size,
                      splitter and motion math); pure, tested
  src/landing/        the new tab page (ADR 0071, docs/new-tab-page.md): grid.rs
                      (placement, push-down collisions, repair), mod.rs (boards,
                      widgets and their size limits, presets, backgrounds, changes,
                      settings), notes.rs (`landing-notes.json`), image.rs (background
                      image headers; hostile input), page.rs (the `data:` shell, its
                      policy and token, routes and calls, the page's state); pure, tested
  src/updates/        the update check (ADR 0056): release root key and manifest URL
                      (unset until the maintainers configure them), install kind,
                      timing, the stored manifest and last serials, the notices'
                      decisions; install.rs (a copy from an AppImage: its sandbox,
                      the installation's files, `pkexec` of the updater); tested
  build.rs            refuses a missing or stale UI build
  ui/                 the browser UI: SolidJS + TypeScript (TSX), built by Vite into
                      ui/dist/index.html, which is embedded at build time
  ui/devtools-theme.css  DevTools' appearance: overrides of their design tokens (ADR 0013)
  ui/vite.landing.config.ts  builds the new tab page into ui/dist/landing/ (landing.js,
                      landing.css), served by the browser from https://new-tab.invalid/
  ui/src/landing/     the new tab page: page.tsx (board, drag, resize, keyboard
                      editing), edit.tsx (edit bar), grid.ts (the browser's grid rule,
                      for previews; test/landing-grid.test.ts), flip.ts (glides),
                      background.tsx, api.ts (calls with the page's token), widgets/
  ui/src/main.tsx     entry: dispatches what the browser pushes, layout classes, mounting
  ui/src/bindings/    TypeScript types generated from the Rust types by `cargo test`
  ui/src/app/         bridge.ts (messages to the browser), store.ts (UI state, the look
                      `applyLook` sets), interact.ts (drag and drop, drop targets with
                      dwell), gestures.ts (sidebar gestures), address.ts, childdoc.ts
                      (opens the top bar, surface and dock popups), clipboard.ts,
                      editinline.ts, focus.ts, highlight.ts, hints.ts (link hints in the
                      UI page), regions.ts (its F6 regions)
  ui/src/components/  icons.tsx, enginelogos.tsx (the engines' favicons in assets/)
  ui/src/sidebar/     sidebar.tsx and footer.tsx, findbar.tsx, spaces.tsx (workspaces),
                      tablist/ (state: shown tabs, selection, drops; rows, pinned tiles,
                      the new tab row, glides; keys.ts the list's keyboard),
                      bookmarks.tsx (favourite tiles and the folder tree; the card is
                      sheets/bookmark.tsx)
  ui/src/omnibox/     address bar, its controls and suggestions (dropdown.tsx draws them
                      on the surface)
  ui/src/sheets/      sheets rising in the sidebar: downloads, workspaces, prompts,
                      history (remotetabs.tsx: other devices' open tabs)
  ui/src/layout/      topbar.tsx and dock.tsx (popups of the UI page that it draws into;
                      what the top bar shows is titlebar.tsx and nav.tsx), surface.tsx
                      (the surface over the window that menus, cards and suggestions use),
                      searchcard.tsx (Search's sources card, drawn into its popup)
  ui/src/overlays/    drawn on the surface: menu/ (context menus: state, panels, layer;
                      reports right-clicks to the browser; actions.ts runs the page's own
                      actions), sitecard/ (shield and lock cards), passwords/ (vault
                      prompts, save card, login dropdown, "Passwords & keys" settings)
  ui/src/plugins/     plugins' pieces: state.ts (trees, layout mode), render.tsx (the
                      component vocabulary), slot.tsx (framed copies per placement,
                      widget library), modal.tsx (plugin modals on the surface);
                      installed plugins: settings.tsx (Settings, Plugins: install, the
                      installed plugins, roll back, uninstall), card.tsx (the install
                      card and hold-to-confirm sheets, drawn by the settings view),
                      consent.tsx (grants, events and audit in a plugin category's
                      browser area), installed.ts (their state)
  ui/src/settings/    settings view shown over the whole window: tree.ts (the sidebar's
                      sections and pages, moved keys; pure, tested by test/), registry,
                      items, view (the tree, its keyboard, search, deep links), fold.ts
                      (sections folding open and closed), sections.tsx (the sections'
                      icons), steps.tsx (a flow's steps), one file per built-in page,
                      engines.tsx (search engines), shortcuts.tsx (Shortcuts and Vim
                      mode), themes.tsx (theme gallery, accent swatches, the editor and
                      export; docs/themes.md), plugins.tsx (one entry per plugin: its
                      categories and pages, the browser's area), onboarding.tsx (the
                      first-run flow, drawn in the settings' place from their own items
                      on a new profile), import.tsx and backups.tsx (Import & backups:
                      import, back up and restore, snapshots, in steps), sites.tsx,
                      sponsorblock.tsx, sync.tsx (their pages)
  ui/test/            `node --test` tests of the UI's pure modules (the settings tree),
                      run by the UI build
  ui/src/styles/      the page's CSS, one file per area; index.css imports them in
                      cascade order (move a rule only where its order cannot matter);
                      appearance.css holds the accent, density and corner variables;
                      every colour is a token in tokens.css, appearance.css or
                      landing-tokens.css (the new tab page's; the UI
                      build fails on a colour written in any other style file)
crates/vault/         keyrings with several unlock methods, sealed data (pure, injected
                      storage and randomness; used by `keys` in the browser): password and
                      recovery codes, FIDO2 hmac-secret (libfido2 loaded with dlopen),
                      TPM 2.0 with a PIN (backend injected; `methods/tpm/wire.rs` is the
                      helper's message format)
  src/                lib.rs, vault.rs, store.rs, prompt.rs, id.rs, acl.rs (Windows);
                      crypto/ (primitives, secret, random, hpke, lookup keys), keyring/
                      (keyring, file format, locked keyring, inbox for saving while
                      locked), methods/ (the UnlockMethod trait: password, recovery,
                      fido2/, tpm/)
  examples/           manual hardware check: fido2_check.rs
crates/sealer/        TPM helper process, the only executable linking tpm2-tss (tss-esapi);
                      one request on stdin, one response on stdout
  examples/           manual hardware check: tpm_check.rs
crates/host/          plugin host processes (ADR 0018), never linked into the browser:
                      `plugin-host` (main.rs, WebAssembly) and `plugin-host-js`
                      (main_js.rs, JavaScript, one process per plugin); args.rs (command
                      line), sandbox/ (its own sandbox in the kernel's order: namespaces,
                      Landlock, rlimits; filter.rs the hand-written seccomp filter and
                      each executable's allowlist), server.rs (the protocol loop on fd
                      3), scheduler.rs (worker threads, inboxes, the `Runtime` trait),
                      abi.rs (per-instance guest bookkeeping: outstanding calls, log
                      rate, usage), wasm.rs (wasmi and the plugin ABI), js/ (QuickJS-ng
                      through rquickjs: the JavaScript ABI, deadline and traps in mod.rs,
                      memory.rs the allocator with the memory limit, source.rs the
                      source check); MIT OR Apache-2.0
  tests/              host.rs drives both real executables; runtime.rs runs test modules
                      (text format) in `plugin-host`; js.rs runs JavaScript modules in
                      `plugin-host-js`; sandbox.rs (own `main`) makes every forbidden
                      system call in a sandboxed child, with each executable's filter
crates/ipc/           plugin protocol between browser, plugin host and plugins: frame
                      codec, messages, requests with `validate`, event wire types, limits
                      (`docs/plugins/ipc.md`); pure: no I/O of its own, no CEF; MIT OR
                      Apache-2.0
  bindings/           plugin SDK types generated from the Rust types by `cargo test`
  fuzz/               `cargo +nightly fuzz` target for the decoders (own workspace)
crates/package/       plugin packages: manifest, container reader and writer, Ed25519
                      signing and verification, key rotation chains, sealed publisher
                      key files; the browser's release manifest and the root key's
                      delegation to the release key (releases.rs);
                      pure: no I/O of its own, no CEF; MIT OR Apache-2.0
  fuzz/               `cargo +nightly fuzz` targets for the manifest, container and
                      rotation parsers (own workspace)
crates/devkit/        plugin authors' CLI (`new`, `build`, `check`, `key new|show|rotate`,
                      `pack`, `sign`; maintainers' `release delegate|add|sign|embed`):
                      file and terminal I/O around `package`, Node and cargo builds;
                      templates/ for `new`; MIT OR Apache-2.0
crates/theme/         themes (ADR 0029): token catalog, `theme.json` parser, contrast and
                      hue rules, layering into a resolved look, the built-in themes
                      (`themes/*.json`, contrast.json High contrast) and accent swatches;
                      layouts (ADR 0031,
                      `src/layout.rs`): the tree, its checks in every combination of the
                      settings it reads, the arrangement the window's views draw, and the
                      browser's own layout (`layouts/default.json`); pure: no I/O, no CEF;
                      MIT OR Apache-2.0
crates/metasearch/    search sources without CEF or I/O (ADR 0070): source.rs the sources
                      (what each receives, terms, requests), adapters/ and html.rs
                      readers of results pages, link.rs and text.rs cleaning,
                      merge.rs, card.rs the sources card's requests and readers
                      (fixtures/card/ hand-written answers, also served by the
                      end-to-end test); pure, tested; MIT OR Apache-2.0
crates/sync/          end-to-end encrypted sync (ADR 0057): the files' format, how
                      devices' changes merge, what a device remembers between rounds;
                      pure, tested
crates/winmain/       the Windows entry point of the browser
crates/import/        reading other browsers' profiles for the importer (ADR 0046):
                      detection, lock checks, Chromium (os_crypt v10/v11 with the keyring
                      through libsecret, logins, cookies, SNSS sessions, bookmarks,
                      preferences) and Firefox (key4.db without NSS, logins.json, places,
                      cookies, mozlz4 sessions, prefs), whether the profile syncs
                      (sync.rs), removal of imported secrets; parsers pure and tested,
                      SQLite opened in memory, never copied
crates/updater/       the root-owned updater of AppImage installs (ADR 0058), run through
                      pkexec or a systemd timer, never linked into the browser:
                      squashfs.rs (the image's reader, hostile input), appimage.rs (the
                      file's parts, fixed names and modes), install.rs (staging, the
                      exchange, files outside /opt, polkit policy, timer, uninstall),
                      update.rs (manifest checks and floors, installs from a file or the
                      network), source.rs (compiled-in key and URL; `test-source` for
                      the container tests only), net.rs; tested in scratch directories;
                      examples/test_releases.rs signs the container tests' releases;
                      GPL-3.0-or-later
crates/plugins/       browser-side plugin logic without CEF (`app` does the CEF work):
  src/capabilities.rs one capability catalog for events and contributions, grades (pure,
                      tested)
  src/events.rs       capability each event kind needs, redaction (kinds and payloads
                      are `ipc::events`) (pure, tested)
  src/bus.rs          event subscriptions, per-receiver queues and batching (pure, tested)
  src/layout.rs       widget layouts: the full vocabulary with bindings, `each` and
                      `when`, validated (pure, tested)
  src/patch.rs        keyed patches applied to a copy's last tree (pure, tested)
  src/resolve.rs      bindings resolved into the literal tree the UI page draws (pure,
                      tested)
  src/widgets.rs      widget files, the placement catalog, placing and restoring copies
                      (pure, tested)
  src/components.rs   declarative component model and the shield card's contribution
                      point (`shield.sections`): validation, required capabilities (pure,
                      tested)
  src/pieces.rs       pieces of the interface plugins may replace (ADR 0032), their
                      grades, and the user's consent per plugin and piece (pure, tested)
  src/newtab.rs       plugins on the new tab page (`newtab.page`, `newtab.grid`): a
                      widget tree written as static HTML without script (pure, tested)
  src/pause.rs        plugins paused per site by the user: site keys, limits, settings
                      round trip (pure, tested)
  src/placement.rs    `host_for`: the shared host or one of its own (pure, tested)
  src/broker.rs       what each plugin request needs and the grant check (pure, tested)
  src/supervisor/     which host runs which instance, liveness, crashes, wake-ups and
                      idle unloading, as actions for the caller (pure, injected clock);
                      widgets.rs logic widgets' trees, gesture tokens, modals and menus
                      requests.rs answers requests (storage, timers, config, rate
                      limits) and hands the rest to the caller
  src/store.rs, timers.rs, gesture.rs, rate.rs
                      a plugin's key-value store, timers, gesture tokens, rate limits
                      (pure, tested)
  src/settings.rs     settings schemas, value checks, declarative migrations (pure,
                      tested; golden migrations in settings/tests.rs)
  src/net.rs          Linux: `net_fetch` with `ureq` (address, host and redirect
                      rules pure and tested; tests/net.rs against local TLS)
  src/hosts/          Linux: the `plugin-io` thread carrying the supervisor's actions out
                      (sockets, stderr, process descriptors); launch.rs starts a host
                      with `clone3` inside its cgroup
  src/scripts.rs, netrules.rs
                      content scripts' checks and source, declarative request rules
                      (ADR 0035; pure, tested)
  src/unpacked.rs     Linux: reads a plugin directory (`--load-plugin`) with the
                      package's rules
  src/consent/        the install card's content, hold-to-confirm decisions, optional
                      capability asks, audit counts (pure, tested)
  src/install/        install records, update decisions, the plugin-set seal and
                      sealed grants' plaintext, verifying a package (pure, tested)
  tests/              hosts.rs runs the real `plugin-host` and `plugin-host-js`;
                      requests.rs a real plugin's requests; fixture_plugin.rs checks
                      the end-to-end fixture plugins (tools/e2e/fixtures/plugin and
                      plugin-requests); widget_plugins.rs loads the widget fixture
                      and the demo
  examples/           manual check: cgroup_check.rs (a host starts inside its cgroup)
sdk/js/               JavaScript SDK (npm, MIT OR Apache-2.0): JSX components for widgets
                      and theme layouts (`src/layout.ts`), and bin/build.mjs, which compiles
                      static widgets into widget files and layouts into `theme.json`
                      layouts and bundles plugin logic; src/logic.ts the logic runtime
                      (hooks, requests, rendering through src/compile.ts), src/patch.ts
                      keyed patches; test/ golden fixtures that `plugins` and `theme`
                      also validate, test/plugin/ logic fixtures (counter.tsx is
                      bundled into crates/host/tests/fixtures/counter.js);
                      bin/testing.mjs the plugin test harness
examples/plugins/     demo-counter: a plugin with a logic widget written in JSX; build/
                      is committed and checked against src/ by the SDK's tests
tools/e2e/smoke.mjs   end-to-end test driving the real browser over DevTools: the list of
                      checks in run order
  lib/                its harness (launch, DevTools sessions, check runner), fixtures
                      (servers, test data, seeded profile), input/menu/clipboard helpers
                      and portal.mjs (the private D-Bus bus file choosers use);
                      ddg-fixture.mjs and sources-fixture.mjs stand in for DuckDuckGo
                      and the sources card's hosts (host resolver rules)
  checks/             the checks, one module per feature area
  fixtures/plugin/    the plugin every launch loads (`--load-plugin`): logic.wat and the
                      committed logic.wasm compiled from it (UPDATE_FIXTURES=1
                      `cargo test -p plugins --test fixture_plugin` rewrites it)
  fixtures/portal/    fake_portal.py: a stand-in for the portal's file chooser (Python,
                      GObject bindings) on the private bus
  fixtures/widget-plugin/  a second plugin every launch loads: one logic widget in
                      hand-written JavaScript (checks/widgets.mjs places it)
tools/e2e/wayland-drag.mjs  drags a tab out of the window on a headless mutter (or
                      Hyprland nested in it) with real pointer input; lib/wayland-pointer.py
                      sends that input through mutter's RemoteDesktop interface
patches/cef/          patches to CEF for the browser's libcef (ADR 0037) and the CEF
                      commit they apply to (`cef-commit`)
patches/chromium/     patches to Chromium itself for the same libcef (ADR 0073)
ci/libcef/            scheduled patched-libcef builds on the build node: Jenkins
                      configuration, jobs, build script and images (ADR 0044,
                      docs/libcef-builds.md)
packaging/            Linux install tree and packages (ADR 0056, packaging/README.md):
                      name.env (product name and application ID), build.sh (release
                      build in a Debian 12 container), stage.sh (the tree and its
                      tarball), deb/, rpm/, aur/ (each format built in its
                      distribution's container), linux/ and icons/ (desktop file,
                      AppStream, icons), appimage/ (the AppImage, ADR 0058), test/
                      (install, sandbox and uninstall tests in containers; appimage.sh
                      the AppImage's installer and updater)
docs/adr/             architecture decision records, NNNN-title.md
docs/security/        threat model and the register of public security claims
results/              measurement runs: JSON plus a README per run
tools/privacy/        network audit (NetLog, strace), idle check, privacy probe
tools/                benchmark harness, usage-logger WebExtension (TypeScript),
                      replay simulator, Python model exploration
```

Planned crates, created only when a task needs them: `helper` (CEF subprocess logic),
`memmgr` (cgroups, freeze, reclaim), `policy` and `predict` (pure logic, no I/O), `shield`
(Brave `adblock` crate, currently a module in `app`), `guard` (startup hardening, currently a
module in `app`). Directories listed above that do
not exist yet are created by the first change that needs them.

## Setup and commands

The toolchain is selected automatically from `rust-toolchain.toml`.

```sh
npm --prefix crates/app/ui ci                 # UI dependencies (once, and after lockfile changes)
npm --prefix crates/app/ui run build          # type-check, test and build the UI page (before cargo)
npm --prefix crates/app/ui test               # only the UI's unit tests (node --test)
cargo build                                   # debug build of the whole workspace
cargo test                                    # all unit and integration tests
cargo fmt --all -- --check                    # formatting
cargo clippy --all-targets -- -D warnings     # lints, warnings are errors
cargo test -p app guard::                     # one crate, filtered by test path
npm --prefix sdk/js ci && npm --prefix sdk/js run check && npm --prefix sdk/js test   # JavaScript SDK (cargo test -p devkit needs the ci)
node tools/e2e/smoke.mjs                      # end-to-end test (Node >= 22; on Xvfb if installed, which also needs xdotool)
BROWSER_E2E_DISPLAY=shared node tools/e2e/smoke.mjs   # the same on the desktop's display
BROWSER_E2E_ONLY='<regex>' node tools/e2e/smoke.mjs   # only the checks whose name matches
BROWSER_E2E_LIST=1 node tools/e2e/smoke.mjs   # the names of the checks, in run order
BROWSER_E2E_REQUIRE_PATCHED=1 node tools/e2e/smoke.mjs   # release runs: a check that needs a libcef patch fails instead of skipping
BROWSER_E2E_PORTAL=1 node tools/e2e/smoke.mjs # fail, not skip, without dbus-daemon or python-gobject
node tools/e2e/governor.mjs                   # freeze/discard end-to-end test (~1 minute)
node tools/e2e/wayland-drag.mjs [--hyprland]  # tab drag-out on Wayland (needs mutter, python-gobject)
node tools/privacy/idle-check.mjs             # no request the user did not cause (~3 min; strace)
node tools/bench/memory.mjs --tabset tools/bench/tabsets/mixed-20.txt --label <name> [-- <switches>]
node tools/bench/run.mjs --suite speedometer --browser release,chromium --runs 5 --name <name>
node tools/bench/ui-state.mjs --label <name> [--binary <path>]   # messages to the UI page
cargo run -p vault --example fido2_check [-- --two-keys]   # manual: real security key(s)
cargo run -p sealer --example tpm_check [-- --wrong-pin]   # manual: this machine's TPM
cargo run -p sealer --example tpm_check -- --swtpm         # manual: two swtpm simulators
target/debug/examples/cgroup_check                 # manual: a plugin host starts in its cgroup (build it with `cargo build -p host -p plugins --examples`; run from a delegated cgroup)
packaging/build.sh && packaging/stage.sh --libcef <dir> --cef-dist <dir>   # Linux install tree; then packaging/{deb,rpm}/build.sh, packaging/test/run.sh <distro> (packaging/README.md)
packaging/appimage/build.sh; packaging/test/appimage.sh <distro>   # the AppImage, and its installer and updater in a container (needs packaging/build.sh --test-updater)
```

Building the workspace needs tpm2-tss (headers and `.pc` files; the Arch package has
them), because the TPM helper (`sealer`) links it through `tss-esapi`; the browser's
executable and `vault` never do (`readelf -d target/debug/browser | grep NEEDED` lists no
libtss2). libfido2 is not needed to build: the FIDO2 method loads `libfido2.so.1` when
first used.

`cargo test` also needs Node, the JavaScript SDK's dependencies
(`npm --prefix sdk/js ci`) and the `wasm32-unknown-unknown` target
(`rustup target add wasm32-unknown-unknown`): the `devkit` tests build its templates,
and fail saying what is missing.

The hardware checks are not part of `cargo test` (which only compiles them): they need a
security key, access to `/dev/tpmrm0` (group `tss` on Arch), or a working `swtpm`, and
they ask for touches and PINs. Each works in a throwaway directory, prints `[ok]` or
`[FAIL]` per step and exits non-zero on failure. Run them after changing `fido2*`,
`tpm*` or the prompt contract, and report which were run. Never run them against a
browser profile, and never use a real PIN that protects anything else.

The benchmark launches the browser in a systemd user scope, opens a tab set, settles and
writes `results/<label>-<date>/run.json`. The browser moves itself into its own
`app-org.chromium.Chromium-*.scope` (older builds: Chromium moved only the browser
process there), so the harness measures every cgroup holding a
descendant of the launched process. Do not compile or run heavy jobs while it measures.

The end-to-end test launches `target/debug/browser` on a throwaway profile with a DevTools
port, serves fixture pages locally, drives the UI page and the tabs, and checks tab
handling, navigation, popups, the error page, bridge isolation and clean exit. Run it after
any change to `shell/`, `ui/` or startup code.

On Linux it starts its own X server with `Xvfb :<n> -screen 0 1400x900x24 -nolisten tcp`
and runs the browser there with `--ozone-platform=x11` (allowed on any profile), so the
clipboard checks never touch the desktop's clipboard and no tiling compositor resizes
the window mid-check. Without Xvfb, or with `BROWSER_E2E_DISPLAY=shared`, it uses the
desktop and restores only the text the clipboard held. A headless Weston
(`weston --backend=headless`) is not a substitute: it has no input seat, so focus and
drag checks fail there. Each DevTools call is limited to 15 s and each check to 90 s; a
check over its limit fails with a message and the run continues.

The checks run in the order `tools/e2e/smoke.mjs` lists them, against one browser, so a
check sees what the checks before it left (open tabs, the active tab and workspace, a
saved login). The header of each module in `tools/e2e/checks/` says what its checks rely
on. Put a new check in the module of its feature and in the list where the state it needs
exists; a check that changes shared state (layout, theme, search engine, workspaces) puts
it back. `BROWSER_E2E_ONLY` runs a subset, which fails where a check relies on one that
did not run; the full run is what counts.

Run the browser on a throwaway profile (never on your real profile while developing):

```sh
cargo run -p app -- --user-data-dir="$(mktemp -d /tmp/browser-dev-XXXX)" https://example.org
./target/debug/browser --user-data-dir=/tmp/browser-dev-1 https://example.org
```

- On Linux the build script gives the `browser` executable a `RUNPATH` of `$ORIGIN`
  (every profile), so it finds `libcef.so` in its own directory without
  `LD_LIBRARY_PATH`; `cargo run` and the end-to-end harness still set `LD_LIBRARY_PATH`,
  which takes precedence over `RUNPATH`. Installed copies rely on the install directory
  being root-owned (ADR 0056).

- Positional arguments are links from another program (`security::relaunch`, ADR 0063):
  asked about by default, in a tab of their own. With a DevTools port (throwaway profiles
  only) the first one, if `http` or `https`, opens directly in the first tab; without
  one the first tab is `about:blank`.
- Without `--user-data-dir` the browser uses the real profile:
  `$XDG_DATA_HOME/nyzuri-browser` (only if `XDG_DATA_HOME` is absolute), otherwise
  `~/.local/share/nyzuri-browser`. The product is Nyzuri Browser (uqLock), a name that
  may still change: keep it in the constants that hold it (`packaging/name.env`,
  `system::profile::APP_DIR_NAME`, `updates::install`, `crates/updater/src/lib.rs`,
  `package::names`). A profile in the earlier `northlight-browser` directory is moved
  at start (ADR 0072); labels that spell "northlight" inside sealed or signed formats
  never change. Tests and automation must never touch the real profile (under either
  name).

CEF binaries (from the `cef-dll-sys` build script):

- The first build downloads the CEF "minimal" distribution (about 340 MB archive, about
  1.6 GB extracted, plus a copy of the runtime files) into the build script's `OUT_DIR`
  under `target/`. `cargo clean`, a new
  worktree or a new profile (`--release`) downloads it again.
- To reuse one download, export `CEF_PATH` to a directory outside the repo
  (e.g. `~/.cache/cef`); the build script downloads into `$CEF_PATH/<cef-version>` if the
  version is missing and checks the version of what it finds.
- On Linux the build script copies the CEF runtime files (`libcef.so`, `*.pak`,
  `icudtl.dat`, `v8_context_snapshot.bin`, SwiftShader/Vulkan libraries, `chrome-sandbox`,
  `locales/`) next to the executable in `target/<profile>/`, and links `libcef` dynamically.
  If you run the binary from elsewhere, keep those files next to it (the `RUNPATH`
  finds `libcef.so` there), or CEF fails at startup.
- `chrome-sandbox` is copied as an ordinary user-owned file, not setuid root. Whether the
  sandbox then starts depends on unprivileged user namespaces being available on the machine.
  If the sandbox fails to start, stop and report it; never work around it (see Security).

### Before every commit

1. `cargo fmt --all -- --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test`
4. For changes that affect startup, the UI or CEF behaviour: `node tools/e2e/smoke.mjs`
   passes, and a manual launch on a throwaway profile looks right.
5. Docs, ADR and `CHANGELOG.md` updated if behaviour, architecture or user-visible output changed.
6. `git diff --staged` reviewed: no unrelated changes, no secrets, no AI references, no
   local files (see Git).

If a check fails on code you did not touch, do not fix it inside your change: report it and
let a human decide (for example a separate `style:` commit).

## Working rules

**Before coding**
- State your assumptions. If a request has several interpretations, list them instead of
  picking one silently. If something is unclear and a wrong guess is costly, ask.
- If there is a simpler approach or the request rests on a mistaken premise, say so before
  implementing.
- Read before writing: the affected code, its callers and the shared utilities. Reuse what
  exists before creating anything new.

**While coding**
- Minimal code: nothing that was not requested, no single-use abstractions, no speculative
  configurability, no new dependencies without justification (see Dependency policy).
- Surgical changes: do not touch adjacent code, comments or formatting. Remove only what your
  change made unused. Mention pre-existing dead code; do not delete it.
- Respect existing conventions. If one looks harmful, say so instead of changing it. If two
  patterns conflict, pick one, explain why, and do not mix them.
- Fail visibly: no silenced errors, no default values, invented data or mocks that make
  something look like it works. If a capability is missing (no swap, no cgroup delegation,
  no presence-gated key), the browser says so in logs and UI and disables the feature.

**Verification**
- Turn every task into a verifiable goal. Bug: write a test that reproduces it, watch it
  fail, then fix it.
- Never weaken, delete, skip or `#[ignore]` a test to make it pass. If you believe a test is
  wrong, say so and explain why.
- Never claim success if something was skipped, could not be run or could not be verified.
  Say exactly what was and was not checked.

## Rust guidelines

**Errors**
- No `unwrap`, `expect` or `panic!` in production paths. The only exception is a documented
  invariant, with a comment explaining why it cannot fail. Tests may use `unwrap`.
- Return `Result` from fallible functions. Error types are small structs or enums
  implementing `Display` (see `profile::NoHomeError`, `guard::Refusal`); adding `thiserror`
  or `anyhow` is a dependency decision.
- Error messages: lowercase, specific, include the failing value and the OS error, and say
  what to do when that is useful: `cannot create profile directory {path}: {err}`.
- Fatal errors in the browser process are printed to stderr with an `error:` prefix and the
  process exits with a non-zero code. Warnings use a `warning:` prefix.
- No silent fallbacks: never replace a failed lookup with a default without telling the user.

**`unsafe`**
- Only inside FFI wrappers (CEF, libc, kernel interfaces), kept as small as possible behind
  a safe API.
- Every `unsafe` block has a `// SAFETY:` comment stating the invariants that make it sound.
- Prefer what the `cef` crate already wraps over raw `cef::sys` calls.

**CEF threading**
- CEF callbacks run on specific CEF threads. Browser creation and window work happen on the
  UI thread (`currently_on(ThreadId::UI)`, see `on_context_initialized`); resource-request
  callbacks such as `OnBeforeResourceLoad` run on the IO thread.
- Never block the UI or IO thread: no file or network I/O, no waits, no locks held across
  slow work. Post work to a worker thread and post results back with CEF tasks.
- `memory.reclaim` writes block for a long time and run only on dedicated worker threads,
  never on UI, IO or devtools-protocol threads.
- Shared state between CEF threads uses atomics or `Mutex`es with short critical sections.

**Testability**
- Keep decision logic in small pure functions; keep I/O at the edges.
- Inject environment, clock and filesystem access instead of reading them inside logic:
  pass `impl Fn(&str) -> Option<String>` for environment lookups (see `profile::resolve`,
  `guard::injection_env_vars`), a timestamp or clock parameter for time, paths or readers
  for files.
- `policy`, `predict` and `ipc` stay free of I/O so the replay simulator and production run
  the same code.

**Platform code**
- Linux-specific code (cgroups, `prctl`, `/proc`, D-Bus) lives behind
  `#[cfg(target_os = "linux")]`. Other platforms get an explicit error such as
  `memory reclaim is not supported on {os}`, never a silent no-op.

**Naming and structure**
- Crate names are short lowercase single words. Modules are named after the concept
  (`profile`, `guard`), not after patterns (`utils`, `manager`, `helpers`).
- Functions describe what they return or do: `user_data_dir`, `check_switches`, `is_subprocess`.
- Constants for fixed lists and names (`DANGEROUS_SWITCHES`, `APP_DIR_NAME`), with a comment
  explaining why each entry is there.

**Logging**
- Until a logging crate is chosen in an ADR, use `eprintln!` with the `error:` and `warning:`
  prefixes.
- Never log secrets, keys, cookies, credentials, page contents or full URLs with query
  strings.

## Testing guidelines

- **Unit tests** live next to the code in `#[cfg(test)] mod tests` and cover pure logic. They
  use no network, no real profile, no real home directory and no real clock; inject what
  they need.
- **Integration tests** (`crates/<name>/tests/`) exercise real CEF, cgroups or the filesystem.
  They use temporary directories and say clearly when the environment lacks what they need
  (fail with a message, never pass silently).
- **Benchmarks and measurements** are not tests. They run through the benchmark harness in
  `tools/` and write to `results/` (see Measurements).
- **Golden tests** compare against hand-written fixtures with known expected output (for
  example a short event trace and the ticks and labels it must produce). Expected values are
  computed by hand or from the specification, never by copying the code's current output.
- A meaningful test fails if the business logic changes. Test behaviour and edge cases (last
  occurrence wins, empty values, paths inside the protected directory), not that a mock was
  called.
- Iterate over the full list when a rule applies to a list (see
  `refuses_every_dangerous_switch_on_real_profile`) so new entries are covered automatically.
- Test names are sentences describing the behaviour: `empty_user_data_dir_means_real_profile`,
  `fails_without_home`. No `test_` prefix.
- Security-relevant code (switch parsing, path comparison, IPC decoding, manifest parsing)
  gets tests for hostile input: odd casing, repeated switches, `--` separators, symlinks.

## Documentation guidelines

**Rustdoc**
- Every module starts with `//!` docs that explain why the module exists and the main design
  constraint, not only what it contains (see `guard.rs`).
- Every public item has `///` docs: what it does, what it returns on failure, and any
  invariant the caller must uphold (`ProfilePaths`: "CEF requires `cache` to be inside `root`").
- Add examples where usage is not obvious; in pure crates write them as doc tests so
  `cargo test` runs them.
- Comments explain why, in self-contained terms: name the external behaviour or source
  (a Chromium switch, a kernel version, a CEF limitation). No references to tasks, plans,
  tickets or conversations.

**README.md** (keep these sections current)
- What the browser is and its current status; supported platforms and prerequisites (kernel,
  cgroup v2, swap or zram); build and run commands; how to report security issues (points
  to `SECURITY.md`); license.

**ADRs** (`docs/adr/NNNN-title.md`, four-digit sequence, kebab-case title)
- Write one for decisions that are expensive to reverse: a new crate or dependency with wide
  reach, process model, engine or windowing changes, security architecture, storage formats,
  platform scope, the license.
- Template:

  ```markdown
  # NNNN. Title

  Status: Proposed | Accepted | Superseded by NNNN | Deprecated
  Date: YYYY-MM-DD

  ## Context
  The forces at play, facts with sources, measurements with links to results/.

  ## Decision
  What we do, stated in one or two sentences, then details.

  ## Consequences
  What becomes easier or harder, risks, and the observation that would make us revisit it.
  ```

- Accepted ADRs are not edited except for their status; a new ADR supersedes an old one.

**docs/ layout**
- `docs/adr/` decisions; `docs/security/threat-model.md` threat model;
  `docs/security/claims.md` every public security claim mapped to the test that proves it;
  other topic documents in kebab-case at the top of `docs/`.

**CHANGELOG.md**
- Keep a Changelog format with an `Unreleased` section and `Added`, `Changed`, `Deprecated`,
  `Removed`, `Fixed`, `Security` headings. Add an entry for every user-visible change.
  Entries describe effects for users, not implementation steps.

**Style**
- Professional, concise, plain English. No marketing language.
- No performance or security claim without backing: performance numbers link to a run in
  `results/`; security claims appear in `docs/security/claims.md` with a test. Mark anything
  not yet measured or verified as `UNVERIFIED`. Never call the browser "unstealable".
- No mention of AI tools or agents anywhere in committed docs.

## Measurements

- Performance numbers come only from the benchmark protocol described in
  `results/README.md`. Never quote a number that is not stored in `results/`, and never
  estimate one and present it as measured.
- Each run lives in `results/<name>-<YYYY-MM-DD>/` with machine-readable JSON and a
  `README.md` recording: kernel, distro, CPU, RAM, GPU, swap type and size (`/proc/swaps`),
  zram algorithm, zswap state, MGLRU state, CPU governor, power source, Chromium/CEF version,
  flags used, commit hash, tab set, sample counts, and how p50/p95 and confidence intervals
  were computed.
- The headline memory figure is the **governed total**: `Pss_Anon + Pss_Shmem` over all
  browser processes, plus `SwapPss` divided by the zram compression ratio (compressed
  pages still occupy RAM). Clean file cache (the mapped CEF library) is excluded because
  the kernel can drop it at any time; report it separately (`cgroup.file`). Never present
  a figure that ignores memory moved to zram. Total PSS, cgroup totals and system memory
  are recorded as diagnostics; system memory is noisy on a shared machine.
- A golden profile is copied fresh for each run; warm-up pass first; baselines run on the
  same day with the same pages. Runs are never edited after the fact; a bad run is replaced
  by a new one with an explanation.

## Security guidelines

- **Never weaken Chromium's protections**, including for performance or debugging: no
  `--no-sandbox`, `--single-process`, `--disable-web-security`, no disabling site isolation,
  no `no_sandbox = 1` in `Settings`, no disabling the `cef` crate's default `sandbox` feature.
- Remote debugging stays off on the real profile (`remote_debugging_port: 0`). The throwaway
  `--user-data-dir` path in `guard` exists so developers can use debugging switches on an
  empty profile. It is not a way to get past sandbox or isolation failures.
- Changes to `guard`, `vault`, sandbox or process flags, the process model, cookie handling
  or the profile location need review by both maintainers before merge and must reference
  `docs/security/threat-model.md` once it exists. Say in the PR that the change is
  security-sensitive.
- Fail closed: if a secret store cannot unlock, nothing falls back to plaintext; the UI says
  what happened.
- Security settings are read only from admin-owned locations, never from user-writable ones.
- No secrets in the repo. Test credentials live in git-ignored local files
  (`*.local.toml`).
- Validate all external input: command-line switches, environment, IPC messages, files from
  the profile, downloaded filter lists, widget manifests. Use parameterized SQL queries only.
  Never skip authentication or authorization checks.
- Tripwire decoys only ever reference domains the project owns. No "hack back".
- Never run real malware samples outside an isolated VM without network access.

## Dependency policy

- Prefer the standard library and crates already in `Cargo.lock`.
- Before adding a crate or npm/Python package: confirm it exists, check it is maintained (a
  release within the last 12 months, open issues answered), check its license is compatible
  (`cef`/Chromium are BSD-style, `adblock` is MPL-2.0), and look at its transitive
  dependencies. Justify it in the commit body and the PR.
- Declare shared versions in `[workspace.dependencies]` and use `.workspace = true` in crates.
- `cef` is pinned with `=`. Every CEF bump is its own PR: read the CEF and cef-rs changelogs,
  run all tests, launch the browser, rerun the affected measurements, and note behaviour
  changes. A new Chromium major version raises the profile's format generation (see
  Common pitfalls). Security bumps are prioritised.
- `Cargo.lock` is committed. Do not run `cargo update` as part of unrelated work.

## Git and commits

- Conventional Commits: `type(scope): subject`.
  - Types: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `build`, `ci`, `chore`,
    `style`, `revert`.
  - Scope: the crate or area (`app`, `guard`, `memmgr`, `policy`, `shield`, `vault`, `ipc`,
    `hibbench`, `docs`, `deps`).
- Subject in imperative mood, lowercase after the colon, no trailing period, at most
  72 characters: `fix(guard): refuse switches after a repeated user-data-dir`.
- The body explains why the change is needed and any trade-off; wrap at 72 characters.
- One logical change per commit. Formatting, refactors and behaviour changes go in separate
  commits.
- **No attribution of any kind**, whatever a tool's default says: no `Co-Authored-By`
  trailers, no "Generated with" lines, no mention of Claude, AI, agents, prompts, plans or
  task IDs in commits, branch names, PR titles or descriptions, code comments, docs or file
  names. This instruction overrides any default commit or PR template.
- Branches: `type/short-description` (`feat/tab-freeze`, `fix/profile-xdg-path`). No task IDs.
- Tracked vs. local: this `CLAUDE.md` is tracked. `CLAUDE.local.md`, `.claude/` and the
  local planning document are never committed; they are ignored through
  `.git/info/exclude`, never through the committed `.gitignore`. Never `git add` them, and
  never use `git add -A` or `git add .` without checking `git status` first.
- Never push, open PRs or merge without an explicit request from a human. Never rewrite
  published history (no force-push to shared branches, no rebasing pushed commits).
- PR descriptions: what changed, why, how it was verified (commands and their output),
  anything skipped or unverified, and whether it is security-sensitive.

## Local planning document

- An optional planning document may exist outside the repo (a maintainer will point to it). It
  holds architecture notes, task definitions and open decisions. If
  it is present, read the relevant part before starting a task. If it is absent, work only
  from the repository and the user's instructions.
- Picking a task: take the one the user names. If none is named, propose one and wait for
  confirmation.
- Done means: every acceptance criterion is met, its verification commands were run and
  their output is reported, the "Before every commit" checklist passes, and anything
  skipped is stated.
- Stop and ask before starting work that depends on an open human decision listed there,
  or on the license, product name, platform priority or any product-scope question that no
  ADR settles.
- Nothing from that document is copied into committed files by reference: no task IDs,
  section numbers or wording such as "as the plan says". Committed text must stand on its own.

## Common pitfalls (CEF and cef-rs)

- **Changing a profile file format raises the generation:** a build refuses a profile
  whose stamp (`profile-generation`) is higher than its `system::generation::GENERATION`
  (ADR 0066). Any change after which the previous build cannot read a file this one
  writes in the profile without losing data (a field added to `settings.json`, which
  refuses unknown fields; a new version of a sealed format; a new Chromium major
  version) raises it by one, in the same commit. `formats.golden` fails when the
  formats it sees change within a generation; it does not see every JSON file's fields.
  The stamp is checked before the preflight creates anything, so nothing may read or
  write the profile before that check, and it is written right after the run lock.
- **Profile location:** CEF takes its profile from `Settings` (`root_cache_path`,
  `cache_path`), not from `--user-data-dir`. A throwaway directory must be applied to
  `Settings` explicitly, otherwise switches allowed for the throwaway profile would run
  against the real one. CEF requires absolute paths, and `cache_path` must be inside
  `root_cache_path`.
- **One executable, many processes:** renderer, GPU and utility processes run `main` again
  with `--type=`. The preflight and checks for the browser process must not run in
  subprocesses, and anything placed before `execute_process` runs in every process.
  `execute_process` returns `>= 0` in subprocesses (exit with that code) and `-1` in the
  browser process. One more process runs the same executable without CEF: the file
  chooser's helper, started by the browser with exactly `--portal-file-chooser` and
  dispatched in `main` before anything else (`system/portal`).
- **API version:** `main` calls `api_hash(sys::CEF_API_VERSION_LAST, 0)` before
  `execute_process` to declare the API version the bindings were built for. Keep that order.
- **Shutdown:** the message loop quits when the open-browser count reaches zero
  (`on_before_close`).
- **Closing a browser in CEF Views:** `do_close` must return 1 and the browser view must be
  detached from the window (posted as a task); returning 0 makes CEF close the whole window.
- **Binding a tab to its browser:** CEF creates the browser when the view joins the window.
  Register the tab before attaching the view and bind it in
  `BrowserViewDelegate::on_browser_created`; matching in `on_after_created` is unreliable.
- **Chrome style vs Alloy style:** CEF allows only one Chrome-style browser view per window
  (`Cannot add multiple Chrome style BrowserViews`), so a custom tab strip requires Alloy
  style. Alloy shows no Chrome UI: error pages, permission prompts and dialogs are ours to
  provide. Permission requests and page dialogs are asked in the UI; a request that
  `prompts.rs` cannot describe is denied without asking (fail closed).
  Off-screen rendering also forces Alloy style. The style is chosen per view via
  `BrowserViewDelegate::browser_runtime_style` and per window via `window_runtime_style`.
- **DevTools (CEF 158):** `show_dev_tools` creates a Chrome-style browser (Chrome's
  `DevToolsWindow`) whatever the delegate asks, and it only works in a window of its
  own: in our Alloy window or an overlay it crashes the browser, and in a Chrome-style
  window it takes over the window (closing DevTools closes the window; refusing that
  leaves a dead Chrome `Browser` that crashes Chrome's download code). The dock
  therefore shows DevTools' frontend in an Alloy view of ours, connected to the page
  through the browser's own WebSocket server (`devtools.rs`, ADR 0013). Do not call
  `show_dev_tools` for tabs. The page's CEF DevTools session (`execute_dev_tools_method`)
  lives as long as the page; anything that enables domains for a while gets a session
  of its own (`Target.attachToTarget` with `flatten`) and detaches it. CEF can answer
  inside `execute_dev_tools_method`, before its id is returned: match answers to ids in
  a posted task. DevTools' appearance (`ui/devtools-theme.css`) overrides their design
  tokens by name; on every CEF bump, check the names still exist in the frontend
  (the dock's end-to-end check fails if they changed).
- **PDF viewer tokens:** the PDF viewer is a frame of Chromium's PDF extension inside
  the tab; the browser styles it with a style sheet made through a DevTools session
  attached to that frame (`shell/pdf_viewer.rs`, ADR 0042). The sheet sets Chromium's
  token names (`ui::theme::pdf_viewer_sheet`): on every CEF bump check the PDF viewer
  tokens still exist in the viewer (`navigation.pdfViewerTheme` fails if they stopped
  applying). Answers from a session attached to a frame carry a `sessionId`, and CEF
  gives them to observers only as raw messages (`on_dev_tools_message`), never to
  `on_dev_tools_method_result`. Annotations (`PdfInk2`) are on by default in CEF 158;
  the viewer's flags (`chrome.resourcesPrivate.getStrings("pdf")`, read by
  `navigation.pdfAnnotations`) show what is on, and the Google ones (Drive, summaries,
  Searchify) must stay off. Saving an annotated PDF asks for a file through
  `chrome.fileSystem.chooseEntry`, which reaches the browser's file chooser
  (`navigation.pdfSavesAnnotations`); an edited PDF asks before it is left (a `leave`
  prompt), which a check that edits must answer.
- **Printing:** Alloy has no print dialog; `shell/handlers/print.rs` answers CEF's print
  handler and saves each job as a PDF (ADR 0043). Out-of-process printing
  (`EnableOopPrintDrivers`, disabled in `tuning.rs`) bypasses CEF's handler and fails
  every job with Chromium's own error dialog; on every CEF bump check that
  `downloads.printSavesPdf` still passes.
- **Page fullscreen:** Alloy only reports `requestFullscreen` (`on_fullscreen_mode_change`);
  `shell/fullscreen.rs` hides the browser's regions, makes the window fullscreen and
  draws the hint (ADR 0047). Chromium grants fullscreen only to a page with the keyboard
  focus, also for a DevTools `userGesture` evaluation: activate the tab with `focus`
  first. A keyboard lock taken in or after fullscreen sends every key but Escape to
  the page, the escape chord included, until the page unlocks: test Escape with the
  real keyboard (`nativeKeyboard`), which is what the lock captures.
- **`BoxLayout` shrinks children:** a child larger than its panel's room is resized,
  never clipped, so a panel cannot slide a view that keeps its size. A preferred size
  with a zero side is "use the default" (the view's current size): hide a view instead
  of giving it a length of 0.
- **cef-rs `wrap_*!` macros:** the unit-struct form (`struct X;`) of delegate macros with
  more than one `impl` block drops the first block and fails to compile; use `struct X {}`.
  Fields cannot carry `///` docs (`no rules expected #`; use `//`) and must be `Clone`
  (wrap a value to take once in `Arc<Mutex<Option<_>>>`).
- **Re-entrancy:** CEF calls can synchronously invoke our handlers. Never hold the
  `RefCell` state borrowed across a CEF call; post a task for structural changes.
  `send_dev_tools_message` can deliver the answer to the observer before it returns:
  record a message id as pending before sending it, never after.
- **Chromium's own systemd scope:** on its first XDG portal request Chromium moves the
  browser process, and only that process, into `app-org.chromium.Chromium-<pid>.scope`
  (`components/dbus/xdg/systemd.cc`; no switch disables it, it is skipped only under
  Flatpak/Snap or without systemd). Processes started before (zygotes, renderers,
  network service) stay in the launch cgroup. `scope::enter` creates that unit first,
  delegated, so Chromium's attempt fails with `UnitExists` (logged by Chromium as an
  `ERROR` line, expected) and everything stays in the browser's own scope. If the unit
  name Chromium computes changes, this silently stops working: keep `scope::unit_name`
  in step with `version_info::nix::GetAppName`. Without the scope, `memory.reclaim` is
  only written to cgroups that contain browser processes exclusively. Other programs can
  move the browser out of its scope too (a process manager that groups processes by
  executable name, e.g. every `browser`); systemd then removes the empty scope. The
  browser warns once, gives the scope up and measures its process tree through `/proc`
  (`Scope::still_inside`). To test the in-scope path on such a machine, run a copy of
  the binary under another name in `target/debug/`.
- **cgroup charging:** memory stays charged to the cgroup that allocated it; moving a
  process to another cgroup does not move its memory. Renderers are therefore moved
  into their own cgroup within milliseconds of the fork (when CEF announces the
  launch); moving them after the page loaded leaves their memory behind.
- **Process titles and argv:** CEF gets the process's original `argv` (`argv.rs`) so
  that Chromium can retitle zygote children as `--type=renderer
  --renderer-client-id=<n>`; Chromium then overwrites the argument memory, so read
  `std::env::args()` only before `execute_process`. Frame identifiers start with the
  renderer client id in hex.
- **Experiments that did not work** (do not retry without new evidence):
  `Memory.forciblyPurgeJavaScriptMemory` destroys the page's JavaScript context;
  `--process-per-site` keeps discarded tabs' memory in the shared renderer;
  `MemoryPurgeOnFreeze`, `--enable-low-end-device-mode`, `--js-flags=--optimize-for-size`,
  `--disable-quic`, `--force-gpu-mem-available-mb`, Skia cache limits and a GC before
  freezing made no measurable difference. mimalloc in place of glibc malloc (exported
  from the executable, which libcef's `__libc_*` imports bind to) held 14-60 % more
  memory than the tuned glibc heap (`results/alloc-mi3-1-mixed5-2026-11-29`); it also
  crashed until `dlsym` was replaced, because libcef looks up `malloc_usable_size` with
  `dlsym(RTLD_NEXT)` and gets glibc's.
  Retested after the heap tuning
  (`results/tabpurge-screen-2026-11-29`, `results/tp-*`): `MemoryPurgeOnFreeze`,
  `HeapProfiler.collectGarbage` and `Memory.simulatePressureNotification` (which acts
  on all processes, not one tab) before freezing free no measurable memory and keep
  no more tabs alive; Chromium already halves a hidden renderer 13-20 s after hiding
  it, before the freeze. Pressure plus collection had fewer anonymous refaults in four
  mixed-20 pairs (unexplained, not adopted, `results/tp-base-1-mixed20-2026-11-29`).
  `Memory.prepareForLeakDetection` terminates the page's workers (protocol description,
  not tried); never use it.
  This V8 does not know `--bytecode-old-age` or `--flush-code-based-on-time`, which
  Chromium's `V8FlushBytecode` and `V8FlushCodeBasedOnTime` features still pass
  (`results/jsflags-saver-1-mixed5-2026-11-29`); check `strings libcef.so` for the
  underscored name before relying on a V8 flag. KSM (`PR_SET_MEMORY_MERGE`) is excluded for
  security: page deduplication across renderers enables cross-site timing side channels.
  Reporting a low-end device to sites (Save-Data, `deviceMemory`, `hardwareConcurrency`)
  saved no memory on 30 heavy sites, and the per-tab DevTools overrides give workers
  and request headers values that contradict the window's
  (`results/capability-signals-2026-11-29`).
  `--disable-extensions` alone does not stop component extensions with a background
  service worker: CEF 158 still starts Chrome's "Gemini in Chrome" extension until
  `--disable-component-extensions-with-background-pages` is added too.
  `GLIBC_TUNABLES=glibc.malloc.arena_max=2` saved nothing measurable: the memory the
  browser process keeps is in its main heap (`results/arena2-mixed20-2026-12-01`).
  Compressing a tab's renderers as soon as it is frozen kept one more tab alive at the
  same honest total but read about six times as many pages back from zram
  (`results/compress-frozen-mixed20-2026-12-01`; the cause is the next pitfall). CEF 158
  lacks `AutomaticLazyFrameLoadingToEmbeds` and `AutomaticLazyFrameLoadingToAds`
  (`results/lazy-frames-check-2026-12-01`).
- **Compress only after Chromium's background purge:** Blink's `MemoryPurgeManager`
  sends every hidden renderer a critical memory-pressure signal at a random time after
  hiding (`MemoryPurgeInBackground`, 1-4 min by default), and V8 and Oilpan then mark
  the whole heap. Memory compressed before that comes back: 70 % within 150 s
  (`results/frozen-touch-2026-12-01`). The browser sets the delays to 15-20 s
  (`tuning::ENABLED_FEATURES`) and the governor compresses a tab only 35 s after hiding
  (`governor::COMPRESS_AFTER`); change both together. `MemoryPurgeOnFreeze` cannot move
  the purge: a freeze asks for one through `RequestMemoryPurgeWithDelay`, which does
  nothing while the background purge's timer is pending, and that timer runs from the
  moment the tab is hidden. Blink's one-shot timers 5 minutes after a page loaded also
  read some compressed memory back in the diagnostics, but not measurably in mixed-20
  (`results/purge-before-compress-2026-12-02`).
- **Allocator:** `libcef.so` does not route `malloc` to PartitionAlloc as Chrome does,
  so every process uses glibc malloc, which keeps freed memory. `heap.rs` sets a fixed
  `mmap` threshold in `main` and trims the heaps on a timer, skipping a trim while
  nothing was freed through libcef (a trim reads every free chunk's header, which
  brings compressed pages back from zram). Never start a thread
  before `execute_process` returns in a zygote: it must stay single-threaded to fork
  renderers; renderers start their trimming thread in `on_web_kit_initialized`. The
  other processes (GPU, network, storage, audio) trim from inside `free`: the
  executable defines `__libc_free`, which libcef's allocator shim imports instead of
  `free`. On every CEF bump check `nm -D --undefined-only libcef.so | grep __libc_free`;
  if the import disappears, those processes silently stop trimming.
- **UI page:** `cargo build` fails until `npm --prefix crates/app/ui run build` has run
  on the current sources: `build.rs` compares a fingerprint of `ui/` with the one Vite
  wrote into `ui/dist/inputs.hash`. The commands and the state the UI exchanges with the
  browser are Rust types (`commands::Command`, `shell::ui_state::UiState`); `cargo test`
  regenerates their TypeScript in `ui/src/bindings/`, which is committed, so changing them
  makes the UI fail to type-check until it is adapted. A new type the UI imports is a
  loop (no bindings until `cargo test` runs, no build until the UI builds): stash the UI
  sources, build the UI, run `cargo test`, restore them and build the UI again.
  `push_state` only asks for a push, sent by one posted task; every other message goes
  through `ui_page::send`, which sends a pending state first, so never call it while the
  shell state is borrowed. Favicons and the link status travel in messages of their own.
  The page's scripts and styles are inlined and
  allowed by hash in its Content-Security-Policy; never add `'unsafe-inline'`, inline
  `style` attributes or remote resources. npm packages never run install scripts
  (`ui/.npmrc`), versions are exact and locked, and runtime dependencies stay minimal.
- **Theme tokens live on the body:** `applyLook` sets the resolved theme's tokens as
  custom properties on each document's body (CSSOM `setProperty`, which the policy
  allows). A custom property declared on `:root` that uses a token resolves it with the
  root's value and never follows the theme: declare derived tokens on `body` or below
  (`tokens.css`). The colour tokens are registered with `@property` so they can fade;
  a style file that reuses one of their names for another type breaks it (`--bar` in
  `layout-preview.css` is a length and is therefore not registered).
- **Link order:** libcef replaces `close()` and looks up libc's with
  `dlsym(RTLD_NEXT)`, so `libcef.so` must precede `libc.so.6` in the binary's `NEEDED`
  list (`readelf -d target/debug/browser | grep NEEDED`). The `#[link(name = "cef")]`
  block in `main.rs` guarantees it; without it, any dependency on the `libc` crate makes
  the browser abort at startup with "close symbol missing".
- **`set_preference` needs a non-empty error buffer:** the cef crate (158.0.0) passes a
  null pointer for an empty `CefString` or `None` as `error`, CEF's C API then refuses
  the call and returns 0, and nothing is set. Use `shell::privacy::set_preference`,
  which always passes a non-empty buffer. The error text does not come back through the
  crate. Preferences reach Alloy-style views (renderer preferences included).
- **cef-rs defaults are not CEF's defaults:** trait methods return `Default::default()`.
  `can_download` then cancels every download and `on_before_resource_load` returns
  `ReturnValue` 0, which is `CANCEL`. Return explicit values. Unhandled
  `on_already_running_app_relaunch` (a second start on the profile) makes CEF open a
  Chrome-style window with Chrome's new tab page. Its command line is the second
  process's whole argv, the switches CEF and the browser's own start add included,
  plus `--xdg-activation-token` when that process had one in its environment, which a
  handled relaunch keeps Chromium from using (ADR 0063).
- **The Chrome Web Store reaches Chromium's installer:** even with
  `--disable-extensions`, Chromium gives pages of `https://chromewebstore.google.com`
  `chrome.webstorePrivate` and `chrome.management`; with them "Add to Chrome" opens
  Chromium's own install dialog and downloads the package before Chromium refuses it.
  CEF's `on_context_created` runs before Chromium adds `window.chrome`, so
  `security::web_store` defines it there with both fixed to `undefined` (Chromium then
  logs "Failed to create API on Chrome object.", expected). The end-to-end check serves
  a fixture at the store's address (`--host-resolver-rules`), which gets the real
  bindings; if a CEF bump changes how they are added, it fails.
- **Known CEF Alloy crashes:** `RequestContext::CloseAllConnections` while tabs are
  being discarded crashed the browser (SIGSEGV in an `AlloyBrowserHostImpl` cookie-flush
  callback); do not call it. FedCM shows a Chrome dialog Alloy lacks and crashed the
  browser, so the `FedCm` feature is disabled. When a check fails, look at
  `coredumpctl list browser` for crashes the test did not report. The browser process
  itself is non-dumpable (`guard::deny_ptrace`), so its own crashes show there only for
  root (with `fs.suid_dumpable` 2); renderers and other subprocesses are unaffected.
- **Non-dumpable browser process:** `PR_SET_DUMPABLE` 0 is inherited by `fork`, and the
  zygote's namespace sandbox is set up in a forked child that must write its own
  `uid_map`; set at startup it made Chromium abort with the SUID-sandbox error. It is
  set in `on_context_initialized`, after the zygotes exist. Debuggers, `perf` and the
  memory benchmark need `--allow-ptrace` (throwaway profiles only).
  A non-dumpable process's `/proc/<pid>` files belong to root, and services that
  identify a D-Bus caller through them refuse it: xdg-desktop-portal 1.22 opens
  `/proc/<pid>/root` of the sender and answers `AccessDenied` ("Unable to open
  /proc/<pid>/root"). Never call a portal from the browser process, and never toggle
  dumpable around a call: a freshly exec'd helper is dumpable and asks instead
  (`system/portal/helper.rs`, ADR 0064). The end-to-end test's fake portal refuses such
  callers too.
- **Benchmark shutdown noise:** stopping the benchmark's systemd scope kills the zygote
  before the browser, which then logs `GPU process launch failed` and aborts with
  `GPU process isn't usable`. That is an artifact of the harness, not a runtime bug.
- **Renderer PIDs:** sandboxed renderers live in their own PID namespace, so `getpid()`
  inside a renderer returns 1. Derive renderer PIDs in the browser process.
- **No renderer PID API:** CEF does not expose renderer process IDs; discover them in the
  browser process through `/proc` (never trust a PID reported by a renderer).
- **Experimental DevTools methods** (for example `Page.setWebLifecycleState`) can change or
  disappear in any CEF bump. Code using them checks the result and fails visibly, and a test
  covers them so a bump catches regressions.
- **Service workers:** Chromium stops an idle worker 30 s after its last event and
  restarts it on demand, and a worker is a DevTools target (`service_worker` in
  `/json/list`) only while it runs, so a list taken after a settle shows none. A
  DevTools session attached to a worker target disables its idle timeout: measure
  with target discovery, not by attaching. A running worker keeps its page's renderer
  alive after a discard (`workers.rs` stops it). Notifications, push and periodic
  background sync are denied by the fail-closed permission handler; background sync
  works (`results/sw-capabilities-2026-11-29`).
- **`--process-per-tab` does nothing** in current Chromium; same-site tabs can share a
  renderer. Never assume one tab equals one process.
- **The window's first frames on X11:** until Chromium's first composited frame, X11
  shows the window's background pixel, which Chromium takes from the GTK theme's window
  colour when it creates the X window (light `#f6f5f4` under Adwaita), before
  `on_window_created`. `CefWindow::SetThemeColor` (window background id) changes
  nothing there, before `show` or in `linux_window_properties`. On Wayland nothing
  shows until the first frame. The startup cover (`startup_cover.rs`) covers everything
  from the first frame on.
- **Window coordinates:** place views and overlays relative to the window's client area
  (`client_area_bounds_in_screen`), never `View::from(&window).bounds_in_screen()`: on
  Windows the window's bounds include its native frame, which shifted corners, menus
  and the surface down by the title bar's height.
- **Wayland:** embedding a CEF browser as a child of a foreign native window is unsupported
  on Wayland; keep CEF-created top-level windows.
- **Wayland drag coordinates (CEF 158):** `screenX` and `screenY` are 0 and a window's
  origin reads as 0,0; `dragend` comes in the coordinates of whichever of our windows
  last had the pointer. mutter clamps that point inside the window, so dragging a tab
  out does nothing there; Hyprland does not, and tear-off works. `work_area_near`
  (`windows.rs`) therefore gets a window-local point on Wayland
  (`tools/e2e/wayland-drag.mjs` reproduces both).
- **`Observers can only be added once!` with private tabs:** a stock libcef logs it
  when a window holds a private tab beside ordinary ones: `CefWidgetImpl` observes the
  `ThemeService` of each profile, and an off-the-record profile shares its original's.
  It is CEF's, not ours; `patches/cef/theme-observer-once.patch` fixes it (ADR 0037),
  and a non-official build such as the patched libcef aborts on it instead. The check
  that the line never appears (`windows.mjs`) therefore runs before any private tab.
- **Overlay views are hit-tested on every pointer motion:** for each motion event,
  Chromium walks the window's view tree once per overlay (`add_overlay_view`) to find
  the target, and on Wayland every motion event is dispatched (X11 coalesces them).
  Corner masks made of one overlay per pixel row saturated the UI thread and delayed
  input and frames by up to seconds. Keep overlays few; draw shapes as one image in a
  label button (`corners.rs`). Do not keep views such as that button in `Shell`: a
  reference dropped after CEF shut down destroys the view then, and Chromium's
  accessibility code aborts (`AXPlatform::GetInstance`). The menu surface is one more
  overlay, a browser view that is never removed: one pixel in the window's corner
  (`RESTING`) until a menu is shown. CEF clips an overlay to the window, so a page in
  one has its size only when the overlay is on the window, and draws at that size a
  few frames later: moved and resized in one step, its first frame showed the bare
  window colour (X11) or the old frame stretched, a flick. The veil, a label button
  overlay showing the backdrop and the panels' boxes, covers the surface until it
  reports its first frame at its size (`SurfaceDrawn`). A visible overlay outside the window still takes the
  pointer: CEF 158 hit-tests it as if it sat at the window's top left at the size its
  page last had, so the sidebar under that rectangle took no clicks. Do not hide the
  surface instead: showing an overlay that can take the focus takes it (the address
  field lost it to its suggestions), and a click on one that cannot leaves the window
  without keyboard focus on X11.
- **The UI view is an overlay** (ADR 0050): the row holds the sidebar's room, and the
  UI view's overlay is placed over it (`place_sidebar`), wider while the compact
  sidebar peeks. Overlays are stacked in the order they are added: one that must stay
  below the sidebar is added before `adopt_sidebar`. Closing the UI browser destroys
  its overlay with the view held (`DetachUiTask`); a UI view left in its overlay when
  the window closed made Chromium abort at exit (0x80000003 on Windows).
- **Snapshots of a page (`Page.captureScreenshot`):** never pass `clip`; Chromium
  applies it by resizing the page's view and emulating the clipped viewport, which the
  page can notice and which redraws it on screen for a frame. Take the whole view (it
  comes at the device scale factor, independent of page zoom and scroll) and crop.
  Chromium finishes a snapshot with the window's next frame; on Wayland an idle window
  draws none for 170-200 ms, so `PokeTask` repaints a panel while snapshots are pending.
- **Clicks move the focus into an overlay's browser view** even with `can_activate`
  0, `set_focusable(0)` or a focus handler that refuses it (`on_set_focus` is not
  called for clicks). A text field whose suggestions or menu are on the surface sees a
  blur; the UI page holds its state until it knows where the focus went.
- **A second interface region costs a renderer unless it is a popup:** every
  top-level browser view gets its own renderer process. The top bar is instead a blank
  `window.open` popup of the UI page, placed in the layout through
  `on_popup_browser_view_created`, which shares the UI's renderer and document state
  (ADR 0009). Chromium blocks `window.open` without a user gesture, so the browser
  asks for it through DevTools `Runtime.evaluate` with `userGesture`; never lift the
  popup blocker, which would lift it for web pages. Solid delegates events per
  document: anything rendered into the popup needs `delegateEvents` on its document.
- **Handler objects:** `wrap_*!` macros generate reference-counted CEF objects. Keep handler
  state small, and check CEF's documentation for the thread a callback runs on before
  sharing state between handlers.
