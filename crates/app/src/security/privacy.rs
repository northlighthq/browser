//! Privacy defaults: which of Chromium's own background services stay off, which
//! privacy preferences each request context gets, and the removal of tracking
//! parameters from the addresses of top-level navigations.
//!
//! Chromium, as CEF 158 builds it, contacts Google's servers on its own: component
//! updates, network time, spelling dictionaries, the "AI mode" eligibility check, Safe
//! Browsing list updates and preconnections to the default search engine
//! (`results/privacy-netlog-2026-12-01`). Each one is controlled here by a command-line
//! switch, a disabled feature or a profile preference, chosen in one place so the list
//! can be checked against a recorded audit. The choices that trade security for privacy,
//! the components of Chromium's component updater (the certificate revocation list among
//! them, `security::components`), are an explicit input. Safe Browsing is always off: its list updates were refused (HTTP 400;
//! the request carries a placeholder API key), so it protects nothing. See
//! `docs/privacy.md`.
//!
//! Everything here is pure: the browser process turns the result into switches before
//! CEF starts and into preferences of each request context, and calls
//! [`strip_tracking_parameters`] on the IO thread.

use crate::workspace::session::Session;
use serde::{Deserialize, Serialize};

/// Query parameters that carry a per-click or per-user identifier, removed from the
/// address of a cross-site top-level navigation. Compared ASCII-case-insensitively
/// after decoding `%XX` escapes (as Firefox lowercases names), so `FBCLID` and
/// `fb%63lid` match too.
///
/// Every entry is on at least one of these lists, as published on 2026-12-01: Brave's
/// query filter (`brave/adblock-lists`, `brave-lists/query-filter.json`, global rule),
/// Firefox's query stripping list (Remote Settings collection `query-stripping`) and
/// AdGuard's URL tracking filter (`AdguardFilters`, `TrackParamFilter/sections/
/// general_url.txt`). Site-specific entries of those lists (Instagram's `igshid`,
/// X's `ref_src`) are not included: they need a per-site table.
pub const TRACKING_PARAMETERS: &[&str] = &[
    // Google Ads and DoubleClick click identifiers.
    "gclid",
    "gbraid",
    "wbraid",
    "dclid",
    // Meta, Microsoft Advertising, X, TikTok, Yandex.
    "fbclid",
    "msclkid",
    "twclid",
    "ttclid",
    "yclid",
    // E-mail recipient identifiers: Mailchimp, HubSpot, Marketo, Vero, Oracle Eloqua
    // (AdGuard only), Olytics, MailerLite.
    "mc_eid",
    "_hsenc",
    "_hsmi",
    "__hssc",
    "__hstc",
    "__hsfp",
    "hsctatracking",
    "mkt_tok",
    "vero_id",
    "vero_conv",
    "elqtrackid",
    "oly_anon_id",
    "oly_enc_id",
    "ml_subscriber",
    "ml_subscriber_hash",
    // Other click or session identifiers.
    "__s",
    "_openstat",
    "rb_clickid",
    "s_cid",
    "wickedid",
];

/// Parameter name prefix of Google Analytics campaign parameters (`utm_source`,
/// `utm_medium`, ...). They name a campaign rather than a person but tell the site where
/// a link was shared. Neither Brave nor Firefox removes them; AdGuard removes the six
/// common ones and about 45 others by name. Removing the whole prefix is this browser's
/// choice, behind a setting of its own (`campaign`).
pub const CAMPAIGN_PREFIX: &str = "utm_";

/// The user's privacy choices (Settings, Privacy), kept in `settings.json` as `privacy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(default, deny_unknown_fields)]
pub struct Choices {
    /// Send Global Privacy Control: `Sec-GPC: 1` on every request and
    /// `navigator.globalPrivacyControl` in pages and workers.
    pub gpc: bool,
    /// Send `DNT: 1`. The W3C closed the specification in 2019 and no law refers to it;
    /// it is one more bit for fingerprinting, so it is off unless the user wants it.
    pub do_not_track: bool,
    /// Block cookies and storage of other sites embedded in a page.
    pub block_third_party_cookies: bool,
    /// Which network interfaces WebRTC may use, and so which addresses it can reveal.
    pub webrtc: WebRtc,
    /// The components Chromium's component updater may fetch from Google, each chosen on
    /// its own (`security::components`).
    pub components: crate::security::components::Components,
    /// Check spelling; the dictionary of the page's language is downloaded from Google.
    pub spellcheck: bool,
    /// Remove click and e-mail identifiers ([`TRACKING_PARAMETERS`]) from the address of
    /// a cross-site navigation.
    pub strip_tracking: bool,
    /// Also remove campaign parameters ([`CAMPAIGN_PREFIX`]); only with `strip_tracking`.
    pub strip_campaign: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            gpc: true,
            do_not_track: false,
            block_third_party_cookies: true,
            webrtc: WebRtc::PublicInterfaceOnly,
            components: crate::security::components::Components::default(),
            spellcheck: false,
            strip_tracking: true,
            strip_campaign: true,
        }
    }
}

