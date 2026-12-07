# Plugins: open questions

Status: replaces section 22 of the earlier single-file design. The numbering of the
earlier questions is kept in section 1.

## 1. Earlier questions and their state

| # | Question | State |
|---|---|---|
| 1 | Distribution: store or curated list, who runs it, who reviews? | **Settled**: marketplaces are static signed indexes anyone can run; the official registry is a repository fed by pull requests, checked by CI and approved by a maintainer, with manual review and both maintainers for sensitive plugins ([marketplaces](marketplaces.md)) |
| 2 | Signing authority: author keys only, or also a project key? | **Settled**: publisher keys sign packages and are pinned on first install; marketplace keys sign indexes; there is no project key for packages ([packages](packages.md), section 3). A marketplace's key signs its index on a maintainer's machine (section 2, question 3) |
| 3 | Do third-party code plugins ship before `vault` exists? | **Superseded**: the vault is wired into the browser. Plugin logic on the real profile waits for the gates in the implementation plan; sensitive grants and sealed stores need a keyring |
| 4 | Licence of the SDK and the manifest format | **Settled**: the SDK, `ipc`, `package` and the protocol and manifest specification are MIT or Apache-2.0 (section 2, question 1) |
| 5 | Clipboard or primary selection for the middle-click gesture | **Answered** earlier: the clipboard |
| 6 | Should first-party features run isolated to exercise the plugin path? | **Superseded**: plugin logic is WASM in sandboxed hosts. The SDK's example widgets exercise the path in tests; whether any built-in feature should ship as a plugin is open (section 2, question 14) |
| 7 | Page overlays: allowed, and with which limits? | **Settled in principle**: one floating widget at a time, off by default, square corners, never over the browser's chrome ([widgets](widgets.md), section 3.6); ships only if the latency spike (S5) is a go |
| 8 | Product name and plugin namespace | **Open** (section 2, question 2) |
| 9 | Should admin policy configure the reserved hotkey set? | **Proposed answer**: yes, policy may add chords (`reserved_chords`), never remove the built-in ones. Needs confirmation |
| 10 | Should the window gain a top bar plugins can contribute to? | **Settled**: the top bar is the window's title bar (ADR 0015); plugins contribute through the `titlebar.*` placements |

## 2. Questions for the maintainers

Each names the work package that needs the answer. Settled questions say so and keep
their number, since other documents cite them by number.

1. **Licences** of `ipc` and `package` (the SDK depends on them) and of the protocol and
   manifest specification. **Settled**: MIT or Apache-2.0 at the user's choice, like the
   SDK ([process-model](process-model.md), section 8.1). This does not decide the
   licence of the rest of the browser. Needed by P1, X1.
2. **Product name**: **Decided (2026-12-07)**: Nyzuri Browser (ADR 0072). The URL
   scheme is `nyzuri://`; the package extension (`.nlplugin`) and the ABI's `nl_` prefix
   (fixed per `api` version) keep the earlier working name, since packages and plugins
   already carry them. All but the ABI prefix live in `package::names`.
3. **Registry key custody**: a GitHub Actions secret in a protected environment,
   offline signing by a maintainer, or a hardware key? **Settled** (ADR 0039): offline
   signing by a maintainer with a `marketmaker` key file; the signed index is committed
   ([marketplaces](marketplaces.md), section 5). Who holds the official marketplace's
   key, and its review process, are open until it is published.
4. **A separate host for sensitive plugins**: should plugins holding `automation` or
   `credentials.fill` get a plugin host process of their own, so that an escape from
   another plugin's instance cannot use their grants? Costs one more process while such
   a plugin is loaded. **Settled**: yes. Every plugin whose manifest lists a capability
   of the Sensitive grade runs in a dedicated host, one per such plugin, never shared
   with another plugin; the others share one host ([process-model](process-model.md),
   section 1.1). Placement follows the manifest, optional capabilities included, so a
   grant given later never finds the plugin in the shared host. Needed by H3.
