//! Where downloaded files are saved.
//!
//! The file name suggested by a website comes from the network, so it is reduced to a
//! single safe path component before use.

use std::path::{Path, PathBuf};

/// Name used when a website suggests nothing usable.
const FALLBACK_NAME: &str = "download";
/// Longest file name kept, in bytes (common Linux file systems allow 255).
const MAX_NAME_BYTES: usize = 200;

/// The download directory: `XDG_DOWNLOAD_DIR` from the environment or from
/// `user-dirs.dirs` (the xdg-user-dirs configuration), else `$HOME/Downloads`.
pub fn directory(
    lookup: impl Fn(&str) -> Option<String>,
    user_dirs: Option<&str>,
) -> Option<PathBuf> {
    let home = lookup("HOME").filter(|h| !h.is_empty())?;
    let configured = lookup("XDG_DOWNLOAD_DIR")
        .or_else(|| user_dirs.and_then(parse_user_dirs))
        .map(|dir| dir.replace("$HOME", &home))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    Some(configured.unwrap_or_else(|| PathBuf::from(home).join("Downloads")))
}

/// The `XDG_DOWNLOAD_DIR="..."` value from a `user-dirs.dirs` file.
fn parse_user_dirs(contents: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let value = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=")?;
        Some(value.trim_matches('"').to_string())
    })
}

/// Turns a suggested file name into one safe path component.
pub fn sanitize(suggested: &str) -> String {
    let cleaned: String = suggested
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // No hidden files and no "." or "..".
    let cleaned = cleaned.trim().trim_start_matches('.').trim();
    let mut name = if cleaned.is_empty() {
        FALLBACK_NAME.to_string()
    } else {
        cleaned.to_string()
    };
    while name.len() > MAX_NAME_BYTES {
        name.pop();
    }
    name
}

/// A path in `dir` for `name` that does not exist yet: `name`, then `stem (1).ext`, ...
pub fn unique_path(dir: &Path, name: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let candidate = dir.join(name);
    if !exists(&candidate) {
        return candidate;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !exists(p))
        .unwrap_or(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| map.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn prefers_environment_then_user_dirs_then_home() {
        let user_dirs = "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Descargas\"\n";
        assert_eq!(
            directory(
                env(&[("HOME", "/h"), ("XDG_DOWNLOAD_DIR", "/dl")]),
                Some(user_dirs)
            ),
            Some(PathBuf::from("/dl"))
        );
        assert_eq!(
            directory(env(&[("HOME", "/h")]), Some(user_dirs)),
            Some(PathBuf::from("/h/Descargas"))
        );
        assert_eq!(
            directory(env(&[("HOME", "/h")]), None),
            Some(PathBuf::from("/h/Downloads"))
        );
        assert_eq!(directory(env(&[]), None), None);
    }

    #[test]
    fn ignores_relative_configured_directories() {
        assert_eq!(
            directory(env(&[("HOME", "/h"), ("XDG_DOWNLOAD_DIR", "rel")]), None),
            Some(PathBuf::from("/h/Downloads"))
        );
    }

    #[test]
    fn strips_path_traversal_and_hidden_names() {
        assert_eq!(sanitize("../../.bashrc"), "_.._.bashrc");
        assert_eq!(sanitize("/etc/passwd"), "_etc_passwd");
        assert_eq!(sanitize(".profile"), "profile");
        assert_eq!(sanitize(".."), FALLBACK_NAME);
        assert_eq!(sanitize("a\\b\0c\nd"), "a_b_c_d");
        assert_eq!(sanitize("   "), FALLBACK_NAME);
        assert_eq!(sanitize("report.pdf"), "report.pdf");
    }

    #[test]
    fn limits_name_length_on_char_boundaries() {
        let long = "é".repeat(150);
        let name = sanitize(&long);
        assert!(name.len() <= MAX_NAME_BYTES);
        assert!(name.chars().all(|c| c == 'é'));
    }

    #[test]
    fn picks_a_free_name() {
        let taken: HashSet<PathBuf> =
            [PathBuf::from("/d/a.txt"), PathBuf::from("/d/a (1).txt")].into();
        let exists = |p: &Path| taken.contains(p);
        assert_eq!(
            unique_path(Path::new("/d"), "a.txt", exists),
            PathBuf::from("/d/a (2).txt")
        );
        assert_eq!(
            unique_path(Path::new("/d"), "b.txt", exists),
            PathBuf::from("/d/b.txt")
        );
        let taken_plain: HashSet<PathBuf> = [PathBuf::from("/d/README")].into();
        assert_eq!(
            unique_path(Path::new("/d"), "README", |p| taken_plain.contains(p)),
            PathBuf::from("/d/README (1)")
        );
    }
}
