# Privacy: background requests, privacy signals and tracking protection

This document records what the browser sends without the user asking, what CEF 158
lets us change, and the proposed defaults and settings. The decision itself is
`docs/adr/NNNN-privacy-defaults.md`. The pure logic is in `crates/app/src/privacy.rs`;
nothing calls it yet. Measurements are in `results/privacy-netlog-2026-12-01/`.

Status: design. Everything marked "proposed" is not implemented.

## 1. What the browser sends on its own today

Measured with `tools/privacy/netaudit.mjs` on a throwaway profile under Xvfb, with CEF
158.0.6 (Chromium 158.0.8127.89), debug build. The run waits 120 s idle, opens
`https://example.org/` in the tab, then waits 300 s idle. Chromium's NetLog records
every request of Chromium's network stack with its traffic annotation, the id Chromium
gives each kind of request. A separate run under `strace` lists the host names the
browser resolves and the connections it opens, including those outside Chromium's
network stack. Details, the raw counts and the protocol are in the run's README.

| Host | What it is (annotation) | When | Control in CEF 158 | Checked |
|---|---|---|---|---|
| `update.googleapis.com` (POST, https) | Component updater: asks for about twenty components (`update_client`) | At start, then repeatedly from 60 s to about 3 minutes while it installs them | `--disable-component-update` | Stops it |
| `edgedl.me.gvt1.com` (GET, plain **http**) | Component downloads: CRLSet, PKI metadata (CT log list), Widevine, Safe Browsing helpers, optimization guide models, on-device search suggestion model, Privacy Sandbox attestations, hyphenation, password strength data and others (`update_client`) | After each update check | Same switch | Stops it |
| `clients2.google.com` (GET, plain **http**) | Network time query (`network_time_component`) | At start | Feature `NetworkTimeServiceQuerying` | Stops it |
| `redirector.gvt1.com`, then a Google cache node `rr*---sn-*.gvt1.com` | Spell checking dictionary `en-us-10-2.bdic` (`spellcheck_hunspell_dictionary`); the redirect carries the client's IP address in its query | At start | Pref `browser.enable_spellchecking` | Stops it |
| `www.google.com/async/folae` | "AI mode" eligibility check (`aim_eligibility_fetch`) | At start | Feature `AimEnabled` | Stops it |
| `www.google.com` (connections only) | Preconnections to the default search engine (Google, Chromium's default; our address bar does not use it) | At start, after each navigation, at close | Pref `net.network_prediction_options` = 2 | Stops it |
| `safebrowsing.googleapis.com` | Safe Browsing list update (`safe_browsing_v4_update`); Google answers **HTTP 400**; the request carries the placeholder key `dummytoken` (response body not captured) | Minutes after start (298 s in `baseline`) | Pref `safebrowsing.enabled`; `--disable-background-networking` | Both together stop it over 7 minutes; the pref alone stopped it over 4 minutes, shorter than the latest update seen (UNVERIFIED alone) |
| `easylist.to` | Our own filter-list download (ADR 0011), outside Chromium's network stack: invisible in the NetLog, seen in `strace` | First start, then daily | Settings, Privacy, filter lists | Ours |

Not observed in these runs, with their control (from Chromium's source at the 158 tag;
see section 3): variations seed (off in unbranded builds unless
`--variations-server-url` is given), domain reliability beacons
(`--disable-domain-reliability`; also need metrics consent), translate
(`translate.enabled`), autofill field type queries (feature
`AutofillServerCommunication`), optimization guide hints (feature `OptimizationHints`),
Cast/DIAL discovery (feature `MediaRouter`), GCM (no push: the permission handler denies
it), DNS-over-HTTPS probes (no DoH events in the NetLog), captive portal checks, and the
"Gemini in Chrome" component extension (already stopped by
`--disable-component-extensions-with-background-pages`, `tuning.rs`). They depend on
page content or features the audit page does not use, so "not observed" is not "never
sent"; the phase 2 test pages cover the ones a page can trigger.

Connections to `2001:4860:4860::8888` port 443 in `strace` carry no data: Chromium's
IPv6 reachability check connects a UDP socket to Google's DNS address to choose a route
and closes it without sending (no `sendto` on it, never in the socket table).

With every control above applied, the NetLog showed no request but the page's own,
idle before and after the page (`defaults`, 7 minutes), and `strace` showed no name
resolved but the page's and `easylist.to` for our filter lists (`defaultsStrace`,
3 minutes).

