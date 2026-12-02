# Plugins: implementation plan

Status: proposed. Work packages are small enough for one agent each, under a
maintainer's review. Every package ends with the "Before every commit" checklist of
`CLAUDE.md` passing, its tests written first where it fixes or pins behaviour, docs and
`CHANGELOG.md` updated for user-visible changes, and anything skipped stated.

**Review**: packages marked **S** are security-sensitive (they touch `guard`, the vault,
process flags or the process model, a sandbox, a parser of external input, cookie or
credential handling, or what pages and plugins can do) and need review by both
maintainers before merge, with the pull request saying so. Others need one maintainer.

**Parallelism**: packages in the same phase with no dependency between them can run in
parallel. Pure crates (`ipc`, `package`) have no CEF dependency and can start as soon as
the refactor creates them.

## Phase 0. Refactor prerequisites

Done by the code-quality refactor that precedes the platform
([process-model](process-model.md), section 8). Listed so the plugin packages can name
them as dependencies. R1 and the CodeQL half of R4 are done.

| Id | Package | Acceptance |
|---|---|---|
| R1 | Split `shell.rs` into modules, one move per commit, no behaviour change (done: `crates/app/src/shell/`, process-model section 8.2) | End-to-end tests pass after each commit; no module over about 2,000 lines |
| R2 | Create the crates `ipc`, `package`, `plugins` (empty APIs), move `events.rs`, `bus.rs`, `components.rs` into `plugins`, merge the two `Capability` enums; the `ts-rs` output for plugin types moves from `sdk/src/bindings/` to `crates/ipc/bindings/` (done; `plugins` does not depend on `ipc` or `package` yet, nothing uses them) | `cargo test` passes; the bus and shield tests run unchanged in the new crate |
| R3 | One UI-thread posting helper and one worker facility; one browser-held DevTools client used by snapshots, freezing, site cards and the dock | Existing users migrated; no new behaviour |
| R4 | CodeQL baseline for the workspace (done, `docs/code-quality.md`); `cargo fuzz` scaffolding (development only) | Baseline stored; findings triaged by a maintainer |

## Phase 1. Spikes and measurements

On throwaway branches; each ends with written answers in these documents (replacing
UNVERIFIED marks) and, for measurements, a run in `results/` with the README the
benchmark protocol requires.

| Id | Question | Depends | Acceptance |
|---|---|---|---|
| S1 | wasmi against wasmtime: executable size, host baseline memory, memory per instance for the three templates, module translation time, time per JSON delivery, a compute benchmark (done: `results/plugin-runtime-s1-2026-12-02/`, prototypes in `spikes/plugin-runtime/`; wasmi with lazy translation confirmed for WebAssembly plugins in ADR 0018. It also measured Pulley and QuickJS-ng for JavaScript logic, compiled to WebAssembly and native; the engine choice is open, see ADR 0018's consequences) | R2 | Run stored; ADR 0018 confirmed or revisited with the numbers |
| S2 | Sandbox: the minimal seccomp allowlist (from `strace -f` under the templates), whether user namespaces and Landlock are available on the maintainers' distributions, ordering of `unshare` before worker threads, `CLONE_INTO_CGROUP` placement (done on one machine: `results/plugin-runtime-sandbox-2026-12-02/`; list, order and reasons in [process-model](process-model.md) section 3; `clone3(CLONE_INTO_CGROUP)` into a delegated scope's leaf works. Not done: the other maintainer's distribution, and the list with worker threads and a socket, which is H1's) | R2 | Allowlist written as a constant with reasons; host baseline under the sandbox measured |
| S3 | Which CEF callback sees an unknown scheme in Alloy style, whether it carries the user-gesture flag, for links, forms, `location`, `window.open` and frames | R1 | Written answer with a fixture page per way |
| S4 | `Accessibility.getFullAXTree`, `DOMSnapshot.captureSnapshot`, `DOM.getNodeForLocation` through a flattened child session in CEF 158; snapshot time and size on fixture pages and three heavy sites | R3 | Written answer; observation table (not a benchmark claim unless stored in `results/`) |
| S5 | Pointer latency with one persistent overlay holding a UI-page popup (floating widget) and with the agent ring image, with ADR 0006's method | R1 | Latency observations; go or no-go for `page.floating` |
| S6 | DevTools isolated worlds in CEF 158 through a flattened child session: `Page.addScriptToEvaluateOnNewDocument` with `worldName` and `runImmediately`, `Runtime.addBinding` with `executionContextName` (the main world must not see the binding), out-of-process frames through `Target.setAutoAttach`, an isolated world's CSP against requests from that world, and the memory and back-forward-cache effect of one session per tab (ADR 0035) | R3 | Written answer with a fixture page per point; memory run in `results/` |
| S7 | Portals and D-Bus from a helper: which application id portals see for the browser and for a helper in a child cgroup of its scope; GlobalShortcuts, RemoteDesktop and StatusNotifierItem on the maintainers' desktops; D-Bus `EXTERNAL` authentication from a helper in a user namespace; Landlock `RESOLVE_UNIX` allowing one bus socket (ADR 0034) | R2 | Written answer per desktop; UNVERIFIED marks in ADR 0034 replaced |
| S8 | The runner's sandbox: a Landlock ruleset applied before `execve` holds in the program (files, pathname and abstract sockets, signals, TCP, ptrace of the browser), measured on the maintainers' kernels; which common programs (`beet`, `ffmpeg`, `op`, `rclone`) run under it (ADR 0034) | R2 | Integration test sketch and a written answer; ADR 0034 confirmed or revisited |

