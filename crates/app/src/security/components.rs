//! Which of Chromium's components the browser lets Chromium's component updater fetch
//! from Google, and the switches that tell libcef.
//!
//! CEF 158 registers about twenty components with the component updater; with the
//! updater on, every one of them is checked for at start, a minute later and then every
//! five hours, and downloaded (`docs/privacy.md`). Most serve features this browser
//! does not have or turned off. The user chooses each useful one here, all off by
//! default; the others are never registered (ADR 0078).
//!
//! Only a libcef with the project's patch (`patches/chromium/component-allowlist.patch`
//! with `patches/cef/optional-components.patch`) can register some components and not
//! others: it reads the list from [`ALLOW_SWITCH`]. A stock libcef registers all of them
//! whenever the updater runs, so there the updater stays off whatever is chosen, and the
//! browser says so (fail closed: a choice of one component never brings twenty).
//!
//! Pure: the browser process turns [`plan`] into switches before CEF starts.

use serde::{Deserialize, Serialize};

/// Switch that stops the component updater (`chrome/browser/chrome_browser_main.cc`).
pub const NO_COMPONENT_UPDATES: &str = "disable-component-update";

/// Switch whose value lists, separated by commas, the only components the patched
/// libcef registers with the component updater (`CrxUpdateService::RegisterComponent`
/// refuses the others). A stock libcef ignores it.
pub const ALLOW_SWITCH: &str = "allowed-components";

/// Switch that lets the patched libcef load a Widevine CDM, and only one Google signed
/// (`security::widevine`). Without it the patched libcef ignores the CDM hint file and
/// every CDM directory. A stock libcef ignores the switch and loads whatever the hint
/// names (see `security::widevine`).
pub const WIDEVINE_SWITCH: &str = "allow-widevine-cdm";

/// The components the user may choose, all off by default (`Settings`, Privacy).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(default, deny_unknown_fields)]
pub struct Components {
    /// The certificate revocation list (CRLSet): certificates and keys Google revoked or
    /// blocked, checked by the network service on every TLS connection.
    pub crl_set: bool,
    /// Certificate pins of high-value sites and the Certificate Transparency log list.
    pub pki_metadata: bool,
    /// Hyphenation dictionaries for `hyphens: auto` in pages.
    pub hyphenation: bool,
    /// The Widevine CDM, which plays protected video (Netflix and similar).
    pub widevine: bool,
}

/// One component the user may choose.
#[derive(Debug, Clone, Copy)]
pub struct Component {
    /// The component's CRX id: the first 16 bytes of the SHA-256 of its publisher key,
    /// each nibble written as a letter `a`-`p`.
    pub id: &'static str,
    /// Whether `components` has it on.
    pub chosen: fn(&Components) -> bool,
}

/// Every component the user may choose, with the id CEF 158 registers it under
/// (`chrome/browser/component_updater/*_component_installer.cc`; the ids were also
/// observed in update requests and in `component_crx_cache/metadata.json`).
pub const CHOOSABLE: &[Component] = &[
    Component {
        id: "hfnkpimlhhgieaddgfemjhofmfblmnib",
        chosen: |c| c.crl_set,
    },
    Component {
        id: "efniojlnjndmcbiieegkicadnoecjjef",
        chosen: |c| c.pki_metadata,
    },
    Component {
        id: "jamhcnnkihinmdlkakkaopbjbbcngflc",
        chosen: |c| c.hyphenation,
    },
    Component {
        id: crate::security::widevine::WIDEVINE_ID,
        chosen: |c| c.widevine,
    },
];

