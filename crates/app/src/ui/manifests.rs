//! The browser's vocabulary for plugin manifests: the catalogs and run-time validators a
//! manifest is checked against when a package is installed or loaded.
//!
//! `package` parses manifests but cannot depend on the browser, so the browser passes
//! its catalogs in. Each check here calls the code that judges the same thing at run
//! time (the capability catalog and event kinds of `plugins`, the menu contexts and
//! `when` grammar of `menus`, the hotkey rules of `keymap`), so a manifest cannot pass
//! a check the running browser would fail, and the two cannot drift apart.

use crate::input::keymap::{self, Chord};
use crate::input::menus::{self, Context};
use package::manifest::Vocabulary;
use plugins::capabilities::Capability;
use plugins::events::{EventKind, KindRules, Requirement};
use plugins::pieces::Piece;
use serde::Deserialize;
use serde::de::IntoDeserializer;
use serde::de::value::{Error as ValueError, StrDeserializer};

/// Menu contexts plugins cannot add entries to.
const CLOSED_CONTEXTS: &[Context] = &[
    // Developer entries exist on throwaway profiles only, for the browser's own tools.
    Context::Developer,
    // The profile and container menus manage the browser's identities and sessions.
    Context::Profile,
    Context::ContainerPicker,
];

/// The browser's catalogs, for [`package::manifest::parse`].
pub struct BrowserVocabulary;

/// The value of a serde enum (`Capability`, `EventKind`) named `name`, as manifests and
/// the plugin protocol spell it.
fn by_name<'a, T: Deserialize<'a>>(name: &'a str) -> Option<T> {
    let deserializer: StrDeserializer<'a, ValueError> = name.into_deserializer();
    T::deserialize(deserializer).ok()
}

impl Vocabulary for BrowserVocabulary {
    fn is_capability(&self, name: &str) -> bool {
        by_name::<Capability>(name).is_some()
    }

    fn reveals_browsing_data(&self, capability: &str) -> bool {
        by_name::<Capability>(capability).is_some_and(Capability::reveals_browsing_data)
    }

    /// Kinds the bus delivers to subscribers. A plugin's own notifications (its hotkey)
    /// reach it as deliveries, and `plugin.events_dropped` comes without asking.
    fn is_event_kind(&self, kind: &str) -> bool {
        by_name::<EventKind>(kind)
            .is_some_and(|k| matches!(k.requirement(), Requirement::Capability(_)))
    }

    fn is_menu_context(&self, context: &str) -> bool {
        Context::ALL
            .iter()
            .any(|c| c.name() == context && !CLOSED_CONTEXTS.contains(c))
    }

    fn check_when(&self, predicate: &str) -> Result<(), String> {
        menus::parse(predicate).map(|_| ())
    }

    /// Any chord `keymap::plugin_may_bind` allows, written as the browser writes it
    /// (`Ctrl+Alt+W`), so that the install card shows what the manifest says.
    fn check_hotkey(&self, text: &str) -> Result<(), String> {
        let chord: Chord = text.parse()?;
        if chord.to_string() != text {
            return Err(format!("is not written as the browser writes it: {chord}"));
        }
        keymap::plugin_may_bind(chord)
    }