### Other findings

- **Chromium keeps its own history on disk.** `Default/History` recorded every visited
  address in the default session (`baseline` run: example.org and the new-tab page),
  against ADR 0003 ("browsing data in memory only"). `history.saving_disabled` = true
  stops it (`defaults` run: no rows). `Favicons`, `Top Sites`, `Network Persistent
  State` (servers and their protocols) and `TransportSecurity` (HSTS hosts) are also
  written; they need their own review.
- **`RequestContext::set_preference` from the cef crate fails with an empty error
  buffer.** The cef crate (158.0.0) turns an empty `CefString` passed as the `error`
  out-parameter, and `None`, into a null pointer; CEF's C API rejects a null `error`
  and returns 0 without setting anything. Passing a non-empty `CefString` as the error
  buffer works: every preference in `privacy::context_preferences` was set and read
  back on the global context and on a private context, and the probe saw their effect
  (third-party cookie blocked, no WebRTC candidates, no history rows). This was
  checked once with a temporary change that is not in the repository; phase 2 makes it
  a test. It is the likely reason ADR 0014's `autofill.profile_enabled` change "failed
  without an error" (not retried yet). The error text never comes back through the
  crate either.
- **Seeded preferences equal set preferences.** The audit and the probe set
  preferences by writing `Default/Preferences` before the first start, which needs no
  code. Through `set_preference`, the temporary check confirmed the effect of the
  third-party cookie, WebRTC and history preferences; GPC and DNT set that way are
  UNVERIFIED (read back correctly, effect not probed).
- **Preferences reach Alloy-style views.** GPC, DNT and the WebRTC policy travel in
  Chromium's renderer preferences; all three took effect in tabs (GPC and WebRTC in
  the stored `defaults` probe; `DNT: 1` on every request in an earlier probe that is
  not stored).
- **Safe Browsing gives no protection in this build**: its update was refused (HTTP
  400). The request carries the placeholder API key `dummytoken`, the likely cause
  (inferred; the response body was not captured). It only tells Google that the
  browser runs.
- **Certificate Transparency is not enforced**: `CertificateTransparencyAskBeforeEnabling`
  is on only in Google-branded builds (`chrome/browser/browser_features.cc`), so the PKI
  metadata component (the CT log list) buys nothing today.
- **`--log-net-log` is accepted on the real profile.** `guard` does not refuse it, and
  `--net-log-capture-mode=Everything` records cookies and credentials to a file of the
  caller's choice. A program that can start the browser can use it to steal sessions.
  This needs a `guard` change (security-sensitive, both maintainers).

## 2. What CEF 158 lets us control

- **Switches and features** on the browser process command line in
  `App::on_before_command_line_processing` (`app.rs` already merges
  `--disable-features`; `--enable-features` needs the same merge). Read at start only:
  changing one needs a restart. Unknown feature names are ignored silently, so every
  entry needs a test that observes its effect.
- **Profile preferences** per request context with `set_preference` (with the
  workaround above), on the UI thread, after the context exists. They apply live. The
  default session, each container and each private session are separate contexts, so
  each gets its own values. A private context has no file, so its preferences are set
  every time it is created.
- **Content settings** per context with `RequestContext::set_content_setting`
  (cookies, JavaScript, sensors, and others) for a site or as the default. CEF does not
  set defaults on an incognito context. Persistent contexts write them to
  `Default/Preferences`.
- **Request handling**: `ResourceRequestHandler::on_before_resource_load` (IO thread)
  can change a request's URL, headers and referrer; the shield already uses it.
- **Renderer**: `RenderProcessHandler::on_context_created` can run script in each frame
  before the page (the login and cosmetic scripts do), but not in workers.
- **Not available without patching Chromium**: per-site GPC, canvas/WebGL/audio
  farbling, spoofed hardware values that workers also see, a different default
  referrer policy, removing client hints.

## 3. Research summary

