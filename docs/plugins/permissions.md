# Plugins: capabilities, consent and the sensitive tier

Status: proposed design. The capabilities used by events and shield sections are
implemented as one catalog in the crate `plugins` (`capabilities.rs`), shared by
events and shield sections.

## 1. Model

- A plugin's manifest lists every capability it may ever use, as `required` or
  `optional`. Requesting an unlisted capability at run time fails with 403.
- The browser checks the capability of every request and every event delivery in the
  browser process ([ipc](ipc.md), section 6). The host's word is never taken.
- Capabilities are graded by what they reveal or allow. The grade decides how consent
  is asked, how the install card shows it and what the audit view records.

## 2. Catalog

| Capability | Grade | Gives | Consent |
|---|---|---|---|
| (none) | - | Own contributions, commands, configuration, storage, timers; events about its own contributions | Implicit |
| `browser.events` | Low | Theme, window focus, settings opened and closed, startup and shutdown, sidebar gestures | Install card |
| `notify` | Low | Status-area notices, attributed | Install card |
| `clipboard.write` | Low | Write text during a gesture on its own control | Install card |
| `theme.apply` | Low | Switch to one of the plugin's own themes at run time (`theme_apply`), checked like the user's choice, at most 10 per minute; token overrides at run time are not available yet ([ADR 0031](../adr/0031-theme-layouts-and-part-styles.md)) | Install card |
| `device.gamepad` | Low | Gamepad input, sampled by the browser from the UI page at a bounded rate ([ADR 0034](../adr/0034-system-capabilities-brokered-by-the-browser.md); input while the window is unfocused UNVERIFIED) | Install card |
| `desktop.tray`, `desktop.notifications`, `desktop.media` | Low | A tray item, system notifications with buttons, an MPRIS player of its own (ADR 0034) | Install card |
| `system.power`, `system.network`, `system.disk` | Low | Battery and power profile; online, metered and connectivity (never network names or addresses); free space of its granted folders' volumes and the download folder (ADR 0034) | Install card |
| `tabs.read` | Medium | Tab ids, order, pinned, muted, audible, sleeping, workspace and group membership. No addresses, no titles | Install card |
| `tabs.write` | Medium | Open `http`/`https` tabs, close, move, pin, mute, activate; rate-limited; private tabs only with `tabs.private`, and never opens one | Install card |
| `workspaces.read`, `workspaces.write` | Medium | Workspace and group names, icons, colours; create, rename, restyle | Install card |
| `net:<host>` | Medium | HTTPS to that exact host ([storage-and-network](storage-and-network.md)) | Install card, each host listed |
| `net:user` | Medium | HTTPS to hosts the user enters in the plugin's `url` settings marked `grants_host` (an LLM endpoint, a self-hosted server), each host confirmed in a prompt when the setting is saved | Install card ("hosts you enter in its settings"), then per host |
| `omnibox.keyword` | Medium | What the user types in the address bar after the plugin's keyword and a space, or after its prefix character ([ADR 0075](../adr/0075-live-address-bar-suggestions-from-plugins.md)), nothing else | Install card, with the keyword and the prefix |
| `files.pick` | Medium | A file the user chooses in the system file chooser, read once or written once (ADR 0034) | Install card; each use is the user's choice in the chooser, during a gesture |
| `device.midi` | Medium | One MIDI device, without system-exclusive messages (ADR 0034) | Per device, in the browser's chooser |
| `desktop.shortcuts` | Medium | Global shortcuts through the desktop's portal (ADR 0034) | Per shortcut; the portal confirms the binding |
| `desktop.autostart` | Medium | Start the browser with the session; never a plugin alone (ADR 0034) | A card when the plugin asks, during a gesture |
| `shield.lists` | Medium | Filter lists from its package (Adblock syntax without scriptlets, style injection or rewriting options) that block requests and hide elements on every site, each off until the user turns it on in the plugin's settings; reads nothing (ADR 0035) | Install card, each list named |
| `page.styles` | Medium | Validated styles and element hiding on the pages its content scripts' match patterns name; reads nothing ([ADR 0035](../adr/0035-plugins-that-modify-pages.md)) | Install card, each pattern listed, or "all sites" |
| `page.rules` | Medium | Declarative request rules on listed sites: block, upgrade, same-site redirect, limited request header changes; never sees traffic (ADR 0035) | Install card, each site listed |
| `tabs.origins` | High | Origin of each tab and navigation | Install card, emphasised |
| `tabs.urls` | High | Full address and title of each tab and navigation; addresses can carry session tokens | Install card, emphasised |
| `history.read` | High | The session's visited pages | Install card, emphasised |
| `downloads.read` | High | Download names, sizes, states, source origins | Install card, emphasised |
| `shield.read` | High | What blocking did on a page: counts, and blocked hosts with `tabs.origins` | Install card, emphasised |
| `files.read` | High | Read files in one folder the user granted, and watch it for changes; relative paths only (ADR 0034) | Per folder, in the chooser and a card naming it |
| `net:lan` | High | HTTP, HTTPS, WebSocket and TCP or TLS streams to one host or device on the local network; mDNS discovery through the browser's chooser (ADR 0034) | Per host or device, confirmed in a card |
| `device.midi.sysex` | High | One MIDI device with system-exclusive messages (device configuration and firmware) (ADR 0034) | Per device, in the browser's chooser |
| `device.bluetooth` | High | One Bluetooth LE device through BlueZ: connect, GATT reads, writes and notifications (ADR 0034) | Per device, in the browser's chooser after a scan the user started |
| `page.redirect` | High | Redirects from listed sites to a fixed URL on a host it holds `net:` for (ADR 0035) | Install card, emphasised, each site listed |
| `ui.html` | High | Draw the ordinary interface pieces it replaces with HTML, in a renderer of its own with an opaque origin and a browser-set CSP; never trust pieces ([ADR 0032](../adr/0032-experience-plugins-replace-interface-pieces.md)) | Install card, emphasised |
| `omnibox.suggest` | Critical | Everything the user types in the address bar, as typed, for live suggestions ([ADR 0075](../adr/0075-live-address-bar-suggestions-from-plugins.md)); needs `contributes.omnibox` (a keyword or prefix) and is refused with `local` storage. The whole input, numbered, as `omnibox_input` in mode `live`, only what the user typed or pasted (never the address the field shows on focus, nor input that starts with it), never in a private tab or a protected container's tab whatever else it holds (`tabs.private` and `containers.protected` included), never input `omnibox::has_credentials` marks, and never in a keyword or prefix mode or after a search engine's keyword and a space. Its rows go below the browser's first row and never become the row Enter chooses | Install card, emphasised; always hold-to-confirm, on the card when required and in its settings when optional; runs in a plugin host of its own |
| `page.read` | Critical | A structured snapshot of the tab the user invoked the plugin on, once per gesture | Install card, emphasised; used only after a gesture |
| `clipboard.read` | Critical | Clipboard text, read by the UI page during a click on the plugin's own control | Install card, emphasised; used only during a gesture |
| `tabs.private` | Critical | Private tabs and private groups exist for it as other tabs do, within its other grants: their events and requests, its menu entries and shortcuts there, and its scripts, styles, filter lists and request rules in their pages; never the address-bar keyword, downloads, `tab_open`, `credentials.fill`, `automation` or its new tab page there; protected containers' tabs only with `containers.protected` ([ADR 0065](../adr/0065-protected-containers-and-plugins.md)); what it learns can outlast the private session ([ADR 0062](../adr/0062-private-tabs-and-plugins.md)) | Install card, emphasised; always hold-to-confirm, on the card when required and in its settings when optional; revocable there at any time |
| `containers.protected` | Critical | The protected containers the user allowed it, one by one, exist for it as other tabs and files do, within its other grants: their events and requests, its menu entries and shortcuts there, its scripts, styles, filter lists and request rules in their pages, and their downloads with `downloads.read`; none until the user turns one on, in the container's settings or the plugin's; never the address-bar keyword or `tab_open` there; what it learns can outlast the container's lock ([ADR 0065](../adr/0065-protected-containers-and-plugins.md)) | Install card, emphasised; always hold-to-confirm, on the card when required and in its settings when optional; revocable there at any time, which also turns every container off |
| `files.write` | Critical | Write files in one folder the user granted, within a quota; implies `files.read` there (ADR 0034) | Per folder, in the chooser and a card naming it |
| `device.hid`, `device.serial` | Critical | One HID device (never keyboards, mice or security keys) or one serial device, through a helper holding only it (ADR 0034) | Per device, in the browser's chooser |
| `capture.camera`, `capture.microphone` | Critical | Frames or audio from Chromium's own capture, at bounded rates, with an indicator (ADR 0034) | Install card, emphasised; per use a card, then the system's consent if it asks |
| `page.scripts` | Critical | JavaScript from its package in an isolated world of its own on the pages its content scripts' match patterns name, messages to its logic through the browser (`page_message`, `page_post`); private tabs only with `tabs.private`, protected containers only with `containers.protected` and only those allowed; a per-tab indicator (not built yet) (ADR 0035) | Install card, emphasised, each pattern listed; patterns that reach all sites ask with hold-to-confirm |
| `page.scripts.main` | Critical | With `page.scripts`: its entries marked `world: "MAIN"` run in the pages' own world on the pages their patterns name, where the pages see them and can change what they do; no way to its logic there; private tabs only with `tabs.private`, protected containers only with `containers.protected` and only those allowed (ADR 0035, "Main-world scripts") | Install card, emphasised, each pattern listed; always hold-to-confirm (choosing sites one by one: not built yet) |
| `automation` | Sensitive | Drive tabs as an agent within a site scope ([automation](automation.md)) | Hold-to-confirm |
| `credentials.fill` | Sensitive | Ask the browser to fill saved logins through handles ([passwords](passwords.md)) | Hold-to-confirm |
| `credentials.provide` | Sensitive | Be a credential source in the browser's login dropdown; learns an origin only when the user opens the dropdown there; hands over a secret once per fill (ADR 0034) | Hold-to-confirm |
| `program:<id>` | Sensitive | Run one declared program with its declared arguments under a Landlock ruleset derived from the declaration (ADR 0034) | Hold-to-confirm per program; indicator while it runs |
| `dbus:<id>` | Sensitive | Call the exact D-Bus methods and receive the signals one declared interface lists (ADR 0034) | Hold-to-confirm per interface; indicator while in use |
| `capture.screen` | Sensitive | Screen or window capture through Chromium and the ScreenCast portal (ADR 0034) | Hold-to-confirm once; per use a card and the portal's picker; indicator |
| `input.emulate`, `input.capture` | Sensitive | Emulate pointer and keyboard input (RemoteDesktop portal); capture local input behind pointer barriers (InputCapture portal) (ADR 0034) | Hold-to-confirm; the portal's dialog; indicator with Stop |

