//! Location of the browser's data on disk, and the move of a profile from the name the
//! browser had before.
//!
//! Deciding where the profile is and whether an old one moves is pure (the environment
//! and what is on disk are passed in); the browser process does the move itself, before
//! anything reads or creates the profile.

use std::path::{Path, PathBuf};

/// The product's name in paths: the data directory, `/opt/<name>` and the command
/// (`packaging/name.env`'s `NAME`, which `stage.sh` checks against this).
pub const APP_DIR_NAME: &str = "nyzuri-browser";

/// The data directory's name under the browser's earlier working name. A profile found
/// there, and none under [`APP_DIR_NAME`], is moved to the new name at start.
pub const LEGACY_APP_DIR_NAME: &str = "northlight-browser";

/// Paths handed to CEF. CEF requires `cache` to be inside `root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePaths {
    /// `root_cache_path`: everything the browser stores lives below it.
    pub root: PathBuf,
    /// `cache_path`: the (single) user profile.
    pub cache: PathBuf,
}

/// No usable base directory for the profile; the variables that were consulted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoHomeError(&'static str);

impl std::fmt::Display for NoHomeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cannot locate the profile: {}", self.0)
    }
}

/// Resolves the profile location for the platform: the XDG data directory on Linux,
/// the local application data directory on Windows.
pub fn resolve(lookup: impl Fn(&str) -> Option<String>) -> Result<ProfilePaths, NoHomeError> {
    #[cfg(windows)]
    return resolve_windows(lookup);
    #[cfg(not(windows))]
    return resolve_xdg(lookup);
}

/// Resolves the profile location following the XDG base directory spec.
///
/// `XDG_DATA_HOME` is used only when it is an absolute path, as the spec requires. The
/// check is on the string (a leading `/`), so the rule is the same, and tested, on every
/// platform.
#[cfg(any(not(windows), test))]
fn resolve_xdg(lookup: impl Fn(&str) -> Option<String>) -> Result<ProfilePaths, NoHomeError> {
    let data_home = lookup("XDG_DATA_HOME")
        .filter(|p| p.starts_with('/'))
        .map(PathBuf::from)
        .or_else(|| {
            lookup("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share"))
        })
        .ok_or(NoHomeError("neither XDG_DATA_HOME nor HOME is set"))?;
    Ok(paths_in(data_home))
}

/// Resolves the profile location below `%LOCALAPPDATA%` (machine-local, not roamed),
/// where Windows applications keep caches and profiles.
///
/// The value must be an absolute path (`C:\...` or `\\server\...`); a relative one
/// would place the profile wherever the browser happens to be started.
#[cfg(any(windows, test))]
fn resolve_windows(lookup: impl Fn(&str) -> Option<String>) -> Result<ProfilePaths, NoHomeError> {
    let local = lookup("LOCALAPPDATA")
        .filter(|p| is_absolute_windows_path(p))
        .ok_or(NoHomeError("LOCALAPPDATA is not set to an absolute path"))?;
    Ok(paths_in(PathBuf::from(local)))
}

/// Whether `path` is an absolute Windows path: a drive letter followed by a separator,
/// or a UNC path. Checked on the string so that the rule is the same (and tested) on
/// every platform.
#[cfg(any(windows, test))]
fn is_absolute_windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    drive || path.starts_with(r"\\")
}

fn paths_in(base: PathBuf) -> ProfilePaths {
    let root = base.join(APP_DIR_NAME);
    let cache = root.join("profile");
    ProfilePaths { root, cache }
}

/// Where a real profile root was under the earlier name: `root` with [`APP_DIR_NAME`]
/// at the start of its last component replaced by [`LEGACY_APP_DIR_NAME`], for the
/// installed profile (`<data>/<name>`) and the portable one (`<data>/<name>-portable`).
/// `None` for any other directory (a `--user-data-dir`, which never moves).
pub fn legacy_root(root: &Path) -> Option<PathBuf> {
    let name = root.file_name()?.to_str()?;
    let rest = name.strip_prefix(APP_DIR_NAME)?;
    if !rest.is_empty() && rest != "-portable" {
        return None;
    }
    Some(root.with_file_name(format!("{LEGACY_APP_DIR_NAME}{rest}")))
}

