# Privacy: background requests, privacy signals and tracking protection

This document records what the browser sends without the user asking, what CEF 158
lets us change, and the proposed defaults and settings. The decision itself is
`docs/adr/0017-privacy-defaults.md`. The decisions are in `crates/app/src/security/privacy.rs`
(pure, tested); `app.rs` adds its switches and features, and `shell/privacy.rs` sets its
preferences on every request context and removes tracking parameters. Measurements are
in `results/privacy-netlog-2026-12-01/` and `results/privacy-dsp-2026-12-01/`.

Status: implemented as section 9 describes, except the per-site third-party cookie
exception (section 6). The defaults are the ADR's "chosen defaults, pending user
confirmation". Sections 1 to 3 describe the browser before this work.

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
| `update.googleapis.com` (POST, https) | Component updater: asks for about twenty components (`update_client`) | At start, then repeatedly from 60 s to about 3 minutes while it installs them | `--disable-component-update`; with the patched libcef, `--allowed-components` (ADR 0078) | Stops it; limits it to the components listed |
| `edgedl.me.gvt1.com` (GET, plain **http**) | Component downloads: CRLSet, PKI metadata (CT log list), Widevine, Safe Browsing helpers, optimization guide models, on-device search suggestion model, Privacy Sandbox attestations, hyphenation, password strength data and others (`update_client`) | After each update check | Same switches; the patched libcef downloads over HTTPS only (the host serves the same files over HTTPS) | Stops it; limits it as above |
| `clients2.google.com` (GET, plain **http**) | Network time query (`network_time_component`) | At start | Feature `NetworkTimeServiceQuerying` | Stops it |
| `redirector.gvt1.com`, then a Google cache node `rr*---sn-*.gvt1.com` | Spell checking dictionary `en-us-10-2.bdic` (`spellcheck_hunspell_dictionary`); the redirect carries the client's IP address in its query | At start | Pref `browser.enable_spellchecking` | Stops it |
| `www.google.com/async/folae` | "AI mode" eligibility check (`aim_eligibility_fetch`) | At start | Feature `AimEnabled` | Stops it |
| `www.google.com` (connections only) | Preconnections to the default search engine (Google, Chromium's default; our address bar does not use it) | At start, after each navigation, at close | Pref `net.network_prediction_options` = 2 | Stops it |
| `safebrowsing.googleapis.com` | Safe Browsing list update (`safe_browsing_v4_update`); Google answers **HTTP 400**; the request carries the placeholder key `dummytoken` (response body not captured) | Minutes after start (298 s in `baseline`) | Pref `safebrowsing.enabled`; `--disable-background-networking` | Both together stop it over 7 minutes; the pref alone stopped it over 4 minutes, shorter than the latest update seen (UNVERIFIED alone) |
| `easylist.to` | Our own filter-list download (ADR 0011), outside Chromium's network stack: invisible in the NetLog, seen in `strace` | First start, then daily | Settings, Ad blocking, filter lists | Ours |
| `malware-filter.gitlab.io` | Our own threat-list download (ADR 0033), like the filter lists: the Phishing URL Blocklist, on by default since 2026-12-02, after these runs | First start, then daily | Settings, Security, malicious sites | Ours (UNVERIFIED in a run: the idle check allows it as a catalog host) |
| `cdn.jsdelivr.net`, and `malware-filter.gitlab.io` for the Malicious URL Blocklist | The other threat lists' downloads, off by default | Daily, only once the user turns one on | Settings, Security, malicious sites | Ours |
| `raw.githubusercontent.com` | Scriptlets (ADR 0054): uBlock Origin's resource files at one reviewed commit (`/gorhill/uBlock/<commit>/src/js/...`, 35 files), off by default, outside Chromium's network stack | When the user turns scriptlets on, then only when a newer reviewed release is accepted (never while the pinned one is in use) | Settings, Ad blocking, "Remove video ads and anti-blocker walls with scriptlets"; also the first-run flow's last step | Ours (not in the idle runs: off by default) |
| `ublockorigin.github.io` | uBlock filters and Quick fixes lists, off by default; turning scriptlets on turns both on | Daily, once on; with scriptlets on also at each start (ADR 0083) | Settings, Ad blocking, filter lists | Ours |
| `updates.uqlock.com`, the project's release host (Cloudflare Pages) | Our own update check (ADR 0056, ADR 0068), outside Chromium's network stack: `GET` of the signed release manifest (`https://updates.uqlock.com/<channel>/x86_64/manifest.json`, `<channel>` being the release channel the copy was built for: `stable`, `beta` or `nightly`, ADR 0077) and of its signature (`<url>.sig`), carrying only `Host`: no cookie, user agent, `Accept`, `Accept-Encoding` or `Referer`, no version, no redirect followed; the URL is the same for every copy of a channel and architecture, which is all it tells the host | In release builds (a developer build run from `target/` makes none): 10 minutes after start plus up to an hour at random, then every 24 hours plus up to an hour, and at most once a day across restarts; never in a developer build | Settings, Privacy, "Check for updates" (on once configured) | Ours (off in this build) |
| `updates.uqlock.com`, then `github.com` and GitHub's asset host (`release-assets.githubusercontent.com` or `objects.githubusercontent.com`), from the root-owned updater | The updater of a copy installed from the AppImage (ADR 0058, ADR 0068), run by root, not by the browser: the same two bare requests to `updates.uqlock.com` as the update check (no redirect followed), then, when there is a newer release, its AppImage from the project's GitHub release (`https://github.com/uqlock/browser/releases/download/v<version>/<file>`), equally bare, following GitHub's redirect to its asset host (at most 5 redirects, HTTPS only); GitHub learns the release fetched and the IP address | Daily at a random time within 6 hours of midnight, or soon after boot when a run was missed, in the silent update mode only; and when the user clicks "Update now" | The update mode in Settings, Privacy (installed copies only); the browser's "Check for updates" does not stop it | Ours (off in this build) |
| A plugin marketplace's host: `raw.githubusercontent.com` for the official one and for those on GitHub, and for marketplaces that keep their packages as GitHub release assets (the official one does), `github.com` and GitHub's asset host (`release-assets.githubusercontent.com`, earlier `objects.githubusercontent.com`) | Plugin marketplaces (ADR 0039, ADR 0076), through Chromium's network stack in a request context of their own: the signed index and its signature (no redirect followed), and on install the package, whose download follows GitHub's redirect to its asset host (at most 5 redirects, HTTPS only); no cookie, referrer or identifier; each host learns the IP address, and the asset host which package was fetched | Only when the user adds or opens a marketplace (once per session unless Refresh is pressed) or installs from one; never at start-up | Settings, Plugins, Install: nothing is fetched unless the user acts | Ours (not in the idle runs: only on the user's action) |
| `sponsor.ajay.app` | Our own SponsorBlock lookup (ADR 0055), off by default, outside Chromium's network stack like the filter lists: `GET /api/skipSegments/<5 hex characters of SHA-256(video id)>?categories=[all eleven]&actionTypes=[skip,mute,full,poi]`, no cookie, `Referer` or `Origin` | Only once the user turns it on: when a tab's main frame shows a YouTube watch page whose video was not looked up in the last 30 minutes (60 s after a failure), and for open watch pages when it is turned on | Settings, SponsorBlock, "Use SponsorBlock on YouTube" | Ours (added after these runs) |
| The WebDAV server the user connects | Sync (ADR 0057, `docs/sync.md`), off by default, outside Chromium's network stack: `MKCOL`, `PROPFIND` (depth 1), `GET`, `PUT` and `DELETE` of the browser's own folder `northlight-sync/` and its encrypted files, with Basic authentication (the user's app password) and the user agent `sync`, no cookie, `Referer` or `Origin`, no proxy, no redirect followed | Only once the user connects the server in Settings, Sync (one check) and turns sync on or joins: when the sync keyring is unlocked, 3 s after a synced setting changed, every 5 minutes and on "Sync now"; never while the sync keyring is locked | Settings, Sync, "Stop sync" | Ours (end to end: no request while sync is off or after it stopped) |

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
  stops it (`defaults` run: no rows), but Chromium still records every download there
  (URL and target path), and CEF cannot mark a download as not to be kept; the browser
  therefore removes `History` and `History-journal` before CEF starts and after it shut
  down (`privacy::CHROMIUM_HISTORY_FILES`), in the run holding the profile's run lock
  only: a second start on a profile in use leaves the running browser's files alone. After a visit to example.org and a clean
  exit with the defaults, the host was still named in two files of `Default`:
  `Network Persistent State` (servers and the protocols they offered), which is
  browsing data on disk against ADR 0003 and remains open, and `Preferences` (see the
  next finding). `Favicons`, `Top Sites` and `TransportSecurity` did not name it in
  that run.
- **Chromium records the sites visited in `Preferences`.** After the end-to-end suite
  (a dozen local sites, clicks and key presses, permission requests, plain and
  protected containers), the per-site records in the `Preferences` files of the
  default profile and of the containers' directories were
  `profile.content_settings.exceptions.site_engagement` (a score per origin) and
  `media_engagement` (visits and playbacks per origin, written for every visit,
  whether or not the page played anything), besides the permission answers ADR 0038
  manages; a request the browser denies without asking added `midi_sysex` (see ADR
  0038). A later probe with a site that sends `Accept-CH` found
  `client_hints` (the hints each origin asked for) as well, and a site that opened a
  file chooser through the File System Access API added
  `file_system_access_chooser_data` and `file_system_last_picked_directory` (the
  directory last picked, per origin). Chromium saves them
  lazily: a probe found none in the file while it browsed and all of them after exit.
  Chromium 158 has no switch, feature or preference that stops them (`strings
  libcef.so` has no `RecordMediaEngagementScores`), so the browser empties them when
  a context is ready and before CEF shuts down, and when a protected container's
  context is released (`privacy::CHROMIUM_SITE_RECORDS`). That is not enough on its
  own: Chromium's chooser permissions keep every origin they touched in memory, also
  once its last object is revoked, and save it again, as a record with no objects
  that still names the origin, when the origin's last tab closes and when the profile
  shuts down (`components/permissions/object_permission_context_base.cc`:
  `RevokeObjectPermissions` keeps the origin's entry; `Shutdown` of the File System
  Access context and the destructor flush pending saves). A file picked shortly before
  exit left `file_system_access_chooser_data` naming its site in every such run. The
  browser therefore also takes the records out of the `Preferences` files of the
  default profile and of the containers' directories before CEF starts and after it
  shut down, when no Chromium code is left to write them
  (`privacy::remove_site_records`); a file it cannot read, parse or write is reported
  with a warning and keeps its records. Emptying the client hints
  means a site's first request of a later session goes without them until the site
  asks again; emptying the chooser's records means its next file chooser opens at the
  default directory. While the browser runs they can be in the file between Chromium's
  saves, and after a crash or a `SIGTERM` (observed: `site_engagement` stayed after
  one) until the next start. A deleted
  container's directory keeps all its site data until the next start removes it. The
  list holds what was observed; content settings that the suite's sites never
  trigger (for example `ssl_cert_decisions`, `https_enforced`, `app_banner`,
  `sound`, `cookie_controls_metadata`, `notification_interactions`) are UNVERIFIED.
- **Chromium writes the zoom of every site to `Preferences`.** Zooming a page puts its
  host and level in `partition.per_host_zoom_levels` of the session's `Preferences`
  file, for the default session and every container. The browser watches that
  preference on each session and resets it when Chromium writes it, and resets what an
  earlier run left there when the session starts (`shell/page_zoom.rs`). Chromium reads
  the preference only when a session starts, so a site keeps its zoom in memory until
  the browser closes; levels left by an earlier run still apply for the first run after
  this change. Checked by the end-to-end check "zoom is kept per site in memory, not in
  the profile", which reads the file after Chromium wrote it.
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

## 4. Defaults

Goal: no connection the user did not cause, at idle or while browsing, except those
listed here with a reason.

Always (no setting):

- Switches `--disable-component-update` (unless the user chose a Chromium component and
  the libcef has the patch that limits the updater to it, ADR 0078),
  `--disable-background-networking`, `--disable-domain-reliability`.
- Features disabled: `NetworkTimeServiceQuerying`, `AimEnabled`, `OptimizationHints`,
  `OptimizationGuideModelExecution`, `PredictionModelComponentDelivery`, `MediaRouter`,
  `AutofillServerCommunication`, `PdfSaveToDrive` (the PDF viewer's "Save to Google
  Drive" button), and the Privacy Sandbox set above.
- Features enabled: `GlobalPrivacyControlApi`, `UniversalOptOutSettings` (the
  preference decides).
- Preferences on every context: `safebrowsing.enabled` false,
  `net.network_prediction_options` 2, `enable_a_ping` false, `translate.enabled` false,
  `spellcheck.use_spelling_service` false, `history.saving_disabled` true, the Privacy
  Sandbox preferences false; Chromium's site and media engagement records emptied when
  the context is ready and before CEF shuts down.

Exceptions, each justified:

1. **Filter lists** (`easylist.to` and the others the user enabled), at first start,
   then daily. The user sees and controls them in Settings, Ad blocking and Security; they carry no
   identifier but the IP address and a fixed User-Agent. The Phishing URL Blocklist
   (`malware-filter.gitlab.io`) is a threat list on by default and is downloaded the
   same way; the other threat lists (`malware-filter.gitlab.io`, `cdn.jsdelivr.net`
   for HaGeZi's) are off by default and downloaded only once the user turns one on.
   Addresses are matched against the downloaded copy, never sent anywhere
   (`docs/adr/0033-scam-prevention.md`).
2. **Scriptlets, off by default** (ADR 0054). Turned on by the user, in Settings,
   Privacy or the first-run flow, the browser downloads uBlock Origin's resource files
   from `raw.githubusercontent.com` at the commit of a reviewed release and turns on the
   uBlock filters and Quick fixes lists (`ublockorigin.github.io`, daily and at each start). The files are
   fetched again only when a newer reviewed release is accepted; requests carry no
   identifier but the IP address and a fixed User-Agent. A signed manifest of reviewed
   releases would be fetched daily from the project's host once one is configured; none
   is (no key), so that request does not exist yet. Turning scriptlets off deletes the
   files.
3. **Search suggestions** while the user types in the address bar or the new tab page's
   search box: on by default, off in the search settings; never for private tabs or
   input that looks like an address, a path or a secret (ADR 0010).
4. **Component updates: off by default (pending confirmation).** Superseded in part by
   ADR 0078: each useful component (CRLSet, PKI metadata, hyphenation, Widevine) is now a
   choice of its own, off by default, and the patched libcef registers only the chosen
   ones and downloads them over HTTPS; the others are never registered. A proposal to
   turn CRLSet and PKI metadata on by default, with CT enforcement, is in ADR 0078 and
   undecided. The findings that led there: they are the only
   source of the CRLSet, Chromium's revocation list for a small set of high-value
   certificates. With the updater off from the first start the browser has **no CRLSet
   at all**: the `defaults` and `attributionA` profiles have no
   `CertificateRevocation` directory, the baseline profiles do. Against it: repeated
   requests to Google with the browser's version (a check every few hours after the
   first burst, UNVERIFIED), plus about twenty components we do not use (Widevine,
   models, Privacy Sandbox attestations), downloaded over plain http (signed, so not
   tampered with, but visible). CT enforcement is off in this build, so PKI metadata
   adds nothing. CEF's `CefComponentUpdater` can update one component on demand, but
   only while the updater runs; with `--disable-component-update` no component is
   registered. Whether the updater can be limited to CRLSet without the others is
   UNVERIFIED.
5. **Safe Browsing: off.** It does not work in this build (HTTP 400). The filter lists
   block known malware and phishing domains only partly; that gap is stated in the UI.
6. **Spell checking: off by default**, because enabling it downloads the dictionary of
   each language from Google (with the client's IP address in the redirect). When the
   user turns it on, the note says so.
7. **Search's sources card**, only while the search engine is Search (not the default;
   ADR 0070). Each search the user sends from the address bar sends its query, once,
   to five hosts besides DuckDuckGo:

   | Host | Request |
   |------|---------|
   | `<language>.wikipedia.org` | `/w/api.php`, `list=search`, 3 results |
   | `www.wikidata.org` | `/w/api.php`, `wbsearchentities`, 3 items, `language=<language>` |
   | `api.stackexchange.com` | `/2.3/search/advanced`, `site=stackoverflow`, 3 questions |
   | `api.github.com` | `/search/repositories`, 3 repositories |
   | `hn.algolia.com` | `/api/v1/search`, `tags=story`, 3 stories |

   `<language>` is the two- or three-letter code of the system locale (`LC_ALL`,
   `LC_MESSAGES`, `LANG`), `en` when there is none; Wikipedia and Wikidata therefore
   learn the locale's language. Each request is a GET in the request context of
   `navigation::fetch`, which keeps nothing and shares nothing with the tabs: no
   cookies, credentials, cache or referrer, no redirect followed, no retry. Chromium
   adds the tabs' User-Agent, `Accept-Language`, `Accept-Encoding` and `Sec-Fetch-*`;
   `Sec-GPC: 1` follows the user's Global Privacy Control choice. Each host therefore
   sees the query, the IP address and those headers, nothing else. Nothing is sent
   before the search is submitted, for DuckDuckGo's next page, for a search typed into
   DuckDuckGo's own field, or from private tabs, which show no card (container tabs
   do). To turn it off, choose another engine in Settings, Search & address bar,
   "Search engine"; no setting turns off only the card or single sources yet. The skin
   added to
   DuckDuckGo's page sends nothing: its only message, through a binding in its own
   world, tells the browser the page has painted.

Settings defaults: GPC on, DNT off, third-party cookies blocked, WebRTC
"default route only", tracking parameters removed, campaign (`utm_*`) parameters
removed, component updates off, spell checking off, the ad, tracker and phishing
lists on.

## 5. Settings (Settings, Privacy, Ad blocking and Security)

Each group says which settings category holds it (`ui/src/settings/`; label, then note,
then default). Notes are kept to one line, so each switch stays beside its label:

**Scam protection** (Settings › Security; `docs/adr/0033-scam-prevention.md`)

- *Warn when a saved password is typed on another site* (Settings › Passwords & keys) —
  "Compared in this browser,
  never sent; while locked, by short tags that can match wrongly". On. Typed characters are kept in memory per tab
  (at most 128) and compared with the saved passwords in the passwords' worker thread;
  dismissals last until the browser closes and are never written to the profile. For
  the check while locked, the profile keeps `passwords/<keyring>.tags` beside the
  sealed stores: a salt, a 16-bit tag per saved password and an id per site, both from
  Argon2id, no password, user name or site name (ADR 0033 section 7). It is written
  when a login is saved or changed and at each unlock, and deleted, salt included,
  when the setting is turned off.
- *Remove commands that pages copy to run* — "Only commands that hide what they do;
  the sidebar says what was removed". On. A script in every page of a tab reports text
  the page writes to the clipboard to the browser process, which judges it there; the
  script is installed whether the setting is on or off, and its wrapped functions can
  tell a page that this browser is in use.
- *Warn about addresses that imitate sites you use* — "Compared with your bookmarks,
  saved passwords and this session's history; nothing is sent". On. While it is on,
  the browser keeps the origins of the saved logins of the unlocked keyrings in memory,
  and nothing else of them: no user names, no passwords (user names are kept only
  while the settings show the saved logins); the sites the user continued to are
  remembered per tab until the browser closes.
- *Stop pages that flood you with dialogs* — "After 3 dialogs in 10 seconds, or a
  request you refused asked again in the tab". On. Per tab, in memory: the times of
  the page's dialogs within the last 10 seconds (kept with the setting off too, so
  that the escape chord can tell a page that flooded the tab), and the permission
  requests the user refused there (origin and what was asked, at most 32), forgotten
  when the tab shows another site or closes.
- *Mark downloads that are programs in disguise* (Settings › General › Downloads & files) —
  "Judged from the file's name and
  the site; the file is saved all the same and never opened". On. While it is on, the
  browser keeps the origins of the saved logins of the unlocked keyrings in memory, as
  for look-alike addresses (no user names), to tell whether the site is one the user
  uses.

**Ad blocking** (Settings › Ad blocking, with the filter lists;
`docs/adr/0054-scriptlets-downloaded-on-request.md` for scriptlets)

- *Block ads and trackers* — On.
- *Remove video ads and anti-blocker walls with scriptlets* — the note says that it
  downloads uBlock Origin's scriptlets, code by the uBlock Origin authors under the GPL
  version 3, from its repository on GitHub; that it runs them in the pages the uBlock
  filters and Quick fixes lists name, before the page's own scripts; that only files
  matching a reviewed release's SHA-256 are used; and that it turns those two lists on.
  Off. Below it, the code in use (uBlock Origin version and commit), a download in
  progress, why no code is in use, and that automatic updates are off while no project
  key is configured. Off deletes the downloaded files; the two lists stay on until
  turned off. The same switch is in the first-run flow's last step.

**Malicious sites** (Settings › Security, before "Scam protection";
`docs/adr/0033-scam-prevention.md`)

- One switch per list: *Phishing URL Blocklist (malware-filter)* (on),
  *Malicious URL Blocklist (malware-filter)* (off), *HaGeZi Threat Intelligence Feeds*
  (off). The note names the list's source and licence and why it is on or off by
  default (the terms of its sources); once on, the list's state comes first, as for
  filter lists. A list that is on is downloaded at first start and then daily from its
  fixed address and checked in this browser against top-level navigations only; the
  hosts the user continued to are remembered per tab until the browser closes. A
  profile created before the phishing list became a default keeps the lists its
  settings name.
- A line without a switch: "Safe Browsing is not available — Google refuses its updates
  in this browser; the lists above block some malicious sites". Below the group, each
  list's source, licence and why it is on or off by default.

**Signals to sites** (Settings › Privacy, as are the groups below)

- *Ask sites not to sell or share my data* — "Global Privacy Control: a legal opt-out
  in some US states. Always on in private tabs". On.
- *Send Do Not Track (deprecated)* — "An older signal that most sites ignore. It makes
  the browser easier to tell apart". Off.

**Cookies and tracking**

- *Block third-party cookies* — "Embedded sites cannot use cookies; some sign-ins may
  break. Always on in private tabs". On.
- *Remove tracking parameters from links* — "Removes fbclid, gclid and similar from
  links to other sites; the shield can keep them". On.
- *Also remove campaign parameters (utm_)* — "They tell a site where you found a link"
  ("Only while tracking parameters are removed" when the previous one is off). On.

**WebRTC**

- *Networks calls can use* — "Default route only" (default; "Calls work; a VPN or a
  second network is not revealed"), "All networks" ("Local addresses are still hidden
  behind generated names"), "Only through a proxy" ("No address is revealed; calls
  without a proxy fail").

**Chromium components** (ADR 0078; only with the patched libcef, otherwise the switches
are disabled with the reason, and a component chosen before can only be turned off)

- A status line: "All off by default; Chromium's other components are never downloaded"
  (or that changes apply when the browser starts again, with a Restart button), and
  "Each chosen component makes the browser ask Google's update service over HTTPS
  shortly after every start and every five hours: Google sees your IP address, when the
  browser runs and which components it has".
- *Certificate revocation list (CRLSet)* — "Google's list of revoked certificates and
  keys, checked on every secure connection. Without it a stolen certificate a site
  revoked still works here". Off.
- *Certificate pins and Certificate Transparency logs* — "Lets the browser refuse
  certificates for high-value sites that their owners did not have issued". Off.
- *Hyphenation dictionaries* — "Lets pages break words at line ends (CSS hyphens:
  auto)". Off.
- *Play protected video (Netflix and similar)* — "Downloads Google's closed-source
  Widevine module (about 21 MB) and lets sites play protected video through it. Only a
  module Google signed is loaded. Needs two restarts: the first downloads it, the second
  loads it", then whether this start loaded it, is still waiting for it, or refused it
  and why. Off. The browser checks the module's signatures (`security::widevine`).

**Connections the browser makes**

- *Check spelling* — "Downloads a dictionary for each language from Google". Off.
- *Check for updates* — "Once a day, asks <host> for the list of releases: two plain
  requests that carry nothing about you. It never downloads a release". On. A developer
  build (run from Cargo's `target/`) never checks. While it is on, the
  browser fetches the project's release manifest and its signature (see the table in
  section 1), keeps the last one accepted in `<profile>/updates/` with the time of the
  last check, the serials of the last manifest accepted and the release last shown, and
  shows a notice when a newer release exists; every kind of install, a package
  manager's included, is only told, never updated by the browser. A copy installed from
  the AppImage is updated by its root-owned updater instead, in the mode chosen at
  install time (ADR 0058), which makes requests of its own (see the table in section 1). When no manifest could be accepted
  for 14 days it says so once. Turned off, no request is made from then on and the
  notices go. These files are in the profile, which any program running as you can
  change: such a program can hide the notices.
- A line without a switch: "This copy: <version>, <channel> channel, <how it was
  installed>" (the release channel the build follows, ADR 0077), with the
  newest release the last check found, or why the last check failed.

**Settings, Sync** (ADR 0057, `docs/sync.md`; a section of its own)

- Off until the user connects storage (a folder, or a WebDAV server over `https://`)
  and turns sync on or joins with a recovery code. Off, no request is made and nothing
  is written outside the profile. On, the storage receives only files sealed under the
  sync key, padded to fixed sizes and under random names: the provider learns how many
  files there are, their padded sizes and when they are written, which tells when and
  roughly how much synced data changes, but not what it is or which device wrote it.
- What syncs, each a switch: bookmarks, settings, themes, shortcuts. History, open
  tabs, passwords and cookies never sync in this version.
- A folder is only written by the browser; whatever program carries it to the other
  computers (Syncthing, a cloud client, a share) makes its own requests.

**Settings, SponsorBlock** (ADR 0055; a page of its own under Privacy & security, next to Ad blocking)

- *Use SponsorBlock on YouTube* — "Looks up the segments of each YouTube video you open
  by 5 characters of a hash of its id". Off. While it is on, the browser process looks
  up the video of a tab whose main frame shows `youtube.com/watch?v=<id>` (`www.`,
  `m.`; not Shorts or embedded players) with the first 5 hex characters of the SHA-256
  of the id; the server answers with every video sharing them (a few dozen at most) and
  the browser keeps the one it asked for. Every lookup asks for all categories and
  actions, so it tells nothing about the choices below. Answers stay in memory for 30
  minutes (failures 60 seconds), at most 512 videos per session, never on disk, apart
  for each private session and container; private tabs and containers look up too.
  The request shows in `strace`, not in the NetLog, and Chromium's proxy settings do
  not apply to it. While it is on, every YouTube page gets a script at its start that
  draws the segments on the player's progress bar and the notices in the player; YouTube
  can see its elements and its seeks, and so tell that it is on and which choices were
  made. Off, no script is installed and nothing is sent.
- A line with a Reset button: the time saved, "<duration> saved in <n> segments" —
  "Counted on this device only: two numbers, nothing about which videos. Private tabs are
  not counted". Kept in `settings.json` as `sponsorblock_stats`.
- One row per category, with its colour on the progress bar and four choices (Skip,
  Button, Bar only, Off): *Sponsor* (Skip), *Self-promotion* (Button), *Exclusive access*
  (a whole-video label: Label or Off; Label), *Interaction reminder* (Button), *Highlight*
  (Jump, Offer, Bar only, Off; Offer), *Intro*, *Endcards and credits*, *Preview and
  recap*, *Hook*, *Filler and tangents*, *Non-music section* (Bar only).
- *Shortest segment to skip* — "Shorter segments are only drawn on the progress bar".
  Any length (0 to 30 s).
- Lines without a switch: what is sent, and "Segment data from SponsorBlock,
  sponsor.ajay.app, CC BY-NC-SA 4.0 — Marked by its community. This browser only reads
  it: it never submits or votes".

The Chromium components are switches, read at start; the other settings apply at once
in every session.

## 6. Per-site overrides

In the shield card's own section (`sitecard.rs`, ADR 0012):

- *Remove tracking parameters* — turned off, links to the site keep their parameters
  until the browser closes (memory only, like "allow ads"; `KEEP_PARAMETERS` in
  `shell/privacy.rs`).
- *Allow third-party cookies here* — **not offered.** The intended mechanism, a cookie
  content setting with the page's site as top-level pattern
  (`set_content_setting(COOKIES, ALLOW)`), read back as ALLOW but did not let the
  cross-site frame of the end-to-end fixture keep or send cookies, with the site with
  or without port as pattern. The fixture's sites are 127.0.0.1 and localhost on a
  non-default port; whether it works on real sites is UNVERIFIED. If it is added later,
  exceptions must be cleared at every start (they are written to `Default/Preferences`,
  a list of sites on disk, against ADR 0003), for example by setting
  `profile.content_settings.exceptions.cookies` to an empty dictionary.
- GPC and DNT: no per-site switch; Chromium has none, and removing the header in the
  request handler would leave `navigator.globalPrivacyControl` true.

## 7. Containers and private sessions

- Every request context gets `privacy::context_preferences` when it is created, through
  `set_preference` with the error-buffer workaround, and again when a setting changes.
- Containers follow the global settings. Per-container overrides are not proposed.
- Private sessions always send GPC and block third-party cookies, whatever the
  settings; they exist to share less.
- The new tab page (`docs/new-tab-page.md`, ADR 0071) fetches nothing from the
  internet: its code, style, data and background images come from the browser itself,
  and its search box asks for suggestions only under the address bar's rules. Its
  notes and to-do lists are kept in the profile in plain text (`landing-notes.json`,
  readable only by the user's account), never synced. A private tab or a container
  shows only the clock and search: no bookmarks, tabs, workspaces, notes, counts,
  plugins' widgets or the user's background image.
- File choosers (ADR 0041) start in the folder of the last file chosen, which Chromium
  remembers per profile. A private session's profile is in memory, so its folders are
  forgotten with it and never offered to other tabs; a profile on disk keeps the last
  folder in its preferences, as Chrome does. The browser adds no memory of its own.
- The upload menu (ADR 0061) offers a tab only its own session's last downloads, so a
  private tab never sees the normal ones and other tabs never see a private tab's. A
  file it fetches from a link is asked for without cookies, a referrer or the cache,
  whatever the tab's session; a private tab's copy is kept in memory
  (`$XDG_RUNTIME_DIR`), a normal tab's under the profile, each until its tab closes.
- The upload menu's "From <storage>…" lists the user's own files on the storage sync
  is connected to, while the sync keyring is unlocked. Private tabs may use it too: the
  storage is the user's, connected by the user, and a listing or a file sends the
  storage nothing of the private session (no cookie, no page address, only the folder
  or file asked for, with the sync credentials); the file is kept in memory as for a
  link. The storage provider learns which folders were listed and which file was
  taken, and when. Opening the menu sends nothing; the requests start when the item is
  chosen.
- Sync's "Open tabs" is off by default. Turned on, the open tabs of the default
  session go, sealed, to the user's other devices; private tabs, container tabs and
  tabs of private groups never do. While tabs change, the storage gets a sealed file
  at most every 30 seconds, which tells the provider when the user is browsing more
  finely than the other kinds do. The sealed sync state in the profile holds the
  other devices' last tabs whenever any device of the group sends them, even on a
  device that has open tabs off; it is removed with the rest of sync's data when sync
  stops.
- Pages of private tabs and protected containers are never bookmarked, whether by
  the ribbon, Ctrl+D or a tab dragged onto a bookmark folder (ADR 0069): a bookmark is
  kept in the settings file and synced. Importing and exporting a bookmark file reads
  and writes only the file the user chose; nothing is sent anywhere.
- Snapshots of the profile's settings and remembered site permissions (ADR 0049) keep
  a removed bookmark, a forgotten site permission or a deleted container's name in
  `backups/snapshots/` for up to 30 days after the change, in plain form like the files
  themselves. Nothing of a private session is in them: private sessions write none of
  these files.

## 8. Fingerprinting: what is feasible

A proposed change: `docs/adr/0079-anti-fingerprinting-personas.md` (Proposed, nothing
implemented) plans an anti-fingerprinting layer as Chromium patches in the patched
libcef, with uniform values, per-site noise and optional OS personas. Once accepted and
implemented, it would replace the "Not feasible" list and the impersonation stance
below. Until then this section, and every claim in it, stands.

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

## 9. Implementation

1. **Preference wrapper** (`shell/privacy.rs`, `set_preference`): always hands CEF a
   non-empty error buffer and reports a refusal as a `warning:` naming the preference,
   its value and whether it is modifiable. ADR 0014's `autofill.profile_enabled` works
   through it: the end-to-end check that searches the profile for the typed user name
   fails without it (`Default/Web Data`) and passes with it.
2. **Startup** (`app.rs`): `privacy::startup` switches, `--disable-features` and
   `--enable-features` merged with what is already on the command line.
3. **Per-context preferences**: the default session's at start (`shell::open`), each
   container's and private session's when its context is created (`request_context`),
   and every context's when a setting changes (`set_privacy`). Some services read
   their preference once, when the profile is created, before `set_preference` can
   reach them: on a new profile the spelling dictionary was still downloaded (idle
   check). So before CEF starts, a default profile (`<root>/Default`) without a
   `Preferences` file gets one written with the same preferences
   (`privacy::first_run_preferences`, `seed_preferences` in `lib.rs`). Containers are
   not seeded (a protected one must get no directory before it is unlocked), and
   private sessions have no file; whether a service there reads a preference before it
   is set is UNVERIFIED.
4. **Settings**: `privacy` in `settings.json` (`privacy::Choices`, unknown fields
   refused, an unknown WebRTC policy dropped with a warning), the rows of section 5 in
   `ui/src/settings/privacy.tsx`, command `set_privacy`, event setting `privacy`.
5. **Tracking parameters** (`on_before_resource_load`, main-frame GET navigations):
   CEF reports a navigation's initiator as `null`, so the referrer names the page the
   link was on; without either (typed, pasted, another program) the navigation counts
   as cross-site. Redirect chains are not inspected.
6. **Shield card**: "Remove tracking parameters" (section 6).
7. **`guard`**: `log-net-log`, `net-log-capture-mode` and `net-log-max-size-mb` refused
   on the real profile.
8. **Tests**: `privacy::tests`, `settings::tests`, `guard::tests`, `sitecard::tests`;
   end-to-end (`tools/e2e/checks/privacy.mjs`): GPC on navigation, cross-site frame,
   subresource and worker script and in `navigator.globalPrivacyControl` of the page,
   the frame and the worker; settings applying at once (GPC off, DNT on) while a
   private tab keeps GPC; third-party cookies refused while first-party ones work;
   tracking parameters removed from a cross-site link and kept on a same-site one;
   after exit, no fixture address in `Default/History` and no typed user name anywhere
   in the profile (`checks/shutdown.mjs`). `tools/privacy/idle-check.mjs` runs the
   network audit under `strace` and fails on any request the user did not cause; run
   it by hand on every CEF bump (it needs strace and the network, so it is not part of
   the end-to-end run).

Not done: the cost of `net.network_prediction_options` = 2 on page loads is not
measured (UNVERIFIED); the per-site third-party cookie exception (section 6).

## 10. Decisions

The defaults chosen while the user was away, each a setting, are listed in the ADR
under "Chosen defaults, pending user confirmation".