/// Chromium's WebRTC IP handling policies (`webrtc.ip_handling_policy`,
/// `third_party/blink/common/peerconnection/webrtc_ip_handling_policy.cc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum WebRtc {
    /// Every interface; local addresses are still hidden behind mDNS names.
    All,
    /// Only the interface of the default route: no VPN or second network is revealed.
    PublicInterfaceOnly,
    /// No UDP unless a proxy carries it: no address is revealed, but calls fail
    /// without a proxy that supports UDP.
    ProxyOnly,
}

impl WebRtc {
    pub fn pref_value(self) -> &'static str {
        match self {
            WebRtc::All => "default",
            WebRtc::PublicInterfaceOnly => "default_public_interface_only",
            WebRtc::ProxyOnly => "disable_non_proxied_udp",
        }
    }
}

/// A profile preference value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pref {
    Bool(bool),
    Int(i32),
    Str(&'static str),
}

/// What the browser process adds to its command line before CEF starts. Features are
/// merged into `--disable-features` and `--enable-features` with the values already
/// there (`tuning::merge_features`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Startup {
    pub switches: Vec<&'static str>,
    /// Switches with a value (the components allowed).
    pub valued: Vec<(&'static str, String)>,
    pub disabled_features: Vec<&'static str>,
    pub enabled_features: Vec<&'static str>,
    /// Why the chosen components cannot be had with this libcef, for standard error.
    pub refused: Option<&'static str>,
}

/// Switches that stop background services. None weakens the sandbox, site isolation or
/// certificate checks.
pub const BACKGROUND_SWITCHES: &[&str] = &[
    // Variations seed and translate list fetches, Safe Browsing list updates, the
    // intranet redirect detector's random-host probes, upgrade checks
    // (`chrome/common/chrome_switches.h` and its readers). The Safe Browsing update
    // was observed and refused with HTTP 400; it carries the placeholder key
    // `dummytoken`.
    "disable-background-networking",
    // Reliability beacons sent to Google about Google sites (domain reliability). Not
    // observed: it also needs metrics consent, which CEF never gives.
    "disable-domain-reliability",
];

/// Features disabled to stop background requests and the ad APIs of the Privacy
/// Sandbox.
pub const DISABLED_FEATURES: &[&str] = &[
    // Observed: `clients2.google.com/time/1/current`, at every start, over plain http.
    "NetworkTimeServiceQuerying",
    // Observed: `www.google.com/async/folae`, the "AI mode" eligibility check, at
    // every start.
    "AimEnabled",
    // Optimization guide: hints and model downloads. Its model manifest came through
    // the component updater; the features stop the rest (Brave disables the same).
    "OptimizationHints",
    "OptimizationGuideModelExecution",
    "PredictionModelComponentDelivery",
    // Cast and DIAL discovery on the local network. Not observed (it waits for a cast
    // dialog, which this browser does not have).
    "MediaRouter",
    // Form field type queries to Google. Not observed on the audit pages.
    "AutofillServerCommunication",
    // The PDF viewer's "Save to Google Drive" button, which uploads the document to the
    // Google account signed in to the browser (this browser has none). Disabling the
    // feature removes the button (`pdfSaveToDrive` in the viewer's data).
    "PdfSaveToDrive",
    // Privacy Sandbox APIs still on by default in Chromium 158: Topics, Attribution
    // Reporting, Fenced Frames, Protected Audience. Disabling them removed
    // `document.browsingTopics`, `attributionSrc` and `HTMLFencedFrameElement` from
    // pages (fixture probe).
    "BrowsingTopics",
    "ConversionMeasurement",
    "FencedFrames",
    "Fledge",
    "AdInterestGroupAPI",
    "PrivacySandboxAdsAPIsOverride",
];

/// Features enabled so that Global Privacy Control follows a per-profile preference
/// (`universal_optout.enabled`, see [`context_preferences`]). Without the preference set
/// nothing is sent. `GlobalPrivacyControlForce` would ignore the preference; Chromium
/// keeps it for tests only.
pub const ENABLED_FEATURES: &[&str] = &["GlobalPrivacyControlApi", "UniversalOptOutSettings"];

