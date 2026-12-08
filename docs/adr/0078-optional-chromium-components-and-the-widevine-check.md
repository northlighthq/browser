# 0078. Optional Chromium components and the Widevine check

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-08

Supersedes the component part of ADR 0017 (one switch for every component); the rest of
ADR 0017 stands.

## Context

- CEF 158 (Alloy style, on Chrome's bootstrap) registers about twenty components with
  Chromium's component updater (`chrome/browser/component_updater/registration.cc`).
  Under ADR 0017 one setting, `privacy.component_updates`, let the updater run for all
  of them or for none: turning it on to get the certificate revocation list also
  fetched a dozen components for features this browser does not have, and Widevine.
- The update server lists plain HTTP download addresses first for some components
  (`edgedl.me.gvt1.com`), and Chromium keeps a plain HTTP fallback for the update check
  (`ConfiguratorImpl::UpdateUrl`). On 2026-12-08 `edgedl.me.gvt1.com` answered HTTPS
  with a valid certificate (status 200) for full CRX addresses, the Widevine CRX
  (21,970,001 bytes) and the `diffgen-puffin` addresses: the same files are available
  over HTTPS.
- **The Widevine hint is a code-loading vector.** On Linux, every zygote and every
  sandboxed child started without one loads the CDM before its sandbox starts
  (`content::PreloadLibraryCdms`). Which library it loads comes from the hint file
  `<profile>/WidevineCdm/latest-component-updated-widevine-cdm`, whose `Path` the
  component updater writes (`GetHintedWidevineCdmDirectory`). Nothing checks the
  library: whatever the hint names is loaded, whether or not the user ever chose
  Widevine, and whether or not the component updater runs. A program running as the
  user can write the hint (it can write the whole profile) and so run its code in the
  browser's zygotes, and from there in every renderer forked from them. The end-to-end
  check `components.mjs` reproduces it on a stock libcef with the browser's own check
  turned off: the planted library is mapped in the unsandboxed zygote.
- Google signs the Widevine component twice: `_metadata/verified_contents.json` holds a
  payload listing a SHA-256 tree hash (4096-byte blocks, 128 digests per level) of every
  file, signed (JWS, RS256) with the Widevine publisher key and with the Chrome Web
  Store key. The publisher key's SHA-256 is Chromium's `kWidevineSha2Hash`
  (`e8cecf42…37ef`), which also gives the component's id; the store key is Chromium's
  `kWebstoreSignaturesPublicKey` (`b5e40962…86b0`). Both signatures of Google's metadata
  for version 4.10.3112.0 verify with these keys, and the tree hash of the real library
  (21,965,296 bytes) is the signed one (`widevine::tests`). The publisher key is RSA-1024.
- A library can be loaded from a sealed memfd through `/proc/self/fd/<n>`; a process
  forked afterwards that opens the same name gets the already loaded library without
  opening anything (glibc matches loaded objects by name). Checked with the real CDM:
  it loads, `GetCdmVersion` returns 4.10.3112.0 and `InitializeCdmModule_4` runs.
- Official libcef builds check indirect calls (CFI, ADR 0073): a patch that calls into
  the browser through a function pointer must do so in a `DISABLE_CFI_ICALL` function.
  A switch is data and needs no call at all.
- In unbranded builds Certificate Transparency is enforced only with the feature
  `CertificateTransparencyAskBeforeEnabling`
  (`SystemNetworkContextManager::IsCertificateTransparencyEnabled`), and its log list,
  like the key pins, comes from the PKIMetadata component.

### The components

Read from CEF 158's registration and observed in update requests and in
`component_crx_cache/metadata.json` of a run with the updater on.

| Component | Id | Verdict | Why |
|---|---|---|---|
| CRLSet | `hfnkpimlhhgieaddgfemjhofmfblmnib` | Choosable | Revoked and blocked certificates and keys, checked on every TLS connection; Chromium does no online revocation check. |
| PKIMetadata | `efniojlnjndmcbiieegkicadnoecjjef` | Choosable | Key pins of high-value sites and the CT log list. |
| Hyphenation | `jamhcnnkihinmdlkakkaopbjbbcngflc` | Choosable | Dictionaries for `hyphens: auto` in pages. |
| Widevine CDM | `oimompecagnajdejgnnjijobebaeigek` | Choosable | Protected video (Netflix and similar). |
| ActorSafetyLists | `ninodabcejpeglfjbkhdplaoglpcbffj` | Never | Chrome's page-acting agent; not here. |
| AmountExtractionHeuristicRegexes | `hajigopbbjhghbfimgkfmpenfkclmohk` | Never | Chromium autofill payments; off. |
| CaptchaProviders | `pficcddpglkpaaihklmahepgjmefdnom` | Never | Chrome's agent and metrics. |
| Crowd Deny | `ggkkehgbnfjpeggfpleeakpidbkibbmn` | Never | Notification prompts are always denied here. |
| FileTypePolicies | `khaoiebndkojlmppeemjhbpbandiljpe` | Never | Alloy-style downloads skip Chrome's danger checks. |
| MEIPreload | `laoigpblnllgcgjnjnllmfolckpjlhki` | Never | Lets listed sites autoplay with sound. |
| OnDeviceHeadSuggestModel | `obedbbhbpmojnkanicioggnmelmoomoc` | Never | Chrome's omnibox; the address bar is the browser's own. |
| OptimizationGuideModelsManifest | `ceofaddefefcbblgcgnibnonglccbfja` | Never | The optimization guide is disabled (ADR 0017). |
| PrivacySandboxAttestationsPreloaded | `niikhdgajlphfehepabhhblakbdgeefj` | Never | The Privacy Sandbox APIs are disabled. |
| SafetyTips | `jflookgnkcckhobaglndicnbbgbonegd` | Never | A bubble of Chrome's UI that Alloy lacks. |
| SSLErrorAssistant | `giekcmmlnklenlaomppkphknjmnnpneh` | Never | Chrome's interstitial; errors show the browser's page. |
| Subresource Filter | `gcmjkmgdlgnkkcocmoeiminaijmmjnii` | Never | Tied to Safe Browsing, which is off; the shield blocks ads. |
| TrustTokenKeyCommitments | `kiabhabjdbkjdpjbpigfodbdjmbglcoo` | Never | Private State Token issuers could mark the user. |
| WasmTtsEngine | `bjbcblmdcnggnibecjikpoljcgkbgphl` | Never | Chrome's reading mode. |
| ZxcvbnData | `ojhpjlocmbogdgmfpkhlaaeamibhnphh` | Never | Chrome's password manager; passwords are the browser's. |

Also registered and never served in that run: OriginTrials, Indigo,
PrivateVerificationTokens, HistorySearchStrings, DictationConnector,
IwaKeyDistribution, CommerceHeuristics, ScreenAI, PlatformRuntime, AIEmbeddings,
TranslateKit. None is choosable, so none is allowed either.

## Decision

Each useful component is a choice of its own, all off by default, and libcef registers
only the chosen ones. Widevine is loaded only when chosen, and only a CDM Google signed,
from the bytes that were checked.

- **Settings.** `privacy.components` holds `crl_set`, `pki_metadata`, `hyphenation` and
  `widevine` (`security::components`). Settings, Privacy, "Chromium components" shows
  one switch per component with what it does and what it costs, and a status line:
  every chosen component makes the browser ask Google's update service at start and
  every five hours (the IP address, when the browser runs, which components it has).
  Widevine's switch is "Play protected video (Netflix and similar)" and says it needs
  two restarts (the first downloads it, the second loads it); the status line offers
  the restart (`RestartBrowser`, which starts the browser again with the same switches,
  without the addresses it opened). The old `component_updates: true` becomes every
  choosable component, keeping what the user had; `false` becomes none.
- **Switches, not callbacks.** With nothing chosen the browser passes
  `--disable-component-update`, as before. Otherwise it passes
  `--allowed-components=<ids>` and, with Widevine, `--allow-widevine-cdm`. The startup
  guard refuses both, and `--component-updater`, on the real profile.
- **`patches/chromium/component-allowlist.patch`.** `CrxUpdateService::RegisterComponent`
  refuses a component the switch does not list (without the switch, nothing changes);
  the installer's registration then stops before `ComponentReady`, so a copy already in
  the profile is not loaded either. `CrxDownloader::StartDownload` upgrades plain HTTP
  addresses to HTTPS and drops what it cannot upgrade, and the update check has no plain
  HTTP fallback.
- **`patches/cef/optional-components.patch`.** CEF copies `--allow-widevine-cdm` to every
  child process. `ChromeContentClientCef::AddContentDecryptionModules` filters what
  `RegisterCdmInfo` found (`libcef/browser/embedder/widevine_cdm_check.cc`): the CDM stays
  only with the switch; only in the browser process (registration, never loaded there),
  the generic zygote and a CDM process started without a zygote; only if the hint names
  a version directory spelled exactly `<profile>/WidevineCdm/<digits and dots>`; and only
  if the library's tree hash is listed in `verified_contents.json` signed by both keys
  above, compiled in. The zygote copies the verified bytes into a sealed memfd
  (`F_SEAL_SHRINK|GROW|WRITE|SEAL`), places it at descriptor 1013, loads
  `/proc/self/fd/1013` and closes the descriptor; every process registers that path. Each
  process decides once. Exports: `cef_component_allowlist_supported` (marker) and
  `cef_widevine_cdm_verdict` (the browser process's verdict: off, loaded, missing,
  outside, unsigned, mismatch, unreadable). Refusals are printed on standard error.
- **A refusal is visible.** On the patched libcef the browser reads the verdict on a
  worker thread after start and shows a refused CDM in the window (Protection notice)
  and in Settings.
- **Stock libcef.** It cannot limit the updater, so with any component chosen the
  updater stays off, the browser warns at every start, and Settings disables the
  switches (a chosen one can still be turned off) with the reason. It also loads any
  hinted CDM, so before CEF starts the browser checks the hint itself
  (`security::widevine::check_profile`): with Widevine off it moves the hint aside
  (`latest-component-updated-widevine-cdm.refused`); with Widevine on it keeps it only if
  the library is Google's by the same rules; a library that is not Google's is reported
  on standard error and in the window. On the patched libcef the same check moves aside
  only a hint naming a directory outside the profile, which only another program writes.

### Proposal, not decided: CRLSet and PKIMetadata on by default

The security case is real. Without CRLSet the browser has no revocation at all: a
certificate whose key was stolen stays valid here until it expires. Without PKIMetadata
there are no key pins and no CT log list, so a misissued certificate for any site is
accepted; with it and `CertificateTransparencyAskBeforeEnabling` the browser would
enforce CT as Chrome does. Shorter certificate lifetimes (CA/Browser Forum ballot
SC-081: down to 47 days by 2029) narrow the first gap over the coming years, not the
second. The cost is the update check: Google's update service sees the IP address and
that the browser runs, at start and every five hours, which ADR 0017 set out to avoid,
and which these switches let the user refuse. Proposed for the maintainers: both on by
default for new profiles, CT enforcement enabled with them, and the first-run flow
saying so. Not done here.

## Consequences

- A user who wants revocation or protected video no longer gets twenty components with
  it, and nothing reaches Google unless a component is chosen.
- A program that writes the hint no longer gets its library into the zygotes of a
  patched libcef, whatever the settings; with Widevine on it can at most make the
  browser load another Google-signed Widevine, such as an older version (rollback is
  not detected: the metadata has no expiry and the version is not pinned).
- Residual risks:
  - On a stock libcef the check is a tripwire: it runs once, before CEF starts, and a
    program that writes the hint again after it still has its library loaded.
  - The libcef check reads the library in the browser process and in the zygote at
    start (about 21 MB, hashed twice) when Widevine is on, and keeps one sealed copy in
    the zygote's memory: that copy counts as shared memory in the governed total
    (UNVERIFIED: not measured).
  - The manifest beside the library (codecs, versions) is read by Chromium and not
    checked; it is data, but a changed one can make playback fail.
  - A kernel or security module that forbids executable memfds (`vm.memfd_noexec=2`,
    an SELinux `execmem` rule) makes the load fail; Widevine is then refused, visibly.
  - If Google drops either signature, every new version is refused until the patch
    changes.
  - If the hint changes between Chromium's reading and the check, the CDM is refused
    for that run.
  - The verdict the browser shows is the browser process's; a refusal in the zygote
    alone (memfd or load failure) is only on standard error.
- Both patches must be rebased on every CEF bump; the build checks their exports, and
  `components.mjs` checks a planted hint.
- Revisit if Chromium verifies hinted CDMs itself, if CEF gains a component policy API,
  or if the maintainers take the proposal above.
