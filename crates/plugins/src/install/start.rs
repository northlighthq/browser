//! When an installed plugin may start (`docs/plugins/packages.md`, section 9; ADR 0084).
//!
//! Another program running as the user can write the profile: a package signed with its
//! own key and a record in `installed.json` that pins that key and grants it anything.
//! The plugin-set seal finds such a plugin only once the Passwords keyring is unlocked,
//! so until then a plugin holding a capability of the Critical or Sensitive grade
//! (scripts in every page, everything typed in the address bar, private tabs) does not
//! start at all: it waits for the seal check of the session, and without a Passwords
//! keyring, which no seal can be made under, it never starts. Plugins holding nothing
//! of those grades start at once, as before.
//!
//! The rule is about what the plugin holds, never what it might be granted later: a
//! Critical capability the manifest lists as optional and the user has not granted
//! does not hold it back, and a later grant goes through the same rule.

use super::records::Record;
use crate::capabilities::{Capability, Grade};
use std::collections::BTreeSet;

/// Whether the profile has a Passwords keyring, as far as the browser knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyring {
    /// The vault has not said yet.
    Unknown,
    Missing,
    Present,
}

/// Whether an installed plugin that is on may run now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Now,
    /// It holds, or may hold, a guarded capability: it starts once the plugin-set seal
    /// was checked this session and did not turn it off.
    AfterSealCheck,
    /// It holds a guarded capability and the profile has no Passwords keyring, so its
    /// grants can never be checked: it does not start.
    NeedsKeyring,
}

/// Whether holding `capability` keeps a plugin from starting before the seal check:
/// the Critical and Sensitive grades.
pub fn guarded(capability: Capability) -> bool {
    capability.grade() >= Grade::Critical
}

/// The catalog's capabilities `record` grants in plain text, whatever their grade: a
/// sensitive one written there is never used (`records`), but it still holds the plugin
/// back, since only another program writes it there.
pub fn recorded(record: &Record) -> BTreeSet<Capability> {
    record
        .grants
        .iter()
        .filter_map(|name| Capability::from_name(name))
        .collect()
}

/// Whether a plugin that is on may start now. `granted` is what it holds: its
/// recorded grants and the sensitive grants read from their seal. `lists_sensitive`
/// says its manifest lists a sensitive capability, whose grant is sealed and unknown
/// until the check; without a keyring no such grant can exist.
pub fn start(
    granted: impl IntoIterator<Item = Capability>,
    lists_sensitive: bool,
    keyring: Keyring,
    seal_checked: bool,
) -> Start {
    if seal_checked {
        return Start::Now;
    }
    let holds = granted.into_iter().any(guarded);
    match keyring {
        Keyring::Missing if holds => Start::NeedsKeyring,
        Keyring::Missing => Start::Now,
        Keyring::Unknown | Keyring::Present if holds || lists_sensitive => Start::AfterSealCheck,
        Keyring::Unknown | Keyring::Present => Start::Now,
    }
}

/// Whether `capability` may be granted: a guarded one only with a Passwords keyring,
/// under which the change can be sealed.
pub fn may_grant(capability: Capability, keyring: Keyring) -> bool {
    !guarded(capability) || keyring == Keyring::Present
}