/// The command-line part of `choices`, on a libcef that has the patch choosing
/// components (`patched`) or not (`security::components::plan`).
pub fn startup(choices: &Choices, patched: bool) -> Startup {
    let components = crate::security::components::plan(&choices.components, patched);
    let mut switches = BACKGROUND_SWITCHES.to_vec();
    switches.extend(components.switches);
    Startup {
        switches,
        valued: components.valued,
        disabled_features: DISABLED_FEATURES.to_vec(),
        enabled_features: ENABLED_FEATURES.to_vec(),
        refused: components.refused,
    }
}

/// Preferences that are the same for every choice and every session.
pub const FIXED_PREFERENCES: &[(&str, Pref)] = &[
    // Safe Browsing's list update was refused (HTTP 400, placeholder API key), so it
    // protects nothing and only tells Google that the browser runs.
    ("safebrowsing.enabled", Pref::Bool(false)),
    // Observed: preconnections to the default search engine (`www.google.com`) at
    // start and after each navigation. 2 is "never predict".
    ("net.network_prediction_options", Pref::Int(2)),
    // Hyperlink auditing (`<a ping>`): a request to a tracker on every link click.
    ("enable_a_ping", Pref::Bool(false)),
    // No translate offer, so no translate requests.
    ("translate.enabled", Pref::Bool(false)),
    // Misspelled words are never sent to Google's spelling service.
    ("spellcheck.use_spelling_service", Pref::Bool(false)),
    // Chromium's own history database (`Default/History`) recorded visited addresses
    // on disk; the browser keeps its history in memory (`docs/adr/0003-*`).
    ("history.saving_disabled", Pref::Bool(true)),
    // Chromium's form history (Autocomplete) kept typed user names in plain form in
    // `Web Data` (`docs/adr/0014-*`); saved logins are the browser's own.
    ("autofill.profile_enabled", Pref::Bool(false)),
    // Privacy Sandbox preferences, explicitly off; Related Website Sets is on by
    // default and lets listed sites share cookies.
    ("privacy_sandbox.m1.topics_enabled", Pref::Bool(false)),
    ("privacy_sandbox.m1.fledge_enabled", Pref::Bool(false)),
    (
        "privacy_sandbox.m1.ad_measurement_enabled",
        Pref::Bool(false),
    ),
    (
        "privacy_sandbox.first_party_sets_enabled",
        Pref::Bool(false),
    ),
];

/// `profile.cookie_controls_mode` values (`components/content_settings/core/browser/
/// cookie_settings.h`).
const COOKIES_ALLOW_THIRD_PARTY: i32 = 0;
const COOKIES_BLOCK_THIRD_PARTY: i32 = 1;

/// The preferences of the request context of `session`. A private session always sends
/// GPC and blocks third-party cookies, whatever the choices: it exists to share less.
pub fn context_preferences(choices: &Choices, session: Session) -> Vec<(&'static str, Pref)> {
    let private = matches!(session, Session::Private { .. });
    let mut prefs = FIXED_PREFERENCES.to_vec();
    prefs.extend([
        (
            "universal_optout.enabled",
            Pref::Bool(choices.gpc || private),
        ),
        ("enable_do_not_track", Pref::Bool(choices.do_not_track)),
        (
            "profile.cookie_controls_mode",
            Pref::Int(if choices.block_third_party_cookies || private {
                COOKIES_BLOCK_THIRD_PARTY
            } else {
                COOKIES_ALLOW_THIRD_PARTY
            }),
        ),
        (
            "webrtc.ip_handling_policy",
            Pref::Str(choices.webrtc.pref_value()),
        ),
        (
            "browser.enable_spellchecking",
            Pref::Bool(choices.spellcheck),
        ),
    ]);
    prefs
}

/// Files of Chromium's history database in a profile directory. With
/// `history.saving_disabled` it holds no visited address, but Chromium still records
/// every download there (URL and target path; observed with `sqlite3`), and CEF has no
/// way to mark a download as not to be kept. The browser removes the files before CEF
/// starts and after it shut down, so a download's record lasts for the session at most
/// (`docs/adr/0003-*`).
pub const CHROMIUM_HISTORY_FILES: &[&str] = &["History", "History-journal"];

