//! Location of the browser's data on disk.

use std::path::PathBuf;

/// Working name for the data directory, until the product name is final.
pub const APP_DIR_NAME: &str = "northlight-browser";

/// Paths handed to CEF. CEF requires `cache` to be inside `root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePaths {
    /// `root_cache_path`: everything the browser stores lives below it.
    pub root: PathBuf,
    /// `cache_path`: the (single) user profile.
    pub cache: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoHomeError;

impl std::fmt::Display for NoHomeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cannot locate the profile: neither XDG_DATA_HOME nor HOME is set"
        )
    }
}

/// Resolves the profile location following the XDG base directory spec.
///
/// `XDG_DATA_HOME` is used only when it is an absolute path, as the spec requires.
pub fn resolve(lookup: impl Fn(&str) -> Option<String>) -> Result<ProfilePaths, NoHomeError> {
    let data_home = lookup("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            lookup("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share"))
        })
        .ok_or(NoHomeError)?;

    let root = data_home.join(APP_DIR_NAME);
    let cache = root.join("profile");
    Ok(ProfilePaths { root, cache })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_absolute_xdg_data_home() {
        let paths = resolve(|k| match k {
            "XDG_DATA_HOME" => Some("/data".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(paths.root, PathBuf::from("/data/northlight-browser"));
        assert_eq!(
            paths.cache,
            PathBuf::from("/data/northlight-browser/profile")
        );
    }

    #[test]
    fn ignores_relative_xdg_data_home() {
        let paths = resolve(|k| match k {
            "XDG_DATA_HOME" => Some("relative/dir".into()),
            "HOME" => Some("/home/u".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            paths.root,
            PathBuf::from("/home/u/.local/share/northlight-browser")
        );
    }

    #[test]
    fn fails_without_home() {
        assert_eq!(resolve(|_| None), Err(NoHomeError));
    }

    #[test]
    fn cache_is_inside_root() {
        let paths = resolve(|k| (k == "HOME").then(|| "/home/u".to_string())).unwrap();
        assert!(paths.cache.starts_with(&paths.root));
    }
}
