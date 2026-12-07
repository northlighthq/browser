# Plugins: threat model

Status: proposed. `docs/security/threat-model.md` does not exist yet; when it is
written, it should include this document. None of the tests named here exist yet; they
are the tests the implementation plan adds, and each verified claim then goes into
`docs/security/claims.md` with its test.

## 1. Assets

Browsing data (addresses, titles, history, downloads, page content), saved passwords,
cookies and site storage, vault keys, the privileged UI bridge, the user's trust in the
browser's interface (lock, prompts, cards, the agent indicator), the user's accounts on
sites an agent may act on, plugin data (stores, API keys in plugin settings), publisher
and marketplace keys, memory and CPU. With ADRs 0034 to 0036 also: the user's files,
devices on the local network, attached devices, the desktop session (input, screen,
D-Bus services), secrets of third-party password managers that provider plugins hold,
and the data that flows between plugins through services.

## 2. Adversaries

1. A malicious plugin author, or a legitimate plugin turned malicious by an update or a
   stolen publisher key.
2. A website: attacking a plugin through data it shows or fetches, abusing install links,
   or injecting instructions into an agent's context (prompt injection).
3. A compromised plugin instance: a plugin whose logic was subverted by hostile data.
4. A compromised plugin host process: a WASM runtime escape, by any plugin loaded in
   that host.
5. A malicious or compromised marketplace, including the official registry's CI.
6. Same-user malware (infostealer) using the plugin system for persistence, data access
   or exfiltration.
7. A local program, D-Bus service or device that a plugin reaches through a grant, and
   a device on the local network: each may be hostile or vulnerable, and may answer a
   plugin with hostile data.
8. Out of scope, as for the whole browser: root or admin malware, and physical access
   to an unlocked machine.

## 3. Threats per capability

