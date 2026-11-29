//! Interface preferences kept between sessions.
//!
//! Only preferences that say nothing about what the user browses are stored here, in
//! plain JSON in the profile. Browsing data (history, pinned tabs) is not written to
//! disk until it can be kept in an encrypted store, since readable browsing data on
//! disk is what infostealers collect.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// File name of the preferences, inside the profile root.
pub const FILE_NAME: &str = "settings.json";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Light theme instead of the dark one.
    pub light: bool,
    /// Sidebar shows icons only.
    pub compact: bool,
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
pub fn save(file: &Path, settings: Settings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(&settings)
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
                compact: false
            })
        );
    }

    #[test]
    fn rejects_unknown_fields_and_wrong_types() {
        assert!(parse(r#"{"light":true,"history":["https://x.test"]}"#).is_err());
        assert!(parse(r#"{"light":"yes"}"#).is_err());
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
        };
        save(&file, saved).unwrap();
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
