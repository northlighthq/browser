//! Interface preferences kept between sessions.
//!
//! Only preferences that say nothing about what the user browses are stored here, in
//! plain JSON in the profile. Browsing data (history, pinned tabs) is not written to
//! disk until it can be kept in an encrypted store, since readable browsing data on
//! disk is what infostealers collect.

use crate::omnibox::SearchEngine;
use crate::session::{Container, Containers};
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
    /// Names, colours and keyring ids of the containers, but nothing of what they hold
    /// (see `session::Container`).
    pub containers: Vec<Container>,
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
            containers: Vec::new(),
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
        let (containers, dropped) = Containers::restore(&self.containers, &[]);
        warnings.extend(dropped);
        // A workspace opens its new tabs in its container, so the container must exist
        // and open without a passphrase.
        for workspace in &mut self.workspaces {
            if let Some(id) = workspace.container
                && let Err(e) = containers.bindable(id)
            {
                warnings.push(format!(
                    "workspace {:?} opens new tabs without a container: {e}",
                    workspace.name
                ));
                workspace.container = None;
            }
        }
        self.containers = containers.saved();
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
    fn workspaces_lose_bindings_to_missing_or_protected_containers() {
        let hostile = parse(
            r#"{"containers":[
                {"id":1,"name":"Work","color":"blue"},
                {"id":2,"name":"Bank","color":"green","keyring":"0123456789abcdef0123456789abcdef"},
                {"id":1,"name":"Twice","color":"red"}],
              "workspaces":[
                {"name":"a","icon":"home","color":"blue","container":1},
                {"name":"b","icon":"home","color":"blue","container":2},
                {"name":"c","icon":"home","color":"blue","container":9}]}"#,
        )
        .unwrap();
        let (clean, warnings) = hostile.sanitized();
        let bindings: Vec<Option<u32>> = clean.workspaces.iter().map(|w| w.container).collect();
        assert_eq!(bindings, vec![Some(1), None, None]);
        let ids: Vec<u32> = clean.containers.iter().map(|c| c.id).collect();
        assert_eq!(
            ids,
            vec![1, 2],
            "the protected one is kept, the duplicate is not"
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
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
                container: Some(2),
            }],
            containers: vec![Container {
                id: 2,
                name: "Work".to_string(),
                color: crate::spaces::Color::Blue,
                keyring: None,
            }],
            search: SearchEngine::Startpage,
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
