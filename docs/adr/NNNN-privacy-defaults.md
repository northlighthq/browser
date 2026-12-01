# NNNN. Privacy defaults

Status: Proposed
Date: 2026-12-01

## Context

Users want the browser to send nothing they did not cause, to tell sites not to sell
their data, and to resist tracking, with clear settings. Facts, measured or read from
source (details and sources in `docs/privacy.md`):

- At every start, Chromium as CEF 158 builds it contacts Google on its own: the
  component updater (`update.googleapis.com`, downloads from `edgedl.me.gvt1.com` over
  plain http), network time (`clients2.google.com`, plain http), a spelling dictionary
  (`redirector.gvt1.com`), the "AI mode" eligibility check (`www.google.com`),
  preconnections to Google as default search engine, and Safe Browsing a few minutes
  later (`results/privacy-netlog-2026-12-01`).
- Each has a control that works without patching Chromium: a switch, a feature or a
  profile preference. With all of them the NetLog showed no request but the page's own,
  and `strace` no host name but the page's and our filter lists' (`easylist.to`)
  (`defaults` and `defaultsStrace` runs in the same directory).
- Safe Browsing's update was refused (HTTP 400; it carries a placeholder API key).
  Certificate Transparency is not enforced in unbranded builds. The certificate
  revocation list (CRLSet) arrives only through the component updater, together with
  about twenty components the browser does not use.
- Chromium 158 implements Global Privacy Control natively, per profile, behind two
  features and the preference `universal_optout.enabled`. California and Colorado give
  the signal legal weight; California requires browsers to offer one from 2027-01-01.
  Do Not Track is deprecated and adds fingerprinting entropy.
- `RequestContext::set_preference` in the cef crate 158.0.0 fails when the error
  buffer is empty or absent: it then passes a null pointer, which CEF rejects. With a
  non-empty buffer every preference we need was set and read back, on the global and
  on an in-memory context (a one-off check; effect seen for cookies, WebRTC and
  history). Seeding `Default/Preferences` before the first start showed the effect of
  those the audit and the probe can observe: GPC, DNT, third-party cookies, WebRTC,
  history, spell checking, Safe Browsing and prediction.
- Chromium's own `History` database records visited addresses on disk, against ADR 0003.
- Fingerprinting defences that work (Brave's farbling) are Chromium patches.

## Decision

The browser makes no request on its own except those the user enabled (filter lists,
search suggestions), and sends Global Privacy Control by default.

- At start, the browser process adds the switches and features of `privacy::startup`:
  component updates, background networking and domain reliability off; network time,
  AI-mode eligibility, optimization guide, media router, autofill server and the
  Privacy Sandbox ad APIs disabled; Chromium's GPC features enabled.
- Every request context gets `privacy::context_preferences` when it is created and
  when a setting changes: Safe Browsing, prediction, hyperlink auditing, translate,
  spelling service and Chromium's history off; GPC, DNT, third-party cookies, WebRTC
  policy and spell checking from the settings. Private sessions always send GPC and
  block third-party cookies.
- Tracking parameters on a curated, sourced list are removed from cross-site top-level
  navigations, and `utm_*` with its own setting.
- Settings, Privacy gains "Signals to sites", "Cookies and tracking", "WebRTC" and
  "Connections the browser makes" (`docs/privacy.md`, section 5).
- Chromium preferences are set through one wrapper that always hands CEF a non-empty
  error buffer and reports a refusal as a warning naming the preference.
- `--log-net-log`, `--net-log-capture-mode` and `--net-log-max-size-mb` are refused on
  the real profile (`guard`).
- No fingerprinting claim is made beyond what Chromium already does.

### Chosen defaults, pending user confirmation

Each is a setting; these values were chosen while the user was away and are to be
confirmed:

1. Component updates: **off**. The browser then has no CRLSet at all, never an ageing
   copy. Turning them on fetches the CRLSet and about twenty other components from
   Google, partly over plain http, and takes effect at the next start.
2. Safe Browsing: **off**, without a setting: its update was refused (HTTP 400; the
   request carries a placeholder API key), so it protects nothing in this build.
3. Spell checking: **off**; turning it on downloads dictionaries from Google.
4. Per-site third-party cookie exceptions: meant to be session-only and cleared at every
   start. **Not shipped**: a cookie content setting with the page's site or origin as
   top-level pattern (`RequestContext::set_content_setting`, read back as ALLOW) did not
   let a cross-site frame keep or send cookies in the end-to-end fixture (127.0.0.1 and
   localhost on a non-default port). Whether it works on real sites is UNVERIFIED.
5. GPC: **on**. DNT: **off**, labelled deprecated.
6. Tracking parameters: **on** for click and e-mail identifiers; `utm_*` with its own
   setting, **on**. Per-site exception in the shield card, for the session.
7. `net.network_prediction_options` = 2: **on**. The narrower
   `default_search_provider.enabled` = false alone did not stop the preconnections to
   Google (`results/privacy-dsp-2026-12-01`). The cost
   of no prediction on page loads is not measured (UNVERIFIED).
8. Private sessions always send GPC and block third-party cookies: **kept**.

## Consequences

- A fresh start sends nothing to Google; the user's IP address and browser version stop
  reaching it on every launch.
- Without component updates the browser has no CRLSet at all (none is downloaded on a
  new profile), Widevine (DRM video) is never installed, and new Chromium components
  never arrive between CEF bumps. If the updater stays on, its traffic is the one
  remaining exception and is stated in the settings.
- No Safe Browsing: malware and phishing protection rests on the filter lists. The UI
  says so.
- Spell checking is off until the user accepts a dictionary download from Google.
- Feature names change without notice between Chromium versions and unknown names are
  ignored silently. Every CEF bump reruns the NetLog audit and the GPC probe; a request
  that reappears fails the check.
- The set_preference workaround depends on the cef crate's behaviour; every crate
  update reruns the preference check.
- Revisit when the cef crate or CEF exposes per-site GPC, when Google retires the
  remaining Privacy Sandbox features, or if the component updater can be limited to
  CRLSet.
