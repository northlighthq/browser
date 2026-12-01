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
and marketplace keys, memory and CPU.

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
7. Out of scope, as for the whole browser: root or admin malware, and physical access
   to an unlocked machine.

## 3. Threats per capability

| Capability | Abuse | Mitigations | Residual |
|---|---|---|---|
| (own resources) | Spam the interface with widgets, modals, notices | Placement limits, modals only after gestures, notice rate, attribution frames | Annoyance until uninstalled |
| `browser.events`, `notify` | Fingerprint usage patterns; phishing notices | Low-value data; notices attributed, rate-limited, plain text | |
| `tabs.read`, `workspaces.read` | Profile the user's activity (counts, timing) | No addresses or titles at this grade | Activity timing is visible to it |
| `tabs.write`, `workspaces.write` | Open tabs to malicious sites, close work | `http`/`https` only, rate limits, never private tabs, audit counts | It can open a phishing page in a tab |
| `net:<host>`, `net:user` | Exfiltrate whatever else it can read; fetch tracking data | Exact hosts on the install card or confirmed per host; read-plus-network sentence; no cookies; public addresses only | Anything it may read can be sent to its hosts |
| `omnibox.keyword` | Capture typed text | Only text after its keyword in keyword mode, which shows its name | What the user types to it |
| `tabs.origins`, `tabs.urls`, `history.read`, `downloads.read`, `shield.read` | Browsing history theft | High grade, emphasised on the card, event switches off by default, read counts and threshold notice | With network grants, full theft of what it may read: by design, disclosed |
| `page.read` | Read page content | Only after a gesture on that tab, once | The page the user invoked it on |
| `clipboard.read`, `clipboard.write` | Read secrets copied by the user; replace clipboard contents | Only during a click on its own control, read by the UI page | The clipboard at that click |
| `automation` | Act as the user on sites: purchases, messages, data theft; be steered by page text | Hold-to-confirm, site scope, agent tabs only, session prompt by default, indicator with Stop, takeover, no protocol access, password and payment values hidden, obscured-click check, audit, rate limits | Within its scope it can do what the user can; prompt injection within scope is not preventable by the browser (user's responsibility after hold-to-confirm, product decision) |
| `credentials.fill` | Sign the user in where it should not; learn passwords | Handles only, exact origin, card on every use by default, sealed handle table | One origin probe per allowed step; fills the user allowed |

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
| A plugin with a sensitive capability shares a process with another plugin | `host_for` places it from the manifest's grades; a dedicated host is never reused and refuses a second `load` | unit: `host_for` over the catalog, load sequences in any order; integration: ordinary and sensitive fixture plugins run in separate host processes; a dedicated host exits on a second `load` |
| Plugin reads browsing data without consent | Grades, install card, redaction, default-off High events | unit: `redact` over every kind and grade |
| Plugin exfiltrates what it reads | Network only through the browser, granted hosts, public addresses | integration: ungranted host, redirect and rebinding refused |
| Plugin loads remote code | Modules only from the verified package; no network in the host; no `eval` (WASM) | integration: a module cannot be replaced at run time; update requires signature |
| Plugin spoofs browser interface | Declarative components, attribution frames, reserved icons and placements, address-bar icons hidden while editing and on warnings, the indicator is not a placement | unit: reserved icons refused; e2e: frames present |
| Plugin phishes credentials in its components | No password inputs; "typed text goes to <plugin>" note | unit: schema refuses password fields |
| Plugin acts as a keylogger | Only its hotkeys and keyword-mode text; no key stream | unit: keymap delivers to the binding's owner only; e2e: no delivery without the keyword |
| Plugin denies service | Fuel, memory limits, cgroup limits, inbox and queue bounds, rate limits, idle unloading, three-strike disable | integration: fuel exhaustion and memory limit reported; e2e: a looping plugin does not stall the UI |
| Website spams install links | Gesture, frame, concurrency, rate and block rules; dialog before download | e2e: install link rules |
| Website or network tampers with a package | Publisher signature, digests, pinned keys | unit: signature tests |
| Malicious marketplace or registry CI | Publisher signatures still required, pinned keys win, serial and expiry, "not reviewed" notice for third-party marketplaces | unit: index tests |
| Stolen publisher key pushes a malicious update | Updates off by default; new permissions need consent; marketplace revocation | unit: update decisions |
| Same-user malware installs or grants plugins | Install records verified at load; seal under a keyring detected at unlock; sensitive grants only when sealed | e2e: package changed on disk disabled; unsealed sensitive grant ignored |
| Plugin weakens Chromium protections | No capability touches switches, sandbox, site isolation or DevTools; `guard` unchanged | review; `guard` tests |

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
  browser says so.
