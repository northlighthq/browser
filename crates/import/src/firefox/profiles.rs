//! Firefox's `profiles.ini`: the profiles of one installation and where they are.
//!
//! The format is an INI file with one `[ProfileN]` section per profile (`Name`, `Path`,
//! `IsRelative`); other sections (`[General]`, `[InstallXXXX]`, `[BackgroundTasks...]`)
//! are ignored.

use std::path::{Component, Path, PathBuf};

/// A profile as `profiles.ini` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub path: String,
    pub relative: bool,
}

/// Every `[ProfileN]` section with a `Path`, in file order.
pub fn parse(text: &str) -> Vec<Listed> {
    let mut out = Vec::new();
    let mut current: Option<Listed> = None;
    let push = |p: Option<Listed>, out: &mut Vec<Listed>| {
        if let Some(p) = p.filter(|p| !p.path.is_empty()) {
            out.push(p);
        }
    };
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            push(current.take(), &mut out);
            let section = &line[1..line.len() - 1];
            if section
                .strip_prefix("Profile")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                current = Some(Listed {
                    name: String::new(),
                    path: String::new(),
                    // Firefox treats a missing IsRelative as relative.
                    relative: true,
                });
            }
            continue;
        }
        let Some(profile) = current.as_mut() else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Name" => profile.name = value.trim().to_string(),
            "Path" => profile.path = value.trim().to_string(),
            "IsRelative" => profile.relative = value.trim() != "0",
            _ => {}
        }
    }
    push(current, &mut out);
    out
}

/// The directory of `listed` under the installation's `root`. A relative path must stay
/// inside `root` (no `..`, no absolute path); an absolute one must be absolute.
pub fn resolve(root: &Path, listed: &Listed) -> Option<PathBuf> {
    let path = Path::new(&listed.path);
    if listed.relative {
        let inside =
            !listed.path.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)));
        inside.then(|| root.join(path))
    } else {
        let clean = path.is_absolute()
            && path
                .components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
        clean.then(|| path.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_read_from_their_sections() {
        let text = "[Install4F96D1932A9F858E]\nDefault=x.default-release\nLocked=1\n\n\
                    [Profile1]\nName=default\nIsRelative=1\nPath=y.default\nDefault=1\n\n\
                    [Profile0]\r\nName = default-release \r\nIsRelative=0\r\nPath=/home/u/p\r\n\n\
                    [General]\nStartWithLastProfile=1\nVersion=2\n\n\
                    [ProfileX]\nName=bad\nPath=z\n\n[Profile2]\nName=no path\n";
        assert_eq!(
            parse(text),
            [
                Listed {
                    name: "default".into(),
                    path: "y.default".into(),
                    relative: true
                },
                Listed {
                    name: "default-release".into(),
                    path: "/home/u/p".into(),
                    relative: false
                },
            ]
        );
    }

    #[test]
    fn paths_cannot_leave_the_installation_unless_absolute() {
        let root = Path::new("/r");
        let listed = |path: &str, relative| Listed {
            name: String::new(),
            path: path.into(),
            relative,
        };
        assert_eq!(
            resolve(root, &listed("a.default", true)),
            Some("/r/a.default".into())
        );
        assert_eq!(
            resolve(root, &listed("Profiles/a", true)),
            Some("/r/Profiles/a".into())
        );
        for bad in ["../a", "/etc", "a/../../b", "./a", ""] {
            assert_eq!(resolve(root, &listed(bad, true)), None, "{bad}");
        }
        assert_eq!(
            resolve(root, &listed("/home/u/p", false)),
            Some("/home/u/p".into())
        );
        assert_eq!(resolve(root, &listed("rel", false)), None);
        assert_eq!(resolve(root, &listed("/home/../etc", false)), None);
    }
}
