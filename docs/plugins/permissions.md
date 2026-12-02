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
| `theme.apply` | Low | Apply the plugin's own themes or token overrides at run time, validated and guarded like any theme, rate-limited ([ADR 0031](../adr/0031-theme-layouts-and-part-styles.md)) | Install card |
| `tabs.read` | Medium | Tab ids, order, pinned, muted, audible, sleeping, workspace and group membership. No addresses, no titles | Install card |
| `tabs.write` | Medium | Open `http`/`https` tabs, close, move, pin, mute, activate; rate-limited; never private tabs | Install card |
| `workspaces.read`, `workspaces.write` | Medium | Workspace and group names, icons, colours; create, rename, restyle | Install card |
| `net:<host>` | Medium | HTTPS to that exact host ([storage-and-network](storage-and-network.md)) | Install card, each host listed |
| `net:user` | Medium | HTTPS to hosts the user enters in the plugin's `url` settings marked `grants_host` (an LLM endpoint, a self-hosted server), each host confirmed in a prompt when the setting is saved | Install card ("hosts you enter in its settings"), then per host |
| `omnibox.keyword` | Medium | What the user types in the address bar after the plugin's keyword and a space, nothing else | Install card, with the keyword |
| `tabs.origins` | High | Origin of each tab and navigation | Install card, emphasised |
| `tabs.urls` | High | Full address and title of each tab and navigation; addresses can carry session tokens | Install card, emphasised |
| `history.read` | High | The session's visited pages | Install card, emphasised |
| `downloads.read` | High | Download names, sizes, states, source origins | Install card, emphasised |
| `shield.read` | High | What blocking did on a page: counts, and blocked hosts with `tabs.origins` | Install card, emphasised |
| `ui.html` | High | Draw the ordinary interface pieces it replaces with HTML, in a renderer of its own with an opaque origin and a browser-set CSP; never trust pieces ([ADR 0032](../adr/0032-experience-plugins-replace-interface-pieces.md)) | Install card, emphasised |
| `page.read` | Critical | A structured snapshot of the tab the user invoked the plugin on, once per gesture | Install card, emphasised; used only after a gesture |
| `clipboard.read` | Critical | Clipboard text, read by the UI page during a click on the plugin's own control | Install card, emphasised; used only during a gesture |
| `automation` | Sensitive | Drive tabs as an agent within a site scope ([automation](automation.md)) | Hold-to-confirm |
| `credentials.fill` | Sensitive | Ask the browser to fill saved logins through handles ([passwords](passwords.md)) | Hold-to-confirm |

A plugin whose manifest lists a capability of the Sensitive grade, as required or
optional, runs in a plugin host process of its own and never shares one with another
plugin ([process-model](process-model.md), section 1.1). The grade decides it, not the
capability's name, so a capability graded sensitive later gets the same treatment.

Never available, by any grant: cookies, the HTTP cache, passwords and keys in plain
text, the vault, other plugins' storage and grants, the keystroke stream, DevTools
protocol access, process flags and switches, the profile directory and file system
paths, browser `Command`s, script evaluation in pages, private tabs.

Any High, Critical or sensitive reading capability combined with any `net:` capability is shown
as one sentence on the install card: "Tab counter can read the addresses of your tabs
and send them to api.example.org."

## 3. Grant options

Some capabilities carry options chosen at grant time and shown on the sheet:

| Capability | Option | Default | Meaning |
|---|---|---|---|
| `automation` | `sites` | the sites the manifest lists | Exact hosts (`example.org`), host suffixes (`*.example.org`) or "all sites"; "all sites" adds a sentence to the sheet |
| `automation` | `ask_each_session` | on | A short card "Let Agent start on example.org?" (Allow, Deny) when the plugin starts a session; the user can turn it off on the plugins page |
| `automation` | `files` | `ask` | File chooser policy: `ask` (the browser's own chooser each time), `never` ([automation](automation.md), section 6) |
| `automation` | `downloads` | `ask` | `ask` each download, `allow` to the download folder, `never` |
| `credentials.fill` | `ask_each_use` | on | Every fill asks; per login and site the user may later choose "don't ask again for this plugin" (another hold-to-confirm) |

## 4. Sensitive capabilities and hold-to-confirm

### 4.1 When

The sheet appears after the install card for each sensitive capability the plugin
requires (one sheet per capability), and when a plugin asks for an optional sensitive
capability during a gesture. Declining a required one cancels the installation;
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
   passwords."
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
profile cannot grant a sensitive capability without unlocking the keyring.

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
- unit: `host_for` places every manifest that lists a sensitive capability, required or
  optional, in a dedicated host (iterating over the catalog's sensitive grade) and every
  other manifest in the shared host;
- unit: policy refused when not root-owned or writable by others; every key applied;
- e2e: install with a sensitive capability shows the sheet; confirming by DevTools
  input on the UI page within the arming time fails, after it succeeds; an automation
  session cannot press the sheet's control; revocation ends an active session.