/// Chromium's per-site records in a context's `Preferences` file (its content settings
/// registry's names): a list of the sites visited, kept on disk although the browser's
/// history is memory-only (`docs/adr/0003-*`). Chromium 158 has no switch, feature or
/// preference that stops recording them, so the browser empties them when a context is
/// ready and again before CEF shuts down, and takes them out of the files before CEF
/// starts and after it shut down ([`remove_site_records`]).
pub const CHROMIUM_SITE_RECORDS: &[&str] = &[
    // A score per visited origin, raised by navigations and input (observed after one
    // visit with clicks and key presses).
    "profile.content_settings.exceptions.site_engagement",
    // Visits and media playbacks per origin, recorded for every visit whether or not
    // the page played anything (observed).
    "profile.content_settings.exceptions.media_engagement",
    // The client hints each origin asked for with `Accept-CH` (observed), kept so the
    // first request of a later visit carries them; emptied, a site asks again.
    "profile.content_settings.exceptions.client_hints",
    // The directory last picked in a file chooser opened by the File System Access API,
    // per origin (observed after a site's `showOpenFilePicker`): a visited site with a
    // local path. Emptied, the chooser opens at its default directory.
    "profile.content_settings.exceptions.file_system_access_chooser_data",
    // The same chooser's last picked directory per origin, kept alongside the above
    // (observed together with it).
    "profile.content_settings.exceptions.file_system_last_picked_directory",
];

/// The preferences of a new profile, as the JSON of Chromium's `Preferences` file:
/// dotted names become nested objects. Some services read their preference once, when
/// the profile is created, before `set_preference` can reach them (the spelling
/// dictionary was downloaded at the first start although `browser.enable_spellchecking`
/// was set at once), so a profile that has no `Preferences` file yet gets this one.
pub fn first_run_preferences(prefs: &[(&str, Pref)]) -> serde_json::Value {
    let mut root = serde_json::Map::new();
    for (name, value) in prefs {
        let value = match *value {
            Pref::Bool(b) => serde_json::Value::from(b),
            Pref::Int(i) => serde_json::Value::from(i),
            Pref::Str(s) => serde_json::Value::from(s),
        };
        let parts: Vec<&str> = name.split('.').collect();
        insert(&mut root, &parts, value);
    }
    serde_json::Value::Object(root)
}

/// Takes Chromium's per-site records (`CHROMIUM_SITE_RECORDS`) out of the JSON of a
/// `Preferences` file; Chromium reads a missing record as an empty one. Returns whether
/// anything was taken out. Everything else, remembered answers included, stays.
///
/// Emptying the records through CEF is not enough: Chromium's chooser permissions keep
/// a copy of each origin they touched in memory and write it back, as a record with no
/// objects that still names the origin, whenever a save of theirs is due, also while
/// the profile shuts down after the browser's last clear
/// (`components/permissions/object_permission_context_base.cc`:
/// `RevokeObjectPermissions` keeps the origin's entry, `FlushScheduledSaveSettingsCalls`
/// runs from `Shutdown` and the destructor). The file is therefore cleaned once no
/// writer is left.
pub fn remove_site_records(prefs: &mut serde_json::Value) -> bool {
    let mut removed = false;
    for name in CHROMIUM_SITE_RECORDS {
        let parts: Vec<&str> = name.split('.').collect();
        let Some((last, parents)) = parts.split_last() else {
            continue;
        };
        let parent = parents
            .iter()
            .try_fold(&mut *prefs, |node, part| node.get_mut(*part));
        if let Some(map) = parent.and_then(serde_json::Value::as_object_mut) {
            removed |= map.remove(*last).is_some();
        }
    }
    removed
}

/// Puts `value` at the path `parts` of `node`. A name that is also a prefix of another
/// (none in Chromium's preferences) is skipped rather than overwritten.
fn insert(
    node: &mut serde_json::Map<String, serde_json::Value>,
    parts: &[&str],
    value: serde_json::Value,
) {
    match parts {
        [] => {}
        [last] => {
            node.entry(last.to_string()).or_insert(value);
        }
        [first, rest @ ..] => {
            let entry = node
                .entry(first.to_string())
                .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
            if let Some(map) = entry.as_object_mut() {
                insert(map, rest, value);
            }
        }
    }
}

/// Longest address processed. Chromium refuses longer URLs (`url::kMaxURLChars`, 2 MiB).
pub const MAX_URL_LEN: usize = 2 * 1024 * 1024;

/// How a top-level navigation came about, as the request handler knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Navigation {
    /// The main frame of a tab (never a subframe, a subresource or a download).
    pub top_level: bool,
    /// The page that started it belongs to another site (registrable domain) than the
    /// destination, or nothing started it (typed, pasted, opened from another program).
    pub cross_site: bool,
}

/// Whether tracking parameters are removed from this navigation. Only cross-site
/// top-level navigations: a site's own links may use the same names for its own needs
/// (Brave's query filter also strips only cross-site requests, and also strips when
/// nothing started the navigation), and subresources are left to the filter lists.
/// `enabled` is the setting, already resolved for the site.
pub fn strips(enabled: bool, navigation: Navigation) -> bool {
    enabled && navigation.top_level && navigation.cross_site
}

