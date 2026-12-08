# 0079. Anti-fingerprinting: uniform values, per-site noise and OS personas

Status: Proposed (security-sensitive: Blink patches; needs review by both maintainers)
Date: 2026-12-08

## Context

The goal, as the user put it: sites must not be able to discriminate against the user by
their device, and the user must not be easy to identify. The user also wants the browser
to be able to present itself as Windows, Linux or macOS. These are two different
properties, and the evidence below treats them separately:

- **Unlinkability**: a site or a tracker embedded in many sites cannot recognise the same
  browser across sites, or on the same site across sessions, from what the browser
  exposes.
- **No discrimination by device**: what a site learns about the machine (OS, cores,
  memory, GPU, screen) does not single the user out or change how the site treats them.

### Where the browser stands

- `docs/privacy.md` section 8 says canvas, WebGL, audio and font farbling are "not
  feasible", because they need Chromium patches, and that "claiming to be Chrome would be
  impersonation and is not proposed". It ends: "the browser blocks trackers, removes
  known identifiers and cuts the browser's own reports, but does not make it hard to
  fingerprint". ADR 0017 decides that "no fingerprinting claim is made beyond what
  Chromium already does", and `docs/security/claims.md` ("Privacy") marks resistance to
  fingerprinting as not claimed.
- The first reason is outdated. Since ADR 0037, ADR 0073 and `docs/libcef-builds.md` the
  browser ships a libcef built from source with patches to CEF (`patches/cef/`) and to
  Chromium (`patches/chromium/`), built by Jenkins from `main` only (ADR 0044).
- The other reasons stand. `results/capability-signals-2026-11-29` applied DevTools
  overrides and a replaced getter per tab and found:
  - dedicated workers reported the real `hardwareConcurrency` (16) while the window
    reported the override (2);
  - the replaced `deviceMemory` getter showed its source instead of `[native code]`;
  - extra headers went out without the site's `Accept-CH` opt-in, unlike Chromium;
  - emulated reduced motion disagreed between navigation and subresource requests.

  Script injection (`on_context_created`) does not reach workers and is visible to the
  page (section 8). Comparing window and worker values is a common bot check.
- Today, unmodified, the browser reports:
  - a reduced user agent (`X11; Linux x86_64`, `Chrome/158.0.0.0`);
  - client hints with the brands `Chromium` and a GREASE brand, not `Google Chrome`;
  - the machine's real rounded memory (`deviceMemory` 32 on a 30 GiB machine);
  - the real core count (`docs/privacy.md` section 3;
    `results/capability-signals-2026-11-29`).
- The browser's own page scripts are a fingerprint. `shell/renderer.rs` installs in
  every web page's main world, before the page's scripts:
  - the login script (`passwords::logins::inject`);
  - the clipboard guard (`security::clickfix::inject`, on by default), whose module
    documentation says its wrapped functions are not native code and "tell a page
    this browser apart";
  - scriptlets (off by default) and the SponsorBlock preparation (`media::skipper`);
  - on the Chrome Web Store's origin only, a `window.chrome` with two properties fixed
    to `undefined` (`security::web_store`, ADR 0059).
- Codecs and DRM:
  - `ci/libcef/args-*.gn` set no `proprietary_codecs` or `ffmpeg_branding`, so the
    build has Chromium's free codec set.
  - A check on 2026-12-07 on a build of `0f0b5a08` (patched libcef; not stored in
    `results/`) found H.264, AAC and HEVC reported unsupported (`canPlayType`, Media
    Source), VP9, AV1, Opus and MP3 supported, and `com.widevine.alpha` refused.
  - `enable_widevine=true` is set, but the Widevine CDM arrives only through the
    component updater, which is off by default (ADR 0017).
  - Whether proprietary codecs are built in is an open decision (patent licensing).
- CEF 158's API has no per-context user agent:
  - `CefSettings.user_agent` and `user_agent_product` are global (`--user-agent`);
  - only `accept_language_list` can be set per request context
    (`include/internal/cef_types.h`);
  - nothing reaches client-hint brands, worker values, readbacks or fonts.
- Each container and each private session is a request context of its own (`docs/privacy.md`
  section 7). Chromium does not reuse a renderer process for another browser context
  (the process-reuse suitability check in `RenderProcessHostImpl`; to confirm at the 158
  tag), so a value fixed per context can be fixed per renderer process.