- **Global Privacy Control** is a W3C Working Draft of the Privacy Working Group
  (latest 2026-09-24, https://www.w3.org/TR/gpc/): `Sec-GPC: 1` on all requests,
  `navigator.globalPrivacyControl` on `Navigator` and `WorkerNavigator`. California
  regulations (11 CCR 7025) make businesses honour it as an opt-out of sale or sharing;
  California's AB 566 requires browsers to offer an opt-out signal from 2027-01-01;
  Colorado lists GPC as a universal opt-out mechanism. Brave sends it by default;
  Firefox sends it in private windows by default. Chromium 158 implements it natively:
  `GlobalPrivacyControlApi` plus `UniversalOptOutSettings` make it follow the profile
  preference `universal_optout.enabled`
  (`third_party/blink/common/global_privacy_control/global_privacy_control_util.cc`,
  `chrome/browser/renderer_preferences_util.cc`). `GlobalPrivacyControlForce` ignores
  the preference and is kept for tests. Checked with the probe: header on navigations,
  frames, subresources and worker scripts; property true in the page, a cross-site
  frame and a worker.
- **Do Not Track** was closed by the W3C in 2019; MDN marks it deprecated; Firefox
  removed its setting in version 135. It is one more fingerprinting bit and no law
  refers to it. Chromium's `enable_do_not_track` works in CEF (earlier probe, not
  stored; phase 2 adds the test).
- **Third-party cookies**: Google kept them in Chrome (April 2025).
  `profile.cookie_controls_mode` = 1 blocks them (checked: no cookie stored or sent from
  a cross-site frame or subresource).
- **Privacy Sandbox**: Google retired Topics, Protected Audience, Attribution Reporting
  and others in October 2025, but Chromium 158 still exposes `document.browsingTopics`,
  `attributionSrc` and `HTMLFencedFrameElement`. Disabling `BrowsingTopics`,
  `ConversionMeasurement`, `FencedFrames` (plus `Fledge`, `AdInterestGroupAPI`,
  `PrivacySandboxAdsAPIsOverride`, which Brave also disables) removed all three
  (checked). `privacy_sandbox.first_party_sets_enabled` (Related Website Sets) is on by
  default.
- **WebRTC**: by default host candidates are already mDNS names, not addresses
  (checked). `default_public_interface_only` limits WebRTC to the default route's
  interface (no VPN or second network); `disable_non_proxied_udp` removes UDP without a
  proxy (calls fail). The probe used no STUN server, so public-address exposure was not
  measured. `--force-webrtc-ip-handling-policy` is ignored outside content_shell.
- **User-Agent**: reduced (`Chrome/158.0.0.0`, `X11; Linux x86_64`), no CEF token.
  Client hints list `Chromium` and a GREASE brand, not `Google Chrome`, which tells
  sites this is not Chrome; `getHighEntropyValues` returns the full version.
- **ungoogled-chromium** removes Google hosts at build time and patches in
  fingerprinting noise; its reachable equivalents are the switches, features and
  preferences above. Its default-preference patch (background mode, hyperlink
  auditing, prediction, search suggestions, translate, autofill, third-party cookies)
  maps to preferences one for one.
- **Brave** additionally farbles canvas, WebGL, audio, `hardwareConcurrency`,
  `deviceMemory`, plugins and fonts with a per-site, per-session seed, all by patches,
  and strips tracking parameters on cross-site requests (also when nothing initiated
  the navigation).
- **Tracking parameters**: Brave's list (`brave/adblock-lists`,
  `brave-lists/query-filter.json`), Firefox's (`query-stripping` Remote Settings
  collection, on in ETP Strict only) and AdGuard's URL tracking filter. Neither Brave
  nor Firefox removes `utm_*`; AdGuard removes the common ones by name.

## 4. Proposed defaults

Goal: no connection the user did not cause, at idle or while browsing, except those
listed here with a reason.

Always (no setting):

- Switches `--disable-component-update` (unless the user turns component updates on),
  `--disable-background-networking`, `--disable-domain-reliability`.
- Features disabled: `NetworkTimeServiceQuerying`, `AimEnabled`, `OptimizationHints`,
  `OptimizationGuideModelExecution`, `PredictionModelComponentDelivery`, `MediaRouter`,
  `AutofillServerCommunication`, and the Privacy Sandbox set above.
- Features enabled: `GlobalPrivacyControlApi`, `UniversalOptOutSettings` (the
  preference decides).
- Preferences on every context: `safebrowsing.enabled` false,
  `net.network_prediction_options` 2, `enable_a_ping` false, `translate.enabled` false,
  `spellcheck.use_spelling_service` false, `history.saving_disabled` true, the Privacy
  Sandbox preferences false.

Exceptions, each justified:

1. **Filter lists** (`easylist.to` and the others the user enabled), daily. The user
   sees and controls them in Settings, Privacy; they carry no identifier but the IP
   address and a fixed User-Agent.
