//! Interface preferences kept between sessions.
//!
//! Only preferences that say nothing about what the user browses are stored here, in
//! plain JSON in the profile. Browsing data (history, pinned tabs) is not written to
//! disk until it can be kept in an encrypted store, since readable browsing data on
//! disk is what infostealers collect.

use crate::keymap::{Gestures, Keymap};
use crate::omnibox::SearchEngine;
use crate::spaces::SavedWorkspace;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// File name of the preferences, inside the profile root.
pub const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Light theme instead of the dark one.
    pub light: bool,
    /// Follow the system's light or dark preference; `light` then holds the last one.
    pub follow_system: bool,
    /// Sidebar shows icons only.
    pub compact: bool,
    /// Where address-bar searches go.
    pub search: SearchEngine,
    /// Block ads and trackers.
    pub ad_blocking: bool,
    /// Where downloads are saved; `None`: the system's download directory.
    pub download_dir: Option<PathBuf>,
    /// Memory budget of the tab governor in MiB (Linux); `None`: the default.
    pub memory_budget_mb: Option<u64>,
    /// Names, icons and colours of the workspaces, but not their tabs (see
    /// `spaces::SavedWorkspace`). Validated by `spaces::Spaces::restore` when loaded.
    pub workspaces: Vec<SavedWorkspace>,
    /// The user's keyboard shortcuts by action name, replacing that action's defaults
    /// (`"reload": ["Ctrl+R"]`). Names and chords are kept as text and validated by
    /// `keymap::Keymap::restore`, so one unknown entry is dropped instead of making the
    /// whole file unreadable.
    pub shortcuts: BTreeMap<String, Vec<String>>,
    /// The user's sidebar gesture bindings by gesture name (`null`: off), validated by
    /// `keymap::Gestures::restore`.
    pub gestures: BTreeMap<String, Option<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            light: false,
            follow_system: false,
            compact: false,
            search: SearchEngine::default(),
            ad_blocking: true,
            download_dir: None,
            memory_budget_mb: None,
            workspaces: Vec::new(),
            shortcuts: BTreeMap::new(),
            gestures: BTreeMap::new(),
        }
    }
}

/// Smallest memory budget accepted, in MiB; the same floor as `--memory-budget-mb`.
pub const MIN_MEMORY_BUDGET_MB: u64 = 128;

impl Settings {
    /// Drops values that cannot be used, with a warning for each: the file is in the
    /// profile, which other programs can write.
    pub fn sanitized(mut self) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        if let Some(dir) = &self.download_dir
            && !dir.is_absolute()
        {
            warnings.push(format!(
                "ignoring the download folder {}: it is not an absolute path",
                dir.display()
            ));
            self.download_dir = None;
        }
        if let Some(mb) = self.memory_budget_mb
            && mb < MIN_MEMORY_BUDGET_MB
        {
            warnings.push(format!(
                "ignoring the memory budget of {mb} MiB: it is below {MIN_MEMORY_BUDGET_MB} MiB"
            ));
            self.memory_budget_mb = None;
        }
        let (keymap, keymap_warnings) = Keymap::restore(&self.shortcuts);
        warnings.extend(keymap_warnings);
        self.shortcuts = keymap.saved();
        let (gestures, gesture_warnings) = Gestures::restore(&self.gestures);
        warnings.extend(gesture_warnings);
        self.gestures = gestures.saved();
        (self, warnings)
    }
}

/// Where the preferences live for a profile rooted at `root`.
pub fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// Parses stored preferences. Fields missing from the file take their defaults; unknown
/// fields or malformed JSON are errors.
pub fn parse(text: &str) -> Result<Settings, String> {
    serde_json::from_str(text).map_err(|e| format!("invalid settings: {e}"))
}

/// Reads the preferences at `file`. A missing file means first run and yields the
/// defaults; any other failure is an error the caller reports.
pub fn load(file: &Path) -> Result<Settings, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("cannot read {}: {e}", file.display())),
    }
}

