//! Chromium options the user may change (Settings, Chromium): a closed catalog compiled
//! into the browser, never a free-form switch or feature list.
//!
//! chrome://flags is not an option: it does not render in Alloy-style views (CEF 158
//! leaves the tab on `about:blank`), and what it writes, the `Local State` list
//! `browser.enabled_labs_experiments`, is the same channel that let any program of the
//! user turn site isolation off (see `guard::HARDENING_SWITCHES`). Instead, each entry
//! here was chosen by hand: it changes speed, memory, privacy or the look of pages,
//! never weakens a protection, and says what it costs. Everything that does weaken one,
//! and everything the browser itself sets, is listed in [`REFUSED`] with the reason, so
//! the settings can show what cannot be changed and why.
//!
//! Two kinds of control: a Chromium feature (`base::Feature`), which Chromium reads once
//! at startup from `--enable-features` and `--disable-features`, so a change applies at
//! the next start; and a preference of every request context, set at once through
//! `RequestContext::set_preference`. The user's choices live in `settings.json`, which
//! other programs can write: that is acceptable only because nothing in the catalog
//! weakens a protection, and every choice read from the file is checked against it.
//!
//! Pure: the browser process turns [`features`] into its feature switches before CEF
//! starts (not in safe mode) and [`preferences`] into preferences of each context.

use crate::security::guard;
use crate::security::privacy::{self, Pref};
use crate::system::tuning;
use serde::Serialize;
use std::collections::BTreeMap;

/// Where an option is shown in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "ChromiumCategory"))]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Performance,
    Security,
    Rendering,
    WebPlatform,
}

/// What an option is when the user has not chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "ChromiumDefault"))]
#[serde(rename_all = "snake_case")]
pub enum Baseline {
    /// Chromium decides; the browser passes nothing, so it can differ between builds.
    Chromium,
    /// The browser sets it on, or the preference's default value is the `on` one.
    On,
    /// The browser sets it off, or the preference's default value is the `off` one.
    Off,
}

/// How an option reaches Chromium.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// A Chromium feature, enabled or disabled at startup: the change applies at the next
    /// start. The name is a plain feature name, without parameters.
    Feature(&'static str),
    /// A preference set on every request context, at once.
    Preference {
        name: &'static str,
        on: Pref,
        off: Pref,
    },
}

/// One option of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Stable id, kept in `settings.json`.
    pub id: &'static str,
    pub label: &'static str,
    /// What it does and what it costs, in the user's terms.
    pub description: &'static str,
    pub category: Category,
    pub control: Control,
    pub baseline: Baseline,
    /// When the browser sets this feature itself (its memory tuning): what choosing
    /// otherwise undoes. The settings show it next to the option.
    pub overrides: Option<&'static str>,
}

/// The `profile.default_content_setting_values.*` values (`ContentSetting` in
/// `components/content_settings/core/common/content_settings.h`).
const CONTENT_SETTING_ALLOW: i32 = 1;
const CONTENT_SETTING_BLOCK: i32 = 2;

