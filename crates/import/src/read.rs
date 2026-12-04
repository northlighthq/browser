//! Reading what the user chose from one profile, whichever family it belongs to, and
//! saying beforehand which files that reads.

use crate::chromium::{
    self,
    crypt::{Decryptor, KeySource},
};
use crate::firefox::{self, nss};
use crate::sources::{Family, Profile};
use crate::{Bookmark, Choices, Cookie, Error, Login, Read, Setting, Window};

/// What one import read: for each kind the user chose, what was read or why it failed.
#[derive(Debug, Default)]
pub struct Imported {
    pub bookmarks: Option<Result<Read<Bookmark>, Error>>,
    pub logins: Option<Result<Read<Login>, Error>>,
    pub windows: Option<Result<Read<Window>, Error>>,
    pub cookies: Option<Result<Read<Cookie>, Error>>,
    pub settings: Option<Result<Vec<Setting>, Error>>,
}

/// Why nothing was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The Firefox profile has a primary password and the one given is not it.
    PrimaryPassword,
}

/// What reading `choices` from `profile` reads, one line per kind, for the user to see
/// before anything is read.
pub fn plan(profile: &Profile, choices: Choices) -> Vec<String> {
    let mut out = Vec::new();
    let chromium = profile.browser.family == Family::Chromium;
    if choices.bookmarks {
        out.push(if chromium {
            "Bookmarks: the file \"Bookmarks\"".to_string()
        } else {
            "Bookmarks: the bookmarks of \"places.sqlite\" (not its history)".to_string()
        });
    }
    if choices.passwords {
        out.push(if chromium {
            format!(
                "Passwords: \"Login Data\" and \"Login Data For Account\", and the key \"{}\" \
                 from the system keyring if they need it",
                profile.browser.keyring_label.unwrap_or_default()
            )
        } else {
            "Passwords: \"logins.json\" and its key database \"key4.db\" (with the primary \
             password, if one is set)"
                .to_string()
        });
    }
    if choices.tabs {
        out.push(if chromium {
            "Open tabs: the newest file in \"Sessions\"".to_string()
        } else {
            "Open tabs: \"sessionstore.jsonlz4\" or \"sessionstore-backups/recovery.jsonlz4\""
                .to_string()
        });
    }
    if choices.cookies {
        out.push(if chromium {
            "Cookies: the cookie database \"Cookies\" (and the keyring key, if needed)".to_string()
        } else {
            "Cookies: \"cookies.sqlite\"".to_string()
        });
    }
    if choices.settings {
        out.push(if chromium {
            "Settings: \"Preferences\" (search engine and download folder only)".to_string()
        } else {
            "Settings: \"prefs.js\" and \"search.json.mozlz4\" (search engine and download \
             folder only)"
                .to_string()
        });
    }
    if choices.passwords || choices.cookies {
        // `sync::of_profile`: before offering to remove them from the source.
        out.push(if chromium {
            "Sync: whether \"Preferences\" says the profile syncs with an account (not the \
             account itself)"
                .to_string()
        } else {
            "Sync: whether \"prefs.js\" says the profile syncs with an account (not the \
             account itself)"
                .to_string()
        });
    }
    out
}

/// Whether reading `choices` from `profile` needs a Firefox primary password.
pub fn needs_primary_password(profile: &Profile, choices: Choices) -> Result<bool, Error> {
    if profile.browser.family != Family::Firefox || !(choices.passwords) {
        return Ok(false);
    }
    Ok(nss::KeyDb::read(&profile.dir)?.has_primary_password())
}

/// Reads `choices` from `profile`. `keys` gives the keyring secret of a Chromium
/// profile; `primary_password` unlocks a Firefox profile's key database (`""` for
/// none); `now` (Unix seconds) decides which cookies have expired.
pub fn read(
    profile: &Profile,
    choices: Choices,
    keys: &dyn KeySource,
    primary_password: &str,
    now: i64,
) -> Result<Imported, Stop> {
    let dir = &profile.dir;
    let mut out = Imported::default();
    match profile.browser.family {
        Family::Chromium => {
            let decryptor = Decryptor::new(keys);
            if choices.bookmarks {
                out.bookmarks = Some(chromium::read_bookmarks(dir));
            }
            if choices.passwords {
                let mut read = Read::default();
                out.logins =
                    Some(chromium::logins::read_profile(dir, &decryptor, &mut read).map(|()| read));
            }
            if choices.tabs {
                out.windows = Some(chromium::read_tabs(dir));
            }
            if choices.cookies {
                out.cookies = Some(chromium::cookies::read_profile(dir, &decryptor, now));
            }
            if choices.settings {
                out.settings = Some(chromium::read_settings(dir));
            }
        }
        Family::Firefox => {
            if choices.passwords {
                out.logins = Some(match nss::KeyDb::read(dir) {
                    Err(e) => Err(e),
                    Ok(db) => match db.unlock(primary_password) {
                        Err(nss::UnlockError::WrongPassword) => return Err(Stop::PrimaryPassword),
                        Err(nss::UnlockError::Other(e)) => Err(e),
                        Ok(keys) => nss::read_logins(dir, &keys),
                    },
                });
            }
            if choices.bookmarks {
                out.bookmarks = Some(firefox::places::read_profile(dir));
            }
            if choices.tabs {
                out.windows = Some(firefox::read_tabs(dir));
            }
            if choices.cookies {
                out.cookies = Some(firefox::cookies::read_profile(dir, now));
            }
            if choices.settings {
                out.settings = Some(firefox::prefs::read_profile(dir));
            }
        }
    }
    Ok(out)
}
