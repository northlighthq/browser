//! Reading the user's own data from another browser's profile on this machine, for the
//! browser's importer (ADR 0046): bookmarks, saved passwords, the tabs of the last
//! session, cookies and the few settings that have an equivalent.
//!
//! This crate is the importer's reading half; `app` asks the user, seals the passwords
//! in its vault, opens the tabs and sets the cookies. Design constraints:
//! - Nothing here starts on its own. Every function reads only the profile directory it
//!   is given, which the user chose in the browser's settings, and nothing goes over the
//!   network.
//! - Nothing is written outside the source profile, not even a temporary copy: SQLite
//!   databases are read into memory and opened there (`db`). The only writes to the
//!   source profile are in `cleanup`, which removes the secrets the user imported, once
//!   they confirm it.
//! - Decrypted secrets live in `Zeroizing` buffers and are never printed: `Debug` of
//!   every type that holds one is redacted, and error messages never quote a value,
//!   a user name or an address.
//! - Profiles are input from another program: every parser bounds what it reads, and
//!   every malformed record is skipped and counted, never trusted.
//! - The system keyring is reached only through its API (`chromium::keyring`); the one
//!   fixed key used is Chromium's documented `peanuts` key for values it stored without
//!   a keyring (`chromium::crypt`).
//!
//! Linux only: the profile locations, the system keyring (libsecret) and the browsers'
//! lock files are Linux's. On other platforms the crate is empty, and the browser
//! refuses to import with a message.

#![cfg(target_os = "linux")]
// Everything in this crate reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

pub mod chromium;
pub mod cleanup;
pub mod db;
mod decrypt;
pub mod firefox;
pub mod lock;
pub mod read;
pub mod sources;
pub mod sync;

use std::collections::BTreeMap;
use std::fmt;
use zeroize::Zeroizing;

pub use sources::{Browser, Family, Profile};

/// Largest file read from a profile, in bytes. Real bookmark files, password and cookie
/// databases and session files are far smaller; a larger one is refused rather than
/// read into memory.
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;

/// What the user chose to import.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Choices {
    pub bookmarks: bool,
    pub passwords: bool,
    pub tabs: bool,
    pub cookies: bool,
    pub settings: bool,
}

/// A bookmark: its address, its title, and the names of the folders it was in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub folders: Vec<String>,
}

/// A saved login. `url` is where it was saved (an origin or a page's address).
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub url: String,
    pub username: Zeroizing<String>,
    pub password: Zeroizing<String>,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Login([redacted])")
    }
}

/// How a cookie is sent with cross-site requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SameSite {
    Unspecified,
    None,
    Lax,
    Strict,
}

/// A cookie. `domain` is as the browser stored it: with a leading dot for a domain
/// cookie, without one for a host-only cookie.
#[derive(Clone, PartialEq, Eq)]
pub struct Cookie {
    pub domain: String,
    pub name: String,
    pub value: Zeroizing<String>,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
    /// When it expires, in seconds since the Unix epoch; `None` for a session cookie.
    pub expires: Option<i64>,
    /// When it was created, in seconds since the Unix epoch.
    pub created: i64,
}

impl fmt::Debug for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cookie([redacted])")
    }
}

/// A tab of the last session: the page it showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub url: String,
    pub title: String,
}

/// A window of the last session with its tabs, in their order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Window {
    pub tabs: Vec<Tab>,
}

/// A settings value found in the source profile, as the source stored it; `app`
/// decides what it maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setting {
    /// The default search engine: its name and, when the source stores one that works
    /// outside it, its search URL with `%s` for the query (empty otherwise).
    SearchEngine { name: String, template: String },
    /// Where downloads are saved.
    DownloadDir(String),
    /// Something the source sets that has no equivalent here (shown by name only).
    Unmapped(String),
}

/// What was read of one kind, and what was left out and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read<T> {
    pub items: Vec<T>,
    /// How many records were left out, by reason (a short sentence without values).
    pub skipped: BTreeMap<&'static str, usize>,
}

impl<T> Default for Read<T> {
    fn default() -> Self {
        Read {
            items: Vec::new(),
            skipped: BTreeMap::new(),
        }
    }
}

impl<T> Read<T> {
    pub fn skip(&mut self, why: &'static str) {
        *self.skipped.entry(why).or_insert(0) += 1;
    }
}

/// Why something could not be read. The message names files and what to do, never a
/// value from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(text: String) -> Self {
        Error(text)
    }
}

/// Microseconds between 1601-01-01 (Windows' and Chromium's epoch) and the Unix epoch.
const WINDOWS_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;

/// A Chromium time (microseconds since 1601-01-01) in seconds since the Unix epoch.
pub fn chromium_time(micros: i64) -> i64 {
    micros.div_euclid(1_000_000) - WINDOWS_EPOCH_OFFSET_SECS
}

/// Whether `url` is an address worth opening or keeping: `http` or `https`, bounded,
/// without control characters. Other schemes (`file:`, `javascript:`, `data:`, the
/// source browser's own pages) are left out.
pub fn web_url(url: &str) -> bool {
    let lower = url
        .get(..8)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && url.len() <= 8192
        && !url.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_times_convert_to_unix_seconds() {
        // 2021-01-01T00:00:00Z.
        assert_eq!(chromium_time(13_253_932_800_000_000), 1_609_459_200);
        assert_eq!(chromium_time(0), -WINDOWS_EPOCH_OFFSET_SECS);
    }

    #[test]
    fn only_web_addresses_are_kept() {
        assert!(web_url("https://example.test/a?b"));
        assert!(web_url("HTTP://example.test/"));
        for url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "chrome://settings",
            "about:home",
            "data:text/html,x",
            "",
            "https://x.test/\n",
        ] {
            assert!(!web_url(url), "{url}");
        }
        assert!(!web_url(&format!("https://x.test/{}", "a".repeat(9000))));
    }

    #[test]
    fn secrets_are_not_printed() {
        let login = Login {
            url: "https://a.test".into(),
            username: Zeroizing::new("user".into()),
            password: Zeroizing::new("hunter2".into()),
        };
        let text = format!("{login:?}");
        assert!(!text.contains("hunter2") && !text.contains("user"));
    }
}