/// `url` without its tracking parameters, and without its campaign parameters when
/// `campaign`, or `None` when nothing is removed (or the address is not http(s), or too
/// long). The scheme, host, path, the other parameters (with their order and encoding)
/// and the fragment are kept byte for byte.
pub fn strip_tracking_parameters(url: &str, campaign: bool) -> Option<String> {
    if url.len() > MAX_URL_LEN || !is_http(url) {
        return None;
    }
    // In an http(s) URL the fragment starts at the first `#`, and the query at the first
    // `?` before it (WHATWG URL parsing: neither character can appear in the authority
    // or the path unescaped).
    let (before_fragment, fragment) = match url.find('#') {
        Some(i) => url.split_at(i),
        None => (url, ""),
    };
    let (base, query) = before_fragment.split_once('?')?;
    let mut kept = Vec::new();
    let mut removed = false;
    for pair in query.split('&') {
        let name = pair.split_once('=').map_or(pair, |(n, _)| n);
        if is_tracking_parameter(name, campaign) {
            removed = true;
        } else {
            kept.push(pair);
        }
    }
    if !removed {
        return None;
    }
    let mut out = String::with_capacity(url.len());
    out.push_str(base);
    // Empty pieces (`a=1&&b=2`) are kept as they were; only a query left with nothing
    // at all loses its `?`.
    if kept.iter().any(|p| !p.is_empty()) {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    out.push_str(fragment);
    Some(out)
}

fn is_http(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && rest.starts_with("//")
}

/// Whether a raw (still escaped) parameter name is a tracking parameter.
fn is_tracking_parameter(raw: &str, campaign: bool) -> bool {
    // `+` means a space in form-encoded names; no tracking parameter contains one.
    let Some(name) = percent_decode_ascii(raw) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    TRACKING_PARAMETERS.contains(&name.as_str())
        || (campaign && name.len() > CAMPAIGN_PREFIX.len() && name.starts_with(CAMPAIGN_PREFIX))
}

/// Decodes `%XX` escapes of a parameter name. `None` when the result is not ASCII or an
/// escape is malformed: such a name is not on any list and is left alone.
fn percent_decode_ascii(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            let hex = raw.get(i + 1..i + 3)?;
            let value = u8::from_str_radix(hex, 16).ok()?;
            if !value.is_ascii() {
                return None;
            }
            out.push(char::from(value));
            i += 3;
        } else if b.is_ascii() {
            out.push(char::from(b));
            i += 1;
        } else {
            return None;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSIONS: [Session; 3] = [
        Session::Default,
        Session::Private { id: 1 },
        Session::Container { id: 2 },
    ];

    fn pref(prefs: &[(&'static str, Pref)], name: &str) -> Pref {
        let found: Vec<_> = prefs.iter().filter(|(n, _)| *n == name).collect();
        assert_eq!(found.len(), 1, "{name} set {} times", found.len());
        found[0].1
    }

    #[test]
    fn component_updates_are_off_unless_chosen() {
        use crate::security::components::{Components, NO_COMPONENT_UPDATES};
        for patched in [false, true] {
            let off = startup(&Choices::default(), patched);
            assert!(off.switches.contains(&NO_COMPONENT_UPDATES));
            let on = startup(
                &Choices {
                    components: Components {
                        crl_set: true,
                        ..Components::default()
                    },
                    ..Choices::default()
                },
                patched,
            );
            // A stock libcef would bring every component: it gets none.
            assert_eq!(on.switches.contains(&NO_COMPONENT_UPDATES), !patched);
            assert_eq!(on.refused.is_some(), !patched);
            for s in BACKGROUND_SWITCHES {
                assert!(on.switches.contains(s) && off.switches.contains(s), "{s}");
            }
        }
    }

    #[test]
    fn no_switch_weakens_chromium_protections() {
        // The sandbox, site isolation and certificate switches refused by `guard`.
        const WEAKENING: &[&str] = &[
            "no-sandbox",
            "single-process",
            "disable-web-security",
            "disable-site-isolation-trials",
            "ignore-certificate-errors",
            "allow-running-insecure-content",
            "disable-features",
            "enable-features",
        ];
        let every = Choices {
            components: crate::security::components::Components {
                crl_set: true,
                pki_metadata: true,
                hyphenation: true,
                widevine: true,
            },
            ..Choices::default()
        };
        let all = [true, false]
            .into_iter()
            .flat_map(|patched| {
                startup(&every, patched)
                    .switches
                    .into_iter()
                    .chain(startup(&Choices::default(), patched).switches)
            })
            .collect::<Vec<_>>();
        for s in all {
            assert!(!WEAKENING.contains(&s), "{s}");
            assert!(!s.starts_with('-') && !s.contains('='), "{s}");
        }
    }

    #[test]
    fn features_are_listed_once_and_never_both_enabled_and_disabled() {
        let s = startup(&Choices::default(), true);
        for f in &s.disabled_features {
            assert!(!s.enabled_features.contains(f), "{f}");
            assert_eq!(
                s.disabled_features.iter().filter(|x| *x == f).count(),
                1,
                "{f}"
            );
            assert!(!f.contains(',') && !f.is_empty(), "{f}");
        }
        for f in &s.enabled_features {
            assert_eq!(
                s.enabled_features.iter().filter(|x| *x == f).count(),
                1,
                "{f}"
            );
        }
        // The test-only switch that ignores the user's choice is never used.
        assert!(!s.enabled_features.contains(&"GlobalPrivacyControlForce"));
    }

    #[test]
    fn every_session_gets_every_preference_exactly_once() {
        for session in SESSIONS {
            let prefs = context_preferences(&Choices::default(), session);
            for (name, _) in &prefs {
                pref(&prefs, name);
            }
            for (name, value) in FIXED_PREFERENCES {
                assert_eq!(pref(&prefs, name), *value, "{name}");
            }
        }
    }

    #[test]
    fn gpc_and_dnt_follow_the_choices_outside_private_sessions() {
        for gpc in [false, true] {
            for dnt in [false, true] {
                let choices = Choices {
                    gpc,
                    do_not_track: dnt,
                    ..Choices::default()
                };
                for session in [Session::Default, Session::Container { id: 3 }] {
                    let prefs = context_preferences(&choices, session);
                    assert_eq!(pref(&prefs, "universal_optout.enabled"), Pref::Bool(gpc));
                    assert_eq!(pref(&prefs, "enable_do_not_track"), Pref::Bool(dnt));
                }
            }
        }
    }

    #[test]
    fn private_sessions_always_send_gpc_and_block_third_party_cookies() {
        let lax = Choices {
            gpc: false,
            block_third_party_cookies: false,
            ..Choices::default()
        };
        let prefs = context_preferences(&lax, Session::Private { id: 9 });
        assert_eq!(pref(&prefs, "universal_optout.enabled"), Pref::Bool(true));
        assert_eq!(pref(&prefs, "profile.cookie_controls_mode"), Pref::Int(1));
        let prefs = context_preferences(&lax, Session::Default);
        assert_eq!(pref(&prefs, "universal_optout.enabled"), Pref::Bool(false));
        assert_eq!(pref(&prefs, "profile.cookie_controls_mode"), Pref::Int(0));
    }

    #[test]
    fn webrtc_policies_use_chromiums_names() {
        for (policy, name) in [
            (WebRtc::All, "default"),
            (WebRtc::PublicInterfaceOnly, "default_public_interface_only"),
            (WebRtc::ProxyOnly, "disable_non_proxied_udp"),
        ] {
            let choices = Choices {
                webrtc: policy,
                ..Choices::default()
            };
            let prefs = context_preferences(&choices, Session::Default);
            assert_eq!(pref(&prefs, "webrtc.ip_handling_policy"), Pref::Str(name));
        }
    }

    #[test]
    fn defaults_share_the_least() {
        let d = Choices::default();
        assert!(d.gpc && d.block_third_party_cookies && !d.spellcheck);
        assert_eq!(
            d.components,
            crate::security::components::Components::default()
        );
        assert!(!d.do_not_track);
        assert_eq!(d.webrtc, WebRtc::PublicInterfaceOnly);
    }

    #[test]
    fn first_run_preferences_nest_every_preference_once() {
        let prefs = context_preferences(&Choices::default(), Session::Default);
        let json = first_run_preferences(&prefs);
        for (name, value) in &prefs {
            let mut node = &json;
            for part in name.split('.') {
                node = node.get(part).unwrap_or_else(|| panic!("{name} missing"));
            }
            let expected = match *value {
                Pref::Bool(b) => serde_json::Value::from(b),
                Pref::Int(i) => serde_json::Value::from(i),
                Pref::Str(s) => serde_json::Value::from(s),
            };
            assert_eq!(*node, expected, "{name}");
        }
        assert_eq!(json["browser"]["enable_spellchecking"], false);
        assert_eq!(json["universal_optout"]["enabled"], true);
    }

    #[test]
    fn a_name_that_is_a_prefix_of_another_does_not_overwrite_it() {
        let json = first_run_preferences(&[
            ("a.b", Pref::Bool(true)),
            ("a.b.c", Pref::Int(1)),
            ("a", Pref::Int(2)),
        ]);
        assert_eq!(json["a"]["b"], true);
    }

    /// A `Preferences` file as Chromium leaves it after a session: every site record
    /// naming a visited origin (the chooser's one with no objects left, as Chromium
    /// writes it back at shutdown), a remembered answer and unrelated preferences.
    fn preferences_with_records() -> serde_json::Value {
        let mut prefs = serde_json::json!({
            "browser": { "enable_spellchecking": false },
            "profile": { "content_settings": { "exceptions": {
                "notifications": { "https://remembered.example:443,*": { "setting": 2 } },
            } } },
        });
        for name in CHROMIUM_SITE_RECORDS {
            let mut node = &mut prefs;
            for part in name.split('.') {
                node = node
                    .as_object_mut()
                    .unwrap()
                    .entry(part)
                    .or_insert_with(|| serde_json::json!({}));
            }
            *node = serde_json::json!({
                "http://127.0.0.1:35353,*": {
                    "last_modified": "13440989930180061",
                    "setting": { "chosen-objects": [] },
                },
            });
        }
        prefs
    }

    #[test]
    fn every_site_record_is_taken_out_of_the_preferences_file() {
        let mut prefs = preferences_with_records();
        assert!(remove_site_records(&mut prefs));
        let exceptions = &prefs["profile"]["content_settings"]["exceptions"];
        for name in CHROMIUM_SITE_RECORDS {
            let last = name.rsplit('.').next().unwrap();
            assert!(exceptions.get(last).is_none(), "{name} stayed");
        }
        assert!(!prefs.to_string().contains("127.0.0.1"), "{prefs}");
    }

    #[test]
    fn remembered_answers_and_other_preferences_stay() {
        let mut prefs = preferences_with_records();
        remove_site_records(&mut prefs);
        assert_eq!(
            prefs["profile"]["content_settings"]["exceptions"]["notifications"],
            serde_json::json!({ "https://remembered.example:443,*": { "setting": 2 } })
        );
        assert_eq!(prefs["browser"]["enable_spellchecking"], false);
    }

    #[test]
    fn preferences_without_site_records_are_left_as_they_are() {
        for json in [
            serde_json::json!({}),
            serde_json::json!({ "profile": 3 }),
            serde_json::json!({ "profile": { "content_settings": [] } }),
            serde_json::json!({ "profile": { "content_settings": { "exceptions": {
                "notifications": { "https://a.example:443,*": { "setting": 1 } },
            } } } }),
            serde_json::json!([1, 2]),
        ] {
            let mut prefs = json.clone();
            assert!(!remove_site_records(&mut prefs), "{json}");
            assert_eq!(prefs, json);
        }
    }

    #[test]
    fn one_site_record_alone_is_taken_out() {
        for name in CHROMIUM_SITE_RECORDS {
            let mut prefs = serde_json::json!({});
            let mut node = &mut prefs;
            for part in name.split('.') {
                node = node
                    .as_object_mut()
                    .unwrap()
                    .entry(part)
                    .or_insert_with(|| serde_json::json!({}));
            }
            *node = serde_json::json!({ "http://localhost:1,*": {} });
            assert!(remove_site_records(&mut prefs), "{name}");
            assert!(!prefs.to_string().contains("localhost"), "{name}: {prefs}");
        }
    }

    /// Tracking and campaign parameters both removed.
    fn strip(url: &str) -> Option<String> {
        strip_tracking_parameters(url, true)
    }

    #[test]
    fn removes_every_listed_parameter() {
        for p in TRACKING_PARAMETERS {
            let url = format!("https://shop.example/item?id=7&{p}=abc123#reviews");
            assert_eq!(
                strip(&url).as_deref(),
                Some("https://shop.example/item?id=7#reviews"),
                "{p}"
            );
        }
    }

    #[test]
    fn removes_campaign_parameters_by_prefix() {
        assert_eq!(
            strip("https://news.example/a?utm_source=x&utm_medium=email&utm_campaign=y&page=2")
                .as_deref(),
            Some("https://news.example/a?page=2")
        );
    }

    #[test]
    fn campaign_parameters_stay_when_their_setting_is_off() {
        let url = "https://news.example/a?utm_source=x&gclid=1";
        assert_eq!(
            strip_tracking_parameters(url, false).as_deref(),
            Some("https://news.example/a?utm_source=x")
        );
        assert_eq!(
            strip_tracking_parameters("https://news.example/a?utm_source=x", false),
            None
        );
    }

    #[test]
    fn the_prefix_alone_is_not_a_parameter_name() {
        assert_eq!(strip("https://a.example/?utm_=1"), None);
    }

    #[test]
    fn leaves_urls_without_tracking_parameters_alone() {
        for url in [
            "https://a.example/",
            "https://a.example/?q=gclid",
            "https://a.example/?gclidx=1&xgclid=2",
            "https://a.example/search?q=fbclid%3D1",
            "https://a.example/#fbclid=1",
            "https://a.example/path/fbclid=1",
        ] {
            assert_eq!(strip(url), None, "{url}");
        }
    }

    #[test]
    fn drops_the_question_mark_when_nothing_is_left() {
        assert_eq!(
            strip("https://a.example/p?fbclid=1").as_deref(),
            Some("https://a.example/p")
        );
        assert_eq!(
            strip("https://a.example/p?fbclid=1#top").as_deref(),
            Some("https://a.example/p#top")
        );
    }

    #[test]
    fn keeps_other_parameters_in_order_and_encoding() {
        assert_eq!(
            strip("https://a.example/?b=%2F&gclid=1&a=x+y&c").as_deref(),
            Some("https://a.example/?b=%2F&a=x+y&c")
        );
    }

    #[test]
    fn keeps_empty_pieces_between_other_parameters() {
        assert_eq!(
            strip("https://a.example/?a=1&&gclid=2&b=3").as_deref(),
            Some("https://a.example/?a=1&&b=3")
        );
    }

    #[test]
    fn matches_odd_casing_and_escaped_names() {
        for name in [
            "FBCLID",
            "FbClId",
            "fb%63lid",
            "%66%62%63%6C%69%64",
            "UTM_Source",
        ] {
            let url = format!("https://a.example/?{name}=1&k=v");
            assert_eq!(
                strip(&url).as_deref(),
                Some("https://a.example/?k=v"),
                "{name}"
            );
        }
    }

    #[test]
    fn removes_repeated_and_valueless_parameters() {
        assert_eq!(
            strip("https://a.example/?gclid&gclid=1&gclid=2&x=1").as_deref(),
            Some("https://a.example/?x=1")
        );
    }

    #[test]
    fn malformed_or_non_ascii_escapes_are_not_matched() {
        for url in [
            "https://a.example/?fbcl%=1",
            "https://a.example/?fbcl%6=1",
            "https://a.example/?fbcl%zz=1",
            "https://a.example/?fbcl%C3%ADd=1",
            "https://a.example/?fbclíd=1",
        ] {
            assert_eq!(strip(url), None, "{url}");
        }
    }

    #[test]
    fn only_http_and_https_addresses_are_touched() {
        for url in [
            "ftp://a.example/?gclid=1",
            "file:///tmp/x?gclid=1",
            "data:text/html,?gclid=1",
            "javascript:void(0)//?gclid=1",
            "about:blank?gclid=1",
            "https:a.example/?gclid=1",
            "",
            "?gclid=1",
        ] {
            assert_eq!(strip(url), None, "{url}");
        }
        assert_eq!(
            strip("HTTP://a.example/?gclid=1").as_deref(),
            Some("HTTP://a.example/")
        );
    }

    #[test]
    fn a_question_mark_in_the_fragment_is_not_a_query() {
        assert_eq!(strip("https://a.example/#x?gclid=1"), None);
        assert_eq!(
            strip("https://a.example/?gclid=1#x?gclid=2").as_deref(),
            Some("https://a.example/#x?gclid=2")
        );
    }

    #[test]
    fn credentials_ports_and_ipv6_hosts_are_kept() {
        assert_eq!(
            strip("https://u:p@[2001:db8::1]:8443/a?fbclid=1&x=2").as_deref(),
            Some("https://u:p@[2001:db8::1]:8443/a?x=2")
        );
    }

    #[test]
    fn oversized_addresses_are_left_alone() {
        let url = format!("https://a.example/?gclid=1&x={}", "a".repeat(MAX_URL_LEN));
        assert_eq!(strip(&url), None);
        let url = format!("https://a.example/?gclid=1&x={}", "a".repeat(1000));
        assert!(strip(&url).is_some());
    }

    #[test]
    fn every_listed_name_is_lowercase_ascii_without_separators() {
        for p in TRACKING_PARAMETERS.iter().chain([&CAMPAIGN_PREFIX]) {
            assert!(!p.is_empty());
            assert!(
                p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "{p}"
            );
        }
    }

    #[test]
    fn strips_only_cross_site_top_level_navigations_when_enabled() {
        let nav = |top_level, cross_site| Navigation {
            top_level,
            cross_site,
        };
        assert!(strips(true, nav(true, true)));
        assert!(!strips(true, nav(true, false)));
        assert!(!strips(true, nav(false, true)));
        assert!(!strips(false, nav(true, true)));
    }
}