| Capability | Abuse | Mitigations | Residual |
|---|---|---|---|
| (own resources) | Spam the interface with widgets, modals, notices | Placement limits, modals only after gestures, notice rate, attribution frames | Annoyance until uninstalled |
| `browser.events`, `notify` | Fingerprint usage patterns; phishing notices | Low-value data; notices attributed, rate-limited, plain text | |
| `tabs.read`, `workspaces.read` | Profile the user's activity (counts, timing) | No addresses or titles at this grade | Activity timing is visible to it |
| `tabs.write`, `workspaces.write` | Open tabs to malicious sites, close work | `http`/`https` only, rate limits, private tabs only with `tabs.private`, never opens one, audit counts | It can open a phishing page in a tab |
| `tabs.private` | Learn and keep what the user does in private tabs; change private pages | Critical, hold-to-confirm whether required or optional, off until granted, revocable in its settings (events stop at once, scripts and rules from the next document and request); the sheet says what it learns can outlast the private session; no pause from a private tab's card, which would record the site ([ADR 0062](../adr/0062-private-tabs-and-plugins.md)); protected containers stay hidden without `containers.protected` ([ADR 0065](../adr/0065-protected-containers-and-plugins.md)) | Within its other grants, what the user does in private tabs, kept or sent after they close |
| `containers.protected` | Learn and keep what the user does in the protected containers allowed for it; change their pages | Critical, hold-to-confirm whether required or optional, off until granted, revocable in its settings; the grant opens no container: the user turns each on in the container's settings or the plugin's, and turning one off, revoking or deleting the container hides it at once (queued events dropped, scripts and rules from the next document and request); never the address-bar keyword or `tab_open` there; no pause from the card, which would record the site ([ADR 0065](../adr/0065-protected-containers-and-plugins.md)) | Within its other grants, what the user does in the allowed containers, kept or sent after they lock |
| `net:<host>`, `net:user` | Exfiltrate whatever else it can read; fetch tracking data | Exact hosts on the install card or confirmed per host; read-plus-network sentence; no cookies; public addresses only | Anything it may read can be sent to its hosts |
| `omnibox.keyword` | Capture typed text | Only text after its keyword or prefix in keyword or prefix mode, which shows its name; never in private tabs or protected containers | What the user types to it |
| `omnibox.suggest` | Capture everything typed in the address bar, searches, typed addresses and pasted secrets included; take over navigation through its rows | Critical, hold-to-confirm whether required or optional, naming the hosts it may send to; its plugin in a host of its own; never in private tabs or protected containers whatever else it holds; only typed or pasted input, never the address shown on focus nor input that starts with it, never input with credentials, never in a keyword or prefix mode or after a search engine keyword; its rows never take the browser's first row and Enter never chooses them; late rows only at the end of the list ([ADR 0075](../adr/0075-live-address-bar-suggestions-from-plugins.md)) | Every search and typed address of its user, and a secret pasted there by mistake, kept or sent to its hosts: by design, disclosed on the sheet. The browser cannot tell an edit of the shown address from typing: an edit other than adding text after it (characters removed or changed) is sent, so a plugin can learn the current page's address that way (UNVERIFIED how often users edit it) |
| `tabs.origins`, `tabs.urls`, `history.read`, `downloads.read`, `shield.read` | Browsing history theft | High grade, emphasised on the card, event switches off by default, read counts and threshold notice | With network grants, full theft of what it may read: by design, disclosed |
| `page.read` | Read page content | Only after a gesture on that tab, once | The page the user invoked it on |
| `clipboard.read`, `clipboard.write` | Read secrets copied by the user; replace clipboard contents | Only during a click on its own control, read by the UI page | The clipboard at that click |
| `automation` | Act as the user on sites: purchases, messages, data theft; be steered by page text | Hold-to-confirm, site scope, agent tabs only, session prompt by default, indicator with Stop, takeover, no protocol access, password and payment values hidden, obscured-click check, audit, rate limits | Within its scope it can do what the user can; prompt injection within scope is not preventable by the browser (user's responsibility after hold-to-confirm, product decision) |
| `credentials.fill` | Sign the user in where it should not; learn passwords | Handles only, exact origin, card on every use by default, sealed handle table | One origin probe per allowed step; fills the user allowed |
| `files.pick`, `files.read`, `files.write` | Read documents and secrets; plant or destroy files (a script in a writable folder, a ransomware-like rewrite) | Per folder; refused folders (home itself, profile, other programs' configuration); `openat2` beneath the grant without links out or mounts; relative paths only; quotas; read counts; Critical grade for writes | Everything in a granted folder, readable and, with `files.write`, replaceable |
| `program:<id>` | Run a program as the user to escape the sandbox; abuse a vulnerable program with crafted arguments | Declared binary owned by root, typed argument shapes without leading `-`, Landlock ruleset from the declaration, `RESOLVE_UNIX` keeping the session bus out, no inherited descriptors, fresh environment, limits, hold-to-confirm per program, indicator, audit; refused without Landlock ABI 9 | Whatever the program can do inside its ruleset; bugs in the program; system calls Landlock does not confine |
| `net:lan` | Attack routers, printers and IoT devices without authentication; map the network | One confirmed host or device per grant; discovery only through the browser's chooser; certificate pinned; High grade | The granted device's whole interface |
| `device.*` | Reprogram a device (firmware), act as a keyboard, read a security key | Per device in a browser chooser; keyboards, mice, FIDO and HID over GATT refused; one helper per device with per-class `ioctl` lists; HID and serial Critical | A granted device that accepts firmware updates can be reflashed |
| `desktop.*`, `system.*` | Persistence (autostart), phishing notifications, global keylogging through shortcuts, fingerprinting | Autostart starts the browser only; notifications attributed and rate-limited; shortcuts are single chords the portal confirms; network state without names or addresses | Annoyance; a shortcut fires for the plugin while the browser is in the background |
| `capture.*`, `input.emulate`, `input.capture` | Record the screen or the room; drive other applications; capture keystrokes | Critical or Sensitive, the browser's card before the system's dialog, indicator for the whole use, Stop, restore tokens per plugin | During a granted use, everything on screen or every input crossing the barrier |
| `dbus:<id>` | Reach privileged services through the session or system bus | Exact declared methods with signatures; refused destinations (systemd, portals, secrets, polkit, logind, BlueZ, keyrings, the browser's names); helper per plugin and bus | What the declared methods do |
| `credentials.provide` | Learn which sites the user visits; offer a wrong login | Origin given only when the user opens the dropdown there; entries for other origins dropped; the browser fills; secret not stored | The origins where the user opened the dropdown; a malicious provider can offer bad entries |
| `page.styles`, `page.rules`, `page.redirect` | Hide or restyle page content to mislead; break sites; leak visits through redirects | Validated rules without resource loads or `content`; no substitution into redirect targets; cross-host redirects High; protective response headers never changed; never on the browser's pages | A plugin can hide parts of the sites it lists |
| `page.scripts` | Read and change everything on its sites, filled passwords included; act as the user there with the site's cookies; send data out through the page | Site list, never all sites by default, hold-to-confirm for all sites, isolated world, name-scoped binding, per-tab indicator, pause, audit counts, dedicated host, note in the login dropdown | Within its sites, everything the site shows or the user types, and requests the page could make |
| Services (ADR 0036) | Pass data or actions between plugins around the install card (a reader paired with a sender) | Labels and effects per interface, link consent with the read-plus-network sentence, hold-to-confirm for sensitive effects, caller identity, schemas both ways, per-link limits | Two plugins of one author still share what the user consented to |

## 4. Shared and dedicated hosts

Plugins without a sensitive capability run in one shared host process; each plugin
whose manifest lists a sensitive capability runs in a dedicated host process of its own
([process-model](process-model.md), section 1.1). Inside the shared host, isolation
between plugins rests on wasmi's memory safety and the host's message handling; between
hosts, it rests on separate processes, each in the same sandbox.

- **What an escape in the shared host gives**: a plugin that escapes its instance can
  read the memory of every instance loaded in the shared host (their stores' cached
  values, API keys) and send requests with any of their instance ids, so it holds the
  union of those plugins' grants. That union never contains a sensitive capability:
  no agent session, no element reference in an agent tab and no login handle is ever
  in the shared host. It can contain High and Critical reading capabilities and the
  `net:` hosts of the plugins loaded with it.
- **What an escape in a dedicated host gives**: that plugin's own memory and grants,
  which it already had.
- **What neither gives**: the browser process, the UI page, pages, cookies, passwords
  and the vault are outside every host; the sandbox (no network, no files, seccomp)
  confines each process; hosts have no channel between them; a message naming an
  instance of another host kills the sending host ([ipc](ipc.md), section 6);
  sensitive capabilities still pass through browser-drawn cards, the agent indicator
  and sealed grants; every request is still checked against the grants of the instance
  id it names.
- **Plugins with content scripts** run in dedicated hosts too (ADR 0035): their logic
  receives messages written by pages on every listed site, so they are the most
  exposed to hostile input.
- **Helpers** (ADR 0034) are not plugin hosts: the `bus`, `device` and `runner` helpers
  run no plugin code, hold one resource each and reach the browser only over their own
  socket. A compromised plugin reaches a helper only through requests the browser
  checked; a compromised helper holds its one resource (a bus connection, a device, a
  program's rights), not the browser.
- **Reducing it**: an interpreter without executable memory, an audited runtime, fuzzed
  message decoding on both sides, killing a host on any protocol violation, instances
  unloaded when idle (fewer co-resident plugins), and dedicated hosts for plugins with
  sensitive capabilities, decided from the manifest so that no grant given later finds
  the plugin in the shared host.

## 5. Cross-cutting threats

| Threat | Mitigation | Planned test |
|---|---|---|
| Plugin issues browser `Command`s or reaches the UI bridge | The host has only the `ipc` socket; `PluginRequest` is separate from `Command`; capability check per request | unit: `required_capability` over every variant; integration: the host has no other descriptor |
| Plugin code escapes the host process | seccomp allowlist, no `PROT_EXEC`, non-dumpable, no-new-privs, namespaces and Landlock where available | integration: each forbidden system call kills the host; the host cannot open a file or socket |
| Host forges messages for plugins it does not run | Instance ids assigned by the browser, unique across hosts; protocol violations kill the host | unit: unknown instance and another host's instance kill the sending host |
| A plugin with a sensitive capability shares a process with another plugin | `host_for` places it from the manifest's grades and the catalog's running-alone mark (`page.scripts`); a dedicated host is never reused and refuses a second `load` | unit: `host_for` over the catalog, load sequences in any order; integration: ordinary and sensitive fixture plugins run in separate host processes; a dedicated host exits on a second `load` |
| Plugin reads browsing data without consent | Grades, install card, redaction, default-off High events | unit: `redact` over every kind and grade |
| Plugin exfiltrates what it reads | Network only through the browser, granted hosts, public addresses | integration: ungranted host, redirect and rebinding refused |
| Plugin loads remote code | Modules only from the verified package; no network in the host; no `eval` (WASM) | integration: a module cannot be replaced at run time; update requires signature |
| Plugin spoofs browser interface | Declarative components, attribution frames, reserved icons and placements, address-bar icons hidden while editing and on warnings, the indicator is not a placement | unit: reserved icons refused; e2e: frames present |
| A hostile image in a plugin's package attacks the UI page | Address-bar row icons only from the verified package or unpacked directory, never from a message; at most 32 KiB each and 32 per package before anything is decoded, at most 64 px a side by the PNG header; the rows' mark (the manifest's icon) at most 256 KiB as the package rules allow and 256 px a side by its header; both decoded and re-encoded by CEF in the browser process; the UI page gets only the re-encoded `data:` URL ([ADR 0075](../adr/0075-live-address-bar-suggestions-from-plugins.md)) | unit: `row_icons::tests`, `install::tests::only_a_plugin_with_address_bar_rows_takes_its_row_icons`, `unpacked::tests::an_address_bar_plugin_takes_its_small_pngs_and_its_icon_as_row_icons_and_no_link`, `plugin_omnibox::tests::hostile_icons_are_refused_before_decoding`; e2e: the live check sees a re-encoded icon and the re-encoded mark |
| Plugin phishes credentials in its components | No password inputs; "typed text goes to <plugin>" note | unit: schema refuses password fields |
| Plugin acts as a keylogger | Only its hotkeys and keyword-mode text; no key stream | unit: keymap delivers to the binding's owner only; e2e: no delivery without the keyword |
| Plugin denies service | Fuel, memory limits, cgroup limits, inbox and queue bounds, rate limits, idle unloading, three-strike disable | integration: fuel exhaustion and memory limit reported; e2e: a looping plugin does not stall the UI |
| Website spams install links | Gesture, frame, concurrency, rate and block rules; dialog before download | e2e: install link rules |
| Website or network tampers with a package | Publisher signature, digests, pinned keys | unit: signature tests |
| Malicious marketplace or registry CI | Publisher signatures still required, pinned keys win, serial and expiry, "not reviewed" notice for third-party marketplaces | unit: index tests |
| Stolen publisher key pushes a malicious update | Updates off by default; new permissions need consent; marketplace revocation | unit: update decisions |
| Same-user malware installs or grants plugins | Install records verified at load; seal under a keyring detected at unlock; sensitive grants only when sealed | e2e: package changed on disk disabled; unsealed sensitive grant ignored |
| Plugin weakens Chromium protections | No capability touches switches, sandbox, site isolation or DevTools; `guard` unchanged | review; `guard` tests |
| A plugin gets a descriptor or socket into its host | No descriptor travels to a host; files and devices reach it as bytes; the host's filter refuses `recvmsg` and `sendmsg` | integration: a host cannot receive a descriptor; file and device requests answer with bytes only |
| A grant for one resource is used for another | Every request names the resource; the broker checks the grant's resource, not only the capability | unit: over every system capability in the catalog |
| A grant of one plugin serves another (directly or through a service) | Grants keyed by plugin id and publisher key; services check labels and consent per link | unit: link evaluation over grant changes |
| A portal's remembered consent for the browser serves another plugin | The browser's card first; restore tokens and sessions kept per plugin | e2e: a second plugin asking for the same portal resource sees the browser's card |
| A declared program reaches the session bus or the browser | Landlock `RESOLVE_UNIX`, abstract-socket and signal scopes, ptrace confined to the domain, fresh environment | integration (Y5) |
| The page's main world calls a plugin's binding or reaches its world | Binding exposed by `executionContextName` to the plugin's world only; context ids mapped to frames by the browser | e2e (W3) |
| Request rules leak browsing data | No substitution into targets; plugin sees match counts only | unit (W2) |
| Content scripts weaken scam prevention (ADR 0033) | Clipboard wrapping installed in each plugin world; dialogs counted per page; warning pages never modified | e2e (W3) |

## 6. Residual risks

- A plugin granted a reading capability and a network host can send everything it reads
  there; the install card says so; the browser cannot tell use from abuse.
- An agent within its scope can be steered by page content.
- A WASM runtime escape in the shared host gives the union of the grants of the
  plugins loaded there, which never include a sensitive capability (section 4).
- Without a vault keyring, outside changes to installed plugins are not detected; with
  one, they are detected at the next unlock, not before.
- Same-user malware can synthesise input and hold to confirm, or modify the browser
  binary; out of scope.
- Isolation layers that depend on the kernel (namespaces, Landlock) may be missing; the
  browser says so. Declared programs are refused without Landlock ABI 9.
- A declared program, a D-Bus service or a device runs or acts with the user's rights
  within its grant; its own bugs are outside what the browser controls.
- A content script can read what its sites show, filled passwords included, and can
  make the page send it anywhere; the protection is scope, consent and visibility.
- The system's own consent dialogs name the browser (probably as Chromium), not the
  plugin; the browser's card is the only one that names it.