/// The plugins of `records` that a first seal made without a keyring at start-up
/// cannot vouch for: those holding a guarded capability. Nothing could seal their
/// grants when they were written, so the check turns them off rather than sealing them.
pub fn unproved(records: &[&Record]) -> Vec<String> {
    records
        .iter()
        .filter(|r| recorded(r).into_iter().any(guarded))
        .map(|r| r.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consent::testing::key;
    use crate::install::records::Source;
    use std::collections::BTreeMap;

    const KEYRINGS: [Keyring; 3] = [Keyring::Unknown, Keyring::Missing, Keyring::Present];

    fn record(id: &str, grants: &[&str]) -> Record {
        Record {
            id: id.to_string(),
            version: "1.0.0".to_string(),
            key: key(1).public_key().to_hex(),
            package_sha256: "a".repeat(64),
            source: Source::FILE,
            installed: 1,
            updated: 1,
            enabled: true,
            auto_update: false,
            grants: grants.iter().map(|g| g.to_string()).collect(),
            event_switches: BTreeMap::new(),
            previous: None,
            containers: Default::default(),
        }
    }

    #[test]
    fn the_critical_and_sensitive_grades_are_guarded_and_no_other() {
        for capability in Capability::ALL {
            let expected = matches!(capability.grade(), Grade::Critical | Grade::Sensitive);
            assert_eq!(guarded(capability), expected, "{capability:?}");
        }
        assert!(guarded(Capability::PageScripts));
        assert!(guarded(Capability::PageScriptsMain));
        assert!(guarded(Capability::CredentialsFill));
        assert!(!guarded(Capability::TabsUrls));
    }

    #[test]
    fn every_guarded_capability_waits_for_the_seal_check_or_a_keyring() {
        for capability in Capability::ALL.into_iter().filter(|c| guarded(*c)) {
            for lists_sensitive in [false, true] {
                let at = |keyring| start([capability], lists_sensitive, keyring, false);
                assert_eq!(
                    at(Keyring::Present),
                    Start::AfterSealCheck,
                    "{capability:?}"
                );
                assert_eq!(
                    at(Keyring::Unknown),
                    Start::AfterSealCheck,
                    "{capability:?}"
                );
                assert_eq!(at(Keyring::Missing), Start::NeedsKeyring, "{capability:?}");
            }
        }
    }

    #[test]
    fn a_guarded_capability_among_others_still_holds_the_plugin_back() {
        for capability in Capability::ALL.into_iter().filter(|c| guarded(*c)) {
            let mut granted: Vec<Capability> = Capability::ALL
                .into_iter()
                .filter(|c| !guarded(*c))
                .collect();
            granted.push(capability);
            assert_eq!(
                start(granted, false, Keyring::Present, false),
                Start::AfterSealCheck,
                "{capability:?}"
            );
        }
    }

    #[test]
    fn once_the_seal_was_checked_every_plugin_starts() {
        for capability in Capability::ALL {
            for keyring in KEYRINGS {
                for lists_sensitive in [false, true] {
                    assert_eq!(
                        start([capability], lists_sensitive, keyring, true),
                        Start::Now,
                        "{capability:?} {keyring:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn capabilities_below_critical_start_at_once_with_or_without_a_keyring() {
        let lower: Vec<Capability> = Capability::ALL
            .into_iter()
            .filter(|c| c.grade() < Grade::Critical)
            .collect();
        for keyring in KEYRINGS {
            for capability in &lower {
                assert_eq!(start([*capability], false, keyring, false), Start::Now);
            }
            assert_eq!(start(lower.clone(), false, keyring, false), Start::Now);
            assert_eq!(start([], false, keyring, false), Start::Now);
        }
    }

    #[test]
    fn a_sensitive_listing_waits_only_while_a_keyring_may_hold_its_sealed_grant() {
        for keyring in KEYRINGS {
            let expected = match keyring {
                Keyring::Missing => Start::Now,
                Keyring::Unknown | Keyring::Present => Start::AfterSealCheck,
            };
            assert_eq!(
                start([Capability::TabsRead], true, keyring, false),
                expected,
                "{keyring:?}"
            );
        }
    }

    #[test]
    fn guarded_capabilities_are_granted_only_with_a_passwords_keyring() {
        for capability in Capability::ALL {
            for keyring in KEYRINGS {
                let expected = !guarded(capability) || keyring == Keyring::Present;
                assert_eq!(
                    may_grant(capability, keyring),
                    expected,
                    "{capability:?} {keyring:?}"
                );
            }
        }
    }

    #[test]
    fn recorded_grants_are_the_catalog_names_in_the_record_sensitive_ones_included() {
        let r = record(
            "org.example.a",
            &[
                "tabs.read",
                "page.scripts",
                "automation",
                "net:example.org",
                "Page.Scripts",
                "unknown",
            ],
        );
        assert_eq!(
            recorded(&r),
            BTreeSet::from([
                Capability::TabsRead,
                Capability::PageScripts,
                Capability::Automation
            ])
        );
    }

    #[test]
    fn a_first_seal_without_a_keyring_vouches_for_no_guarded_grant() {
        for capability in Capability::ALL {
            let holder = record("org.example.holder", &[capability.name(), "tabs.read"]);
            let plain = record("org.example.plain", &["tabs.read", "net:example.org"]);
            let expected: Vec<String> = if guarded(capability) {
                vec!["org.example.holder".to_string()]
            } else {
                Vec::new()
            };
            assert_eq!(unproved(&[&holder, &plain]), expected, "{capability:?}");
        }
    }
}
