//! Interface preferences kept between sessions.
//!
//! Only preferences that say nothing about what the user browses are stored here, in
//! plain JSON in the profile. Browsing data (history, pinned tabs) is not written to
//! disk until it can be kept in an encrypted store, since readable browsing data on
//! disk is what infostealers collect.

use crate::search::{self, CustomEngine, CustomRef, EngineId};
use crate::spaces::SavedWorkspace;
use serde::{Deserialize, Serialize};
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
    /// Where address-bar searches go: a built-in engine or one of `custom_engines`.
    pub search: EngineId,
    /// Search engines added by the user, validated when loaded (`sanitized`).
    pub custom_engines: Vec<CustomEngine>,
    /// Ask the search engine for suggestions while typing (see `suggest`). Off unless
    /// the user turns it on: it sends what is typed before Enter is pressed.
    pub remote_suggestions: bool,
    /// Block ads and trackers.
    pub ad_blocking: bool,
    /// Where downloads are saved; `None`: the system's download directory.
    pub download_dir: Option<PathBuf>,
    /// Memory budget of the tab governor in MiB (Linux); `None`: the default.
    pub memory_budget_mb: Option<u64>,
    /// Names, icons and colours of the workspaces, but not their tabs (see
    /// `spaces::SavedWorkspace`). Validated by `spaces::Spaces::restore` when loaded.
    pub workspaces: Vec<SavedWorkspace>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            light: false,
            follow_system: false,
            compact: false,
            search: EngineId::default(),
            custom_engines: Vec::new(),
            remote_suggestions: false,
            ad_blocking: true,
            download_dir: None,
            memory_budget_mb: None,
            workspaces: Vec::new(),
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
        let mut engines: Vec<CustomEngine> = Vec::new();
        for engine in std::mem::take(&mut self.custom_engines) {
            let problem = if engines.len() >= search::MAX_CUSTOM_ENGINES {
                Err(format!(
                    "there are more than {} engines",
                    search::MAX_CUSTOM_ENGINES
                ))
            } else if engines.iter().any(|e| e.id == engine.id) {
                Err(format!("its id {} is used twice", engine.id))
            } else {
                engine.check(&engines)
            };
            match problem {
                Ok(()) => engines.push(engine),
                // The name is shown truncated: it comes from a file anyone could write.
                Err(e) => warnings.push(format!(
                    "ignoring the search engine {:?}: {e}",
                    engine
                        .name
                        .chars()
                        .take(search::MAX_NAME_CHARS)
                        .collect::<String>()
                )),
            }
        }
        self.custom_engines = engines;
        if let EngineId::Custom(CustomRef { custom }) = self.search
            && search::engine(self.search, &self.custom_engines).is_none()
        {
            warnings.push(format!(
                "the default search engine (custom engine {custom}) is not available; searching with {} instead",
                crate::omnibox::SearchEngine::default().name()
            ));
            self.search = EngineId::default();
        }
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
    use crate::omnibox::SearchEngine;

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
    fn remote_suggestions_are_off_by_default() {
        assert!(!Settings::default().remote_suggestions);
        assert!(!parse("{}").unwrap().remote_suggestions);
    }

    #[test]
    fn unusable_values_are_dropped_with_a_warning() {
        let hostile =
            parse(r#"{"download_dir":"relative/dir","memory_budget_mb":64,"search":"bing"}"#)
                .unwrap();
        let (clean, warnings) = hostile.sanitized();
        assert_eq!(clean.download_dir, None);
        assert_eq!(clean.memory_budget_mb, None);
        assert_eq!(clean.search, EngineId::Builtin(SearchEngine::Bing));
        assert_eq!(warnings.len(), 2);
        let fine = parse(r#"{"download_dir":"/home/u/dl","memory_budget_mb":128}"#).unwrap();
        let (kept, warnings) = fine.sanitized();
        assert_eq!(kept.download_dir, Some(PathBuf::from("/home/u/dl")));
        assert_eq!(kept.memory_budget_mb, Some(128));
        assert!(warnings.is_empty());
        // A URL is never an engine id; custom engines are listed and validated apart.
        assert!(parse(r#"{"search":"https://evil.test/?q="}"#).is_err());
    }

    #[test]
    fn invalid_custom_engines_are_dropped_with_a_warning_each() {
        let text = r#"{
            "search": {"custom": 3},
            "custom_engines": [
                {"id": 1, "name": "Wiki", "search_url": "https://wiki.example/wiki/%s",
                 "suggest_url": null, "keyword": "w"},
                {"id": 2, "name": "Plain", "search_url": "http://plain.example/?q=%s",
                 "suggest_url": null, "keyword": null},
                {"id": 3, "name": "Script", "search_url": "https://s.example/?q=%s",
                 "suggest_url": "javascript:%s", "keyword": null},
                {"id": 1, "name": "Twin", "search_url": "https://t.example/?q=%s",
                 "suggest_url": null, "keyword": null},
                {"id": 4, "name": "Shadow", "search_url": "https://x.example/?q=%s",
                 "suggest_url": null, "keyword": "W"}
            ]
        }"#;
        let (clean, warnings) = parse(text).unwrap().sanitized();
        let ids: Vec<u32> = clean.custom_engines.iter().map(|e| e.id).collect();
        assert_eq!(ids, [1]);
        // Four rejected engines, and the default that pointed at one of them.
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("\"Plain\"")));
        assert_eq!(clean.search, EngineId::default());
    }

    #[test]
    fn custom_engines_are_capped() {
        let engines: Vec<CustomEngine> = (0..=search::MAX_CUSTOM_ENGINES as u32)
            .map(|id| CustomEngine {
                id,
                name: format!("E{id}"),
                search_url: "https://s.example/?q=%s".to_string(),
                suggest_url: None,
                keyword: None,
            })
            .collect();
        let (clean, warnings) = Settings {
            custom_engines: engines,
            ..Settings::default()
        }
        .sanitized();
        assert_eq!(clean.custom_engines.len(), search::MAX_CUSTOM_ENGINES);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn custom_engine_fields_are_checked_strictly() {
        // Unknown fields (an engine smuggling extra data) and wrong types fail the file.
        assert!(parse(r#"{"custom_engines":[{"id":1,"name":"a","search_url":"https://a.example/?q=%s","suggest_url":null,"keyword":null,"cookie":"x"}]}"#).is_err());
        assert!(parse(r#"{"custom_engines":[{"id":"1","name":"a","search_url":"https://a.example/?q=%s","suggest_url":null,"keyword":null}]}"#).is_err());
        assert!(parse(r#"{"remote_suggestions":"yes"}"#).is_err());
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
            search: EngineId::Custom(CustomRef { custom: 9 }),
            custom_engines: vec![CustomEngine {
                id: 9,
                name: "Wiki".to_string(),
                search_url: "https://wiki.example/wiki/%s".to_string(),
                suggest_url: Some("https://wiki.example/suggest?q=%s".to_string()),
                keyword: Some("w".to_string()),
            }],
            remote_suggestions: true,
            ad_blocking: false,
            download_dir: Some(PathBuf::from("/home/u/dl")),
            memory_budget_mb: Some(2048),
            follow_system: true,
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
