//! Which browsers are installed for this user, and their profiles.
//!
//! Only known locations under the user's home are looked at: the directories each
//! browser uses when installed from the distribution, as a Flatpak or as a Snap. What
//! is read to list profiles is limited to the profile names: Chromium's `Local State`
//! (`profile.info_cache`) and Firefox's `profiles.ini`. Nothing else of a profile is
//! opened until the user picked it and saw what will be read.
//!
//! Home and configuration directories are passed in (`Home`), so tests use temporary
//! directories and the real ones are never touched.

use crate::firefox::profiles;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The two families of profile formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Chromium,
    Firefox,
}

/// How a browser was installed, which decides where its profiles are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    System,
    Flatpak,
    Snap,
}

impl Install {
    pub fn label(self) -> &'static str {
        match self {
            Install::System => "",
            Install::Flatpak => "Flatpak",
            Install::Snap => "Snap",
        }
    }
}

/// A browser the importer knows.
#[derive(Debug, PartialEq, Eq)]
pub struct Browser {
    /// Stable identifier (`chrome`, `firefox` ...).
    pub id: &'static str,
    pub name: &'static str,
    pub family: Family,
    /// Where its data directory is, relative to the home or configuration directory.
    pub places: &'static [(Install, Base, &'static str)],
    /// For the Chromium family: the `application` attribute of the key Chromium stores in
    /// the Secret Service (`chrome_libsecret_os_crypt_password_v2`).
    pub keyring_application: Option<&'static str>,
    /// For the Chromium family: the label of that key, shown to the user.
    pub keyring_label: Option<&'static str>,
}

/// Which directory a place is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    /// The home directory.
    Home,
    /// `$XDG_CONFIG_HOME`, or `~/.config`.
    Config,
}

use Install::{Flatpak, Snap, System};