/// Components CEF 158 registers that this browser never lets the updater fetch, with
/// the reason (ADR 0078 has the full table). They are left out by [`ALLOW_SWITCH`],
/// which lists only chosen ones; this list exists so that a test checks none of them
/// can ever be allowed, and as the record of what was examined.
#[cfg(test)]
pub const NEVER: &[(&str, &str)] = &[
    // Chrome's "actor" (an AI agent acting in pages): no such feature here.
    ("ninodabcejpeglfjbkhdplaoglpcbffj", "ActorSafetyLists"),
    // Autofill's payment amount extraction; Chromium's autofill is off.
    (
        "hajigopbbjhghbfimgkfmpenfkclmohk",
        "AmountExtractionHeuristicRegexes",
    ),
    // Captcha provider list for Chrome's agent and metrics.
    ("pficcddpglkpaaihklmahepgjmefdnom", "CaptchaProviders"),
    // Sites with abusive notification prompts; notifications are always denied here.
    ("ggkkehgbnfjpeggfpleeakpidbkibbmn", "Crowd Deny"),
    // Download danger ratings; Alloy-style downloads skip Chrome's danger checks
    // (`CefDownloadManagerDelegateImpl::DetermineDownloadTarget`).
    ("khaoiebndkojlmppeemjhbpbandiljpe", "FileTypePolicies"),
    // Media engagement preload list: lets listed sites autoplay with sound.
    ("laoigpblnllgcgjnjnllmfolckpjlhki", "MEIPreload"),
    // On-device model for Chrome's omnibox; the address bar here is the browser's own.
    (
        "obedbbhbpmojnkanicioggnmelmoomoc",
        "OnDeviceHeadSuggestModel",
    ),
    // Optimization guide models; the optimization guide is disabled (`privacy`).
    (
        "ceofaddefefcbblgcgnibnonglccbfja",
        "OptimizationGuideModelsManifest",
    ),
    // Privacy Sandbox attestations; its APIs are disabled (`privacy`).
    (
        "niikhdgajlphfehepabhhblakbdgeefj",
        "PrivacySandboxAttestationsPreloaded",
    ),
    // Look-alike domain tips for a bubble of Chrome's UI, which Alloy-style views lack.
    ("jflookgnkcckhobaglndicnbbgbonegd", "SafetyTips"),
    // Data for Chrome's certificate error interstitial; errors show the browser's page.
    ("giekcmmlnklenlaomppkphknjmnnpneh", "SSLErrorAssistant"),
    // Ad filtering on sites Safe Browsing flags; Safe Browsing is off, the shield blocks.
    ("gcmjkmgdlgnkkcocmoeiminaijmmjnii", "Subresource Filter"),
    // Private State Token issuers' keys: they would let listed issuers mark the user.
    (
        "kiabhabjdbkjdpjbpigfodbdjmbglcoo",
        "TrustTokenKeyCommitments",
    ),
    // Text-to-speech engine for Chrome's reading mode.
    ("bjbcblmdcnggnibecjikpoljcgkbgphl", "WasmTtsEngine"),
    // Password strength data for Chrome's password manager; passwords are the browser's.
    ("ojhpjlocmbogdgmfpkhlaaeamibhnphh", "ZxcvbnData"),
];

/// What the browser process adds to its command line for the user's components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Switches without a value.
    pub switches: Vec<&'static str>,
    /// Switches with a value.
    pub valued: Vec<(&'static str, String)>,
    /// Why the choices cannot be applied, for standard error and Settings.
    pub refused: Option<&'static str>,
}

/// What the browser says at every start on a libcef without the patch.
pub const STOCK_WARNING: &str = "this libcef cannot limit Chromium's components or check the Widevine CDM's signature: chosen components stay off, and the profile's CDM is checked once, before the engine starts";

/// Why a stock libcef gets no component at all.
pub const STOCK_REFUSAL: &str = "this libcef cannot limit Chromium's component updater to the chosen components, so it downloads none of them; a libcef with the browser's patch can";

/// The switches for `chosen` on a libcef that has the patch (`patched`) or not.
pub fn plan(chosen: &Components, patched: bool) -> Plan {
    let ids: Vec<&str> = CHOOSABLE
        .iter()
        .filter(|c| (c.chosen)(chosen))
        .map(|c| c.id)
        .collect();
    if ids.is_empty() {
        return Plan {
            switches: vec![NO_COMPONENT_UPDATES],
            valued: Vec::new(),
            refused: None,
        };
    }
    if !patched {
        return Plan {
            switches: vec![NO_COMPONENT_UPDATES],
            valued: Vec::new(),
            refused: Some(STOCK_REFUSAL),
        };
    }
    let mut switches = Vec::new();
    if chosen.widevine {
        switches.push(WIDEVINE_SWITCH);
    }
    Plan {
        switches,
        valued: vec![(ALLOW_SWITCH, ids.join(","))],
        refused: None,
    }
}

