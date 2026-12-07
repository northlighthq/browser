//! Reading installed plugins back (`docs/plugins/packages.md`, section 6.2) and reading
//! a package the user chose to install, on a worker thread. Every package is verified
//! from its bytes each time: nothing about a plugin is used before its package passed
//! [`plugins::install::verify_installed`] or [`plugins::install::check`].

use super::{Store, read_chosen};
use crate::ui::manifests::BrowserVocabulary;
use package::key::PublicKey;
use package::manifest::Manifest;
use plugins::blocking::Blocking;
use plugins::capabilities::Capability;
use plugins::consent::card::{InstallCard, KeyFacts, card};
use plugins::install::records::{Installed, Record};
use plugins::install::seal;
use plugins::install::update::{Decision, Kind, decide};
use plugins::install::{self, Checked};
use plugins::settings::Schema;
use plugins::supervisor::PluginSpec;
use plugins::widgets::WidgetFile;
use std::collections::BTreeSet;
use std::path::Path;

/// An installed plugin as read at start-up.
#[derive(Debug)]
pub struct Entry {
    pub installed: Installed,
    pub state: State,
    /// The verified manifest; `None` when the package did not verify.
    pub manifest: Option<Manifest>,
    /// What the hosts need to run its logic, when it has logic and is on.
    pub spec: Option<PluginSpec>,
    /// Its settings schema, when it declares settings.
    pub settings: Option<Schema>,
    /// Its widget files, read and checked, in the manifest's order.
    pub widgets: Vec<WidgetFile>,
    /// The themes it contributes, checked.
    pub themes: Vec<theme::Theme>,
    /// Its filter lists and request rule files, checked.
    pub blocking: Blocking,
    /// The PNG files its address-bar rows may name as icons, not decoded, and why
    /// others were left out (`plugins::install::row_icons`).
    pub row_icons: (Vec<(String, Vec<u8>)>, Vec<String>),
    /// Sensitive grants revoked while the keyring was locked, to take from its sealed
    /// grants (`plugins::install::seal::decode_revoked`).
    pub revoked: BTreeSet<Capability>,
}

/// Whether an installed plugin runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    On,
    /// The user turned it off.
    Off,
    /// Disabled by the browser, with the reason the user reads.
    Disabled(String),
}

/// Every installed plugin, and the records that could not be read.
#[derive(Debug, Default)]
pub struct Loaded {
    /// The install records' bytes, for the plugin-set seal.
    pub file: Vec<u8>,
    /// The records as last sealed, when a copy was kept, for the plugin-set seal.
    pub sealed_file: Option<Vec<u8>>,
    pub entries: Vec<Entry>,
    /// Records refused and problems with the records file, to report.
    pub problems: Vec<String>,
}

/// Reads and verifies every installed plugin of `store`. A plugin whose package is
/// missing or does not verify is disabled with the reason; records that do not validate
/// are reported and left out. When the records file itself cannot be read, nothing
/// loads.
pub fn load(store: &Store) -> Loaded {
    let (file, records) = match store.read_records() {
        Ok(read) => read,
        Err(e) => {
            return Loaded {
                problems: vec![format!("no installed plugin is loaded: {e}")],
                ..Loaded::default()
            };
        }
    };
    let mut problems: Vec<String> = records
        .refused
        .iter()
        .map(|r| format!("an install record is refused: {r}"))
        .collect();
    let mut entries = Vec::new();
    for installed in records.installed {
        for dropped in &installed.dropped {
            problems.push(format!(
                "plugin {}: {dropped} was dropped from its record",
                installed.record.id
            ));
        }
        let revoked = match store.read_revoked(&installed.record.id) {
            Ok(None) => BTreeSet::new(),
            Ok(Some(bytes)) => {
                let (revoked, why) = seal::decode_revoked(&bytes, &installed.record.id);
                if let Some(why) = why {
                    problems.push(format!(
                        "the revoked grants of {} cannot be read ({why}); all its sensitive grants are revoked",
                        installed.record.id
                    ));
                }
                revoked
            }
            Err(e) => {
                problems.push(format!(
                    "{e}; all sensitive grants of {} are revoked",
                    installed.record.id
                ));
                seal::decode_revoked(b"", &installed.record.id).0
            }
        };
        let opened = open(store, &installed);
        let entry = match opened {
            Ok(opened) => Entry {
                state: if installed.record.enabled {
                    State::On
                } else {
                    State::Off
                },
                manifest: Some(opened.manifest),
                spec: opened.spec,
                settings: opened.settings,
                widgets: opened.widgets,
                themes: opened.themes,
                blocking: opened.blocking,
                row_icons: opened.row_icons,
                revoked,
                installed,
            },
            Err(e) => Entry {
                state: State::Disabled(format!(
                    "{} was changed outside the browser and has been disabled: {e}",
                    installed.record.id
                )),
                manifest: None,
                spec: None,
                settings: None,
                widgets: Vec::new(),
                themes: Vec::new(),
                blocking: Blocking::default(),
                row_icons: (Vec::new(), Vec::new()),
                revoked,
                installed,
            },
        };
        entries.push(entry);
    }
    // Without a copy, or with one the seal does not prove, plugins changed while the
    // keyring was locked count as changed.
    let sealed_file = match store.read_sealed_records() {
        Ok(copy) => copy,
        Err(e) => {
            problems.push(e);
            None
        }
    };
    Loaded {
        file,
        sealed_file,
        entries,
        problems,
    }
}