5. **Revocations without opening a marketplace**: users who never open a marketplace
   and have no automatic updates never see revocations. Should the browser fetch the
   official index (cookieless, once a day) only to apply revocations? That contradicts
   "fetch only when opened". Needed by D4.
6. **Audit log persistence**: keep the automation and credential audit log only for the
   session (proposed), or seal it under the plugins keyring across restarts? It contains
   origins and element names. Needed by A3.
7. **Keyring unlock for sensitive grants**: sensitive grants are honoured only when
   sealed, so an agent needs a keyring unlocked each session. Acceptable friction, or
   should automation (not credentials) be exempt? Needed by D7, A1.
8. **`ask_each_session` default**: on (proposed) or off for automation? The product
   decision puts responsibility on the user after hold-to-confirm. Needed by A1.
9. **Plain `local` storage**: allowed only for plugins that receive no browsing data in
   any form, checked from the manifest (no High or higher capability, no address-bar
   keyword, no gesture-scoped context fields; proposed), or should every persistent store
   be sealed? The rule's value is that such plugins hold only what the user typed into
   their own controls and what they fetched from their own hosts. Needed by D7.
10. **Local model servers**: agents talking to a model server on loopback (Ollama and
    similar) are refused on the real profile by the network rules. Allow `net:localhost`
    as a sensitive grant? Needed by A4. `net:lan` (ADR 0034) covers private,
    unique-local and link-local addresses, not loopback, so it does not answer this.
11. **Files for agents**: may an agent read files it downloaded, or upload files it
    generated? Both are refused now. Needed by A2. ADR 0034's `files.read` and
    `files.write` give a route (the download folder as a granted folder), still
    separate from the automation grant's `files` option.
12. **Live new tab widgets**: the new tab page runs no script, so widgets there are
    snapshots. Accept, or give the page a way to update (script, or another view)?
    Needed by U5.
13. **WebSockets** for plugins (agents with streaming providers use server-sent events,
    which `net_fetch` streams already). Needed by U6. **Partly settled**: allowed to
    granted `net:lan` hosts (ADR 0034); still open for `net:<host>`.
14. **Built-in features as plugins**: should any built-in feature ship as a WASM plugin
    to keep the path exercised in daily use? Needed by X1.
15. **Other platforms**: the plugin host's sandbox is Linux-only; Windows needs its own
    design (job objects, restricted tokens, AppContainer). Until then plugin logic is
    unavailable there. Needed before a Windows release with plugins. The same holds for
    every system capability of ADR 0034 and for the helpers, which answer "not
    supported on {os}".
16. **API stability**: how many browser releases keep an old `api` version working?
    Needed before the first third-party plugin.
17. **Reproducible builds for every registry entry**, or only for sensitive ones
    (proposed)? Needed by D5.
18. **Dynamic context-menu entries** created at run time (Chrome's `contextMenus.create`),
    or declarative entries only (proposed)? Needed by U1.
19. **Plugin interface strings in several languages** (manifest and component text).
    Needed before the first non-English plugin in the registry.
20. **Network stack for plugin traffic**: `ureq` on worker threads (proposed, keeps the UI
    thread free) or CEF's `URLRequest` for proxy and TLS parity with pages? Needed by U6.
21. **Running extension JavaScript in WASM** (an embedded engine per instance) as a
    porting aid. Needed by X3 if wanted. Measured for widget logic
    (`results/plugin-runtime-s1-2026-12-02/`): QuickJS-ng compiled to WebAssembly
    under wasmi costs 552 KiB per instance and 24.92 ms to re-render a 200-node tree,
    18 times native QuickJS on computation; ADR 0018's consequences list the options.
22. **OS integration for install links**: registering the scheme in the desktop file and
    passing a link to a running browser (single-instance behaviour is UNVERIFIED).
    Needed by D2.
23. **Key rotation**: updates signed by a new publisher key are accepted when the
    pinned key signed a rotation statement for it ([packages](packages.md), section 3.2).
    This refines "updates must be signed by the same key". **Settled**: accepted as
    designed. Needed by P3.
24. **Plugin web content**: the earlier design's surfaces (a plugin's own web page in a
    view) are dropped. Is there any case that needs them back? Needed only if requested.