/// Rewrites the single `component_updates` choice of earlier versions inside the
/// `privacy` object into [`Components`]. `true` let the updater fetch every component,
/// Widevine included, so it becomes every choosable one: the user keeps what they had
/// chosen, now without the unused components. `false` becomes nothing. Returns whether
/// anything changed; a value of another type is left for the typed parse to report.
pub fn migrate_settings(privacy: &mut serde_json::Map<String, serde_json::Value>) -> bool {
    let Some(old) = privacy.get("component_updates").and_then(|v| v.as_bool()) else {
        return false;
    };
    privacy.remove("component_updates");
    if old && !privacy.contains_key("components") {
        let all = Components {
            crl_set: true,
            pki_metadata: true,
            hyphenation: true,
            widevine: true,
        };
        // Serializing a struct of booleans cannot fail.
        if let Ok(value) = serde_json::to_value(all) {
            privacy.insert("components".to_string(), value);
        }
    }
    true
}

/// Whether `id` has the form of a CRX id: 32 letters `a`-`p`.
#[cfg(test)]
fn is_crx_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Components = Components {
        crl_set: true,
        pki_metadata: true,
        hyphenation: true,
        widevine: true,
    };

    /// Each choice on its own.
    fn one_at_a_time() -> Vec<Components> {
        vec![
            Components {
                crl_set: true,
                ..Components::default()
            },
            Components {
                pki_metadata: true,
                ..Components::default()
            },
            Components {
                hyphenation: true,
                ..Components::default()
            },
            Components {
                widevine: true,
                ..Components::default()
            },
        ]
    }

    fn allowed(plan: &Plan) -> Vec<String> {
        plan.valued
            .iter()
            .filter(|(name, _)| *name == ALLOW_SWITCH)
            .flat_map(|(_, value)| value.split(',').map(str::to_string))
            .collect()
    }

    #[test]
    fn nothing_chosen_stops_the_updater_on_any_libcef() {
        for patched in [false, true] {
            let plan = plan(&Components::default(), patched);
            assert_eq!(plan.switches, vec![NO_COMPONENT_UPDATES]);
            assert!(plan.valued.is_empty() && plan.refused.is_none());
        }
    }

    #[test]
    fn a_stock_libcef_gets_no_component_whatever_is_chosen() {
        for chosen in one_at_a_time().into_iter().chain([ALL]) {
            let plan = plan(&chosen, false);
            assert_eq!(plan.switches, vec![NO_COMPONENT_UPDATES], "{chosen:?}");
            assert!(plan.valued.is_empty(), "{chosen:?}");
            assert_eq!(plan.refused, Some(STOCK_REFUSAL), "{chosen:?}");
        }
    }

    #[test]
    fn the_patched_libcef_is_allowed_exactly_the_chosen_components() {
        for chosen in one_at_a_time() {
            let plan = plan(&chosen, true);
            assert!(!plan.switches.contains(&NO_COMPONENT_UPDATES), "{chosen:?}");
            let expected: Vec<String> = CHOOSABLE
                .iter()
                .filter(|c| (c.chosen)(&chosen))
                .map(|c| c.id.to_string())
                .collect();
            assert_eq!(expected.len(), 1, "{chosen:?}");
            assert_eq!(allowed(&plan), expected, "{chosen:?}");
            assert!(plan.refused.is_none());
        }
        let every = plan(&ALL, true);
        let mut ids = allowed(&every);
        ids.sort();
        let mut expected: Vec<String> = CHOOSABLE.iter().map(|c| c.id.to_string()).collect();
        expected.sort();
        assert_eq!(ids, expected);
    }

    #[test]
    fn only_a_chosen_widevine_lets_the_cdm_load() {
        for chosen in one_at_a_time().into_iter().chain([ALL]) {
            let plan = plan(&chosen, true);
            assert_eq!(
                plan.switches.contains(&WIDEVINE_SWITCH),
                chosen.widevine,
                "{chosen:?}"
            );
            // The stock libcef ignores the switch: it is never passed there.
            assert!(
                !super::plan(&chosen, false)
                    .switches
                    .contains(&WIDEVINE_SWITCH)
            );
        }
    }

    #[test]
    fn no_unused_component_is_ever_allowed() {
        let every = allowed(&plan(&ALL, true));
        for (id, name) in NEVER {
            assert!(!every.iter().any(|a| a == id), "{name} ({id}) is allowed");
            assert!(
                !CHOOSABLE.iter().any(|c| c.id == *id),
                "{name} is choosable"
            );
        }
    }

    #[test]
    fn every_id_is_a_crx_id_and_listed_once() {
        let ids: Vec<&str> = CHOOSABLE
            .iter()
            .map(|c| c.id)
            .chain(NEVER.iter().map(|(id, _)| *id))
            .collect();
        for id in &ids {
            assert!(is_crx_id(id), "{id}");
            assert_eq!(ids.iter().filter(|x| *x == id).count(), 1, "{id}");
        }
    }

    #[test]
    fn crx_ids_are_32_letters_from_a_to_p() {
        assert!(is_crx_id("oimompecagnajdejgnnjijobebaeigek"));
        for bad in [
            "",
            "oimompecagnajdejgnnjijobebaeige",
            "oimompecagnajdejgnnjijobebaeigekk",
            "Oimompecagnajdejgnnjijobebaeigek",
            "oimompecagnajdejgnnjijobebaeigeq",
            "oimompecagnajdejgnnjijobebaeige,",
            "oimompecagnajdejgnnjijobebaeigé",
        ] {
            assert!(!is_crx_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn switch_names_and_values_cannot_inject_other_switches() {
        let plan = plan(&ALL, true);
        for s in plan
            .switches
            .iter()
            .chain(plan.valued.iter().map(|(n, _)| n))
        {
            assert!(
                !s.starts_with('-') && !s.contains('=') && !s.is_empty(),
                "{s}"
            );
        }
        for (_, value) in &plan.valued {
            assert!(
                value
                    .bytes()
                    .all(|b| b == b',' || (b'a'..=b'p').contains(&b)),
                "{value}"
            );
        }
    }

    #[test]
    fn the_guard_refuses_the_component_switches_on_the_real_profile() {
        use crate::security::guard::DANGEROUS_SWITCHES;
        for name in [ALLOW_SWITCH, WIDEVINE_SWITCH, "component-updater"] {
            assert!(DANGEROUS_SWITCHES.contains(&name), "{name}");
        }
    }

    fn privacy(text: &str) -> serde_json::Map<String, serde_json::Value> {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn the_old_single_choice_on_becomes_every_component() {
        let mut fields = privacy(r#"{"component_updates": true, "webrtc": "default"}"#);
        assert!(migrate_settings(&mut fields));
        assert!(!fields.contains_key("component_updates"));
        let chosen: Components = serde_json::from_value(fields["components"].clone()).unwrap();
        assert_eq!(chosen, ALL);
        assert_eq!(fields["webrtc"], "default");
    }

    #[test]
    fn the_old_single_choice_off_becomes_nothing() {
        let mut fields = privacy(r#"{"component_updates": false}"#);
        assert!(migrate_settings(&mut fields));
        assert!(fields.is_empty());
    }

    #[test]
    fn migration_keeps_choices_already_in_the_new_shape() {
        let mut fields =
            privacy(r#"{"component_updates": true, "components": {"hyphenation": true}}"#);
        assert!(migrate_settings(&mut fields));
        let chosen: Components = serde_json::from_value(fields["components"].clone()).unwrap();
        assert_eq!(
            chosen,
            Components {
                hyphenation: true,
                ..Components::default()
            }
        );
    }

    #[test]
    fn migration_leaves_values_of_another_type_to_the_parse() {
        for text in [r#"{"component_updates": "yes"}"#, r#"{}"#] {
            let mut fields = privacy(text);
            let before = fields.clone();
            assert!(!migrate_settings(&mut fields), "{text}");
            assert_eq!(fields, before);
        }
    }
}
