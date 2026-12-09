# Chromium options in the browser's settings

How the browser lets the user change Chromium's own features and preferences (what
chrome://flags and chrome://settings offer in Chrome), what it refuses, and why. The
decision is recorded in `docs/adr/0045-chromium-options-from-a-closed-catalog.md`; the
code is `crates/app/src/system/flags.rs` (the catalog and its rules, pure and tested),
`crates/app/src/shell/chromium.rs` (applying the choices) and
`crates/app/ui/src/settings/chromium.tsx` (Settings › Chromium).
Settings › Chromium also shows which links to other programs are asked about or
refused; that policy is the browser's own, not part of the catalog, and never reaches
Chromium (`docs/adr/0080-links-to-other-programs-policy-per-scheme.md`).

Everything below was observed with CEF 158.0.6 (Chromium 158.0.8127.89) on Linux, on
throwaway profiles, in December 2026, unless marked UNVERIFIED.

## 1. Summary

- chrome://flags is not usable and should not be: it does not render in Alloy-style views,
  and the file it writes (`Local State`) was a way for any program of the user to switch
  site isolation off on the real profile. The browser now starts Chromium with
  `--no-experiments`, which closes that way.
- The settings offer a closed catalog compiled into the browser: five options, each
  checked to do what it says on this build. Features apply at the next start,
  preferences at once. Everything the browser sets itself, and every switch or feature
  that weakens a protection, is listed as refused, with the reason, in the same
  category.
- A feature that keeps Chromium from starting is undone by starting once with
  `--safe-mode`, which now also starts Chromium without the user's feature choices.

## 2. What exists today

| Where | What it sets | When |
|---|---|---|
| `system/tuning.rs` | `SWITCHES` (no extensions), `DISABLED_FEATURES` (spare renderer, back-forward cache, FedCM), `ENABLED_FEATURES` (`MemoryPurgeInBackground` with 15-20 s delays) | Startup, `system/app.rs` `on_before_command_line_processing` |
| `security/privacy.rs` | `BACKGROUND_SWITCHES`, `--disable-component-update` (none chosen or a stock libcef) or `--allowed-components` and `--allow-widevine-cdm` (`security/components.rs`), `DISABLED_FEATURES` (Google services, Privacy Sandbox APIs), `ENABLED_FEATURES` (GPC); `FIXED_PREFERENCES` and per-session preferences | Switches and features at startup; preferences on each request context when it is ready (`shell/privacy.rs`), and seeded into a new profile's `Preferences` file (`lib.rs` `seed_preferences`) |
| `shell/privacy.rs` `set_preference` | The only way preferences are set: the cef crate (158.0.0) sends a null error buffer otherwise and CEF refuses the call | Run time, UI thread |
| `security/guard.rs` | Refuses `DANGEROUS_SWITCHES` on the real profile (including `--enable-features` and `--disable-features`) and `SANDBOX_SWITCHES` everywhere; `--safe-mode` | Before CEF starts, on `argv` only |
| `system/contents.rs` | `WebContentsDiscard` when the patched libcef is present | Startup |
| `settings.rs` | `settings.json`, parsed with `deny_unknown_fields` and cleaned by `Settings::sanitized`, which drops bad entries one by one with a warning | Startup and every change |

`tuning::merge_features` keeps what the command line already names: on a throwaway
profile a developer's `--disable-features=X` wins over the browser's lists.

## 3. How Chromium options reach a CEF app

**Startup only.** Switches and `base::Feature` states are read once, when Chromium builds
its `FeatureList`, which happens after `App::on_before_command_line_processing` returns
in the browser process; subprocesses get them from the browser process. The browser
appends them there (`system/app.rs`). Changing one needs a restart. Two rules matter:

- Chromium registers `--disable-features` before `--enable-features`, so a feature named
  in both stays disabled (`tuning::merge_features` docs). A user choice must therefore
  remove the feature from the other list, not just add it to one (`flags::features`).
- An unknown feature name is ignored without any message. The catalog therefore names only
  features whose `k<Name>` constant is in this build's `libcef.so` (`strings`), and each
  entry's effect was checked (section 6).

