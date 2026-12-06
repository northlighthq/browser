# Plugins: overview

Status: proposed design. Index and section map: `docs/plugins.md`.

## 1. Requirements

Plugins can:

- add widgets and interface components in many places: the sidebar, the top bar (the
  window's title bar), the footer, the address bar, tab rows, group headers, the
  workspace switcher, the new tab page, the settings, the site cards' shield sections,
  context menus, the downloads sheet, the status area and floating over the page
  ([widgets](widgets.md));
- open their own modals and menus, drawn by the browser on the surface over the window
  ([components](components.md), section 6);
- register settings and typed configuration, hotkeys, gestures and context-menu entries
  ([events-and-contributions](events-and-contributions.md));
- receive events for practically every user action and browser event, but only events
  they declared, were granted and the user has not switched off;
- fetch data over HTTPS from the hosts the user allowed, and keep their own storage;
- drive the browser as an AI agent: tabs, navigation, a structured page snapshot,
  input on element references, screenshots, downloads, under a sensitive permission,
  with an "agent in control" indicator and a stop button ([automation](automation.md));
- sign the user in on the exact site with a saved password they never see
  ([passwords](passwords.md)).

Plugin logic is WebAssembly; authors write Rust or any language that compiles to it.
Widgets are declarative by default (no code, almost no memory) with optional WASM
logic. Chrome extensions are not run; a porting guide and tool help their authors move
([porting-chrome-extensions](porting-chrome-extensions.md)).

Privacy, security and memory use are requirements: plugins must not weaken Chromium's
protections, must not make the browser a better target for infostealers, and must not
raise resident memory noticeably when idle.

## 2. Design principles

- **Plugin code never runs in the browser process, the UI page or a web renderer**,
  except content scripts, which run in a web renderer in an isolated world of their own
  and reach the plugin's logic only through the browser
  ([ADR 0035](../adr/0035-plugins-that-modify-pages.md)). Plugin logic
  runs as WebAssembly in sandboxed plugin host processes with no network, no files and
  no CEF (one shared by ordinary plugins, and one of its own for each plugin with a
  sensitive capability), and reaches the browser only through a validated protocol
  whose every request is checked against the plugin's grants in the browser process.
- **Data before code.** Whatever can be declared (a menu entry, a hotkey, a settings
  schema, a widget and the HTTPS data it shows) is declared and executed by the browser.
  Code runs only when needed and is unloaded when idle.
- **Default deny.** A plugin receives nothing it did not declare, the user did not grant
  and it did not subscribe to. Unknown requests fail closed, as unknown permission
  requests do in `prompts.rs`.
- **Notifications, not hooks.** Events report what happened. Plugins cannot delay,
  cancel or rewrite browser actions, so no browser thread ever waits for a plugin.
  Automation acts through requests the browser carries out, never by holding a
  browser thread.
- **The browser draws the browser.** Plugins describe components; the browser renders
  them in its own style and motion, always attributed to the plugin. The lock card, the
  shield's verdict, the permission prompt sheet, the password dropdown and the
  hold-to-confirm sheet are never drawn by or around plugin content.
- **Secrets never cross into plugins.** Cookies, passwords, keys and DevTools sessions
  stay in the browser process; plugins get opaque handles at most.
- **Theft is noisy.** Reads of browsing data are counted and shown; automation and
  credential use are logged in an audit view and shown while they happen; a changed set
  of installed plugins is announced at startup.
- **Fail visibly.** A plugin that crashes, runs out of fuel, exceeds a limit or fails
  validation is stopped and the user is told which plugin and why.

## 3. Terms

| Term | Meaning |
|---|---|
| Plugin | A signed package with a manifest, optional WASM logic, declarative contributions and assets, identified by a plugin id. |
| First-party plugin | A contribution set compiled into the browser; trusted, not isolated. |
| Plugin host | A sandboxed process (`plugin-host` executable, crate `host`) that runs plugins' WASM, one instance per plugin: the shared host runs every ordinary plugin, a dedicated host runs one plugin with a sensitive capability. |
| Instance | One plugin's WASM module instantiated in a host, with its own linear memory, fuel and limits. |
| Contribution | Something a plugin adds: a widget, a menu entry, a command, a hotkey, a gesture binding, a settings schema, a shield section, an event subscription. |
| Command (plugin) | A named action a plugin offers (`<plugin-id>:<name>`), invoked by menus, hotkeys, gestures or widget controls. Distinct from the browser's `Command` enum. |
| Capability | A named right (`tabs.read`, `net:api.example.org`) checked in the browser process. |
| Sensitive capability | A capability granted only after the user read it and held to confirm (`automation`, `credentials.fill`, ...); a plugin that lists one runs in a dedicated host. |
| Grant | A capability the user allowed for one plugin. |
| Event | A typed notification from the browser (`tab.created`). |
| Placement | A place in the interface that accepts widgets, with a size contract (`titlebar.trailing`, `sidebar.top`, ...). Replaces the earlier "slot". |
| Widget | A contribution shown in a placement: a declarative layout, its data bindings and optional WASM logic. |
| Surface | The UI page's popup in a window overlay on which menus, cards and plugin modals are drawn (ADR 0006). |
| Publisher key | The Ed25519 key that signs a plugin's packages; pinned on first install. |
| Marketplace | A static, signed index of plugins published from a Git repository. |
| Handle | An opaque, unguessable identifier the browser gives a plugin in place of a secret (a saved login) or an internal object (a page element). |

## 4. Decisions this design rests on

Made by the product owner; the design works within them.

1. No `.crx` or Manifest V3 runtime. Only this plugin API, a porting guide and a porting
   tool.
2. Plugin logic runs as WASM in one shared, sandboxed plugin host process, one isolated
   instance per plugin with memory and fuel limits, talking to the browser over a
   validated IPC protocol (new crate `ipc`). Widgets are declarative by default with
   optional WASM logic. Plugins with a sensitive capability run in a host process of
   their own, one per plugin, never shared with other plugins
   ([process-model](process-model.md), section 1.1).
3. Publisher-signed manifests, key pinned on first install, updates signed by the same
   key or by a successor key it signed a rotation statement for
   ([packages](packages.md), section 3.2), no automatic updates unless the user enables
   them per plugin, every permission listed on the install card.
4. One-click install from any website through the browser's URL scheme
   (`northlight://install?...`, name provisional and kept in one constant), with an
   authorization dialog before anything is downloaded, designed against abuse.
5. Marketplaces without servers: a Git repository whose index, signed offline by the
   marketplace's key, and packages are read over HTTPS; anyone can run one with
   `devkit marketplace`; users add one by address and key fingerprint; the official one
   (`northlighthq/plugins`) is listed by default (ADR 0039).
6. Sensitive permissions are granted after the user reads them and holds to confirm;
   after that the responsibility is the user's. An "agent in control" indicator and a
   stop button are shown.
7. Saved passwords: a separate sensitive permission, user authorization on every use by
   default, plugins never receive a password, only a handle the browser resolves when it
   fills a field on the exact site; built-in password manager integrations later use
   the same handles.
8. An automation API sufficient to turn the browser into an AI agent's browser, and a
   minimal reference agent plugin built later.
9. Widgets installable from websites and placeable in many places, with size contracts,
   declarative layouts, modals and menus, per-widget configuration, refresh and resource
   budgets.
10. SDK licensed MIT or Apache-2.0 at the user's choice; Rust crates with typed bindings
    generated from the same Rust types as the host protocol. The crates `ipc` and
    `package`, which the SDK depends on, and the protocol and manifest specification
    use the same licence.
11. A code-quality refactor of the browser comes first (splitting `shell.rs`, new crates
    `ipc` and `plugins`, async and memory cleanup, a CodeQL baseline); this design names
    the boundaries it should produce ([process-model](process-model.md), section 8).
    The split of `shell.rs` and the CodeQL baseline are done.

Decision records added by this design:

| Record | Decides |
|---|---|
| `docs/adr/0018-wasm-plugin-host.md` | WASM runtime (wasmi), a shared sandboxed host process and dedicated ones for sensitive plugins, ABI; supersedes ADR 0005 |
| `docs/adr/0019-plugin-signing-and-trust.md` | Ed25519 publisher signatures through `ring`, key pinning, key rotation, updates |
| `docs/adr/0020-install-scheme-and-marketplaces.md` | The install URL scheme and its abuse limits; static signed marketplace indexes (marketplace part superseded by 0039) |
| `docs/adr/0039-marketplaces-as-signed-git-repositories.md` | Marketplaces as Git repositories read over HTTPS, indexes signed offline and pinned by fingerprint, fetched only when the user acts |
| `docs/adr/0021-automation-api-for-agent-plugins.md` | Mapped automation operations over a browser-held DevTools session, element references, safeguards |
| `docs/adr/0022-widget-runtime-and-placements.md` | Hybrid widgets, placements with size contracts, declarative data sources |
| `docs/adr/0023-password-handles-for-plugins.md` | Opaque login handles, fill path, credential providers |
| `docs/adr/0024-no-chrome-extension-runtime.md` | No extension runtime; porting guide and tool instead (superseded by 0058) |
| `docs/adr/0034-system-capabilities-brokered-by-the-browser.md` | Files, programs, the local network, devices, the desktop and credential providers, each per resource through the browser or a narrow helper |
| `docs/adr/0035-plugins-that-modify-pages.md` | Page styles, declarative request rules and content scripts in isolated worlds |
| `docs/adr/0036-services-between-plugins-and-data-only-libraries.md` | Versioned interfaces between plugins with labels and link consent; signed data-only libraries |
| `docs/adr/0058-chrome-extensions-and-the-web-store.md` | No extension runtime and no compatibility layer yet (with the evidence); the Chrome Web Store kept from Chromium's installer |

## 5. Architecture at a glance

```
 browser process (Rust; CEF UI thread owns state)
 +---------------------------------------------------------------------------------+
 | shell (views, CEF handlers)  --emit-->  bus (subscriptions, redaction, queues)    |
 |      ^          ^                              |                                  |
 |      |          |                              v                                  |
 | contribution registry (widgets, menus,   plugins::broker (grants, rate limits,    |
 |  keymap, settings schemas, placements)    audit, request dispatch, handles)      |
 |      |                                    ^            |              |           |
 |      v                                    |            v              v           |
 | UI page (draws widgets, cards,       plugin-io thread   net worker   automation   |
 |  modals; hold-to-confirm sheet)      (frames in/out)    (ureq,       (DevTools    |
 |                                            |            grants)      sessions)    |
 +--------------------------------------------|----------------------------------- --+
                                              | one Unix socket pair per host, ipc frames
                                 +------------+----------------------+
            +--------------------v--------------------+ +------------v-----------+
            | shared plugin-host (crate `host`)       | | dedicated plugin-host, |
            | seccomp, no network, no files,          | | one per plugin with a  |
            | own cgroup; wasmi runtime               | | sensitive capability;  |
            |  [instance A] [instance B] [instance C] | | same sandbox           |
            +-----------------------------------------+ |  [instance D]          |
                                                        +------------------------+
```

- The contribution registry (Rust) holds every plugin's declared contributions and the
  last component tree each widget showed; the UI page renders them from the state it
  already receives. Widgets stay visible while their plugin's instance is unloaded.
- The broker is the only way from the host to anything in the browser. It maps every
  request to the capability it needs (an exhaustive `match`), checks the grant, the
  rate limit and the request's arguments, carries the request out on the right thread,
  and records it for the audit view where the capability says so.
- Each host is started on demand and exits when it has no instance loaded. Declarative
  widgets, menus, hotkeys and data sources never start one.

## 6. What changed from the earlier design

The earlier design (`docs/adr/0005-plugin-system.md`) ran plugin code as JavaScript in a
windowless browser per plugin on a `plugin://` origin, and offered "surfaces" (a
browser view of the plugin's own page) for custom pixels. Both are dropped:

- No `plugin://` scheme, no plugin pages, no `pluginQuery` router. The M0 questions
  about custom-scheme process placement and windowless rendering no longer apply.
- No Tier 2 surfaces. Custom pixels are limited to what components can draw (images
  the browser re-encodes, sparklines, meters, a `canvas`-free chart node). Whether a
  plugin may ever show its own web content is an open question
  ([open-questions](open-questions.md)).
- One shared process for ordinary plugins instead of one renderer per running plugin,
  with isolation between them provided by the WASM runtime rather than by processes;
  each plugin with a sensitive capability gets a process of its own (consequences in
  [threat-model](threat-model.md), section 4).
- What stays: tiers of declarative and code contributions, graded capabilities, the
  event bus with redaction and acknowledgements, notifications instead of hooks, menus
  and keymap as data, the component vocabulary and the shield contribution point.

## 7. Built-in features as first-party contributions

First-party contributions use the same manifest model, registry, capability
declarations and event subscriptions, but are compiled into the browser and trusted.
Already done this way: the shield card's sections (`components.rs`), context menus
(`menus.rs`), the keymap's default layer and the sidebar gestures. The browser shows no
widgets of its own (the earlier clock and media cards were removed with the title-bar
interface); the example widgets of the SDK (clock, weather from a declared data source)
are the first third-party-shaped widgets and are used by the end-to-end tests.

Not plugins: the tab governor, the startup guard, ad blocking (`shield`), permission
prompts, saving downloads, the address bar's own logic, the vault and saved passwords,
profile and settings storage.

## 8. Risks

| Risk | Effect | Mitigation |
|---|---|---|
| A WASM runtime bug lets one plugin escape its instance | In the shared host, it reads the other plugins' memory there and can send requests as any of them (union of their grants, never a sensitive one) | Interpreter without executable memory; OS sandbox around every host; secrets never in a host; plugins with sensitive capabilities in hosts of their own; sensitive operations need browser-drawn confirmation |
| The sandbox cannot be set up on a system (no seccomp) | No plugin logic | Fail closed with a visible reason; declarative widgets still work |
| The automation API depends on experimental DevTools methods | A CEF bump breaks agents | Each method checked and tested; mapped operations hide the protocol from plugins |
| Interpreter speed is too low for some plugins | Slow widgets or agents | Fuel budgets sized from measurement; wasmtime kept as the measured alternative |
| The API becomes a compatibility burden | Slower changes for two maintainers | `api` version; small surface; first-party contributions exercise it first |
| Declarative components are too limited | Authors ask for web content | Grow the vocabulary from real needs |
| Spoofing through allowed text and icons | Users trust plugin UI as browser UI | Attribution frames, reserved icons and placements, review of the vocabulary |
| Install-link spam or social engineering | Users install harmful plugins | Gesture requirement, rate limits, dialog before download, full permission card, hold-to-confirm for sensitive permissions |
| A marketplace key or CI is compromised | A new user installs a malicious package | Publisher signatures still required; pinned keys survive; index freshness and rollback checks |

## 9. Out of scope

- Chrome extensions, WebExtensions APIs and `.crx` packages; `--disable-extensions`
  stays.
- Native code plugins and plugin code in the browser process or the UI page. Native
  companion applications are a last resort; system access goes through the browser
  (ADR 0034).
- Request interception that shows traffic to plugins, and code in pages outside a
  plugin's own isolated world. Declarative request rules, page styles and content
  scripts are within scope under ADR 0035.
- Raw DevTools protocol access, `Runtime.evaluate` in pages, cookies, HTTP cache, the
  vault, keys and passwords in plain text.
- Remote code loading outside the signed install and update flow.
- Plugin sync between devices, payments, ratings and reviews in marketplaces.
- Gestures over page content.
- Defending against root or admin malware, and preventing same-user malware from
  modifying the browser's files (detection only).