    /// A piece of `plugins::pieces`' catalog, written as it writes it.
    fn is_piece(&self, name: &str) -> bool {
        Piece::from_name(name).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use package::manifest::{Capability as Listed, parse};
    use serde_json::{Value, json};

    fn check(value: &Value) -> Result<package::manifest::Manifest, String> {
        parse(&serde_json::to_vec(value).unwrap(), &BrowserVocabulary).map_err(|e| e.to_string())
    }

    /// The example of `docs/plugins/packages.md`, section 1, with today's catalog:
    /// `notify` does not exist yet, so `browser.events` takes its place.
    fn example() -> Value {
        json!({
          "manifest_version": 1,
          "id": "org.example.weather",
          "name": "Weather",
          "version": "1.2.0",
          "api": 1,
          "description": "Current weather for a city you choose.",
          "publisher": { "name": "Example Org", "url": "https://example.org" },
          "homepage": "https://example.org/weather",
          "icon": "icon.png",
          "logic": { "module": "weather.wasm", "memory_mib": 8 },
          "capabilities": {
            "required": ["net:api.example.org"],
            "optional": ["browser.events"]
          },
          "scopes": {},
          "events": [{ "kind": "window.theme_changed", "wake": false }],
          "contributes": {
            "commands": [{ "id": "refresh", "title": "Refresh weather" }],
            "widgets": [{ "id": "now", "file": "widgets/now.json" }],
            "data_sources": [{ "id": "current", "file": "sources/current.json" }],
            "menus": [{ "context": "sidebar_empty", "command": "refresh", "title": "Refresh weather", "when": "always" }],
            "hotkeys": [{ "command": "refresh", "suggested": "Ctrl+Alt+W" }],
            "settings": { "schema": "settings.schema.json", "version": 1 }
          },
          "update": { "release_url": "https://example.org/weather/release.json" }
        })
    }

    fn with(pointer: &str, value: Value) -> Value {
        let mut manifest = example();
        *manifest.pointer_mut(pointer).unwrap() = value;
        manifest
    }

    #[test]
    fn the_documented_example_parses_with_the_browsers_catalogs() {
        let manifest = check(&example()).unwrap();
        assert_eq!(
            manifest.optional,
            [Listed::Named("browser.events".to_string())]
        );
    }

    #[test]
    fn every_capability_of_the_catalog_is_accepted() {
        for capability in Capability::ALL {
            let mut manifest = with("/capabilities/optional/0", json!(capability.name()));
            // What some capabilities need beside them: a scope, their contributions,
            // `page.rules` for `page.redirect` and `omnibox.keyword` for
            // `omnibox.suggest`.
            match capability {
                Capability::Automation => {
                    manifest["scopes"] = json!({ "automation": { "sites": ["example.org"] } });
                }
                Capability::ShieldLists => {
                    manifest["contributes"]["filter_lists"] =
                        json!([{ "id": "ads", "title": "Ads", "file": "ads.txt" }]);
                }
                Capability::PageRules | Capability::PageRedirect => {
                    manifest["contributes"]["rule_resources"] = json!([
                        { "id": "r", "title": "Rules", "file": "r.json", "enabled": true }
                    ]);
                    manifest["scopes"] = json!({ "page.rules": { "sites": ["*"] } });
                    if capability == Capability::PageRedirect {
                        manifest["scopes"]["page.redirect"] = json!({ "sites": ["example.org"] });
                        manifest["capabilities"]["optional"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!("page.rules"));
                    }
                }
                Capability::PageStyles => {
                    manifest["contributes"]["content_scripts"] =
                        json!([{ "matches": ["https://example.org/*"], "css": ["s.css"] }]);
                }
                Capability::PageScripts => {
                    manifest["contributes"]["content_scripts"] =
                        json!([{ "matches": ["https://example.org/*"], "js": ["s.js"] }]);
                }
                Capability::OmniboxKeyword => {
                    manifest["contributes"]["omnibox"] = json!({ "keyword": "wiki" });
                }
                Capability::OmniboxSuggest => {
                    manifest["contributes"]["omnibox"] = json!({ "keyword": "wiki" });
                    manifest["capabilities"]["optional"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!("omnibox.keyword"));
                }
                Capability::PageScriptsMain => {
                    manifest["contributes"]["content_scripts"] = json!([
                        { "matches": ["https://example.org/*"], "js": ["s.js"], "world": "MAIN" }
                    ]);
                    manifest["capabilities"]["optional"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!("page.scripts"));
                }
                _ => {}
            }
            let result = check(&manifest);
            assert!(result.is_ok(), "{}: {result:?}", capability.name());
        }
    }

    #[test]
    fn names_outside_the_catalog_are_refused() {
        for name in [
            "tabs",
            "Notify",
            "automation.all",
            "credentials",
            "net:",
            "history",
        ] {
            let error = check(&with("/capabilities/optional/0", json!(name))).unwrap_err();
            assert!(error.starts_with("capabilities.optional[0]"), "{error}");
        }
    }

    #[test]
    fn every_capability_name_is_known_and_graded() {
        // Browsing data: addresses, history, downloads, blocked hosts, the pages a
        // replaced piece draws, page snapshots, the clipboard, agent sessions and
        // logins (High and above), and what is typed after a keyword.
        for capability in Capability::ALL {
            let name = capability.name();
            assert!(BrowserVocabulary.is_capability(name), "{name}");
            assert_eq!(
                BrowserVocabulary.reveals_browsing_data(name),
                capability.grade() >= plugins::capabilities::Grade::High
                    || capability == Capability::OmniboxKeyword,
                "{name}"
            );
        }
        for (name, reveals) in [
            ("browser.events", false),
            ("tabs.read", false),
            ("workspaces.read", false),
            ("tabs.origins", true),
            ("tabs.urls", true),
            ("downloads.read", true),
            ("shield.read", true),
            ("automation", true),
        ] {
            assert_eq!(
                BrowserVocabulary.reveals_browsing_data(name),
                reveals,
                "{name}"
            );
        }
        for name in ["Tabs.read", "tabs.read ", "TabsRead", ""] {
            assert!(!BrowserVocabulary.is_capability(name), "{name:?}");
        }
    }

    #[test]
    fn every_event_kind_a_capability_unlocks_can_be_subscribed() {
        for &kind in EventKind::ALL {
            let name = serde_json::to_value(kind).unwrap();
            let name = name.as_str().unwrap();
            let subscribable = matches!(kind.requirement(), Requirement::Capability(_));
            assert_eq!(
                BrowserVocabulary.is_event_kind(name),
                subscribable,
                "{name}"
            );
            let result = check(&with("/events/0/kind", json!(name)));
            assert_eq!(result.is_ok(), subscribable, "{name}: {result:?}");
        }
        assert!(!BrowserVocabulary.is_event_kind("contribution.hotkey_pressed"));
        assert!(!BrowserVocabulary.is_event_kind("plugin.events_dropped"));
        assert!(!BrowserVocabulary.is_event_kind("Window.theme_changed"));
    }

    #[test]
    fn every_open_menu_context_is_accepted_and_closed_ones_refused() {
        for context in Context::ALL {
            let open = !CLOSED_CONTEXTS.contains(&context);
            let result = check(&with("/contributes/menus/0/context", json!(context.name())));
            assert_eq!(result.is_ok(), open, "{}: {result:?}", context.name());
        }
        for name in ["sidebar", "Page", "widget", ""] {
            assert!(!BrowserVocabulary.is_menu_context(name), "{name:?}");
        }
    }

    #[test]
    fn when_predicates_use_the_menus_grammar() {
        for ok in [
            "always",
            "link && !editable",
            "tab.pinned || selection",
            "setting.kind == toggle",
        ] {
            assert!(
                check(&with("/contributes/menus/0/when", json!(ok))).is_ok(),
                "{ok}"
            );
        }
        for bad in [
            "link.scheme in [https, http]",
            "cookies",
            "link &&",
            "((((((((((((((((((link))))))))))))))))))",
            "",
        ] {
            let error = check(&with("/contributes/menus/0/when", json!(bad))).unwrap_err();
            assert!(error.starts_with("contributes.menus[0].when"), "{error}");
        }
    }

    #[test]
    fn hotkeys_follow_the_keymaps_rules_in_its_spelling() {
        for ok in ["Ctrl+Alt+W", "Ctrl+Shift+K", "Alt+Shift+P", "F7"] {
            assert!(
                check(&with("/contributes/hotkeys/0/suggested", json!(ok))).is_ok(),
                "{ok}"
            );
        }
        for bad in [
            "ctrl+alt+w",
            "Alt+Ctrl+W",
            "Control+Alt+W",
            "Ctrl+L",
            "Ctrl+C",
            "W",
            "Shift+W",
            "Ctrl+Alt+F1",
            "Ctrl+Alt+",
            "Ctrl+Ctrl+W",
            "Hyper+W",
        ] {
            let error = check(&with("/contributes/hotkeys/0/suggested", json!(bad))).unwrap_err();
            assert!(
                error.starts_with("contributes.hotkeys[0].suggested"),
                "{bad}: {error}"
            );
        }
    }

    fn replacing(pieces: Value) -> Value {
        let mut manifest = example();
        manifest["replaces"] = pieces;
        manifest
    }

    #[test]
    fn every_piece_of_the_catalog_may_be_replaced() {
        // ADR 0032's catalog, written out by hand.
        let all = [
            "tab_list",
            "groups",
            "workspaces",
            "sidebar_panels",
            "footer",
            "new_tab_page",
            "downloads",
            "menus",
            "find_bar",
            "settings_sections",
            "window_controls",
            "error_pages",
            "omnibox",
            "site_cards",
            "prompts",
            "passwords",
            "hold_to_confirm",
            "agent_indicator",
        ];
        assert_eq!(all.len(), Piece::ALL.len());
        let manifest = check(&replacing(json!(all))).unwrap();
        assert_eq!(manifest.replaces, all);
        for bad in ["Omnibox", "address_bar", "lock", "tab-list", "tabs", ""] {
            let error = check(&replacing(json!([bad]))).unwrap_err();
            assert!(error.starts_with("replaces[0]: "), "{bad}: {error}");
        }
    }
}