A plugin whose manifest lists a capability of the Sensitive grade, as required or
optional, runs in a plugin host process of its own and never shares one with another
plugin ([process-model](process-model.md), section 1.1). The grade decides it, not the
capability's name, so a capability graded sensitive later gets the same treatment. The
catalog can also mark a capability below that grade as running alone: `page.scripts`
(and `page.scripts.main`), because its logic receives messages written by pages on every
site in its list (ADR 0035), and `omnibox.suggest`, which sees everything typed in the
address bar (ADR 0075). `host_for` reads the mark from the catalog, never the name.

System capabilities (ADR 0034) are granted per resource: a folder, a file, a host, a
device, a program, a D-Bus interface, a shortcut. The plugin's page and the "System
access" settings list each grant with its resource and last use, and revoking one
closes what the browser or a helper holds for it at once.

Never available, by any grant: cookies, the HTTP cache, passwords and keys in plain
text, the vault, other plugins' storage and grants, the keystroke stream, DevTools
protocol access, process flags and switches, the profile directory, absolute file system
paths and any file outside a folder or file the user granted (ADR 0034), descriptors and
sockets inside a plugin host, browser `Command`s, script evaluation in pages outside the
plugin's own isolated world (ADR 0035), private tabs without `tabs.private` (ADR 0062), protected containers' tabs and files
without `containers.protected` and the user allowing that container (ADR 0065).