/// What is at a profile location, without following a final symbolic link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Missing,
    Directory,
    /// A symbolic link, whether or not it leads anywhere.
    Link,
    /// A file or anything else that is not a directory.
    Other,
}

/// What becomes of the profile under the earlier name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    /// Nothing to move: there is no old profile, or it is the new one.
    Nothing,
    /// Only the old profile exists: rename `from` (a directory, or a link to one, which
    /// is moved as a link) to `to`.
    Rename { from: PathBuf, to: PathBuf },
    /// Both exist and are different directories: the new one is used and the old one
    /// left as it is, with a warning.
    Both { old: PathBuf, new: PathBuf },
    /// The old location holds something that is not a profile: left as it is, with a
    /// warning.
    NotAProfile { old: PathBuf },
}

/// Decides the move from `old` to `new` given what is at each and, when both exist,
/// whether they are the same directory (one a link to the other). A dangling link at
/// `new` counts as present: the browser never replaces what the user put there.
pub fn plan_move(old: &Path, old_entry: Entry, new: &Path, new_entry: Entry, same: bool) -> Move {
    if old == new {
        return Move::Nothing;
    }
    match (old_entry, new_entry) {
        (Entry::Missing, _) => Move::Nothing,
        (Entry::Other, _) => Move::NotAProfile {
            old: old.to_path_buf(),
        },
        (Entry::Directory | Entry::Link, Entry::Missing) => Move::Rename {
            from: old.to_path_buf(),
            to: new.to_path_buf(),
        },
        (Entry::Directory | Entry::Link, _) if same => Move::Nothing,
        (Entry::Directory | Entry::Link, _) => Move::Both {
            old: old.to_path_buf(),
            new: new.to_path_buf(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_absolute_xdg_data_home() {
        let paths = resolve_xdg(|k| match k {
            "XDG_DATA_HOME" => Some("/data".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(paths.root, PathBuf::from("/data/nyzuri-browser"));
        assert_eq!(paths.cache, PathBuf::from("/data/nyzuri-browser/profile"));
    }

    #[test]
    fn ignores_relative_xdg_data_home() {
        let paths = resolve_xdg(|k| match k {
            "XDG_DATA_HOME" => Some("relative/dir".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            paths.root,
            PathBuf::from("/home/u/.local/share/nyzuri-browser")
        );
    }

    #[test]
    fn fails_without_home() {
        assert!(resolve_xdg(|_| None).is_err());
    }

    #[test]
    fn cache_is_inside_root() {
        let paths = resolve_xdg(|k| (k == "HOME").then(|| "/home/u".to_string())).unwrap();
        assert!(paths.cache.starts_with(&paths.root));
    }

    #[test]
    fn the_old_profile_is_beside_the_new_one_for_installed_and_portable_copies() {
        let data = Path::new("/home/u/.local/share");
        let installed = data.join(APP_DIR_NAME);
        assert_eq!(
            legacy_root(&installed),
            Some(data.join(LEGACY_APP_DIR_NAME))
        );
        let portable = data.join(format!("{APP_DIR_NAME}-portable"));
        assert_eq!(
            legacy_root(&portable),
            Some(data.join(format!("{LEGACY_APP_DIR_NAME}-portable")))
        );
    }

    #[test]
    fn other_directories_have_no_old_profile() {
        for root in [
            "/tmp/browser-dev-1".to_string(),
            format!("/data/{APP_DIR_NAME}-dev"),
            format!("/data/{APP_DIR_NAME}-portable-2"),
            format!("/data/x{APP_DIR_NAME}"),
            "/".to_string(),
        ] {
            assert_eq!(legacy_root(Path::new(&root)), None, "{root}");
        }
    }

    #[test]
    fn the_old_profile_follows_the_resolved_base_with_a_relative_xdg_data_home() {
        let paths = resolve_xdg(|k| match k {
            "XDG_DATA_HOME" => Some("relative/dir".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            legacy_root(&paths.root),
            Some(PathBuf::from("/home/u/.local/share").join(LEGACY_APP_DIR_NAME))
        );
        let paths = resolve_xdg(|k| match k {
            "XDG_DATA_HOME" => Some("/data".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            legacy_root(&paths.root),
            Some(PathBuf::from("/data").join(LEGACY_APP_DIR_NAME))
        );
    }

    const OLD: &str = "/d/old-browser";
    const NEW: &str = "/d/new-browser";

    fn plan(old: Entry, new: Entry, same: bool) -> Move {
        plan_move(Path::new(OLD), old, Path::new(NEW), new, same)
    }

    #[test]
    fn only_an_old_profile_is_renamed() {
        for old in [Entry::Directory, Entry::Link] {
            assert_eq!(
                plan(old, Entry::Missing, false),
                Move::Rename {
                    from: OLD.into(),
                    to: NEW.into()
                },
                "{old:?}"
            );
        }
    }

    #[test]
    fn without_an_old_profile_nothing_moves() {
        for new in [Entry::Missing, Entry::Directory, Entry::Link, Entry::Other] {
            assert_eq!(plan(Entry::Missing, new, false), Move::Nothing, "{new:?}");
        }
    }

    #[test]
    fn with_both_profiles_nothing_moves_and_the_user_is_told() {
        // A dangling link or a file at the new location counts as present too.
        for old in [Entry::Directory, Entry::Link] {
            for new in [Entry::Directory, Entry::Link, Entry::Other] {
                assert_eq!(
                    plan(old, new, false),
                    Move::Both {
                        old: OLD.into(),
                        new: NEW.into()
                    },
                    "{old:?} {new:?}"
                );
            }
        }
    }

    #[test]
    fn one_profile_linked_from_the_other_name_is_not_two() {
        for (old, new) in [
            (Entry::Link, Entry::Directory),
            (Entry::Directory, Entry::Link),
        ] {
            assert_eq!(plan(old, new, true), Move::Nothing, "{old:?} {new:?}");
        }
    }

    #[test]
    fn an_old_location_that_is_not_a_directory_is_left_alone() {
        for new in [Entry::Missing, Entry::Directory] {
            assert_eq!(
                plan(Entry::Other, new, false),
                Move::NotAProfile { old: OLD.into() }
            );
        }
    }

    #[test]
    fn the_same_location_under_both_names_moves_nothing() {
        let same = Path::new(NEW);
        assert_eq!(
            plan_move(same, Entry::Directory, same, Entry::Directory, false),
            Move::Nothing
        );
    }

    #[test]
    fn windows_profile_lives_in_local_app_data() {
        let local = r"C:\Users\u\AppData\Local";
        let paths = resolve_windows(|k| (k == "LOCALAPPDATA").then(|| local.to_string())).unwrap();
        assert_eq!(paths.root, PathBuf::from(local).join(APP_DIR_NAME));
        assert!(paths.cache.starts_with(&paths.root));
    }

    #[test]
    fn windows_ignores_xdg_and_home() {
        let unix_only = |k: &str| match k {
            "XDG_DATA_HOME" => Some("/data".to_string()),
            "HOME" => Some("/home/u".to_string()),
            _ => None,
        };
        assert!(resolve_windows(unix_only).is_err());
    }

    #[test]
    fn windows_refuses_missing_empty_or_relative_local_app_data() {
        for value in [
            None,
            Some(""),
            Some("AppData\\Local"),
            Some("C:"),
            Some("C:relative"),
            Some("/tmp"),
        ] {
            let result = resolve_windows(|k| {
                (k == "LOCALAPPDATA")
                    .then(|| value.map(str::to_string))
                    .flatten()
            });
            assert!(result.is_err(), "{value:?}");
        }
    }

    #[test]
    fn windows_absolute_paths() {
        for path in [r"C:\x", "c:/x", r"\\server\share\x", r"Z:\"] {
            assert!(is_absolute_windows_path(path), "{path}");
        }
    }
}