/// Every option the user may change. Feature names were checked against CEF 158's
/// `libcef.so` (each has a `k<Name>` feature constant); what each does was checked as
/// `docs/chromium-flags.md` records, and entries not checked say so there.
pub const CATALOG: &[Entry] = &[
    Entry {
        id: "back-forward-cache",
        label: "Instant back and forward",
        description: "Keeps the page you left alive in memory so Back shows it at once. Every tab then holds two pages",
        category: Category::Performance,
        control: Control::Feature("BackForwardCache"),
        baseline: Baseline::Off,
        overrides: Some("The browser turns this off to save memory; turning it on undoes that"),
    },
    Entry {
        id: "spare-renderer",
        label: "Keep a spare page process ready",
        description: "Starts the next page's process in advance; navigations start a little sooner at the cost of one idle process",
        category: Category::Performance,
        control: Control::Feature("SpareRendererForSitePerProcess"),
        baseline: Baseline::Off,
        overrides: Some(
            "The browser turns this off so no idle process waits; turning it on undoes that",
        ),
    },
    Entry {
        id: "javascript-optimizers",
        label: "Optimize JavaScript",
        description: "Off, pages run JavaScript without V8's optimizing compilers, like Chrome's V8 optimizer setting. Scripts run slower",
        category: Category::Security,
        control: Control::Preference {
            name: "profile.default_content_setting_values.javascript_optimizer",
            on: Pref::Int(CONTENT_SETTING_ALLOW),
            off: Pref::Int(CONTENT_SETTING_BLOCK),
        },
        baseline: Baseline::On,
        overrides: None,
    },
    Entry {
        id: "overlay-scrollbars",
        label: "Overlay scrollbars",
        description: "Thin scrollbars drawn over the page that appear while scrolling, so pages get their full width",
        category: Category::Rendering,
        control: Control::Feature("OverlayScrollbar"),
        baseline: Baseline::Chromium,
        overrides: None,
    },
    Entry {
        id: "webnn",
        label: "Web Neural Network API",
        description: "Lets pages run machine-learning models on the GPU or NPU (navigator.ml). Off in this Chromium unless turned on; on, pages reach more of the graphics stack",
        category: Category::WebPlatform,
        control: Control::Feature("WebMachineLearningNeuralNetwork"),
        baseline: Baseline::Chromium,
        overrides: None,
    },
];

/// Switches, features and chrome://flags entries the settings refuse, grouped by reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "ChromiumRefused"))]
pub struct Refused {
    pub title: &'static str,
    pub reason: &'static str,
    pub names: &'static [&'static str],
}

/// What the settings refuse to change. Lists the browser keeps elsewhere are referenced,
/// not copied, so a new entry there is listed here too; the tests check that everything
/// the browser sets itself is either here or in [`CATALOG`].
pub const REFUSED: &[Refused] = &[
    Refused {
        title: "Sandbox",
        reason: "Runs web content without Chromium's sandbox. Refused on every profile, also for development",
        names: guard::SANDBOX_SWITCHES,
    },
    Refused {
        title: "Startup guard",
        reason: "Debugging channels, code loading, isolation, sandbox, certificate, TLS key logging, traffic redirection and logging switches, like every switch the browser does not accept on your profile. Refused on your profile when the browser starts; allowed only on a throwaway profile for development",
        names: guard::DANGEROUS_SWITCHES,
    },
    Refused {
        title: "Site isolation and secure origins",
        reason: "Lets one site's page share a process with another's, or treats a plain-HTTP site as secure",
        names: &[
            "SitePerProcess",
            "IsolateOrigins",
            "site-isolation-trial-opt-out",
            "unsafely-treat-insecure-origin-as-secure",
            "WebRtcHideLocalIpsWithMdns",
        ],
    },
    Refused {
        title: "Wider attack surface",
        reason: "Exposes graphics drivers or unfinished web APIs that Chromium itself keeps from pages",
        names: &[
            "ignore-gpu-blocklist",
            "enable-unsafe-webgpu",
            "enable-unsafe-swiftshader",
            "enable-experimental-web-platform-features",
        ],
    },
    Refused {
        title: "Google services and ad APIs",
        reason: "The browser turns these off so Chromium contacts no Google service on its own and pages get no ad APIs (Privacy settings and docs/privacy.md)",
        names: privacy::DISABLED_FEATURES,
    },
    Refused {
        title: "Background connections",
        reason: "The browser's switches that stop Chromium's background requests",
        names: privacy::BACKGROUND_SWITCHES,
    },
    Refused {
        title: "Privacy signals",
        reason: "Global Privacy Control follows the Privacy setting through these",
        names: privacy::ENABLED_FEATURES,
    },
    Refused {
        title: "The browser's own tuning",
        reason: "Measured choices the tab governor and the Alloy runtime depend on: the background purge timing, discarding in place, no extensions, FedCM, which crashed the browser, and no keyboard grab for pages that lock the keyboard (ADR 0052)",
        names: &[
            "MemoryPurgeInBackground",
            "WebContentsDiscard",
            "FedCm",
            "SystemKeyboardLock",
            "disable-extensions",
            "disable-component-extensions-with-background-pages",
            "no-experiments",
        ],
    },
];