### What other browsers do

**Tor Browser** aims at uniformity: few distinguishable buckets per metric, the same for
every user in a bucket.
- It does not let users choose which OS they appear to be, and says the OS and the
  language "cannot be completely hidden or spoofed"
  (<https://support.torproject.org/anti-fingerprinting/>).
- It reports each OS family under one version: Windows 10, macOS 10.15, Linux on X11.
- Letterboxing: the content area starts rounded to a multiple of 200 × 100 px, and
  margins keep resized windows in shared buckets.
- It limits font enumeration and blocks canvas image extraction (same page).
- Fonts (<https://lists.torproject.org/pipermail/tbb-bugs/2015-July/003981.html>, ticket
  13313; the current per-platform lists were not checked):
  - on Windows and macOS, a per-platform allowlist (`font.system.whitelist`) of fonts
    that ship with the OS, plus Noto fonts for scripts without a system font;
  - on Linux, its own bundled fonts only, through a `fonts.conf`, because Linux system
    fonts differ between distributions.
- From 2018 it sent a Windows user agent in the HTTP header on every desktop OS, while
  JavaScript reported the real OS (Bug 26146,
  <https://bugzilla.mozilla.org/show_bug.cgi?id=1509829>). The mismatch between header
  and `navigator.userAgent` caused compatibility problems and is itself detectable.
  Tor's tracker records a change, taken from Mullvad Browser, that stops spoofing the OS
  in the header
  (<https://gitlab.torproject.org/tpo/applications/tor-browser/-/merge_requests/1160>);
  which release ships it was not verified.

**Brave** randomises ("farbles") instead.
- Seeds (<https://github.com/brave/brave-browser/wiki/Fingerprinting-Protections>):
  - values derive from a seed per session, per site (eTLD+1) and per storage area;
  - third-party frames and scripts share the seed of the top-level eTLD+1.
- Mechanism (2020, <https://brave.com/privacy-updates/4-fingerprinting-defenses-2.0/>):
  - a random session token, made at each start and never exposed, is combined with the
    first-party, top-frame domain by HMAC-SHA-256;
  - the endpoints listed then: canvas readback and `measureText`, `isPointInPath`;
    WebGL readback, parameters and `WEBGL_debug_renderer_info`; Web Audio buffers and
    analysers; `navigator.plugins`; `enumerateDevices`; `userAgent`; XR session
    support.
  - The post lists what "will be modified", not what shipped.
- Strict mode, which blocked APIs, was removed in 1.64 (2024)
  (<https://brave.com/privacy-updates/28-sunsetting-strict-fingerprinting-mode/>): it
  broke sites, fewer than 0.5 % of users ran it, and those few could stand out.
- Fonts and language (1.39, 2022,
  <https://brave.com/privacy-updates/17-language-fingerprinting/>):
  - a page sees web fonts, the OS fonts of the top language, and a random subset of the
    user's fonts fixed per site and session;
  - not on Linux or iOS;
  - `Accept-Language` and `navigator.languages` carry only the top language, with a
    randomised q-weight.
- GPU (1.93, 2026-08-13, on by default,
  <https://brave.com/privacy-updates/38-webgl-webgpu-fingerprinting-protections>): one
  generic WebGL renderer and vendor string for all users, empty WebGPU adapter info, and
  a randomised WebGL extension list.
- User agent (<https://github.com/brave/brave-browser/wiki/User-Agents>): Chrome-shaped,
  with a `Brave` brand in `Sec-CH-UA`, except for sites that discriminate against Brave
  users. Brave does not present another OS.
- Whether Brave farbles `hardwareConcurrency` or `deviceMemory` today was not confirmed
  in the sources read (section 3 of `docs/privacy.md` says it does; unverified).

**Firefox** has two modes.
- `resistFingerprinting` (RFP), from Tor's uplift
  (<https://support.mozilla.org/en-US/kb/resist-fingerprinting>):
  - time zone UTC, language en-US, new windows at fixed sizes;
  - canvas extraction answered with random data;
  - only the fonts that ship with the OS, and one camera and one microphone listed;
  - Mozilla does not recommend it for everyday use.
- Fingerprinting Protection (FPP) is on in private browsing and in Enhanced Tracking
  Protection's Strict mode
  (<https://www.firefox.com/en-US/blog/fingerprinting-protections/>,
  <https://blog.mozilla.org/security/2026/11/10/open-research-stronger-privacy-making-firefox-users-harder-to-fingerprint/>).
  - With Firefox 145 it reports 4 or 8 processors instead of the real count, and hides
    the touch-point count and the taskbar or dock dimensions.
  - It narrows fonts and randomises canvas.
  - Hiding the taskbar size is on in every mode.
  - Mozilla's own estimate: 64 % of users unique without protections, 35 % after its
    first phase, 20 % after the second. That is Mozilla's figure, not an independent
    measurement.

**Precedent for presenting another OS.** None of the three presents an OS other than the
host's: Tor refuses to, Brave and Firefox do not try. Lie-detection pages such as CreepJS
exist to find APIs that were tampered with to evade fingerprinting; cross-OS spoofing is
what they look for.

**Google sign-in.** Google announced in April 2019 that it blocks sign-in from embedded
browser frameworks such as CEF, citing man-in-the-middle phishing
(<https://security.googleblog.com/2019/04/better-protection-against-man-in-middle.html>).
Its developer guidance set the block for all embedded frameworks from 2021-01-04
(<https://developers.googleblog.com/2020/08/guidance-for-our-effort-to-block-less-secure-browser-and-apps.html>).
How Google recognises such a framework is not public.

### What no browser-side layer can change

- **Network**: the IP address, and the passive TCP/IP fingerprint of the host's kernel
  (initial TTL, window size, option order), which a server reads without any script
  and which the browser cannot change without root.
- **TLS and HTTP/2**: they come from Chromium's network stack (BoringSSL). They should
  match Chrome of the same version, as far as both enable the same features (key shares,
  Encrypted Client Hello, ALPS). Chrome's field trials and our disabled features may make
  them differ (to measure, not assumed).
- **Timing and performance**: worker pools reveal the real core count by timing, GPU and
  JIT speed reveal hardware, and input behaviour is out of scope altogether.
- **Codecs and DRM**: we cannot claim support we lack (playback breaks), and Chrome on
  every desktop OS is expected to support H.264 and AAC. EME robustness levels and
  hardware HEVC depend on the OS and GPU.
- **Rendering**: emoji glyphs (Segoe UI Emoji, Apple Color Emoji and Noto Color Emoji
  are different fonts; the first two cannot be bundled) and text rasterisation
  (DirectWrite, CoreText, FreeType) differ by OS. Font metrics can be matched; whether
  pixels can is doubtful.

So 100 % is impossible. A persona of the host's own OS family can be consistent on the
signals a page can check. A persona of another OS cannot, against a page that looks.

## Decision

The browser gets an anti-fingerprinting layer made of Blink and Chromium patches in the
existing libcef pipeline: fixed, shared values for discrete signals, and per-site,
per-session noise for readbacks. Optional personas present another OS for compatibility,
stated plainly as not surviving close inspection. Nothing is implemented by this ADR.
Each phase below has exit criteria, and claims follow only from tests.

### Goals and limits

- **Primary: unlinkability** across sites and sessions against passive JavaScript and
  HTTP fingerprinters and cross-site trackers.
- **Secondary: no discrimination by device**: cores, memory, GPU, screen and OS family
  report bucket values, not the machine's.
- **Not covered**:
  - anti-fraud vendors that combine server-side signals (TCP/IP, TLS, timing,
    behaviour);
  - a site's own first-party login, and a user who signs in anywhere: an account links
    everything;
  - the IP address.

### Two mechanisms, each where it fits

- **Uniform values** where the signal is discrete and pages check it for consistency.
  These include the user agent, client hints, `navigator.platform`, screen and window
  sizes, `hardwareConcurrency` and `deviceMemory`, GPU strings and parameters, media
  queries, the font list, voices and per-OS feature presence. Every user of a persona
  reports the same values, as in Tor Browser. The values are those of a common real
  configuration of Chrome at our Chromium major version, taken from phase 1's
  measurements; for example, cores as 4 or 8 as in Firefox's FPP, if the baseline shows
  those are common.
- **Noise (farbling)** for readbacks whose output depends on hardware and drivers:
  2D canvas, WebGL and WebGPU readback, Web Audio, text measurement where phase 2 shows
  metrics alone are not enough. Values are stable within a site and session and differ
  across sites and sessions, as in Brave.

Why both: a uniform bucket hides a user only among the people in it. Against a script
that recognises this browser, the bucket is "Nyzuri users with this persona", a small
group. Per-site seeds make the same browser look different on every site whatever the
number of users. Noise, though, is detectable: it marks the browser as one that
farbles. That is acceptable for unlinkability, and it means no persona can claim to look
exactly like Chrome under a known-answer test.

### Seeds

- Each request context instance gets a random 256-bit session key when it is created
  (the default session at start, each container when its context is created, each
  private session). It lives only in the browser process's memory and is never written
  to disk or synced. A restart, or a new private session, gives a new key.
- Per-site seed = HMAC-SHA-256(session key, top-level site), where the top-level site is
  the scheme and eTLD+1 of the top-level frame: the top-frame site Chromium already uses
  to partition storage and network state.
  - It is not keyed on the frame's own origin. Otherwise a third-party script embedded on
    many sites would see the same noise everywhere and link them within a session.
    Brave keys the same way.
- Where the seed goes:
  - dedicated workers and worklets inherit their document's seed;
  - shared and service workers use the top-level site of their storage key (Chromium
    partitions third-party storage by top-level site);
  - whether that key is at hand where Blink needs the seed is a phase 3 question.
- The browser process derives per-site seeds and sends them with the navigation commit
  or the worker's start, as data. The session key never reaches a renderer, so a
  compromised renderer of one site does not learn another site's seed.

### Personas

A persona is data, not code: one table per persona with every value the layer reports.
It covers:
- the user-agent OS token and every client hint (`platform`, `platformVersion`,
  `architecture`, `bitness`, `model`, `wow64`, `formFactors`, the full version list),
  and `navigator.platform`;
- screen buckets, device pixel ratio, cores, memory and touch points;
- the font allowlist, voices, scrollbar metrics and system colours;
- the per-OS feature matrix and the GPU parameter tables;
- the codec and EME answers, never above what the build really has;
- the time zone and language policies.

Each value cites the `results/` run it was measured in. Tables reach Blink as data (a
renderer switch or a commit parameter), never as a call back into the browser. That
avoids the CFI trap of official builds (`docs/libcef-builds.md`, `blocked-popups.patch`).

- **Native (the host's OS family; Linux for this Linux-first browser).** The only
  persona that can be consistent with what the host gives away anyway: TCP/IP, emoji,
  rasterisation, scrollbars, voices. It still needs the codec and DRM answers of Chrome
  on Linux. If Chrome on Linux reports H.264 and AAC, as expected, a "Google Chrome on
  Linux" persona is betrayed by our missing codecs until the proprietary-codecs decision
  is made. A "Chromium on Linux" persona is consistent only if phase 1 finds Linux
  Chromium builds without those codecs to be a real population. Phase 1 measures both.
- **Windows and macOS: compatibility personas against discrimination, not unlinkability
  buckets.** They pass server-side user-agent checks and naive script reads. They fail a
  page that checks: codecs and EME, TCP/IP, emoji, rasterisation, voices, per-OS
  features, and for macOS the fonts. Against such a page they make the user a member of
  a small group, "Nyzuri users on Linux claiming Windows", which is more identifiable
  than the native persona. The interface says so where they are chosen. No free font
  metric-compatible with San Francisco (macOS's `system-ui`) or Helvetica Neue was found.
- **Brand and version.**
  - Personas send the brand list of Google Chrome at our Chromium major version:
    `Google Chrome`, `Chromium` and the GREASE brand Chromium's algorithm gives that
    version.
  - Without a persona the browser keeps sending `Chromium`.
  - The major version is always ours: Blink's feature set would contradict a newer one.
  - The full version is our build's (CEF builds Chromium's release tags; to confirm per
    bump).
  - CEF lags Chrome's stable release, so for as long as it lags, our users sit in the
    small bucket of not-yet-updated Chrome.
  - The browser does not forge `X-Client-Data` or any other Google-issued state. Real
    Chrome sends `X-Client-Data` to Google's own sites, at least outside incognito
    (to measure). Its absence is a tell to Google that this ADR accepts.

### Impersonation: what changes and why

`docs/privacy.md` section 8 rejected claiming to be Chrome as impersonation. This ADR
changes that stance narrowly:

- What changes: a persona sends the user-agent string and client-hint brands that
  Google Chrome sends at the same version.
  - These are compatibility tokens that sites use to decide what to serve and whom to
    refuse. Every browser has claimed other browsers' tokens for that reason ("Mozilla/5.0";
    Chromium-based browsers' "Chrome/").
  - A `Chromium`-only brand list is a rare value. With few users, it alone narrows the
    browser down.
  - The user's goal, not being treated differently because of the browser, is the
    purpose.
- What does not change:
  - the browser never calls itself Chrome in its interface, website, documentation or
    any place a person reads, and does not use Google's marks;
  - without a persona it sends `Chromium`;
  - it does not fabricate Google-issued identifiers (`X-Client-Data`, variations state).
- Precedent and risk:
  - No privacy browser among those above sends a brand it is not. Brave omits its own
    brand for sites that discriminate against it; the sources read do not say it then
    sends `Google Chrome`.
  - A `Google Chrome` brand from a browser that Google can recognise as CEF may trigger
    Google's block on embedded frameworks. Google sign-in is in phase 6's breakage pass.
  - The project has no legal opinion on sending another vendor's product name in a
    protocol field (open question 4 below).

### Per-site user-agent presets

The user approved per-site presets (Chrome, Edge, Opera, Firefox, Safari) as a first
step. They are a **compatibility tool, not a privacy feature**, and are described that
way:

- **Chrome, Edge and Opera presets** change the user-agent token and the brand list
  (`Microsoft Edge`, `Opera`). Blink can serve those consistently.
- **Firefox and Safari presets** on Blink are contradicted by feature detection at once:
  `navigator.userAgentData` exists, `window.chrome` exists, and CSS and error formats are
  Blink's. They help only on sites that gate on the user agent server-side.
- Any preset makes the user rarer on that site, so presets are off everywhere by
  default and set per site by the user.
- Header, `navigator.userAgent`, client hints and workers must agree, which is what
  `results/capability-signals-2026-11-29` showed per-tab DevTools overrides fail to do.
  A preset applied through DevTools `Emulation.setUserAgentOverride` (with user-agent
  metadata) ships only for the contexts phase 1's harness shows it reaches (frames,
  dedicated, shared and service workers, request headers). The settings say which
  contexts keep the real value.
- If those contexts disagree, presets wait for the per-frame override below.

### Scope: per request context first

- **First**, a persona and the noise settings apply to a whole request context: the
  default session, a container or a private session. Each context is its own set of
  renderer processes, so values are fixed per process at launch.
- **Patch needed**: CEF 158 sets the user agent only globally, so even per-context
  personas need one. Where Chromium asks the embedder for the user agent and its
  metadata per browser context, the patch looks up that context's persona. The exact
  entry points (`ContentBrowserClient` and CEF's implementation of it) are to be
  confirmed at the 158 tag.
- **Later, per site within a context**: it needs per-request and per-frame user-agent
  overrides in CEF. Chromium's `WebContents` override is per tab, not per site. It also
  needs a rule for a service worker that outlives a persona change: restart it, or keep
  the old persona until it stops. That is out of these phases.
- **Per-site exception**: switching the layer off for one site (for example a bank that
  refuses it) is a toggle in the shield card. It takes effect at the site's next load in
  that context.

### Surfaces, by layer

Every per-OS value below is something phase 1 measures on real Chrome; none is assumed.

| Layer | Surfaces | Approach | Phase |
|---|---|---|---|
| HTTP and client hints | `User-Agent`, `Sec-CH-UA*` low and high entropy, `Accept-Language`, header set and order | persona table; only the top language, as Brave does, the user's choice of which; a fixed q-weight here, where Brave randomises it, so that users stay uniform | 1 |
| navigator | `userAgent`, `userAgentData`, `platform`, `hardwareConcurrency`, `deviceMemory`, `maxTouchPoints`, `languages`, `connection` (rtt, downlink, type), `pdfViewerEnabled`, `plugins` and `mimeTypes`, `webdriver` | persona table, same in every context | 1 |
| screen and window | `screen.*` and `avail*`, `devicePixelRatio`, `outer*` against `inner*` (outer minus inner exposes the sidebar and the top bar), `screenX/Y`, `isExtended` | screen from buckets; outer = inner + the persona's measured window frame; letterboxing considered in phase 1 (costs screen space) | 1 |
| media queries | `prefers-color-scheme`, `prefers-reduced-motion`, `forced-colors`, `color-gamut`, `dynamic-range`, `pointer`, `hover`, `resolution` | persona values except user preferences the user sets (colour scheme stays the user's: one bit, worth the usability) | 1 |
| time and locale | time zone, `Intl` resolved options, date formats | real by default; UTC as an option per context (breaks local times, as in RFP) | 1 |
| storage and memory | `navigator.storage.estimate()` quota (derived from disk size), `performance.memory` limits | fixed persona values | 1 |
| CSS | system colours, scrollbar width and style, system font keywords (`system-ui`, `caption`, `menu`), default families | persona table | 5 |
| fonts | enumeration by measurement, `document.fonts.check`, `src: local()`, emoji glyphs | allowlist plus bundled fonts (below) | 2 |
| readback | 2D canvas and OffscreenCanvas (`getImageData`, `toDataURL`, `toBlob`, `convertToBlob`), `measureText`, WebGL `readPixels`, Web Audio (offline rendering, analysers, buffers), `getClientRects` of text | seeded noise | 3 |
| GPU | WebGL vendor and renderer, `getParameter` limits, extensions, shader precision; WebGPU adapter info, limits and features | persona table intersected with the real device: never report above what exists | 4 |
| per-OS features | Web Share, speech voices, Web Bluetooth, HID, Serial, USB presence, keyboard layout map, `EyeDropper`, window controls overlay, Battery, `enumerateDevices` before permission, permission states | persona matrix | 5 |
| `window.chrome` | `loadTimes`, `csi`, `app`, `runtime` shape | persona matrix (Alloy style and `--disable-extensions` change it) | 5 |
| media | `canPlayType`, Media Source, Media Capabilities, EME key systems and robustness | report only what plays; the persona's claims are capped by the build | 5 |
| the browser's own scripts | login script, clipboard guard, scriptlets, SponsorBlock, Web Store guard | inventory; per item: an isolated world, a native hook in the patch, or a documented tell | 1 (inventory), 5 |

For GPU strings there is a trade-off. A generic string, as in Brave 1.93, is uniform, but
no real Chrome reports it. A specific real string looks like Chrome, but a different
GPU's limits and precision formats can contradict it. The persona table records which is
chosen per persona, with the measurement behind it.

### Fonts

- Each persona has an allowlist, and the browser bundles the fonts it needs. On Linux,
  as Tor Browser does, the page sees only bundled fonts, through a fontconfig
  configuration of the browser's own. Brave offers no font protection on Linux because
  system fonts differ between distributions. Whether the user's own fonts can stay
  available to the browser's interface but not to pages is a phase 2 question: on Linux,
  sandboxed renderers resolve fonts through a service in the browser process, so a
  restricted fontconfig configuration would apply to the whole browser unless the patch
  filters by requesting context.
- Candidates, each to be checked for licence (file by file) and metric compatibility
  before it is bundled:
  - Liberation Sans, Serif and Mono 2.x (Arial, Times New Roman, Courier New);
  - Carlito (Calibri; SIL OFL 1.1, <https://github.com/googlefonts/carlito>);
  - Caladea (Cambria; Apache-2.0, not OFL, per
    <https://fedoraproject.org/wiki/Google_Crosextra_Caladea_fonts> and CTAN);
  - Selawik (Microsoft's open-source replacement for Segoe UI, OFL,
    <https://learn.microsoft.com/en-gb/typography/font-list/selawik>; its metric
    compatibility is Microsoft's description, unverified);
  - Gelasio (Georgia);
  - Noto families for every script, CJK and emoji included.
- Language and CJK text must keep working: every script gets a fallback font, and pages
  in Chinese, Japanese, Korean, Arabic, Hebrew and Indic scripts are in the breakage
  pass. Noto CJK alone is large (tens of MB, estimate), so package size is measured in
  phase 2.
- Matching metrics should give equal advance widths and defeat width measurement. That
  is a hypothesis phase 2 tests. Rasterisation (FreeType here, DirectWrite or CoreText
  in the persona's OS) still differs, so canvas readback needs noise anyway.

### Default

- **Proposed**: the native persona with noise becomes the default once phase 6 passes,
  with the shield card's per-site exception. It does not change the reported OS family,
  so it avoids the inconsistencies that bring captchas. Brave ships its farbling on by
  default and dropped its opt-in mode partly because its few users stood out.
- Until phase 6 passes, the layer is opt-in per context.
- Windows and macOS personas stay opt-in per context, with a warning that names what
  they do not hide.
- Open question 2 below.

### Threat model (phase 0)

Rows to add to `docs/security/threat-model.md` when this ADR is accepted:

| Adversary | Gets | Does not get |
|---|---|---|
| Passive fingerprinting script in a page or third-party frame | The persona's values; per-site noise, stable for the session; the time zone and language the user kept; that the browser farbles (known-answer tests) | Values that link this site's visit to another site's, or to the same site after a restart; the real cores, memory, GPU, screen and fonts |
| Site with server-side signals (anti-fraud, bot management) | The IP address, the TCP/IP fingerprint of Linux, TLS and HTTP/2 of Chromium, timing, behaviour: enough to see through a Windows or macOS persona | Nothing more than the passive script, from this layer |
| Site the user signs in to | Whatever the account links | (out of scope) |
| Compromised renderer | The real values of its own process, its frames' seeds | The session key, other sites' seeds |

The patches add code to Blink, which runs in sandboxed renderers and handles hostile
input. The noise and table lookups must be bounds-checked and allocation-free on hot
paths. A patch that reads a seed or a table from a switch validates it as untrusted
input.

### Phases and exit criteria

0. **This ADR and the threat-model rows above.**
   - Exit: both maintainers accept it (Blink patches are security-sensitive);
     `docs/security/threat-model.md` gains the rows; `docs/privacy.md` section 8 is
     rewritten to point here.
1. **Baseline and the cheap layer.**
   - A harness, built on `tools/privacy/probe.mjs` and `probe-server.mjs` (which already
     record the user agent, `userAgentData`, client-hint headers, a cross-site frame and
     a worker), collects every surface of the table in each context: main frame,
     cross-origin iframe, dedicated, shared and service workers, audio and paint
     worklets, and the headers of navigations, subresources and worker scripts.
   - It runs on this browser and on real Chrome on real Windows, macOS and Linux
     machines. Virtual machines' GPUs are atypical; which hardware is open question 1 below.
   - Runs are stored as `results/fp-baseline-<os>-<date>/` with the README that CLAUDE.md's
     Measurements section asks for.
   - Then the patch for HTTP, client hints, navigator, platform, screen and window, and
     media queries per request context, and the inventory of the browser's own page
     scripts.
   - Exit:
     - every surface collected from at least one real machine per OS;
     - for the native persona, zero disagreements between contexts and headers in the
       harness, as an end-to-end check that fails on any;
     - a decision per own script.
2. **Fonts.**
   - Exit:
     - enumeration by measurement finds exactly the allowlist in every context;
     - persona fonts' advance widths equal the measured reference;
     - the script and CJK pages render with fallbacks (end-to-end check);
     - the package size change is recorded.
3. **Readback noise**: canvas, audio, WebGL readback.
   - Exit, by test:
     - the same output within a top-level site and session, in every frame and worker
       of it;
     - different output across top-level sites, across sessions and across contexts;
     - a third-party frame embedded in two top-level sites gets different output;
     - visual difference below a threshold set before measuring;
     - cost measured with `tools/bench/run.mjs`.
4. **GPU parameters.**
   - Exit:
     - values equal the persona table in every context;
     - every reported extension and limit works (a test exercises each);
     - nothing above the real device.
5. **Per-OS feature matrix**, `window.chrome`, voices, scrollbars, system colours,
   codecs and EME answers, the own-script decisions carried out.
   - Exit: the matrix matches the native persona's baseline.
6. **Validation.**
   - CreepJS (MIT; its name and logo are trademarks), run locally from a pinned commit,
     shows no tampering lies (non-native functions, changed descriptors or prototypes,
     contradictions between contexts) for any persona. Noise detections are allowed
     only in the readback sections, and listed.
     - Zero detections overall is not reachable with noise, nor with the clipboard
       guard as it is today.
   - FingerprintJS 5 (MIT since 5.0, <https://fingerprint.com/blog/fingerprintjs-version-5-0-mit-license/>;
     4.x is BUSL-1.1) gives a `visitorId` that differs across two sites and across two
     sessions, and is equal within one.
   - A breakage pass over top sites, including:
     - Google sign-in, a bank and a Cloudflare challenge;
     - YouTube, maps, an online editor that uses canvas;
     - right-to-left and CJK pages;
     - run per persona, with failures recorded in `results/`.
   - Measured performance and memory cost (`tools/bench/run.mjs`,
     `tools/bench/memory.mjs`).
   - `docs/security/claims.md` gains rows only for what a test proves.

### Ongoing cost (estimates, not measured)

- Rebasing the Blink patches on every CEF bump. They touch many Blink files, an estimated
  30 to 60. Rebasing could take one to three days per major bump, more when Chromium
  moves an API.
- Updating persona values every Chrome major release (four weeks), on three OSes, on
  real machines.
- The persona's major version must equal ours. Because CEF lags Chrome, the bucket is
  smallest just before each bump.
- Bundled fonts follow their upstream releases.

### Open questions

Decisions this ADR needs from the maintainers before or during the phases:

1. **Baseline hardware**: which real Windows and macOS machines (and Linux machines
   besides the developers'), with which GPU vendors, run phase 1's baseline.
2. **Default**: the native persona with noise on by default after phase 6 (proposed
   above), or opt-in per context only.
3. **Proprietary codecs**: whether the build includes H.264 and AAC (patent licensing),
   and what the EME answers are with and without the Widevine CDM. Without them no
   `Google Chrome` persona is consistent.
4. **The brand name**: a legal view on sending `Google Chrome` in client hints.
5. **Per-site presets**: ship them through DevTools `Emulation.setUserAgentOverride` for
   the contexts it reaches, or wait for the per-frame override in the patch.
6. **Time zone and language**: real time zone by default with UTC as an option, and only
   the top language in `Accept-Language`.
7. **Letterboxing**: whether to round the page area to buckets, at the cost of screen
   space.
8. **The clipboard guard**: move it to a native hook, accept it as a tell, or turn it
   off where the layer is on.
9. **Package size**: a budget for bundled fonts.

## Consequences

- Once accepted and implemented through phase 6, this supersedes `docs/privacy.md`
  section 8's "not feasible" list and its impersonation stance. ADR 0017's "no
  fingerprinting claim is made beyond what Chromium already does" stays true until
  claims backed by phase 6's tests replace it. ADR 0017 itself is not edited.
- Users get unlinkability against passive scripts. They do not get invisibility:
  - pages that look can tell the browser farbles;
  - server-side signals see through Windows and macOS personas;
  - an account links everything.

  The interface says each of these where the layer is turned on.
- Risks:
  - captchas and blocks (Cloudflare, banks, Google) where a persona is inconsistent;
  - Google's embedded-framework block reacting to a `Google Chrome` brand;
  - sites that hash canvas for integrity or caching behaving differently per site;
  - a smaller bucket from every choice the user changes (time zone, language,
    persona);
  - legal questions around the brand name, without an opinion yet.
- The build depends more on source-built libcef. A stock libcef has no layer at all, and
  the browser says so instead of claiming protection.
- The browser's own main-world scripts become a cost to weigh. The clipboard guard as it
  stands identifies this browser.
- The proprietary-codecs decision now matters for privacy too: without H.264 and AAC, no
  persona of Google Chrome is consistent on any OS.
- Revisit if:
  - Chromium or CEF gain per-context user-agent and client-hint control;
  - Chrome itself freezes more values (as it did with the reduced user agent);
  - phase 1 shows the native bucket is already common enough without noise;
  - the patches' rebase cost exceeds what two maintainers can carry.