Any High, Critical or sensitive reading capability combined with any `net:` capability is shown
as one sentence on the install card: "Tab counter can read the addresses of your tabs
and send them to api.example.org." `files.read` counts as a reading capability, and
`net:lan` as a network one. `page.scripts` always shows a sentence of its own, with or
without `net:`, because a content script can make the page send what it reads: "Translator
can read and change what you see on mail.example and can send it anywhere". Services
between plugins carry the same sentences across a link ([ADR 0036](../adr/0036-services-between-plugins-and-data-only-libraries.md)).

## 3. Grant options

Some capabilities carry options chosen at grant time and shown on the sheet:

| Capability | Option | Default | Meaning |
|---|---|---|---|
| `automation` | `sites` | the sites the manifest lists | Exact hosts (`example.org`), host suffixes (`*.example.org`) or "all sites"; "all sites" adds a sentence to the sheet |
| `automation` | `ask_each_session` | on | A short card "Let Agent start on example.org?" (Allow, Deny) when the plugin starts a session; the user can turn it off on the plugins page |
| `automation` | `files` | `ask` | File chooser policy: `ask` (the browser's own chooser each time), `never` ([automation](automation.md), section 6) |
| `automation` | `downloads` | `ask` | `ask` each download, `allow` to the download folder, `never` |
| `credentials.fill` | `ask_each_use` | on | Every fill asks; per login and site the user may later choose "don't ask again for this plugin" (another hold-to-confirm) |
| `files.read`, `files.write` | `folder` | chosen in the chooser | The granted folder; refused for `/`, the home directory itself, system directories, the profile and other programs' configuration folders (ADR 0034) |
| `files.write` | `quota_mib` | 100 | Bytes the plugin may write in that folder |
| `net:lan` | `host` | confirmed in the card | An address with port in a private, unique-local or link-local range, or an mDNS device; the TLS certificate seen in the card is pinned |
| `page.rules`, `page.redirect` | `sites` | the sites the manifest lists | Exact hosts or `*.` suffixes, or all sites (`"*"`): allowed for `page.rules`, never for `page.redirect` |
| `page.styles`, `page.scripts` | `matches` | the content scripts' match patterns | Chrome match patterns (`package::pattern`); a host of `*` reaches all sites, which for `page.scripts` is only the user's choice on the grant, with hold-to-confirm, never the default |
| `program:<id>` | `max_runtime_s` | the declared value | Wall-clock limit per run, at most 3,600 |

`containers.protected` has no option on its sheet: granting it opens no container, and the
user turns the protected containers on for it one by one afterwards, in each container's
settings or the plugin's, where they are turned off again (ADR 0065).

## 4. Sensitive capabilities and hold-to-confirm

### 4.1 When

The sheet appears after the install card for each sensitive capability the plugin
requires (one sheet per capability, and per resource for `program:<id>` and
`dbus:<id>`), when a plugin asks for an optional sensitive capability during a gesture,
when the user chooses "all sites" for `page.scripts`, and when the user consents to a
service link whose effects include a sensitive capability (ADR 0036). Declining a required one cancels the installation;
declining an optional one leaves the plugin installed without it.

### 4.2 Content

Drawn by the UI page on the surface over the window, in the browser's frame (never the
plugin's), with no plugin-supplied text other than its name, publisher fingerprint and
the scope values:

1. Title: "Let Agent control your browser on these sites?" (wording per capability).
2. What it allows, in plain sentences, from a fixed text per capability: for
   `automation`, "read the pages, click, type, open and close tabs, take screenshots,
   and download files on: example.org, *.shop.example". For `credentials.fill`,
   "ask the browser to sign you in with your saved passwords. It never sees the
   passwords." For `program:<id>`, the binary, its argument shape, the folders it may
   read and write, the sockets it may reach, whether it has network access, and "This
   program runs as you. What it does with this access, and any bug in it, is that
   program's." For `page.scripts` on all sites, "read and change everything you see on
   every site, including what you type". For `omnibox.suggest`, "Calculator sees
   everything you type in the address bar", followed, when the plugin lists any `net:`
   capability, by "and can send it to" and each host it lists (`net:user` as "hosts
   you enter in its settings"), the hosts of the card's read-plus-network sentence
   ([ADR 0075](../adr/0075-live-address-bar-suggestions-from-plugins.md)).
3. What can go wrong, fixed text: "An agent can make purchases, send messages and
   change settings on these sites as you."
4. The scope and options of section 3, editable here.
5. The responsibility sentence: "You are responsible for what you allow this plugin to
   do. You can stop it at any time with the Stop button and remove this permission in
   Settings."
6. The hold control: "Hold to allow".

### 4.3 Interaction

- The hold control is disabled for 3 s after the sheet is fully shown, and until the
  sheet has been scrolled to its end when its text overflows.
- Hold for 2 s with the pointer, or hold Space or Enter with the control focused. A
  ring fills while held; releasing early cancels and the ring empties. With reduced
  motion, the ring fills in four steps.
- Accessible alternative: "Can't hold? Type the plugin's name instead" reveals a field;
  typing the name shown above (case-insensitive) and pressing Enter confirms.
- The browser, not the UI page, decides: the UI page sends `hold_started` and
  `hold_ended` (or the typed name), and the browser compares the times it received them
  with the required duration and the arming time it recorded when the sheet was shown.
- Escape, a click outside, a tab switch, the window losing focus or the plugin being
  disabled cancels.
- Nothing a plugin does can press the control: plugins have no input path to the UI
  page, and automation input goes only into tab pages through their own DevTools
  sessions. An end-to-end test checks that an automation session cannot reach the
  sheet.
- Same-user malware that synthesizes input (X11) can hold the control like a user.
  That is outside what the browser can prevent; the grant is still recorded in the
  audit view and the plugins page.

### 4.4 Storage of sensitive grants

Sensitive grants are recorded only sealed under a vault keyring (the Passwords keyring,
or a new one the sheet offers to create), with the context
`plugin grant v1|<plugin id>|<publisher key fingerprint>`. A sensitive grant found in the
plain install records, or sealed for another plugin or key, is ignored and reported.
Using a sensitive capability therefore needs that keyring unlocked in the session; the
first request after start-up gets 423 and the browser shows "Agent needs your saved
passwords and keys unlocked", naming the plugin. Same-user malware that writes the
profile cannot grant a sensitive capability without unlocking the keyring. Critical
grants are kept in the plain records, which the plugin-set seal covers: a plugin holding
one, or listing a sensitive capability on a profile with a keyring, does not start
before the seal was checked in the session, and without a Passwords keyring a Critical capability cannot be granted and
a plugin holding one never starts ([packages](packages.md), section 9;
[ADR 0084](../adr/0084-critical-plugins-wait-for-the-plugin-set-seal.md)). A sensitive
grant revoked while that keyring is locked is written at once to the plugin's
tombstone, `plugins/<id>/grants.revoked` (unsealed: it can only take grants away),
taken from the sealed grants when they are next read, and removed once they are sealed
again (ADR 0067); a tombstone that does not parse revokes all of the plugin's sensitive
grants.

### 4.5 Implementation

- The decisions are pure and tested in `plugins::consent`: `card` (the install card's
  content from a verified manifest, by grade, with the read-plus-network sentence, one
  sentence and one hold per trust piece of ADR 0032, the events and the theme-only
  card), `hold` (the hold and typed-name decisions with an injected clock), `asks`
  (optional capability prompts: gesture, rate) and `audit` (counts of High and
  Critical reads). The browser side is `shell/plugin_install/`, the UI page side
  `ui/src/plugins/`.
- The card and the sheets are drawn over the settings view, not on the surface, and
  outside any category (a category is drawn again whenever its state changes, which
  would end a hold); Install and the hold control are armed by the browser's clock.
- Settings, Plugins installs, lists, rolls back and uninstalls. Grants, event switches
  and audit counts are in one place only: the browser's area of the plugin's own
  settings category, which shows an installed plugin's consent (grades, the hold for a
  sensitive grant, switches kept in its install record) and an unpacked plugin's
  developer switches (`plugin_grant`, which refuses installed plugins). An installed
  plugin that is turned off or disabled keeps its category, drawn from its install
  record and verified manifest without loading it (`plugin_install::ui::
  categories_not_loaded`): its grants and event switches change there as usual,
  except that a disabled plugin's grants can only be revoked; its own settings need
  it on. A disabled plugin whose package did not verify has no manifest to list
  grants from, so it has no category; Uninstall in Settings, Plugins removes it.
- The typed-name alternative is always shown under the hold control. A typed name
  matches when it equals the plugin's name ignoring ASCII case and surrounding white
  space; a non-ASCII letter must match exactly up to case (no look-alikes).
- Sensitive grants are sealed under the Passwords keyring only; without one, granting
  is refused with "set up Passwords & keys first" (no keyring is created from the
  sheet yet). Revoking applies at once, while locked too.
- Not done yet: cancelling on Escape, a tab switch or the window losing focus (only
  the sheet's Cancel); asking for an optional capability at run time (the decision
  exists in `consent::asks`, but plugins cannot send a capability request yet); the
  sheet for `page.scripts` on all sites and for service links.

## 5. Other consent

- **Install card**: every capability, grouped by grade, with hosts, keyword and scopes
  listed one by one ([packages](packages.md), section 5). Required capabilities are
  accepted or the installation is cancelled.
- **Optional capabilities**: asked when the plugin requests them during a gesture, in
  the prompt sheet, naming the plugin. Unanswered or dismissed means denied; a plugin
  may ask again only after another gesture, and at most three times a day per
  capability.
- **Gesture-scoped data**: a menu entry, hotkey or control the user activates gives the
  plugin the declared context fields (the right-clicked link, the selected text, the
  active tab's address) for that one invocation, without a standing grant
  ([events-and-contributions](events-and-contributions.md), section 2).
- **Event switches**: each plugin's page lists its subscribed events with a switch
  each, off for High and above until the user turns them on.

## 6. Revocation

Any grant, and any option of a grant, can be changed on the plugin's page. Revocation
takes effect on the next request and event: the broker refuses at once, queued events
redacted for the old grants are dropped (as the bus does today), an active automation
session for a revoked site ends, and the instance is unloaded if it holds a
subscription it may no longer have. Revoking or granting a sensitive capability does
not move a plugin between hosts: placement follows the manifest (process-model,
section 1.1).

## 7. Audit

- Per plugin and capability, the browser counts reads of High and Critical data
  ("read 142 tab addresses in the last hour") and keeps them in memory for the session.
  The counts never contain the data.
- Automation and credential use are logged per action with time, plugin, session, tab
  origin (never the full address), action kind and outcome, in a bounded in-memory log
  (10,000 entries per session, oldest dropped and counted). The log is viewable from
  the agent indicator and the plugin's page. Whether it should persist across
  restarts (sealed under a keyring) is open ([open-questions](open-questions.md)).
- A plugin whose High-grade reads exceed a threshold in a short window (initially
  1,000 in 10 minutes) is reported in the status area.

## 8. Admin policy

Read only from an admin-owned location (proposed `/etc/<product>/policy.json`, root-owned,
not writable by the user; refused with the reason otherwise). Keys:

| Key | Effect |
|---|---|
| `plugins` | `off`, `declarative_only` or `on` |
| `allow_ids`, `deny_ids` | Plugin ids allowed or refused |
| `required_publishers` | Publisher key fingerprints; packages signed by others are refused |
| `marketplaces` | `default_only`, a list of allowed index URLs and keys, or `any` |
| `install_scheme` | `on` or `off` (links from websites) |
| `sensitive` | Per sensitive capability: `allow` or `deny` |
| `max_grade` | Highest grade a plugin may hold |
| `deny_capabilities` | Capability names refused whatever their grade (`program:*`, `dbus:*`, `net:lan`, `page.scripts`, ...); a manifest requiring one is refused, an optional one is never granted (ADR 0034) |
| `reserved_chords` | Extra chords plugins cannot bind |

Grants and settings stored in the profile never override policy.

## 9. Tests

- unit: the install card text lists every capability, host, keyword and scope of a
  manifest, and the read-plus-network sentence when it applies (iterating over the
  catalog);
- unit: the hold decision with an injected clock: too short, released and pressed
  again, before arming, after cancel, typed name with odd casing and look-alike
  characters;
- unit: a sensitive grant not sealed, sealed for another plugin id or another key is
  ignored;
- unit: `host_for` places every manifest that lists a sensitive capability or one the
  catalog marks as running alone, required or optional, in a dedicated host (iterating
  over the catalog) and every other manifest in the shared host;
- unit: policy refused when not root-owned or writable by others; every key applied;
- unit: every system capability's grant names one resource, and a request for another
  resource of the same capability is refused (iterating over the catalog);
- unit: `deny_capabilities` refuses each listed name and pattern;
- e2e: install with a sensitive capability shows the sheet; confirming by DevTools
  input on the UI page within the arming time fails, after it succeeds; an automation
  session cannot press the sheet's control; revocation ends an active session.

Done: the card, hold, asks, audit and grant-binding units above
(`plugins::consent`, `plugins::install::seal`); the browser-side check that
`plugin_grant` grants only listed, non-sensitive capabilities to unpacked plugins
(`unpacked::check_dev_grant`); e2e `tools/e2e/checks/install.mjs`: a sensitive grant
opens the sheet, a look-alike of the name is refused, the name confirms, and the grant
is sealed and absent from `installed.json`. Not done: the arming-time and automation
e2e checks, policy and system capabilities (D6, Y0).
