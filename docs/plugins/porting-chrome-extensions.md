# Plugins: porting Chrome extensions

Status: proposed design. Decision record: `docs/adr/0059-chrome-extensions-and-the-web-store.md`
(which supersedes ADR 0024 and records which `chrome.*` features 20 popular extensions
need).

The browser runs no Chrome extensions (`.crx`, Manifest V3 or V2). Authors port them to
the plugin API with this guide and the `devkit port` tool, which analyses an extension
and scaffolds a plugin. On the Chrome Web Store the browser turns the install buttons off
and says that extensions cannot be installed.

## 1. What changes for an extension author

| Extension concept | Plugin equivalent | Notes |
|---|---|---|
| `manifest.json` | `plugin.json` ([packages](packages.md)) | Signed package, publisher key pinned |
| Background service worker | WASM logic, event-driven, unloaded when idle | Same lifecycle idea; Rust (or another language) instead of JavaScript; no DOM, no `fetch` of its own |
| Content scripts | `contributes.content_scripts` with `page.styles`, `page.scripts` | Chrome's entry shape (`matches`, `exclude_matches`, `css`, `js`, `run_at`, `world`, `all_frames`) with a stricter match-pattern subset (no ports, IP addresses or `file:`); style sheets work, checked against a property and function allowlist (ADR 0035). Scripts run in an isolated world per plugin; `chrome.runtime.sendMessage` and `onMessage` become `nl.post(text)` and `nl.onMessage(listener)` in the script and `page_message` and `page_post` in the logic; `world: "MAIN"` runs in the page's own world with `page.scripts.main`, each file as the body of a function (its top-level declarations do not become page globals) and without `nl`: talk through the isolated script with `window.postMessage`, as in Chrome |
| Action button and popup | `titlebar.trailing` or `footer` icon opening a modal or `sidebar.panel` | Component trees instead of HTML |
| Side panel | `sidebar.panel` | |
| Options page | Settings schema ([events-and-contributions](events-and-contributions.md), section 4) | No custom HTML |
| New tab override | `newtab.grid` widgets | The new tab page itself is the browser's |
| `host_permissions` for the extension's own requests | `net:<host>` | Pages' requests are never visible to plugins |
| `storage.local` | Plugin store ([storage-and-network](storage-and-network.md)) | `storage.sync` has no equivalent |
| `web_accessible_resources` | None | |

## 2. API map

Status: **same** (direct equivalent), **partial**, **different** (another mechanism) or
**none**.

| `chrome.*` | Status | Plugin API | Gap |
|---|---|---|---|
| `tabs` (query, get, create, update, remove, move) | partial | `tabs_list`, `tab_get`, `tab_open`, `tab_close`, `tab_move`, `tab_pin`, `tab_mute`, `tab_activate` | No `executeScript`; addresses need `tabs.urls`; private tabs only with `tabs.private`, which is asked with a hold like "Allow in Incognito" |
| `tabs.onCreated` and other tab events | same | `tab.*` events | Redacted to grants |
| `tabGroups` | partial | `workspaces.*`, groups | Groups belong to workspaces |
| `windows` | none | | One window per browser today |
| `webNavigation` | partial | `navigation.*` events | No frame-level events |
| `runtime.onInstalled`, `onStartup` | different | `Start.reason` | |
| `runtime.sendMessage`, `connect`, ports | none | | No messaging between plugins or with pages |
| `storage.local`, `storage.session` | same | `storage_*`, `session` mode | |
| `storage.sync`, `storage.managed` | none | | No sync; policy is the browser's |
| `alarms` | same | `timer_set` | Minimum 60 s |
| `notifications` | partial | `notify` | Status-area notices, no system notifications |
| `contextMenus` | different | Declarative `contributes.menus` with `when` predicates and `receives` (the clicked link, image, selection, page address or tab); `onCommand` in the SDK | Menus are data; no dynamic `create` at run time (open question); `documentUrlPatterns` becomes a `when` predicate; in private tabs only with `tabs.private` |
| `commands` | same | `contributes.hotkeys` (suggested, confirmed by the user) | Reserved chords |
| `omnibox` | same | `contributes.omnibox.keyword`, `omnibox.keyword`, the `omnibox_input` delivery, `omnibox_suggestions` (SDK: `onOmniboxInput`, `suggest`) | One keyword per plugin; rows run a declared command or open an `https` address; no `setDefaultSuggestion` or `onInputStarted`/`onInputCancelled` |
| `action`, `browserAction`, `pageAction` | different | Widgets in `titlebar.*`, `footer`, `omnibox.trailing` | Badges up to 3 characters |
| `sidePanel` | same | `sidebar.panel` | |
| `downloads` (search, events) | partial | `downloads_list`, `download.*` events | Cannot start, open or erase downloads; agent downloads via automation |
| `history` | partial | `history_query` | Session history only (the browser keeps no history on disk) |
| `bookmarks` | none | | No bookmark API yet |
| `cookies` | none | | Never available |
| `webRequest`, `declarativeNetRequest`, `proxy` | partial | `contributes.rule_resources` with `page.rules` and `page.redirect` (ADR 0035); filter lists in Adblock syntax with `shield.lists` | `rule_resources` keeps Chrome's `id`, `enabled` and rule shape (`path` is `file`, plus a `title` for the switch); `urlFilter`, domains, resource types, methods and `domainType` match as in Chrome; no `regexFilter`, `transform`, substitution into redirect targets, response headers, `allowAllRequests` or dynamic and session rules; host permissions become `scopes["page.rules"]`; no `webRequest` or `proxy` |
| `scripting`, `tabs.executeScript`, `userScripts` | partial | `page.scripts` declared in the manifest (ADR 0035) | No code injected at run time; scripts come from the package |
| `identity` (OAuth) | none | `net_fetch` with a device-code flow the user completes | Open question |
| `i18n` | none | | Open question |
| `offscreen`, `debugger`, `devtools.*` | none | | No DevTools access; the plugin inspector is the browser's |
| `clipboard` (via DOM in popups) | partial | `clipboard.write`, `clipboard.read` during gestures | |
| `permissions.request` | same | `capability_request` | Sensitive ones need hold-to-confirm |
| `management`, `privacy`, `contentSettings`, `fontSettings`, `system.*`, `tts`, `gcm` | none | | |