**Run time.** Profile preferences are set per request context with
`RequestContext::set_preference` (through `shell::privacy::set_preference`), at once,
and must be set on every context: the default one, each container and each private
session (`apply_chromium` runs where `apply_privacy` runs: when a context becomes ready,
and on every change). Default content settings are preferences too
(`profile.default_content_setting_values.<type>`), so a site-wide default such as the
JavaScript optimizer can be changed this way. Preferences that live in `Local State`
rather than in the profile (for example `dns_over_https.mode`) belong to CEF's global
preference manager, not to a request context; none is in the catalog, and whether the
cef crate's global preference manager accepts them is UNVERIFIED.

**Restart and reload.** A feature needs a restart. A preference applies to the next
navigation or the next process (the JavaScript optimizer setting applied to a page loaded
after it was set; open pages were not re-checked).

## 4. chrome://flags

**It does not render.** Started with `chrome://flags` (or `chrome://settings`) as the
start page, the tab's DevTools target keeps the URL but its document stays `about:blank`
with no title and no error in the log; `chrome://version` and `chrome://gpu` render
(probe: start the browser under Xvfb with `--remote-debugging-port`, read
`document.title` and `document.body.innerText` of the tab). CEF only offers part of
Chrome's WebUI to Alloy-style views; which hosts, and where CEF decides it, was not
traced in CEF's source (UNVERIFIED).

**Its metadata is in the binary, its classification is not.** `about_flags.cc`'s table is
compiled into `libcef.so`: flag names (`ignore-gpu-blocklist`, `smooth-scrolling`,
`enable-parallel-downloading`), their descriptions ("Override software rendering list")
and the expiry machinery (`temporary-unexpire-flags-m157`) are all in `strings
libcef.so`. `flag-metadata.json` (owners, expiry milestone) is a source-tree file used
to generate code; it is not shipped. None of it says which flags weaken security: that
judgement would have to be made per flag, for several hundred flags, again on every CEF
bump.

**What it writes reached Chromium past the startup guard.** chrome://flags stores its
choices in the profile's `Local State` (`browser.enabled_labs_experiments`), and Chromium
turns that list into switches at every start, after `guard::check_switches` has read
`argv`. With this in `Local State` of a throwaway profile:

```json
{"browser": {"enabled_labs_experiments": ["site-isolation-trial-opt-out@1",
  "ignore-gpu-blocklist", "unsafely-treat-insecure-origin-as-secure"]}}
```