/// What a verified package holds for the browser.
struct Opened {
    manifest: Manifest,
    spec: Option<PluginSpec>,
    settings: Option<Schema>,
    widgets: Vec<WidgetFile>,
    themes: Vec<theme::Theme>,
    blocking: Blocking,
    row_icons: (Vec<(String, Vec<u8>)>, Vec<String>),
}

/// Reads and verifies the package kept for `installed`.
fn open(store: &Store, installed: &Installed) -> Result<Opened, String> {
    let bytes = store.read_package(&installed.record.id, &installed.record.version)?;
    let checked = install::verify_installed(&bytes, installed, &BrowserVocabulary)?;
    let settings = install::settings(&checked)?;
    let widgets = install::widgets(&checked)?;
    let spec = install::spec(&checked, settings.as_ref(), &widgets)?;
    let themes = themes_of(&checked)?;
    let blocking = install::blocking(&checked)?;
    let row_icons = install::row_icons(&checked);
    Ok(Opened {
        manifest: checked.manifest,
        spec,
        settings,
        widgets,
        themes,
        blocking,
        row_icons,
    })
}

/// The themes a checked package contributes, each parsed by the theme crate's rules.
/// A plugin's theme ids are its own: equal to the plugin's id or under it
/// (`<plugin id>.<name>`), so no plugin can replace a built-in theme or another
/// plugin's.
pub fn themes_of(checked: &Checked<'_>) -> Result<Vec<theme::Theme>, String> {
    let mut themes = Vec::new();
    for contribution in &checked.manifest.contributes.themes {
        let path = contribution.file.as_str();
        let bytes = checked
            .package
            .file(path)
            .ok_or_else(|| format!("its theme file {path} is missing"))?;
        themes.push(theme_of(&checked.manifest.id, path, bytes)?);
    }
    Ok(themes)
}

/// The theme in the file at `path` of plugin `plugin`, parsed by the theme crate's
/// rules, with an id of the plugin's own (`check_theme_id`).
pub fn theme_of(plugin: &str, path: &str, bytes: &[u8]) -> Result<theme::Theme, String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| format!("its theme file {path} is not UTF-8"))?;
    let theme = theme::Theme::parse(text).map_err(|e| format!("its theme file {path}: {e}"))?;
    check_theme_id(plugin, &theme.id).map_err(|e| format!("its theme file {path}: {e}"))?;
    Ok(theme)
}

/// Whether theme id `theme` belongs to plugin `plugin`: the same id, or one under it.
pub fn check_theme_id(plugin: &str, theme: &str) -> Result<(), String> {
    let under = theme
        .strip_prefix(plugin)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
    if under {
        Ok(())
    } else {
        Err(format!(
            "theme id {theme} is not plugin {plugin}'s: it must be {plugin} or start with {plugin}."
        ))
    }
}

