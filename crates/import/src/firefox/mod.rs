//! Profiles of the Firefox family (Firefox, LibreWolf, Zen, Floorp): directories listed
//! in the installation's `profiles.ini`.

pub mod cookies;
pub mod der;
pub mod mozlz4;
pub mod nss;
pub mod places;
pub mod prefs;
pub mod profiles;
pub mod session;

use crate::{Error, Read, Window};
use std::path::Path;

/// Reads the windows and tabs of the profile's last session.
pub fn read_tabs(profile: &Path) -> Result<Read<Window>, Error> {
    match session::latest_file(profile) {
        Some(path) => session::read_file(&path),
        None => Ok(Read::default()),
    }
}