/// Writes the preferences to `file` through a temporary file and a rename, so a crash
/// never leaves a half-written file.
pub fn save(file: &Path, settings: &Settings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("cannot serialize settings: {e}"))?;
    let temp = file.with_extension("json.tmp");
    std::fs::write(&temp, json).map_err(|e| format!("cannot write {}: {e}", temp.display()))?;
    std::fs::rename(&temp, file).map_err(|e| format!("cannot replace {}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        assert_eq!(parse("{}"), Ok(Settings::default()));
        assert_eq!(
            parse(r#"{"light":true}"#),
            Ok(Settings {
                light: true,
                ..Settings::default()
            })
        );
    }

    #[test]
    fn blocking_is_on_by_default() {
        assert!(Settings::default().ad_blocking);
        assert!(parse("{}").unwrap().ad_blocking);
    }

    #[test]
    fn unusable_values_are_dropped_with_a_warning() {
        let hostile =
            parse(r#"{"download_dir":"relative/dir","memory_budget_mb":64,"search":"bing"}"#)
                .unwrap();
        let (clean, warnings) = hostile.sanitized();
        assert_eq!(clean.download_dir, None);
        assert_eq!(clean.memory_budget_mb, None);
        assert_eq!(clean.search, SearchEngine::Bing);
        assert_eq!(warnings.len(), 2);
        let fine = parse(r#"{"download_dir":"/home/u/dl","memory_budget_mb":128}"#).unwrap();
        let (kept, warnings) = fine.sanitized();
        assert_eq!(kept.download_dir, Some(PathBuf::from("/home/u/dl")));
        assert_eq!(kept.memory_budget_mb, Some(128));
        assert!(warnings.is_empty());
        // Only the listed engines: a URL could send every query elsewhere.
        assert!(parse(r#"{"search":"https://evil.test/?q="}"#).is_err());
    }

    #[test]
    fn unusable_shortcuts_and_gestures_are_dropped_without_losing_the_rest() {
        let text = r#"{"light":true,
            "shortcuts":{"reload":["Ctrl+R","Q"],"launch_missiles":["Ctrl+M"]},
            "gestures":{"sidebar_empty_middle_click":"navigate","sidebar_empty_double_click":null}}"#;
        let (clean, warnings) = parse(text).unwrap().sanitized();
        assert!(clean.light);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert_eq!(
            clean.shortcuts,
            BTreeMap::from([("reload".to_string(), vec!["Ctrl+R".to_string()])])
        );
        assert_eq!(
            clean.gestures,
            BTreeMap::from([("sidebar_empty_double_click".to_string(), None)])
        );
        // Chords are text, never a command with arguments.
        assert!(parse(r#"{"shortcuts":{"reload":[{"cmd":"navigate"}]}}"#).is_err());
    }

    #[test]
    fn rejects_unknown_fields_and_wrong_types() {
        assert!(parse(r#"{"light":true,"history":["https://x.test"]}"#).is_err());
        assert!(parse(r#"{"light":"yes"}"#).is_err());
        // Workspaces keep names, icons and colours only, never tabs.
        assert!(
            parse(r#"{"workspaces":[{"name":"a","icon":"home","color":"blue","urls":[]}]}"#)
                .is_err()
        );
        assert!(parse("not json").is_err());
    }

    #[test]
    fn missing_file_means_defaults_and_saved_settings_load_back() {
        let dir = std::env::temp_dir().join(format!("settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = path(&dir);
        let _ = std::fs::remove_file(&file);
        assert_eq!(load(&file), Ok(Settings::default()));
        let saved = Settings {
            light: true,
            compact: true,
            workspaces: vec![SavedWorkspace {
                name: "Reading".to_string(),
                icon: crate::spaces::Icon::Book,
                color: crate::spaces::Color::Green,
            }],
            search: SearchEngine::Startpage,
            ad_blocking: false,
            download_dir: Some(PathBuf::from("/home/u/dl")),
            memory_budget_mb: Some(2048),
            follow_system: true,
            shortcuts: [("reload".to_string(), vec!["Ctrl+R".to_string()])].into(),
            gestures: [("sidebar_empty_middle_click".to_string(), None)].into(),
        };
        save(&file, &saved).unwrap();
        assert_eq!(load(&file), Ok(saved));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn corrupt_file_is_an_error() {
        let dir = std::env::temp_dir().join(format!("settings-corrupt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = path(&dir);
        std::fs::write(&file, "{").unwrap();
        assert!(load(&file).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