chrome://version showed `--flag-switches-begin --ignore-gpu-blocklist
--disable-site-isolation-trials --unsafely-treat-insecure-origin-as-secure
--flag-switches-end`. Nothing in Chromium limits this to throwaway profiles, so any
program of the user that can write the real profile could have switched site isolation
off, which the guard refuses as a switch (not tried on a real profile: tests never touch
one). Chromium skips the conversion when `--no-experiments` is on its command line
(`switches::kNoExperiments`). The browser now adds it on every profile
(`guard::HARDENING_SWITCHES`); with it, the planted list adds nothing and the browser's
own feature lists are unchanged (chrome://version, and the end-to-end check "chrome://flags
choices in the profile add no switch", which plants the list while the browser is stopped
and reads chrome://version after the restart).

**Conclusion.** Exposing chrome://flags is not wise even if a later CEF renders it: it
offers every flag, including the ones above, and stores them where any program can write
them. Its list is also not needed: the browser's own catalog takes the few options worth
offering, and `--no-experiments` keeps the `Local State` list inert.

## 5. Safety model

1. **Closed catalog.** `flags::CATALOG` is a hand-written list; the settings never take a
   switch, a feature name or a list. The UI sends a catalog id
   (`Command::SetChromiumOption`); anything else is refused, with the reason when it is a
   refused name.
2. **Refused, and shown.** `flags::REFUSED` groups everything that cannot be changed, with
   the reason, and the settings show it read-only:

   | Group | Names | Why |
   |---|---|---|
   | Sandbox | `guard::SANDBOX_SWITCHES` | Web content without the sandbox; refused on every profile |
   | Startup guard | `guard::DANGEROUS_SWITCHES` | Debugging channels, code loading, isolation, sandbox, certificate, TLS key logging, traffic redirection and logging switches; throwaway profiles only, like every switch not on `guard::REAL_PROFILE_SWITCHES` (ADR 0082) |
   | Site isolation and secure origins | `SitePerProcess`, `IsolateOrigins`, `site-isolation-trial-opt-out`, `unsafely-treat-insecure-origin-as-secure`, `WebRtcHideLocalIpsWithMdns` | One site's page in another's process, plain HTTP treated as secure, local addresses revealed to WebRTC |
   | Wider attack surface | `ignore-gpu-blocklist`, `enable-unsafe-webgpu`, `enable-unsafe-swiftshader`, `enable-experimental-web-platform-features` | Drivers Chromium keeps from pages, unfinished APIs all at once |
   | Google services and ad APIs | `privacy::DISABLED_FEATURES` | Chromium would contact Google on its own, pages would get ad APIs (`docs/privacy.md`) |
   | Background connections | `privacy::BACKGROUND_SWITCHES` | The same, as switches |
   | Privacy signals | `privacy::ENABLED_FEATURES` | GPC follows the Privacy setting through them |
   | The browser's own tuning | `MemoryPurgeInBackground`, `WebContentsDiscard`, `FedCm`, `disable-extensions`, `disable-component-extensions-with-background-pages`, `no-experiments` | The governor's timing (CLAUDE.md, "Compress only after Chromium's background purge"), the patched libcef, no extension runtime, and FedCM, which crashed the browser in Alloy |

   The groups reference the browser's own lists, so a new entry there is listed here
   without an edit. Tests iterate over every list: every guard switch is refused however
   it is written (`--`, `=value`, case); every feature and switch the browser sets is
   either in the catalog or refused, never both; nothing in the catalog is refused.
3. **No silent conflict with the browser's tuning.** Two catalog entries change what the
   browser sets for memory: the back-forward cache and the spare renderer. Each carries an
   `overrides` text the settings show under the option, and a test requires that
   text exactly for the entries whose feature the browser sets. Choosing either removes
   the feature from the browser's list before adding it to the user's (otherwise the
   disabled list would silently win). The other way round, a user disabling a feature the
   browser enables, would silently win; no catalog entry can do it, because every feature
   the browser enables is refused (`MemoryPurgeInBackground`, GPC, `WebContentsDiscard`).
   Measurements in `results/` are taken with the default settings; a profile with these
   options on is not what they measured.
4. **The experiments that did not work stay out.** `--process-per-site`,
   `--enable-low-end-device-mode`, `--js-flags`, `MemoryPurgeOnFreeze` and the others listed
   in CLAUDE.md ("Experiments that did not work") are not offered: they saved nothing or
   broke the governor, and `--js-flags` is a guard switch.

## 6. The catalog

Effects were checked on a throwaway profile whose `settings.json` held the choice, with a
probe that starts the browser under Xvfb and reads the result through DevTools and `/proc`
(not committed: it is a manual check). Each row compares the default with the choice.

| Option | Control | Default | Checked |
|---|---|---|---|
| Instant back and forward | feature `BackForwardCache` | off (browser) | A marker set by a page survived Back only with it on; chrome://version: the feature moved from `--disable-features` to `--enable-features` |
| Keep a spare page process ready | feature `SpareRendererForSitePerProcess` | off (browser) | One more renderer process with it on |
| Optimize JavaScript | preference `profile.default_content_setting_values.javascript_optimizer` (1 allow, 2 block) | on | Accepted by `set_preference` in every context (no warning); a CPU-bound loop ran slower with it off in each of three runs per setting, on a new site and on the same site. No figure is claimed: it was not a benchmark |
| Overlay scrollbars | feature `OverlayScrollbar` | Chromium (off on Linux) | A tall page's scrollbar takes 15 px of its width by default, 0 with it on; end-to-end check "a Chromium feature chosen before a restart applies after it" |
| Web Neural Network API | feature `WebMachineLearningNeuralNetwork` | Chromium (off in this build) | `"ml" in navigator` false by default, true with it on |

Considered and left out: `ParallelDownloading` (by default a 64 MiB download from a
server that offers ranges was fetched in one request; with the feature on, the probe's
download never finished within its time limit, so the effect could not be confirmed),
`ReduceAcceptLanguage` (the `Accept-Language` header did not
change with it on), `AcceleratedVideoDecodeLinuxGL` (hardware video decoding: could not be
checked without a VA-API device, and a bad driver takes the GPU process down), HTTPS-First
mode (`https_only_mode_enabled`: its interstitial was not checked in Alloy), DNS over HTTPS
(a `Local State` preference, section 3), the GPU blocklist override and unsafe WebGPU
(refused, section 5).

## 7. Storage, validation and restart

- Choices are kept in `settings.json` as `"chromium": {"<id>": true|false}`; an option not
  listed is at its default. `flags::restore` (called by `Settings::sanitized`) drops an id
  that is not in the catalog with a warning, alone: a choice written by a later version,
  or by another program, does not cost the user the rest of the file. A value that is not
  a boolean makes the file invalid, like every other typed field.
- CLAUDE.md asks that security settings be read only from admin-owned locations.
  `settings.json` is acceptable here because nothing in the catalog weakens a protection:
  another program that writes the file can do no more than the user could in the
  settings, and the one option that strengthens something (JavaScript optimizers off)
  is a preference such a program could turn on again anyway. If an option that weakens a
  protection were ever wanted, it would need an administrator's file.
- A feature change shows "Applies at the next start", and a count of changes waiting for
  a restart at the top of the category. The browser does not restart itself: it does not
  keep tabs across a restart (browsing data is not written to disk), so a "Restart now"
  button would close every tab; see the open questions.
- A choice that keeps Chromium from starting (a GPU feature on a bad driver, say) is
  undone by starting once with `--safe-mode`: safe mode starts Chromium as the browser
  sets it, and the settings then say that no feature choice was applied. The choices are
  kept, so the user can change the culprit and start normally. Preferences are applied in
  safe mode too: they cannot keep Chromium from starting.

## 8. Risks

- **A CEF bump can rename or remove a feature** without any error. The catalog test
  cannot see the binary; the end-to-end check covers overlay scrollbars only. Each bump
  should re-run the checks of section 6 (or a committed probe, see the open questions).
- **The options change what the measurements measured.** With the back-forward cache on,
  every tab holds two pages; the governor does not know. The setting says so.
- **Safe mode needs the user to know it.** A crash at startup prints nothing in the UI.
- **The `Local State` hardening relies on one Chromium switch.** If a later Chromium
  stops honouring `--no-experiments`, the end-to-end check fails; nothing else would
  notice.
- `chromium.mjs`'s restart check depends on Xvfb's classic 15 px scrollbar; a display
  without classic scrollbars would make the first measurement fail loudly, not pass.

## 9. Open questions for the maintainers

0. The `Local State` finding concerns the resident infostealer of
   `docs/security/threat-model.md` ("can read and write the profile"), but that document
   does not model the startup guard yet. Should it, and should it list the other ways a
   file of the profile might change Chromium's switches or features? Only
   `browser.enabled_labs_experiments` was examined. Not examined (UNVERIFIED): a planted
   variations seed in `Local State` (Chromium checks the seed's signature, which should
   refuse it), `--force-fieldtrials` and its parameters on the command line (not refused
   by the guard; on their own they assign trial groups, not features), and preferences of
   `Local State` that change behaviour without a switch.

1. Should the browser restart itself ("Restart now") once tabs can be kept across a
   restart, or should restart stay manual?
2. Should a failed start be detected and the user's feature choices skipped
   automatically next time (a marker written before CEF starts and removed once the
   window opens), instead of relying on `--safe-mode`?
3. Is WebNN acceptable in the catalog? It widens what pages reach (the graphics stack),
   like the entries refused as "wider attack surface", but it is a single API that Chrome
   ships behind an origin trial rather than a blanket switch.
4. Should a committed probe (like `tools/privacy/`) re-check every catalog entry's effect
   after each CEF bump, rather than this document's manual table?
5. Should the refused list name every feature, or only groups, in the UI? It currently
   shows every name; the Google-services group is long.