/// The user's choices by catalog id: on or off. An option not listed is at its baseline.
pub type Choices = BTreeMap<String, bool>;

/// The catalog entry `id`.
pub fn entry(id: &str) -> Option<&'static Entry> {
    CATALOG.iter().find(|e| e.id == id)
}

/// The group that refuses `name`: a switch (leading dashes and a value are ignored), a
/// feature (with or without parameters) or a chrome://flags entry (`name@choice`),
/// compared ignoring ASCII case.
pub fn refusal(name: &str) -> Option<&'static Refused> {
    let bare = name.trim().trim_start_matches('-');
    let bare = bare.split(['=', '@']).next().unwrap_or(bare);
    let bare = tuning::feature_name(bare);
    REFUSED
        .iter()
        .find(|g| g.names.iter().any(|n| n.eq_ignore_ascii_case(bare)))
}

/// The choices kept from `saved` (the `chromium` field of `settings.json`), and a warning
/// for each one dropped: an id that is not in the catalog (written by another program
/// or by a version that had it) is dropped alone.
pub fn restore(saved: &BTreeMap<String, bool>) -> (Choices, Vec<String>) {
    let mut kept = Choices::new();
    let mut warnings = Vec::new();
    for (id, on) in saved {
        if entry(id).is_some() {
            kept.insert(id.clone(), *on);
        } else {
            // The id is shown cut: it comes from a file anyone could write.
            let shown: String = id.chars().take(64).collect();
            warnings.push(match refusal(id) {
                Some(group) => format!(
                    "ignoring the Chromium option {shown:?}: it cannot be changed ({})",
                    group.title
                ),
                None => format!("ignoring the unknown Chromium option {shown:?}"),
            });
        }
    }
    (kept, warnings)
}

/// Whether `entry` is on under `choices`; `None`: Chromium decides.
pub fn state(entry: &Entry, choices: &Choices) -> Option<bool> {
    choices.get(entry.id).copied().or(match entry.baseline {
        Baseline::Chromium => None,
        Baseline::On => Some(true),
        Baseline::Off => Some(false),
    })
}

/// The feature lists to start Chromium with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Features {
    pub enabled: Vec<&'static str>,
    pub disabled: Vec<&'static str>,
}