2. **Search suggestions**, only when the user turns them on (ADR 0010).
3. **Component updates: proposed off, decision needed.** They are the only source of
   the CRLSet, Chromium's revocation list for a small set of high-value certificates.
   With the updater off from the first start the browser has **no CRLSet at all**: the
   `defaults` and `attributionA` profiles have no `CertificateRevocation` directory,
   the baseline profiles do. Against it: repeated requests to Google with the
   browser's version (a check every few hours after the first burst, UNVERIFIED), plus
   about twenty components we do not use (Widevine, models, Privacy Sandbox
   attestations), downloaded over plain http (signed, so not tampered with, but
   visible). CT enforcement is off in this build, so PKI metadata adds nothing. CEF's
   `CefComponentUpdater` can update one component on demand, but only while the
   updater runs; with `--disable-component-update` no component is registered. Whether
   the updater can be limited to CRLSet without the others is UNVERIFIED.
4. **Safe Browsing: off.** It does not work in this build (HTTP 400). The filter lists
   block known malware and phishing domains only partly; that gap is stated in the UI.
5. **Spell checking: off by default**, because enabling it downloads the dictionary of
   each language from Google (with the client's IP address in the redirect). When the
   user turns it on, the note says so.

Proposed settings defaults: GPC on, DNT off, third-party cookies blocked, WebRTC
"default route only", tracking parameters removed, campaign (`utm_*`) parameters
removed, component updates off, spell checking off.

## 5. Settings (Settings, Privacy)

The existing Privacy page has "Blocking" and "Filter lists". Proposed sections and
copy (label, then note):

**Signals to sites**

- *Ask sites not to sell or share my data* — "Sends Global Privacy Control with every
  request. In California and Colorado sites must treat it as an opt-out." On.
- *Send Do Not Track* — "An older signal that most sites ignore. It makes the browser
  easier to tell apart." Off.

**Cookies and tracking**

- *Block third-party cookies* — "Sites embedded in a page cannot keep or read cookies.
  Sign-in widgets and some embedded players may need an exception." On.
- *Remove tracking parameters from links* — "Removes click identifiers such as fbclid
  and gclid when you follow a link to another site." On.
- *Also remove campaign parameters (utm_)* — "They tell a site where you found a link."
  On; disabled while the previous one is off.

**WebRTC**

- *Addresses calls can use* — choice: "Default route only" (default), "All networks",
  "Only through a proxy (calls without a proxy fail)".

**Connections the browser makes**

- *Download security updates from Google* — "Certificate revocation lists and other
  components. Sends the browser's version to Google every few hours." Off (decision
  needed).
- *Check spelling* — "Downloads a dictionary for each language from Google." Off.
- A read-only line: "Safe Browsing is not available in this browser. Filter lists block
  some malicious sites."

Switch and feature settings (component updates) take effect at the next start; the UI
says so. Preference settings apply at once.

## 6. Per-site overrides

Through the shield card's contribution point (`shield.sections`, ADR 0012): a
"Privacy on this site" section from the browser, with

- *Allow third-party cookies here* — through `set_content_setting(COOKIES, ALLOW)` with
  the site as top-level URL (UNVERIFIED that CEF applies a secondary pattern; phase 2
  test). Content settings of persistent contexts are written to `Default/Preferences`,
  which is a list of sites on disk, against ADR 0003. Options: clear them at every
  start and accept that a crash leaves them until the next start, or keep exceptions in
  memory and offer them for private sessions only. Decision needed.
- *Keep tracking parameters here* — memory only, like "allow ads".
- GPC and DNT: no per-site switch; Chromium has none, and removing the header in the
  request handler would leave `navigator.globalPrivacyControl` true.

## 7. Containers and private sessions

- Every request context gets `privacy::context_preferences` when it is created, through
  `set_preference` with the error-buffer workaround, and again when a setting changes.
- Containers follow the global settings. Per-container overrides are not proposed.
- Private sessions always send GPC and block third-party cookies, whatever the
  settings; they exist to share less. Content-setting defaults cannot be set on them
  (CEF refuses for incognito contexts), so per-site cookie exceptions in a private
  session are per-site only.

## 8. Fingerprinting: what is feasible

Feasible without patching Chromium, and proposed:

- WebRTC policy (above); sensors blocked by default (`set_content_setting(SENSORS)`,
  default BLOCK, UNVERIFIED), and the permission handler keeps denying what it cannot
  describe.
- Privacy Sandbox APIs removed (above), which also removes their entropy.
- No DNT by default (one bit less).
- Local font access stays denied by the permission handler.