/// Every browser the importer knows. Chromium's own key names are from
/// `components/os_crypt/async/browser/freedesktop_secret_key_provider.h`; those of the
/// other Chromium browsers follow their product names (Brave's is documented by Brave;
/// Edge's, Vivaldi's and Opera's are not checked against a real installation).
pub const BROWSERS: &[Browser] = &[
    Browser {
        id: "chrome",
        name: "Google Chrome",
        family: Family::Chromium,
        places: &[
            (System, Base::Config, "google-chrome"),
            (
                Flatpak,
                Base::Home,
                ".var/app/com.google.Chrome/config/google-chrome",
            ),
        ],
        keyring_application: Some("chrome"),
        keyring_label: Some("Chrome Safe Storage"),
    },
    Browser {
        id: "chrome-beta",
        name: "Google Chrome Beta",
        family: Family::Chromium,
        places: &[(System, Base::Config, "google-chrome-beta")],
        keyring_application: Some("chrome"),
        keyring_label: Some("Chrome Safe Storage"),
    },
    Browser {
        id: "chromium",
        name: "Chromium",
        family: Family::Chromium,
        places: &[
            (System, Base::Config, "chromium"),
            (
                Flatpak,
                Base::Home,
                ".var/app/org.chromium.Chromium/config/chromium",
            ),
            (Snap, Base::Home, "snap/chromium/common/chromium"),
        ],
        keyring_application: Some("chromium"),
        keyring_label: Some("Chromium Safe Storage"),
    },
    Browser {
        id: "brave",
        name: "Brave",
        family: Family::Chromium,
        places: &[
            (System, Base::Config, "BraveSoftware/Brave-Browser"),
            (
                Flatpak,
                Base::Home,
                ".var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser",
            ),
            (
                Snap,
                Base::Home,
                "snap/brave/current/.config/BraveSoftware/Brave-Browser",
            ),
        ],
        keyring_application: Some("brave"),
        keyring_label: Some("Brave Safe Storage"),
    },
    Browser {
        id: "edge",
        name: "Microsoft Edge",
        family: Family::Chromium,
        places: &[
            (System, Base::Config, "microsoft-edge"),
            (
                Flatpak,
                Base::Home,
                ".var/app/com.microsoft.Edge/config/microsoft-edge",
            ),
        ],
        keyring_application: Some("microsoft-edge"),
        keyring_label: Some("Microsoft Edge Safe Storage"),
    },
    Browser {
        id: "vivaldi",
        name: "Vivaldi",
        family: Family::Chromium,
        places: &[
            (System, Base::Config, "vivaldi"),
            (
                Flatpak,
                Base::Home,
                ".var/app/com.vivaldi.Vivaldi/config/vivaldi",
            ),
        ],
        keyring_application: Some("vivaldi"),
        keyring_label: Some("Vivaldi Safe Storage"),
    },
    Browser {
        id: "opera",
        name: "Opera",
        family: Family::Chromium,
        places: &[
            (System, Base::Config, "opera"),
            (Flatpak, Base::Home, ".var/app/com.opera.Opera/config/opera"),
        ],
        keyring_application: Some("chromium"),
        keyring_label: Some("Chromium Safe Storage"),
    },
    Browser {
        id: "firefox",
        name: "Firefox",
        family: Family::Firefox,
        places: &[
            (System, Base::Home, ".mozilla/firefox"),
            // Firefox 147 and later create new profiles under the XDG directory.
            (System, Base::Config, "mozilla/firefox"),
            (
                Flatpak,
                Base::Home,
                ".var/app/org.mozilla.firefox/.mozilla/firefox",
            ),
            (
                Flatpak,
                Base::Home,
                ".var/app/org.mozilla.firefox/config/mozilla/firefox",
            ),
            (Snap, Base::Home, "snap/firefox/common/.mozilla/firefox"),
        ],
        keyring_application: None,
        keyring_label: None,
    },
    Browser {
        id: "librewolf",
        name: "LibreWolf",
        family: Family::Firefox,
        places: &[
            (System, Base::Home, ".librewolf"),
            (System, Base::Config, "librewolf/librewolf"),
            (
                Flatpak,
                Base::Home,
                ".var/app/io.gitlab.librewolf-community/.librewolf",
            ),
        ],
        keyring_application: None,
        keyring_label: None,
    },
    Browser {
        id: "zen",
        name: "Zen",
        family: Family::Firefox,
        places: &[
            (System, Base::Home, ".zen"),
            (System, Base::Config, "zen"),
            (Flatpak, Base::Home, ".var/app/app.zen_browser.zen/.zen"),
        ],
        keyring_application: None,
        keyring_label: None,
    },
    Browser {
        id: "floorp",
        name: "Floorp",
        family: Family::Firefox,
        places: &[
            (System, Base::Home, ".floorp"),
            (Flatpak, Base::Home, ".var/app/one.ablaze.floorp/.floorp"),
        ],
        keyring_application: None,
        keyring_label: None,
    },
];

/// The user's home and configuration directories, absolute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Home {
    pub home: PathBuf,
    pub config: PathBuf,
}

impl Home {
    /// From the environment: `HOME`, and `XDG_CONFIG_HOME` when it is absolute (the XDG
    /// Base Directory rule), otherwise `~/.config`.
    pub fn from_env(env: impl Fn(&str) -> Option<String>) -> Option<Home> {
        let home = PathBuf::from(env("HOME").filter(|h| !h.is_empty())?);
        if !home.is_absolute() {
            return None;
        }
        let config = env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Some(Home { home, config })
    }

    /// The home of a test double: `root` and `root/.config`.
    pub fn under(root: &Path) -> Home {
        Home {
            home: root.to_path_buf(),
            config: root.join(".config"),
        }
    }

    fn base(&self, base: Base) -> &Path {
        match base {
            Base::Home => &self.home,
            Base::Config => &self.config,
        }
    }
}

/// A profile of an installed browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub browser: &'static Browser,
    pub install: Install,
    /// The browser's data directory: Chromium's user data directory (holding
    /// `Local State` and the lock), or the directory holding Firefox's `profiles.ini`.
    pub root: PathBuf,
    /// The profile's own directory.
    pub dir: PathBuf,
    /// The name the user gave it in that browser, cleaned for display.
    pub name: String,
}

