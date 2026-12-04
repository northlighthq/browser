//! Profiles of the Chromium family (Chrome, Chromium, Brave, Edge, Vivaldi, Opera): one
//! directory per profile inside the browser's user data directory.

pub mod bookmarks;
pub mod cookies;
pub mod crypt;
pub mod keyring;
pub mod logins;
pub mod prefs;
pub mod session;

use crate::{Bookmark, Error, Read, Setting, Window, db};
use std::path::Path;

/// Reads the profile's bookmarks (none when it has no `Bookmarks` file).
pub fn read_bookmarks(profile: &Path) -> Result<Read<Bookmark>, Error> {
    let path = profile.join("Bookmarks");
    if !path.exists() {
        return Ok(Read::default());
    }
    let bytes = db::read_file(&path, "the bookmarks file")?;
    bookmarks::parse(&String::from_utf8_lossy(&bytes))
}

/// Reads the windows and tabs of the profile's last session.
pub fn read_tabs(profile: &Path) -> Result<Read<Window>, Error> {
    let Some(path) = session::latest_file(profile) else {
        return Ok(Read::default());
    };
    let bytes = db::read_file(&path, "the session file")?;
    session::parse(&bytes)
}

/// Reads the settings with an equivalent here.
pub fn read_settings(profile: &Path) -> Result<Vec<Setting>, Error> {
    let path = profile.join("Preferences");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes = db::read_file(&path, "the preferences file")?;
    prefs::parse(&String::from_utf8_lossy(&bytes))
}