25. **Identity towards portals**: the browser's scope is named
    `app-org.chromium.Chromium-<pid>.scope` so that Chromium's own scope attempt fails,
    so portals probably see the browser as `org.chromium.Chromium` and their dialogs
    name Chromium (UNVERIFIED, spike S7). Register a product id through
    `org.freedesktop.host.portal.Registry` (which the portal project expects to
    deprecate), rename the scope (and lose the trick), or accept "Chromium" in system
    dialogs? Needed by Y1, Y3.
    **Decided (2026-12-02)**: system dialogs must name the browser, not Chromium. How to
    get there without losing the scope trick (Chromium's own scope attempt must keep
    failing) is the subject of spike S7: the Registry portal, a renamed scope with
    another way to stop Chromium's move, or both.
26. **Kernel floor for declared programs**: ADR 0034 refuses programs without Landlock
    ABI 9, because older kernels cannot keep the session bus out of the ruleset. Accept
    that floor, or design a mount-namespace alternative for older kernels? Needed by Y5.
    **Decided (2026-12-02)**: accept the floor. On older kernels declared programs are
    unavailable and the browser says why; the isolation is never lowered.
27. **Unlocking a provider plugin's vault**: plugin components have no password field.
    How does a Bitwarden client plugin ask for its master password: a browser-drawn
    field with fixed wording ("<plugin>'s own password"), which could be used to phish
    other passwords, or only through the provider's own unlock elsewhere (an API key in
    settings, a desktop application)? Needed by Y8.
    **Decided (2026-12-02)**: a browser-drawn secret field (`SecretInput`), available
    only to plugins holding `credentials.provide`, with fixed wording naming the plugin
    and its service, so it cannot pass for the browser's or a site's password prompt.
28. **Saving to a provider**: may the save card offer to save a new login to a provider
    plugin, which would send it the password? Proposed: no, the built-in store only, at
    first. Needed by Y8.
    **Decided (2026-12-02)**: yes, as an option on the save card next to the built-in
    store, for providers the user has granted `credentials.provide`.
29. **Fills on pages with content scripts**: the dropdown says that a plugin's script
    runs on the site (ADR 0035). Should fills be refused there by default instead, at
    the cost of breaking password managers and page tools used together? Needed by W3.
    **Decided (2026-12-02)**: fills there need an explicit confirmation that names the
    plugin and says its script can read the filled password. The confirmation offers
    "don't ask again" for that plugin's script on that site, and the settings can turn
    the confirmation off entirely (on by default).
30. **Content scripts in protected containers**: off per container and plugin until the
    user turns them on (proposed), or never? Needed by W3.
    **Decided (2026-12-02)**: as proposed, off per container and plugin until the user
    turns them on.
31. **Response headers in request rules**: CEF's request handler changes request headers
    before the load; changing response headers needs another path (UNVERIFIED). Are
    response header rules wanted at all? Needed by W2.
32. **Compute**: local inference and media processing need native speed. A `compute`
    helper with a fixed set of operations (no plugin code in it), GPU access from a
    sandboxed helper (UNVERIFIED), or nothing until a plugin asks? Needed only if
    requested.
    **Decided (2026-12-02)**: nothing until a plugin asks for it.
33. **Audit persistence for system access**: question 6, extended to programs, D-Bus,
    capture, input and content-script counts. Needed by Y0.
34. **Schema language for services**: the closed subset of ADR 0036, or a standard
    (a JSON Schema dialect, WIT) that SDKs in other languages already parse? Needed by
    V1.
35. **Several providers of one interface**: the user picks one per caller (proposed), or
    one per interface for all callers? Needed by V1.
36. **Credential Exchange for the vault**: import and export of saved passwords through
    the FIDO Alliance's Credential Exchange Format (1.0 Proposed Standard) now, and
    the protocol (CXP, a Working Draft) later? Not a plugin capability; needs its own
    decision record.
    **Decided (2026-12-02)**: later, as its own decision record, once CXP is past
    Working Draft.