## Phase 2. Protocol and packages (pure crates)

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| P1 | `ipc`: message types, frame codec, limits, `PluginRequest::validate`, `ts-rs` export (done: `crates/ipc`, fuzz target in `crates/ipc/fuzz`; the event wire types moved there from `plugins`; choices in [ipc](ipc.md) section 10: limits checked while decoding, attachments only on module loads and fetch bodies, requests of the sensitive capabilities left to A1 and C1, answers only where documented; not done: the JSON Schema export, and running the fuzz target in CI) | S | R2 | Hostile-input tests of [ipc](ipc.md) section 9 (truncation at every byte, every limit, unknown and duplicate fields, wrong tag casing, integers past 2^53, attachment mismatches); round trip of every variant; fuzz target runs 10 minutes clean in CI |
| P2 | `package`: manifest types and parser (done: `package::manifest`, the browser's catalogs in `app::manifests`; choices and gaps in packages section 1.1: file contents wait for P3, U3, U6 and U8, no field yet for the address-bar keyword, gesture suggestions or shield sections, and today's capability catalog refuses capabilities it does not have yet) | S | R2 | Tests of [packages](packages.md) section 11 (manifest); every contribution validated with the run-time validators |
| P3 | `package`: container reader and writer, Ed25519 signing and verification, rotation statements; `devkit key`, `pack`, `sign` (done: `package::container`, `key`, `keyfile`, `rotation`, the CLI `crates/devkit`, fuzz targets `container` and `rotation` in `crates/package/fuzz`; choices in packages sections 2.1 and 3.3: `ed25519-dalek` with strict verification instead of `ring`, sorted entries so each package has one encoding, rotation as a chain of statements, the files a manifest names checked against the container; not done: `devkit check` (needs the browser's catalogs), running the fuzz targets in CI) | S | P2 | Container and signature tests of packages section 11; fuzz target for the reader |
| P4 | `package`: install-link parser and marketplace index format and verification | S | P3 | Link tests (packages section 11) and index tests ([marketplaces](marketplaces.md) section 7) |
| P5 | `plugins`: capability catalog, grades, grant options, install-card text, `required_capability` (partly done for H3: `plugins::capabilities` holds the capabilities requests and events use, graded, and `plugins::broker::required_capability` matches every request variant; not done: the system, page and service capabilities of permissions section 2, `page.scripts` among them, grant options, install-card text) | | P1 | Card text lists every capability and sentence (iterating over the catalog); exhaustive `match` test over every request variant |

## Phase 3. Plugin host

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| H1 | `host` executable: sandbox setup in the specified order, refusal without seccomp, `ready` reporting the layers (done: `crates/host`, executable `plugin-host`; a UTS namespace besides the four planned; Landlock through the `landlock` crate, the filter by hand; tests in `crates/host/tests/`, claims in `docs/security/claims.md`; the browser does not start it yet, which is H3's) | S | S2, P1 | Integration: each forbidden system call kills the host; no file or socket can be opened; the host is non-dumpable; malformed frames make it exit non-zero |
| H2 | `host`: wasmi engine, stores with limits, fuel, ABI exports and imports, scheduler with two workers, inboxes (done: `host::wasm`, `host::scheduler`, `host::abi`; tests in `crates/host/tests/runtime.rs`; the allowlist measured with every test, `results/plugin-host-syscalls-2026-12-02/`, which led to one malloc arena and dropped `mprotect` and `madvise`; the server loop is generic over `scheduler::Runtime`) | S | H1, S1 | Integration with test modules: out-of-bounds pointers trap; unknown import fails with its name; fuel and memory traps reported with the delivery kind; 33rd outstanding call refused |
| H3 | Browser supervisor: the shared host and one dedicated host per loaded plugin with a sensitive capability (`host_for`, process-model section 1.1), spawn from a worker thread, per-host cgroup placement before exec, `plugin-io` thread for every host's socket, heartbeat, kill and restart rules per host, broker skeleton (done: `plugins::placement`, `plugins::supervisor` (pure, unit tests with an injected clock), `plugins::hosts` (the `plugin-io` thread and `hosts::launch`, `clone3` with `CLONE_INTO_CGROUP` into `<scope>/plugins/{shared,dedicated-<n>}`), `plugins::broker`; integration tests in `crates/plugins/tests/hosts.rs` against the real hosts; JavaScript plugins (a `.js` module) run in `plugin-host-js`, one per process, once manifests accept `.js` modules; `page.scripts` gets a dedicated host through the rule for names outside the catalog until P5 adds it, a test fails if it joins the catalog without running alone; R3 is not done, so hosts start on short-lived launcher threads and results reach the UI thread through posted tasks of `shell::plugin_hosts`; placement in a cgroup is a manual check, `target/debug/examples/cgroup_check` run from a delegated cgroup, because a process manager can move cargo's children out of one; requests are carried out by `plugins::supervisor::requests` (storage, timers, configuration, gesture tokens, the rate limits of host-api section 3, 50 log lines a second, at most 32 outstanding calls, a plugin failed after more than 100 refused requests in a minute) and by the browser (`shell::dispatch::plugin`: notices, tabs, workspaces, clipboard, settings); not done: `memory.high`, `memory.max` and `cpu.max` per host, splitting a batch over 256 KiB, an audit of carried out and refused requests per plugin with counts on its page) | S | H2, R3, P2, P5 | Unit: state machine per host with injected clock (hang, crash, three strikes; a dedicated host's crash counts against its plugin only); `host_for` over every capability in the catalog: a manifest listing any sensitive capability or one the catalog marks as running alone (`page.scripts`, ADR 0035), required or optional, gets a dedicated host, any other the shared host; load sequences in every order (two sensitive plugins, sensitive and ordinary, unload and reload) never put a sensitive plugin in a host with another plugin and never reuse a dedicated host; a message naming another host's instance kills only the sender. Integration: two ordinary fixture plugins and one with `automation` loaded together run in two host processes, the shared host never receives a `load` for the sensitive one, and a second one with `credentials.fill` gets a third; a dedicated host exits non-zero on a second `load`; a host that stops reading is killed; protocol violation kills that host only and marks its plugins |
| H4 | `--load-plugin` in `guard` (throwaway only) and loading unpacked plugins; lifecycle and wake-ups; bus delivery as `events` deliveries with `ack` (done: `guard::plugin_dirs`, at most 8 directories, `plugins::unpacked` (symbolic links refused, package size limits), `shell::plugin_hosts`; an unpacked plugin is granted nothing and the UI command `plugin_grant` grants what its manifest lists, sensitive capabilities refused; e2e in `tools/e2e/checks/plugins.mjs` with the fixture plugin `tools/e2e/fixtures/plugin/`, whose `logic.wasm` is checked against `logic.wat`; watching the directories is hot reload, X2) | S | H3, P2 | `guard` tests in every switch spelling; e2e: fixture plugin receives `tab.created` only after the grant and only with its grade's fields; `wake: false` events dropped while unloaded; instance unloaded after 30 s idle and reloaded on a wake event |

## Phase 4. Contributions and interface

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| U1 | Contribution registry: menus, hotkey suggestions, gestures and commands from manifests | | P2, H4 | Unit: per-plugin menu limit and submenu overflow; suggestions inactive until confirmed; e2e: a plugin menu entry runs its command with only the declared fields |
| U2 | Component vocabulary additions, data bindings, rendering in the UI page, attribution frames (done: `plugins::patch` applies keyed patches, `plugins::resolve` resolves bindings into the drawn tree, `plugins::widgets` reads widget files, the supervisor keeps each copy's last tree and refuses invalid trees and patches with the plugin told, `app::shell::plugin_widgets` and `ui/src/plugins/` draw trees in frames that name the plugin, a "development" badge for unpacked plugins, a focused text field naming its plugin; controls reach the plugin with a gesture token; not done: data sources (U6), configuration (U8), the local time zone, package images and icons, clickable links, the plugin's icon in the frame) | | P1 | [components](components.md) section 7 |
| U3 | Placements in the sidebar, footer, compact rail, title bar and status; layout mode, widget library, resizing, placement storage (done as [widgets](widgets.md) section 4.1 says: the seven drawn placements, "Arrange widgets" with the library, size and place selects and Remove, placements in `settings.json`, default placements for unpacked plugins, a placed copy reported as a visible widget for the timer minimum; not done: drag and drop, the `widget` context menu, the title bar's width cap and draggable space, persistence across a restart checked end to end, install-card placement lines) | | U2 | [widgets](widgets.md) section 9 (limits, title bar draggable space, persistence across restart) |
| U4 | Address-bar placements and keyword mode | S | U3 | Icons hidden while editing and on warnings; e2e: no delivery without the keyword, only text after it with it |
| U5 | Tab, group and switcher accessories, downloads sheet, menu header, settings section, shield sections for plugins, new tab snapshots | | U3 | New tab renderer escaping tests; per-tab content never on private tabs |
| U6 | Plugin network client and declarative data sources (partly done: `plugins::net`, `ureq` as open question 20 proposes, with a resolver pinned to the checked public addresses, redirects checked one by one, no cookies and no proxy, [storage-and-network](storage-and-network.md) section 2.4; unit tests with hostile input in `plugins::net`, integration against a local TLS server in `crates/plugins/tests/net.rs`; TODO: declarative data sources, `stream` fetches (503 now), the loopback `http` exception for development, per-host counts on the plugin's page) | S | P1, H3 | [storage-and-network](storage-and-network.md) section 3 network tests; widgets section 9 data-source tests |
| U7 | Modals and plugin menus on the surface (done as [components](components.md) section 6.3 says: framed modals centred on the surface, one on screen, closed on Escape, the close button, a click outside, the focus leaving, a tab switch, a resize or another use of the surface; plugin menus headed by the plugin's name, a choice delivered once; the SDK's `openModal`, `updateModal`, `closeModal` and `useMenu`; not done: anchored modals, closing for the prompt and hold-to-confirm sheets, menu item icons) | | U2 | components section 7 modal tests |
| U8 | Settings schemas, per-widget configuration, migrations, `net:user` host prompts (done: `plugins::settings` (schema, values checked on load and on every change, declarative migrations with golden tests), the plugin's category (`settings/plugins.tsx`) with the new `string` and `list` kinds and the browser's area (state, store mode, grants with switches, event switches, `net:user` hosts to allow or refuse), [events-and-contributions](events-and-contributions.md) section 4.4; e2e in `tools/e2e/checks/plugin-requests.mjs`; not done: per-widget configuration (widgets section 6), `settings.section` widgets, audit counts and memory use in the category) | | U2 | Golden migration tests; values validated in Rust on change and load |
| U9 | Floating widget | | S5, U3 | Only if S5 is a go; latency observation repeated with the real widget |

## Phase 5. Permissions and distribution

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| D1 | Install card, hold-to-confirm sheet, optional capability prompts, event switches, revocation, audit counts | S | P5, U2 | [permissions](permissions.md) section 9 |
| D2 | Install-link flow with abuse limits and the pre-download dialog | S | S3, P4, D1 | Packages section 11 e2e (gesture, frames, rate, nothing fetched before Continue) |
| D3 | Install, update, rollback, uninstall, install records, verification at load, plugin-set seal | S | P3, D1 | Update decision tests; e2e: modified package disabled at start; copied package not loaded |
| D4 | Marketplace client and view: add, fetch on open, cache, revocations | S | P4, U6 | Marketplaces section 7 e2e (one request on open, none otherwise, no cookie, referrer or `If-None-Match`) |
| D5 | Official registry repository, `devkit registry check`, `build-index`, `sign`, workflows | S | P4 | One fixture pull request per failing check; signing workflow restricted to `main`, the key a secret of a protected environment, and every run (the scheduled re-signing included) waiting for a maintainer's approval |
| D6 | Admin policy file | S | D1 | Policy refused unless root-owned; every key applied |
| D7 | Plugin storage modes and sealed stores; sensitive-grant sealing (partly done: `session` and `local` stores with quotas, a `local` store opened only once `store.json` was read, [storage-and-network](storage-and-network.md) section 1.4; TODO: sealed stores through the vault and the plugins keyring (423 until then), sensitive-grant sealing, the unlock card naming the plugin, "Clear data" and the store's size on the plugin's page) | S | H4 | Storage tests; vault integration: another plugin's or key's context refused |

## Phase 6. Sensitive capabilities

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| A1 | Automation core: sessions, agent tabs, scope and parking, flattened child sessions, refs, snapshot, method allowlist | S | S4, D1, D7 | [automation](automation.md) section 12 (plan allowlist, scope, refs, snapshot fixtures, values hidden) |
| A2 | Automation input with the obscured check, keys, screenshots, downloads, file chooser and dialog policies | S | A1 | Automation section 12 e2e (obscured, password typing refused, file chooser never reveals paths) |
| A3 | Agent indicator, Stop and reserved chord, takeover, agent ring, audit log view, rate limits | S | A1, S5 | Stop detaches every session; takeover pauses; an agent cannot press the hold-to-confirm control |
| C1 | Credential handles, provider trait, built-in provider, pick and fill cards, "Plugins with access" settings | S | D7, A1 | [passwords](passwords.md) section 7 (no password or user name in any delivery, log or audit entry) |
| A4 | Reference agent plugin | | A3, X1 (C1 optional) | Automation section 10 acceptance with the fixture shop and fixture model server |

## Phase 6b. System capabilities, page modification and services

From ADR 0034 (system capabilities), ADR 0035 (plugins that modify pages) and ADR 0036
(services and libraries). All of them come after the plugin host and its supervisor
(H3, H4), the broker (H3), the install card and hold-to-confirm sheet (D1), admin
policy (D6) and sealed grants (D7). Order within ADR 0034: files, then the local
network, then devices; programs, generic D-Bus, capture and input emulation only after
Y0 to Y4 have shipped and their audit and indicator have been reviewed.

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| Y0 | Broker for system capabilities: per-resource grants in the install record (sensitive ones sealed), the "System access" settings section, revocation that closes descriptors and kills helpers, the system-access indicator with Stop, audit entries, `deny_capabilities` policy, "not supported on {os}" answers, a generic helper launcher (from a worker thread, next to the browser's executable, empty environment, cgroup leaf before exec) | S | H3, H4, D1, D6, D7 | Unit: a request for a resource not granted is refused for every capability in the catalog; revocation with an injected clock fails pending requests; policy denies each name. Integration: a fixture helper is placed in its cgroup before it executes and is reaped when its grant is revoked |
| Y1 | Files: `files.pick` through the FileChooser portal, `files.read` with watching, `files.write`; `openat2` beneath the grant; refused folders; quotas | S | Y0, S7 | Unit: refused folders (iterating over the list), paths with `..`, absolute paths, NUL, odd Unicode. Integration on a temporary tree: a symbolic link out of the folder, a bind mount inside it and a `/proc` magic link are refused; writes stop at the quota; a rename during a read does not escape; the plugin never receives an absolute path |
| Y2 | `net:lan`: address rules inverted for granted hosts, HTTP, HTTPS with a pinned certificate, WebSocket and TCP or TLS streams; mDNS browsing through the bus helper while the chooser is open | S | Y0, Y3 (Avahi only), U6 | Unit: private, unique-local and link-local ranges in every notation accepted only for a grant; public and loopback refused; a re-resolved mDNS name that turns public is refused; a changed certificate is refused. e2e: the idle check sees no mDNS traffic without a user action |
| Y3 | `bus` helper, integration role: portals, StatusNotifierItem, MPRIS, notifications with buttons, global shortcuts, autostart, system state | S | Y0, S7 | Integration on a private `dbus-daemon`: the helper refuses a destination outside its list; signals reach only the plugin they belong to; the helper's seccomp list is measured as the host's was |
| Y4 | Devices: gamepad from the UI page; `device` helper for HID, serial and MIDI with per-class `ioctl` lists; Bluetooth LE through the bus helper; the browser's device chooser with refused classes | S | Y0, Y3 | Unit: keyboards, mice, FIDO usage pages and HID over GATT never offered (iterating over fixtures); integration with `uhid` or a pseudo-terminal: the helper reaches no path, refuses other `ioctl` requests and exits when revoked |
| Y5 | `program:<id>`: declarations, approval sheet, binary ownership checks, the `runner` helper with the declared Landlock ruleset, limits and output caps | S | Y0, Y1, S8 | Unit: argument shapes with hostile values (leading `-`, NUL, newlines, over-long, placeholders before `--`); a user-writable binary or parent directory refused. Integration: a fixture program cannot read an undeclared folder, connect to the session bus, send a signal to the browser or attach to it, open a TCP socket without `network`; output past the cap kills it; without Landlock ABI 9 the request fails with the stated reason |
| Y6 | `dbus:<id>`: the bus helper's declared role, refused destinations, signature checks | S | Y3 | Integration on a private bus: an undeclared method, a wrong signature and every refused destination fail in the helper and the browser |
| Y7 | Capture: camera, microphone and screen through Chromium in a hidden browser of the browser's, frames re-encoded at bounded rates; input emulation through RemoteDesktop; input capture later (needs libei) | S | Y0, Y3, S7 | e2e on Xvfb where possible: the indicator is shown for the whole use and Stop ends it; restore tokens are per plugin; nothing is captured before the browser's card |
| Y8 | `credentials.provide`: a provider that forwards to a plugin, entries in the browser's dropdown, origin given only when the dropdown opens, secret once per fill, save card suppressed by a session-keyed digest | S | C1, Y0 | e2e with a fixture provider plugin: the plugin receives no origin for a page it was not asked about (every delivery recorded); an entry for another origin is dropped; the secret appears in no log, event, audit entry or the vault |
| W1 | Page styles and element hiding through the shield's path, the CSS validator in Rust | S (parser of external input) | P2, D1 | Every refused property, function, at-rule and selector tested; fuzz target for the parser; e2e: styles apply under `default-src 'none'` and never on the browser's pages |
| W2 | Declarative request rules: validator, compiled matcher on a worker thread, checks on the IO thread after the shield, request header changes, fixed redirects | S | P2, D1 | Unit: no substitution can copy the request into a target; refused headers in odd casing; a plugin `allow` never lifts a shield block. e2e on fixture pages: block, upgrade, same-site and fixed redirects; no round trip to a plugin host on the IO thread (a plugin host that is not running changes nothing) |
| W3 | Content scripts: per-plugin worlds, the prologue (site check, clipboard wrapping), name-scoped bindings, `page_message` and `page_post`, the method allowlist, the per-tab indicator, pause per site, audit counts, password-fill note | S | S6, W1, H3 | Unit: the allowlist over every operation with a recording client; e2e on fixture pages: the main world cannot call the binding or reach the world's objects; a message from an origin outside the list is dropped; scripts never run on the browser's pages, private tabs or protected containers by default; the indicator is shown while a script runs |
| V1 | Services: `exports` and `uses`, schema subset and validation both ways, labels and effects, link consent, version matching, provider choice, limits, failure isolation | S | H3, D1, P2 | Unit: label computation over grant changes and chains; a link without the label's capabilities or consent fails with 403; breaking schema updates within a major version refused; e2e with three fixture plugins: provider crash fails calls with 502 and does not count against the caller |
| V2 | Library packages: `kind: "library"`, references by id and range, inlining before validation, uninstall refused while used | | P3, D3 | Package tests: a library with logic or any capability is refused; a fragment that breaks validation after inlining refuses the dependent |

## Phase 7. Developer experience

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| X1 | `sdk`: exports macro, executor, typed requests, component builders, `sdk::testing`; templates | | P1, H2 | [developer-experience](developer-experience.md) section 8 template tests |
| X2 | `devkit dev`, hot reload, logs, plugin inspector panel in the dock | | X1, H4 | Hot reload e2e; inspector shows traffic after redaction |
| X3 | `devkit port` analyse and scaffold | S (parses hostile archives) | P2 | [porting-chrome-extensions](porting-chrome-extensions.md) section 5 |

## Phase 7b. Themes and JSX widgets

From ADR 0029 (themes) and ADR 0030 (JSX widgets with JavaScript logic). The theme and
static-widget packages need no plugin host and run beside phases 3 to 6.

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| T1 | Move the colour literals of the UI's style files into tokens (no visual change); the UI build fails on a colour literal outside `tokens.css` and `appearance.css` | | | Screenshots of the main surfaces identical before and after on Xvfb; the build check fails on a planted literal |
| T2 | `ui::theme`: token catalog, `theme.json` parser, contrast and hue rules, layering (built-in, theme, overrides), resolved values in `UiState` | S (parser of external input) | | Hostile-input tests (every token, odd casing, duplicates, out-of-range values, names and functions refused); contrast rule iterated over every text token; golden resolution from hand-computed values |
| T3 | Apply resolved tokens in every UI document and every Rust-drawn surface (window background, corner masks, veil, menus, error and new tab pages, DevTools sheet), with the cross-fade | | T2 | e2e: switching theme changes every surface in the same frame (no old colour in the next captured frame); the UI page's CSP unchanged |
| T4 | Settings: theme gallery with previews, editor with live rule checks, export of `theme.json`; accent, density, corners and glass as overrides | | T3 | e2e: an override refused by the contrast rule is named and not applied; settings migrate from today's appearance fields |
| T5 | `themes` contribution in `package`; theme packages installed through D2 and D3 with their own install card | S | T2, P3, D2, D3 | Package tests: a theme package with any capability, logic or other contribution is refused; e2e: installing a signed theme package from a fixture link |
| J1 | `when` node and the remaining vocabulary additions in `plugins::components` (with U2) (done: `plugins::layout`, a widget vocabulary separate from the shield card's `Node` so the card and its renderer are unchanged; choices in [components](components.md) section 1.1: pointers rooted at `/data`, `/config`, `/item`, texts as parts, `each` as a node with `max`, controls refused inside `each`, link URLs literal only, icon allowlist; rendering, resolution, keyed patches and widget-file parsing since done in U2 and U3; not done: the placements' node allowances) | | | [components](components.md) section 7 plus `when` operators and bindings |
| J2 | JavaScript SDK package: components' types, build-time JSX runtime with binding proxies, static compilation to the widget layout, build errors for refused properties (done: `sdk/js/`, choices in [widgets](widgets.md) section 1.2 and [developer-experience](developer-experience.md) section 1: esbuild for TSX, `Num` for `number`, `<Switch>` as nested `when`, logic widgets reported with exit status 2; the expected widget files are checked by `plugins::layout::validate` in `cargo test`; not done: limits checked by the SDK itself (left to the browser's validator), the npm packing and `devkit` integration of J4, and `npm test` in the commit checklist) | | J1 | Golden layouts from hand-written JSX fixtures; every refused property and pattern a build error |
| J3 | JavaScript engine in the plugin host (measured in `results/plugin-runtime-s1-2026-12-02/`; choice open in ADR 0018), `eval` and dynamic import removed, hooks runtime with keyed patches (done: native QuickJS-ng in `plugin-host-js`, one sandboxed host per JavaScript plugin, the deviations in [process-model](process-model.md) section 4 and the ABI in [host-api](host-api.md) section 1.1; the SDK's logic runtime, hooks, requests and keyed patches in [widgets](widgets.md) section 1.2, the patch format a proposal in [components](components.md) section 1.2; `useStorage`, `storage.*` and `getConfig` read through the answers of protocol 2; patch application in the browser and wrappers for modals, menus, events and grants since done with U2 and U7; not done: wrappers for the other gesture-scoped requests (`clipboard_write`, `settings_open`), telling `onChange` from `onSubmit` of a text input, per-process memory measured) | S | H2, J2, spike | Integration: a fixture logic widget renders, handles a click and patches; `eval` and `new Function` throw; memory and time limits trap as for WASM plugins |
| J4 | `devkit build` for JavaScript plugins (Node, bundler pinned and locked, no install scripts), `devkit check` on the output, templates and test harness | | J2, X1 | Template tests as [developer-experience](developer-experience.md) section 8 |

### Theme layouts and part styles (ADR 0031)

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| L1 | Layout tree types, JSX compilation, validation with the invariants evaluated over every combination of the settings it reads (done: `theme::layout`, the browser's own layout in `crates/theme/layouts/default.json`, `layout()` in `sdk/js/src/layout.ts`; choices in ADR 0031 "Decided while implementing" and [themes](../themes.md) "Layouts": `when` nodes on JSON-pointer bindings with `eq` and `ne`, three width classes always part of the check, only the arrangements the views can draw today accepted, region-level placements, no `TabStrip` until it exists; the expected layouts of the SDK's golden tests are checked by `cargo test`; not done: installed themes' layouts and their acceptance, which wait for T5) | S (parser of external input) | T2, J2 | A layout without the omnibox, with two, or with the page under its minimum in any combination is refused; golden trees from JSX fixtures |
| L2 | `shell/layout.rs` as the interpreter of a validated layout; today's arrangements as built-in layouts (done: the arrangement in the shell state and in `UiState`, applied to the existing views; the browser's own layout is one layout for every setting rather than one per arrangement; screenshots of every `address_bar` × `sidebar_side` × `compact` × `dock_side` combination, split view and the settings identical before and after on Xvfb up to the noise between two runs of the same build; e2e `everyOwnLayout`; not done: layouts of installed themes, which wait for T5 and the user's acceptance) | | L1 | e2e: every current layout setting looks as before (screenshots); smoke passes |
| L3 | Part and sub-part catalog; theme style sheets parsed in Rust (CSS syntax, allowlisted selectors and properties, serialised by the browser), contrast per state, the run-time guard that reverts a theme hiding a mandatory piece | S (parser of external input) | T3 | Every refused selector, property and at-rule tested; fuzz target for the parser; e2e: a style applies, the CSP is unchanged, a theme that hides the lock is reverted and named |
| L5 | `theme.apply` for plugins: apply own themes and token overrides at run time, validated, guarded and rate-limited | | L3, H4 | e2e with a fixture plugin; a plugin cannot apply another plugin's theme |
| L4 | New pieces and variants: horizontal tab strip, tab variants | | L2, L3 | e2e per piece in each orientation; drag and drop works in the strip |

### Experience plugins (ADR 0032)

| Id | Package | S | Depends | Acceptance and tests |
|---|---|---|---|---|
| E1 | `replaces` in the manifest, piece catalog with grades, consent on the install card and per piece in the settings, fallback and `--safe-mode`, the escape chord (partly done: `replaces` with `Vocabulary::is_piece`, the catalog and grades in `plugins::pieces`, consent per plugin and piece as a tested model saved in the settings (`replacements`, `replaced_pieces`), `--safe-mode` read by the guard, Ctrl+Shift+L as the escape chord with the browser's own lock card and a switch for replacements; choices in ADR 0032 "Decided while implementing"; not done: the install card and asking again after an update, which need D1; the settings section per piece; the fallback of a failing replacement and the chord over a replaced address bar, which need a replacement to exist (E2); the `package` fuzz target was updated for `replaces` but not run) | S | P2, D1, L2 | A piece not accepted is never replaced; an update adding a piece asks again; e2e: the chord shows the real origin over a replaced address bar |
| E2 | Ordinary pieces replaceable with components: data in and actions out per piece (tab list first) | | E1, J3 | e2e: a fixture plugin's tab list shows tabs, switches, closes and drags; crash falls back to the browser's |
| E3 | Trust primitives (`Origin`, `Lock`, `Answer`, `FillConfirm`, hold-to-confirm control) and trust pieces with components | S | E2 | A prompt answered only by a trusted click on `Answer`; an origin never taken from plugin data; e2e for each trust piece |
| E4 | HTML surfaces (`ui.html`) for ordinary pieces: own renderer, opaque origin, browser CSP, message channel to the plugin's logic | S | E2, H4 | Memory per surface measured in `results/`; no bridge reachable; no network without grants |

## Phase 8. Measurement and claims

| Id | Package | Depends | Acceptance |
|---|---|---|---|
| B1 | Governed memory and idle CPU with 0, 3 and 10 installed plugins, idle and loaded, with one plugin with a sensitive capability loaded (a dedicated host), and with 0, 10 and 30 placed declarative widgets | H4, U3 | Runs in `results/`; the budgets in process-model section 6 and widgets section 7 replaced by measured values or revised |
| B2 | Security claims for what is verified, each with its test, in `docs/security/claims.md` | each S package | No claim without a test; UNVERIFIED where a test is missing |

## Critical path

R2, R3 → S1, S2 → P1 → H1 → H2 → H3 → H4 → D1 → D7 → A1 → A2 → A3 → A4. The
pure packages (P2 to P5), the interface packages (U1 to U8) and the distribution
packages can proceed beside it once their dependencies are met.

## Gates

- No plugin logic on the real profile before H1 to H4, D1, D3 and D7 are merged and the
  plugin-host claims are verified, the dedicated-host tests of H3 included.
- No sensitive capability before the hold-to-confirm sheet (D1) and sealed grants (D7).
- No marketplace or install link on the real profile before D2, D3 and D4.
- No system capability before Y0, and no `program:`, `dbus:`, capture or input
  capability before Y1 to Y4 have shipped and both maintainers have reviewed the
  indicator and the audit.
- No content scripts before S6 has confirmed isolated worlds and name-scoped bindings
  in the CEF version shipped.