/// The browser's own feature lists with the user's feature choices applied. A feature
/// the user chose leaves the browser's lists, whatever its parameters there, and goes to
/// the list the user chose: Chromium registers `--disable-features` first, so a feature
/// left in both would stay disabled whatever the user chose. Features the user did not
/// choose keep the browser's setting.
pub fn features(
    choices: &Choices,
    browser_enabled: &[&'static str],
    browser_disabled: &[&'static str],
) -> Features {
    let chosen: Vec<(&'static str, bool)> = CATALOG
        .iter()
        .filter_map(|e| match e.control {
            Control::Feature(name) => choices.get(e.id).map(|on| (name, *on)),
            Control::Preference { .. } => None,
        })
        .collect();
    let keep = |list: &[&'static str]| -> Vec<&'static str> {
        list.iter()
            .copied()
            .filter(|f| !chosen.iter().any(|(n, _)| tuning::feature_name(f) == *n))
            .collect()
    };
    let mut features = Features {
        enabled: keep(browser_enabled),
        disabled: keep(browser_disabled),
    };
    for (name, on) in chosen {
        if on {
            features.enabled.push(name);
        } else {
            features.disabled.push(name);
        }
    }
    features
}

/// Warnings for features the user turned on that the command line already disables
/// (`existing_disabled`, the value of `--disable-features` before the browser adds its
/// own): Chromium registers the disabled list first and the browser keeps the command
/// line's entries, so such a choice cannot take effect at this start. CEF itself puts
/// features there; a CEF version that adds a catalog feature would otherwise make the
/// option do nothing without a word.
pub fn overridden(choices: &Choices, existing_disabled: &str) -> Vec<String> {
    CATALOG
        .iter()
        .filter_map(|e| match e.control {
            Control::Feature(name) if choices.get(e.id) == Some(&true) => Some((e, name)),
            _ => None,
        })
        .filter(|(_, name)| {
            existing_disabled
                .split(',')
                .any(|f| tuning::feature_name(f) == *name)
        })
        .map(|(e, name)| {
            format!(
                "the Chromium option {:?} stays off at this start: the command line disables {name}",
                e.label
            )
        })
        .collect()
}

/// The value of every catalog preference under `choices`, the baseline's for those not
/// chosen, so that going back to the default sets the default value again (Chromium
/// keeps a preference once set).
pub fn preferences(choices: &Choices) -> Vec<(&'static str, Pref)> {
    CATALOG
        .iter()
        .filter_map(|e| match e.control {
            Control::Preference { name, on, off } => Some((
                name,
                if state(e, choices) == Some(false) {
                    off
                } else {
                    on
                },
            )),
            Control::Feature(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::components;
    use crate::workspace::session::Session;

    /// Every feature the browser sets itself, as its startup code passes them.
    fn browser_features() -> Vec<&'static str> {
        tuning::ENABLED_FEATURES
            .iter()
            .chain(tuning::DISABLED_FEATURES)
            .chain(privacy::ENABLED_FEATURES)
            .chain(privacy::DISABLED_FEATURES)
            .chain(&["WebContentsDiscard"])
            .copied()
            .collect()
    }

    fn feature_of(e: &Entry) -> Option<&'static str> {
        match e.control {
            Control::Feature(name) => Some(name),
            Control::Preference { .. } => None,
        }
    }

    fn choices(pairs: &[(&str, bool)]) -> Choices {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn ids_and_controls_are_unique_and_every_entry_is_described() {
        for (i, e) in CATALOG.iter().enumerate() {
            assert!(
                !e.id.is_empty()
                    && e.id
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{}",
                e.id
            );
            assert!(!e.label.is_empty() && !e.description.is_empty(), "{}", e.id);
            for other in &CATALOG[i + 1..] {
                assert_ne!(e.id, other.id);
                assert_ne!(e.control, other.control, "{} and {}", e.id, other.id);
            }
        }
    }

    #[test]
    fn feature_names_cannot_carry_parameters_or_other_features() {
        for name in CATALOG.iter().filter_map(feature_of) {
            assert!(
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric()),
                "{name}"
            );
            assert_eq!(tuning::feature_name(name), name);
        }
    }

    #[test]
    fn nothing_in_the_catalog_is_refused() {
        for e in CATALOG {
            assert!(refusal(e.id).is_none(), "{}", e.id);
            if let Some(name) = feature_of(e) {
                assert!(refusal(name).is_none(), "{name}");
            }
        }
    }

    #[test]
    fn every_switch_the_guard_refuses_is_listed_as_refused() {
        for name in guard::SANDBOX_SWITCHES
            .iter()
            .chain(guard::DANGEROUS_SWITCHES)
        {
            assert!(refusal(name).is_some(), "{name}");
            assert!(refusal(&format!("--{name}=1")).is_some(), "{name}");
            assert!(refusal(&name.to_ascii_uppercase()).is_some(), "{name}");
        }
    }

    #[test]
    fn site_isolation_and_unsafe_flags_are_refused_however_written() {
        for name in [
            "disable-site-isolation-trials",
            "--disable-site-isolation-trials",
            "site-isolation-trial-opt-out@1",
            "SitePerProcess",
            "IsolateOrigins:isolate_origins/https%3A%2F%2Fa.test",
            "*sitePerProcess",
            "disable-web-security",
            "ignore-gpu-blocklist",
            "unsafely-treat-insecure-origin-as-secure=http://a.test",
            "enable-features",
            "disable-features=SitePerProcess",
            "no-sandbox",
        ] {
            assert!(refusal(name).is_some(), "{name}");
        }
    }

    #[test]
    fn every_feature_and_switch_the_browser_sets_is_in_the_catalog_or_refused() {
        for name in browser_features() {
            let name = tuning::feature_name(name);
            let in_catalog = CATALOG.iter().any(|e| feature_of(e) == Some(name));
            assert!(
                in_catalog != refusal(name).is_some(),
                "{name}: in the catalog {in_catalog}, refused {}",
                refusal(name).is_some()
            );
        }
        for switch in tuning::SWITCHES
            .iter()
            .chain(privacy::BACKGROUND_SWITCHES)
            .chain(&[
                components::NO_COMPONENT_UPDATES,
                components::ALLOW_SWITCH,
                components::WIDEVINE_SWITCH,
            ])
            .chain(guard::HARDENING_SWITCHES)
        {
            // Stopping the component updater is a Privacy setting of its own.
            if *switch != components::NO_COMPONENT_UPDATES {
                assert!(refusal(switch).is_some(), "{switch}");
            }
        }
    }

    #[test]
    fn an_option_overrides_the_browser_exactly_when_the_browser_sets_its_feature() {
        let browser = browser_features();
        for e in CATALOG {
            let set_by_browser =
                feature_of(e).is_some_and(|n| browser.iter().any(|f| tuning::feature_name(f) == n));
            assert_eq!(e.overrides.is_some(), set_by_browser, "{}", e.id);
            if set_by_browser {
                // The baseline shows what the browser sets.
                let n = feature_of(e).unwrap();
                let disabled = tuning::DISABLED_FEATURES.contains(&n);
                assert_eq!(
                    e.baseline,
                    if disabled {
                        Baseline::Off
                    } else {
                        Baseline::On
                    },
                    "{}",
                    e.id
                );
            }
        }
    }

    #[test]
    fn without_choices_the_browsers_lists_are_unchanged() {
        let f = features(
            &Choices::new(),
            tuning::ENABLED_FEATURES,
            tuning::DISABLED_FEATURES,
        );
        assert_eq!(f.enabled, tuning::ENABLED_FEATURES);
        assert_eq!(f.disabled, tuning::DISABLED_FEATURES);
    }

    #[test]
    fn every_feature_choice_lands_in_exactly_one_list() {
        let browser_enabled: Vec<&str> = tuning::ENABLED_FEATURES
            .iter()
            .chain(privacy::ENABLED_FEATURES)
            .copied()
            .collect();
        let browser_disabled: Vec<&str> = tuning::DISABLED_FEATURES
            .iter()
            .chain(privacy::DISABLED_FEATURES)
            .copied()
            .collect();
        for e in CATALOG {
            let Some(name) = feature_of(e) else { continue };
            for on in [true, false] {
                let f = features(&choices(&[(e.id, on)]), &browser_enabled, &browser_disabled);
                let count = |list: &[&str]| {
                    list.iter()
                        .filter(|x| tuning::feature_name(x) == name)
                        .count()
                };
                let (want, other) = if on {
                    (&f.enabled, &f.disabled)
                } else {
                    (&f.disabled, &f.enabled)
                };
                assert_eq!(count(want), 1, "{} {on}", e.id);
                assert_eq!(count(other), 0, "{} {on}", e.id);
                // Nothing else of the browser's changes.
                assert_eq!(
                    f.enabled.len() + f.disabled.len(),
                    browser_enabled.len() + browser_disabled.len() + 1
                        - usize::from(
                            browser_enabled
                                .iter()
                                .chain(&browser_disabled)
                                .any(|x| tuning::feature_name(x) == name)
                        ),
                    "{} {on}",
                    e.id
                );
            }
        }
    }

    #[test]
    fn turning_the_back_forward_cache_on_lifts_the_browsers_memory_tuning() {
        let f = features(
            &choices(&[("back-forward-cache", true)]),
            tuning::ENABLED_FEATURES,
            tuning::DISABLED_FEATURES,
        );
        assert!(f.enabled.contains(&"BackForwardCache"));
        assert!(!f.disabled.contains(&"BackForwardCache"));
        assert!(f.disabled.contains(&"SpareRendererForSitePerProcess"));
        assert!(f.disabled.contains(&"FedCm"));
    }

    #[test]
    fn a_feature_with_parameters_in_the_browsers_list_still_leaves_it() {
        let f = features(
            &choices(&[("overlay-scrollbars", false)]),
            &["OverlayScrollbar:mode/x", "Other"],
            &[],
        );
        assert_eq!(f.enabled, ["Other"]);
        assert_eq!(f.disabled, ["OverlayScrollbar"]);
    }

    #[test]
    fn unknown_and_refused_ids_are_dropped_alone_with_a_warning() {
        let saved: BTreeMap<String, bool> = [
            ("back-forward-cache", true),
            ("no-sandbox", true),
            ("SitePerProcess", false),
            ("made-up", true),
            ("javascript-optimizers", false),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect();
        let (kept, warnings) = restore(&saved);
        assert_eq!(
            kept,
            choices(&[
                ("back-forward-cache", true),
                ("javascript-optimizers", false)
            ])
        );
        assert_eq!(warnings.len(), 3);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("no-sandbox") && w.contains("Sandbox"))
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("made-up") && w.contains("unknown"))
        );
    }

    #[test]
    fn a_long_id_is_cut_in_the_warning() {
        let saved: BTreeMap<String, bool> = [("x".repeat(10_000), true)].into_iter().collect();
        let (kept, warnings) = restore(&saved);
        assert!(kept.is_empty());
        assert!(warnings[0].len() < 200);
    }

    #[test]
    fn every_preference_is_always_set_and_follows_the_choice() {
        for e in CATALOG {
            let Control::Preference { name, on, off } = e.control else {
                continue;
            };
            assert_ne!(on, off, "{}", e.id);
            assert_ne!(
                e.baseline,
                Baseline::Chromium,
                "{}: a preference has a default value",
                e.id
            );
            let value = |c: &Choices| {
                preferences(c)
                    .into_iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| v)
            };
            let default = if e.baseline == Baseline::On { on } else { off };
            assert_eq!(value(&Choices::new()), Some(default), "{}", e.id);
            assert_eq!(value(&choices(&[(e.id, true)])), Some(on), "{}", e.id);
            assert_eq!(value(&choices(&[(e.id, false)])), Some(off), "{}", e.id);
        }
    }

    #[test]
    fn no_preference_is_one_the_privacy_choices_set() {
        let session_prefs: Vec<&str> = [
            Session::Default,
            Session::Private { id: 1 },
            Session::Container { id: 2 },
        ]
        .into_iter()
        .flat_map(|s| privacy::context_preferences(&privacy::Choices::default(), s))
        .map(|(n, _)| n)
        .collect();
        for (name, _) in preferences(&Choices::new()) {
            assert!(!session_prefs.contains(&name), "{name}");
        }
    }

    #[test]
    fn a_feature_the_command_line_disables_is_reported_not_silently_lost() {
        let on = choices(&[("overlay-scrollbars", true)]);
        let warnings = overridden(&on, "GlicActorUi, OverlayScrollbar:x/1");
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("OverlayScrollbar") && warnings[0].contains("Overlay scrollbars")
        );
        assert!(overridden(&on, "OverlayScrollbarX,GlicActorUi").is_empty());
        assert!(overridden(&on, "").is_empty());
        // Turned off, the choice holds whatever the command line says.
        let off = choices(&[("overlay-scrollbars", false)]);
        assert!(overridden(&off, "OverlayScrollbar").is_empty());
    }

    #[test]
    fn blocking_the_javascript_optimizers_sets_the_content_setting_to_block() {
        let prefs = preferences(&choices(&[("javascript-optimizers", false)]));
        assert!(prefs.contains(&(
            "profile.default_content_setting_values.javascript_optimizer",
            Pref::Int(2)
        )));
    }
}