## 3. Porting steps

1. `devkit port analyse <extension>`: report of every API and permission used, with the
   status above and the capabilities the plugin will need.
2. Decide whether the extension is portable: content scripts that change pages and
   request blocking have no equivalent until the tiers proposed in ADR 0035 are
   implemented.
3. `devkit port scaffold <extension> --id <reverse-dns id>`: a plugin directory with a
   manifest, the mapped capabilities, menus, hotkeys and icons, a Rust crate with one
   handler per event the extension listened to, and a `PORTING.md` listing every gap
   with the file and line where the extension used it.
4. Rewrite the logic in Rust with the SDK, using the report as a checklist; replace the
   popup's HTML with a component tree.
5. Test with `devkit dev` ([developer-experience](developer-experience.md)), then sign
   and publish.

Running the extension's JavaScript inside WASM (an embedded JavaScript engine compiled
to WASM) would avoid the rewrite at the cost of an engine per instance; it is not
supported by the SDK (open question). Measured with QuickJS-ng under wasmi: 552 KiB
per instance and 18 times the time of native QuickJS on computation
(`results/plugin-runtime-s1-2026-12-02/`), and extension code would still need the
browser APIs it calls.

## 4. The `port` tool

- **Input**: an unpacked directory, a `.zip`, or a `.crx` (version 3: the `Cr24` magic,
  version, header length and protobuf header are skipped to reach the zip; the
  extension's signature is not verified, since nothing is installed).
- **Hostile input**: archives are read without extracting to disk, with limits (at most
  10,000 entries, 256 MiB uncompressed, a compression ratio of at most 100 per entry,
  paths normalised and refused if they leave the root); nothing from the extension is
  executed.
- **Analysis**: `manifest.json` (permissions, host permissions, background, content
  scripts, action, side panel, commands, options, overrides, declarative rules) and a
  scan of JavaScript files for `chrome.<namespace>.<member>` and
  `browser.<namespace>.<member>` uses. The first version scans tokens with patterns,
  so aliased or computed uses are missed (the report says so); a JavaScript parser
  (for example `oxc_parser`, MIT) is a later dependency decision for `devkit` only.
- **Output**: `port-report.md` and `port-report.json` with, per API: uses (file, line),
  status, plugin equivalent and gap; the capability list; a verdict (`portable`,
  `portable with changes`, `not portable` with reasons).
- **Mapping data**: the table of section 2 as a data file in `devkit`; a test checks that
  every equivalent it names is an existing request, event or capability, so the map
  cannot point at something removed.

## 5. Tests

- unit: CRX3 header parsing with truncated, oversized and wrong-magic input; zip limits
  (bomb, traversal, duplicate names, absolute paths);
- unit: the scanner on fixtures with known API uses (hand-written expected reports);
- unit: every mapping entry names an existing API item;
- integration: scaffolding a fixture extension yields a manifest that `devkit check`
  accepts and a crate that builds.