impl Profile {
    /// A stable identifier for the UI: browser, installation and directory.
    pub fn key(&self) -> String {
        format!("{}:{}", self.browser.id, self.dir.display())
    }
}

/// Most profiles listed per browser installation.
const MAX_PROFILES: usize = 64;
/// Longest profile name shown, in characters.
const MAX_NAME_CHARS: usize = 80;
/// Largest `Local State` or `profiles.ini` read, in bytes.
const MAX_LIST_BYTES: u64 = 8 * 1024 * 1024;

/// The profiles of every known browser found under `home`.
pub fn detect(home: &Home) -> Vec<Profile> {
    let mut out = Vec::new();
    for browser in BROWSERS {
        for &(install, base, relative) in browser.places {
            let root = home.base(base).join(relative);
            if !root.is_dir() {
                continue;
            }
            let found = match browser.family {
                Family::Chromium => chromium_profiles(&root),
                Family::Firefox => firefox_profiles(&root),
            };
            for (dir, name) in found.into_iter().take(MAX_PROFILES) {
                // The same directory can be reached twice (a link from the XDG place).
                if out.iter().any(|p: &Profile| same_dir(&p.dir, &dir)) {
                    continue;
                }
                out.push(Profile {
                    browser,
                    install,
                    root: root.clone(),
                    dir,
                    name,
                });
            }
        }
    }
    out
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Cleans a profile name for display: no control characters, bounded.
fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

fn read_small(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_LIST_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[derive(Deserialize)]
struct LocalState {
    #[serde(default)]
    profile: LocalStateProfiles,
}

#[derive(Deserialize, Default)]
struct LocalStateProfiles {
    #[serde(default)]
    info_cache: BTreeMap<String, InfoCacheEntry>,
}

#[derive(Deserialize)]
struct InfoCacheEntry {
    #[serde(default)]
    name: String,
}

/// Whether `name` is a profile directory name Chromium writes (`Default`, `Profile 3`,
/// `Guest Profile` and `System Profile` are not user profiles), and safe as a single
/// path component.
fn chromium_profile_dir(name: &str) -> bool {
    let plain =
        !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0']);
    plain && name != "Guest Profile" && name != "System Profile"
}

/// Chromium profiles of the user data directory `root`: those `Local State` lists that
/// have a `Preferences` file, or, without a readable `Local State`, every directory with
/// one.
fn chromium_profiles(root: &Path) -> Vec<(PathBuf, String)> {
    let listed = read_small(&root.join("Local State"))
        .and_then(|text| serde_json::from_str::<LocalState>(&text).ok())
        .map(|state| state.profile.info_cache);
    let mut out = Vec::new();
    match listed {
        Some(cache) if !cache.is_empty() => {
            for (dir_name, entry) in cache {
                if !chromium_profile_dir(&dir_name) {
                    continue;
                }
                let dir = root.join(&dir_name);
                if dir.join("Preferences").is_file() {
                    let name = clean_name(&entry.name);
                    out.push((dir, if name.is_empty() { dir_name } else { name }));
                }
            }
        }
        _ => {
            let Ok(entries) = std::fs::read_dir(root) else {
                return out;
            };
            let mut names: Vec<String> = entries
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| chromium_profile_dir(n) && root.join(n).join("Preferences").is_file())
                .collect();
            names.sort();
            out.extend(names.into_iter().map(|n| (root.join(&n), n)));
        }
    }
    out
}

/// Firefox profiles listed in `root/profiles.ini` whose directories exist.
fn firefox_profiles(root: &Path) -> Vec<(PathBuf, String)> {
    let Some(text) = read_small(&root.join("profiles.ini")) else {
        return Vec::new();
    };
    profiles::parse(&text)
        .into_iter()
        .filter_map(|p| {
            let dir = profiles::resolve(root, &p)?;
            dir.is_dir().then(|| (dir, clean_name(&p.name)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::temp_dir;

    #[test]
    fn home_comes_from_the_environment() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            Home::from_env(env(&[("HOME", "/home/u")])),
            Some(Home {
                home: "/home/u".into(),
                config: "/home/u/.config".into()
            })
        );
        assert_eq!(
            Home::from_env(env(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/c")]))
                .unwrap()
                .config,
            PathBuf::from("/c")
        );
        // A relative XDG directory is ignored, as the specification says.
        assert_eq!(
            Home::from_env(env(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "rel")]))
                .unwrap()
                .config,
            PathBuf::from("/home/u/.config")
        );
        assert_eq!(Home::from_env(env(&[])), None);
        assert_eq!(Home::from_env(env(&[("HOME", "relative")])), None);
    }

    #[test]
    fn chromium_and_firefox_profiles_are_found_with_their_names() {
        let root = temp_dir("detect");
        let home = Home::under(&root);
        let chrome = home.config.join("google-chrome");
        for dir in ["Default", "Profile 2", "Guest Profile", "Stale"] {
            std::fs::create_dir_all(chrome.join(dir)).unwrap();
            std::fs::write(chrome.join(dir).join("Preferences"), "{}").unwrap();
        }
        std::fs::write(
            chrome.join("Local State"),
            r#"{"profile":{"info_cache":{
                "Default":{"name":"Work\u0007"},
                "Profile 2":{"name":""},
                "Guest Profile":{"name":"Guest"},
                "../escape":{"name":"x"},
                "Missing":{"name":"gone"}}}}"#,
        )
        .unwrap();
        let firefox = root.join(".mozilla/firefox");
        std::fs::create_dir_all(firefox.join("abc.default-release")).unwrap();
        std::fs::write(
            firefox.join("profiles.ini"),
            "[Profile0]\nName=default-release\nIsRelative=1\nPath=abc.default-release\n\n[Profile1]\nName=gone\nIsRelative=1\nPath=missing\n",
        )
        .unwrap();
        let brave_flatpak =
            root.join(".var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser/Default");
        std::fs::create_dir_all(&brave_flatpak).unwrap();
        std::fs::write(brave_flatpak.join("Preferences"), "{}").unwrap();

        let found: Vec<(String, Install, String)> = detect(&home)
            .into_iter()
            .map(|p| (p.browser.id.to_string(), p.install, p.name))
            .collect();
        assert_eq!(
            found,
            [
                ("chrome".to_string(), System, "Work".to_string()),
                ("chrome".to_string(), System, "Profile 2".to_string()),
                ("brave".to_string(), Flatpak, "Default".to_string()),
                ("firefox".to_string(), System, "default-release".to_string()),
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_missing_local_state_lists_profile_directories() {
        let root = temp_dir("nolocal");
        let chromium = root.join(".config/chromium");
        for dir in ["Profile 1", "Default", "NoPrefs"] {
            std::fs::create_dir_all(chromium.join(dir)).unwrap();
        }
        std::fs::write(chromium.join("Default/Preferences"), "{}").unwrap();
        std::fs::write(chromium.join("Profile 1/Preferences"), "{}").unwrap();
        std::fs::write(chromium.join("Local State"), "not json").unwrap();
        let names: Vec<String> = detect(&Home::under(&root))
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Default", "Profile 1"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nothing_is_found_in_an_empty_home() {
        let root = temp_dir("empty");
        assert!(detect(&Home::under(&root)).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn every_browser_has_a_unique_id_and_chromium_ones_a_keyring_entry() {
        for (i, b) in BROWSERS.iter().enumerate() {
            assert!(BROWSERS[..i].iter().all(|o| o.id != b.id), "{}", b.id);
            assert_eq!(
                b.family == Family::Chromium,
                b.keyring_application.is_some() && b.keyring_label.is_some(),
                "{}",
                b.id
            );
            assert!(
                b.places
                    .iter()
                    .all(|(_, _, p)| !p.starts_with('/') && !p.contains(".."))
            );
        }
    }
}