/// A package the user chose, verified, with its card.
#[derive(Debug)]
pub struct Candidate {
    pub bytes: Vec<u8>,
    pub manifest: Manifest,
    pub key: PublicKey,
    /// SHA-256 of the package, hex.
    pub sha256: String,
    pub card: InstallCard,
    pub spec: Option<PluginSpec>,
    pub settings: Option<Schema>,
    pub widgets: Vec<WidgetFile>,
    pub themes: Vec<theme::Theme>,
    pub blocking: Blocking,
    /// The PNG files its address-bar rows may name as icons, not decoded, and why
    /// others were left out.
    pub row_icons: (Vec<(String, Vec<u8>)>, Vec<String>),
    /// When the plugin is installed already: what replacing it means.
    pub update: Option<Decision>,
}

/// An installed plugin a candidate would replace.
#[derive(Debug, Clone)]
pub struct Current {
    pub manifest: Manifest,
    pub pinned: PublicKey,
    /// Its grants by name, sensitive ones included.
    pub grants: BTreeSet<String>,
}

/// Reads and verifies the package at `file`, which the user chose. `also_signs` names
/// the installed plugins signed by a key, for the card.
/// the installed plugins signed by a key, for the card; `current` finds the installed
/// plugin of an id, which the package would update.
pub fn candidate(
    file: &Path,
    also_signs: &dyn Fn(&PublicKey) -> Vec<String>,
    current: &dyn Fn(&str) -> Option<Current>,
) -> Result<Candidate, String> {
    let bytes = read_chosen(file).map_err(|e| format!("cannot read the package: {e}"))?;
    candidate_of(bytes, Kind::Update, also_signs, current)
}

/// [`candidate`] from the package's bytes; `kind` says whether replacing an installed
/// plugin is an update or the rollback to the version kept for it.
pub fn candidate_of(
    bytes: Vec<u8>,
    kind: Kind,
    also_signs: &dyn Fn(&PublicKey) -> Vec<String>,
    current: &dyn Fn(&str) -> Option<Current>,
) -> Result<Candidate, String> {
    let checked = install::check(&bytes, &BrowserVocabulary)?;
    let update = match current(&checked.manifest.id) {
        Some(now) => Some(decide(
            kind,
            &now.manifest,
            &now.pinned,
            &now.grants,
            &checked.manifest,
            &checked.package,
        )?),
        None => None,
    };
    let key = *checked.package.key();
    let settings = install::settings(&checked)?;
    let widgets = install::widgets(&checked)?;
    let spec = install::spec(&checked, settings.as_ref(), &widgets)?;
    let themes = themes_of(&checked)?;
    let blocking = install::blocking(&checked)?;
    let row_icons = install::row_icons(&checked);
    let facts = KeyFacts {
        fingerprint: key.fingerprint().to_string(),
        fingerprint_full: key.fingerprint().full(),
        also_signs: also_signs(&key),
    };
    let card = card(&checked.manifest, &facts);
    let manifest = checked.manifest;
    let sha256 = checked.sha256;
    Ok(Candidate {
        bytes,
        manifest,
        key,
        sha256,
        card,
        spec,
        settings,
        widgets,
        themes,
        blocking,
        row_icons,
        update,
    })
}

/// The package kept for rolling the plugin of `record` back, verified against the
/// digest recorded for it, as a candidate.
pub fn rollback(store: &Store, record: &Record, current: Current) -> Result<Candidate, String> {
    let previous = record
        .previous
        .as_ref()
        .ok_or("no earlier version is kept")?;
    let bytes = store.read_package(&record.id, &previous.version)?;
    let digest = plugins::install::records::hex(&plugins::install::seal::sha256(&bytes));
    if digest != previous.package_sha256 {
        return Err("the earlier version's package was changed outside the browser".to_string());
    }
    let found = candidate_of(bytes, Kind::Rollback, &|_| Vec::new(), &|_| {
        Some(current.clone())
    })?;
    if found.manifest.version.to_string() != previous.version {
        return Err(format!(
            "the kept package is version {}, not {}",
            found.manifest.version, previous.version
        ));
    }
    Ok(found)
}