Not feasible, and not claimed:

- Canvas, WebGL, WebAudio and font-measurement farbling: Brave and ungoogled-chromium
  do it with patches. Script injected by `on_context_created` does not reach workers,
  is visible to the page, and makes the browser more unusual, not less.
- `hardwareConcurrency`, `deviceMemory`, screen and time zone: DevTools overrides exist
  per tab but give workers and request headers different values
  (`results/capability-signals-2026-11-29`).
- The WebGL renderer string (the GPU model) is exposed; only `--disable-webgl` hides
  it, which breaks maps and many sites. Not proposed. (The probe ran under Xvfb without
  WebGL, so its value was not recorded.)
- The client hints say `Chromium`, not `Google Chrome`; with few users of this browser,
  that alone narrows it down. Claiming to be Chrome would be impersonation and is not
  proposed.

Honest statement for users: the browser blocks trackers, removes known identifiers and
cuts the browser's own reports, but does not make it hard to fingerprint.

## 9. Phase 2 plan

Work packages, each with its test; all need the `shell` refactor to have landed.

1. **set_preference wrapper** (small, `app`): a safe function that calls
   `set_preference` with a non-empty error buffer and reports failure with the
   preference name; unit-free, covered by the probe test below. Retry ADR 0014's
   `autofill.profile_enabled` with it.
2. **Startup switches and features** (`app.rs`): append `privacy::startup` to the
   command line, merge `--enable-features` like `--disable-features`. Test: the
   NetLog e2e test below.
3. **Per-context preferences** (`shell`): apply `privacy::context_preferences` to the
   global context in `on_context_initialized`, to every container and private context
   at creation, and on settings changes.
4. **Settings** (`settings.rs`, UI): a `privacy` object in `settings.json` with the
   fields of `privacy::Choices`, validated like the rest; the settings rows of section
   5; TypeScript bindings.
5. **Tracking parameter removal** (`shell`, request handler): in
   `on_before_resource_load` for main-frame GET navigations, `privacy::strips` with
   `cross_site` from the adblock crate's registrable-domain check (already a
   dependency), then `request.set_url`. Test: e2e, a cross-site link with `fbclid`
   arrives without it at a fixture server; a same-site one keeps it.
6. **Site card section** (`sitecard.rs`, UI): section 6, after the cookie exception
   decision.
7. **`guard`: refuse `log-net-log`, `net-log-capture-mode` and `log-file` on the real
   profile** (security-sensitive, both maintainers).
8. **Tests**:
   - e2e (`tools/e2e`): fixture server receives `Sec-GPC: 1` on navigation, frame,
     subresource and worker script; `navigator.globalPrivacyControl` true in page,
     frame and worker; no `DNT`; a cross-site frame's cookie is not stored; the same in
     a private tab with GPC turned off in the settings; turning GPC off removes the
     header in the default session without a restart.
   - Idle network test (`tools/privacy/netaudit.mjs` in a check mode): 120 s idle and
     a local page, then fail on any NetLog request whose annotation is not the page's
     (`navigation_url_loader`, `blink_resource_loader`, ...), and on any resolved name
     in `strace` other than the page's and the enabled filter lists' hosts. Run on every
     CEF bump, since feature names change without notice.
   - Unit tests already in `privacy.rs`; add one per new preference.
9. **Docs**: README (privacy claims with `UNVERIFIED` until the tests exist),
   `docs/security/claims.md` rows for "no background requests at idle" and "GPC
   reaches every request", CHANGELOG entries.

## 10. Decisions needed

- Component updates (CRLSet) off by default, or on with the other components?
- Safe Browsing: confirm "off" given that its updates are refused (HTTP 400).
- Spell checking off by default (dictionary downloads from Google)?
- Per-site third-party cookie exceptions written to the profile, or session-only?
- GPC on by default (recommended), DNT off (recommended).
- `utm_*` removal on by default (no other browser does it by default)?
- `net.network_prediction_options` = 2 turns off all preconnection and prefetching,
  not only the preconnections to Google, and may slow page loads (not measured). The
  narrower `default_search_provider.enabled` = false (Chromium's own default search
  engine, unused by our address bar) was only ever tried together with the prediction
  preference; alone it is untested.
- Private sessions force GPC on and block third-party cookies even when the user
  turned those settings off. Keep that, or follow the settings everywhere?
- The `guard` change for `--log-net-log`.
