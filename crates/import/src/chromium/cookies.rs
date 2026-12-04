//! Chromium's cookies: the `cookies` table of the profile's `Cookies` database
//! (`net/extras/sqlite/sqlite_persistent_cookie_store.cc`), values encrypted as `crypt`
//! describes. From database version 24 the decrypted value starts with the SHA-256 of
//! the cookie's domain, which is checked and removed.

use super::crypt::{Decryptor, Failure};
use crate::{Cookie, Error, Read, SameSite, chromium_time, db};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// Most cookies read.
pub const MAX_COOKIES: usize = 200_000;

/// Where a profile's cookie database is: `Network/Cookies` in newer versions, `Cookies`
/// in older ones.
pub fn path(profile: &Path) -> Option<PathBuf> {
    [
        profile.join("Network").join("Cookies"),
        profile.join("Cookies"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Reads the cookies of `profile` that have not expired at `now` (Unix seconds).
///
/// # Errors
/// The database cannot be opened or read, or the key its values need cannot be had.
pub fn read_profile(
    profile: &Path,
    decryptor: &Decryptor,
    now: i64,
) -> Result<Read<Cookie>, Error> {
    let Some(path) = path(profile) else {
        return Ok(Read::default());
    };
    let database = db::open(&path, "the cookie database")?;
    read_db(database.conn(), decryptor, now)
}

pub fn read_db(conn: &Connection, decryptor: &Decryptor, now: i64) -> Result<Read<Cookie>, Error> {
    let failed = |e: rusqlite::Error| Error(format!("cannot read the cookies: {e}"));
    let version: i64 = conn
        .query_row("SELECT value FROM meta WHERE key = 'version'", [], |r| {
            r.get::<_, String>(0)
                .map(|v| v.parse().unwrap_or(0))
                .or_else(|_| r.get::<_, i64>(0))
        })
        .unwrap_or(0);
    let has_partition = conn
        .prepare("SELECT top_frame_site_key FROM cookies LIMIT 0")
        .is_ok();
    let sql = format!(
        "SELECT host_key, name, value, encrypted_value, path, expires_utc, is_secure, \
         is_httponly, has_expires, samesite, creation_utc, {} FROM cookies",
        if has_partition {
            "top_frame_site_key"
        } else {
            "''"
        }
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| {
        Error(format!(
            "the cookie database has a format the importer does not know (version {version}): {e}"
        ))
    })?;
    let mut rows = stmt.query([]).map_err(failed)?;
    let mut read = Read::default();
    loop {
        let row = match rows.next() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(e) => return Err(failed(e)),
        };
        if read.items.len() >= MAX_COOKIES {
            read.skip("there were too many cookies");
            continue;
        }
        let domain: String = row.get(0).unwrap_or_default();
        let name: String = row.get(1).unwrap_or_default();
        let plain_value: Zeroizing<String> = Zeroizing::new(row.get(2).unwrap_or_default());
        let sealed: Zeroizing<Vec<u8>> = Zeroizing::new(row.get(3).unwrap_or_default());
        let path: String = row.get(4).unwrap_or_default();
        let expires: i64 = row.get(5).unwrap_or(0);
        let secure: bool = row.get::<_, i64>(6).unwrap_or(0) != 0;
        let http_only: bool = row.get::<_, i64>(7).unwrap_or(0) != 0;
        let has_expires: bool = row.get::<_, i64>(8).unwrap_or(0) != 0;
        let same_site = match row.get::<_, i64>(9).unwrap_or(-1) {
            0 => SameSite::None,
            1 => SameSite::Lax,
            2 => SameSite::Strict,
            _ => SameSite::Unspecified,
        };
        let created: i64 = row.get(10).unwrap_or(0);
        let partition: String = row.get(11).unwrap_or_default();
        if !partition.is_empty() {
            read.skip("cookies partitioned by the site they were embedded in");
            continue;
        }
        if domain.is_empty() || domain.chars().any(|c| c.is_control() || c == ' ') {
            read.skip("cookies without a valid domain");
            continue;
        }
        let expires = has_expires.then(|| chromium_time(expires));
        if expires.is_some_and(|e| e <= now) {
            read.skip("cookies that had expired");
            continue;
        }
        let value = if !plain_value.is_empty() || sealed.is_empty() {
            plain_value
        } else {
            let plain = match decryptor.decrypt(&sealed) {
                Ok(plain) => plain,
                Err(Failure::Key(e)) => return Err(e),
                Err(Failure::Value) => {
                    read.skip("cookies that did not decrypt");
                    continue;
                }
            };
            let body: &[u8] = if version >= 24 {
                let hash = ring::digest::digest(&ring::digest::SHA256, domain.as_bytes());
                match plain.strip_prefix(hash.as_ref()) {
                    Some(body) => body,
                    None => {
                        read.skip("cookies stored for another domain");
                        continue;
                    }
                }
            } else {
                &plain
            };
            match std::str::from_utf8(body) {
                Ok(text) => Zeroizing::new(text.to_string()),
                Err(_) => {
                    read.skip("cookies whose value is not text");
                    continue;
                }
            }
        };
        read.items.push(Cookie {
            domain,
            name,
            value,
            path: if path.is_empty() { "/".into() } else { path },
            secure,
            http_only,
            same_site,
            expires,
            created: chromium_time(created),
        });
    }
    Ok(read)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::crypt::tests::{FakeKeyring, seal};
    use super::*;
    use crate::db::tests::{file_with, temp_dir};

    /// The version 24 schema (`CreateV24Schema`) and its `meta` table.
    pub(crate) const SCHEMA: &str =
        "CREATE TABLE meta(key LONGVARCHAR NOT NULL UNIQUE PRIMARY KEY, value LONGVARCHAR);
        INSERT INTO meta VALUES ('version', '24');
        CREATE TABLE cookies(creation_utc INTEGER NOT NULL, host_key TEXT NOT NULL,
        top_frame_site_key TEXT NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL,
        encrypted_value BLOB NOT NULL, path TEXT NOT NULL, expires_utc INTEGER NOT NULL,
        is_secure INTEGER NOT NULL, is_httponly INTEGER NOT NULL, last_access_utc INTEGER NOT NULL,
        has_expires INTEGER NOT NULL, is_persistent INTEGER NOT NULL, priority INTEGER NOT NULL,
        samesite INTEGER NOT NULL, source_scheme INTEGER NOT NULL, source_port INTEGER NOT NULL,
        last_update_utc INTEGER NOT NULL, source_type INTEGER NOT NULL,
        has_cross_site_ancestor INTEGER NOT NULL);";

    /// 2030-01-01 and 2020-01-01 in Chromium time.
    const FUTURE: i64 = (1_893_456_000 + 11_644_473_600) * 1_000_000;
    const PAST: i64 = (1_577_836_800 + 11_644_473_600) * 1_000_000;
    const NOW: i64 = 1_767_225_600;

    #[expect(
        clippy::too_many_arguments,
        reason = "one argument per column of a test row"
    )]
    pub(crate) fn add(
        conn: &Connection,
        host: &str,
        name: &str,
        value: &str,
        sealed: &[u8],
        partition: &str,
        expires: i64,
        samesite: i64,
    ) {
        conn.execute(
            "INSERT INTO cookies VALUES (?1, ?2, ?3, ?4, ?5, ?6, '/', ?7, 1, 1, 0, 1, 1, 1, ?8, 2, 443, 0, 0, 0)",
            rusqlite::params![PAST, host, partition, name, value, sealed, expires, samesite],
        )
        .unwrap();
    }

    pub(crate) fn hashed(host: &str, value: &[u8]) -> Vec<u8> {
        let mut plain = ring::digest::digest(&ring::digest::SHA256, host.as_bytes())
            .as_ref()
            .to_vec();
        plain.extend_from_slice(value);
        plain
    }

    #[test]
    fn cookies_are_decrypted_checked_and_filtered() {
        let dir = temp_dir("cookies");
        std::fs::create_dir_all(dir.join("Network")).unwrap();
        let path = file_with(&dir.join("Network"), "Cookies", SCHEMA);
        let conn = Connection::open(&path).unwrap();
        add(
            &conn,
            ".a.test",
            "sid",
            "",
            &seal(b"v10", b"peanuts", &hashed(".a.test", b"s3cret")),
            "",
            FUTURE,
            1,
        );
        add(&conn, "b.test", "pref", "plain", b"", "", FUTURE, -1);
        add(
            &conn,
            "c.test",
            "old",
            "",
            &seal(b"v10", b"peanuts", &hashed("c.test", b"x")),
            "",
            PAST,
            0,
        );
        add(
            &conn,
            "d.test",
            "moved",
            "",
            &seal(b"v10", b"peanuts", &hashed("evil.test", b"x")),
            "",
            FUTURE,
            0,
        );
        add(
            &conn,
            "e.test",
            "chips",
            "v",
            b"",
            "https://top.test",
            FUTURE,
            0,
        );
        add(
            &conn,
            "f.test",
            "v11",
            "",
            &seal(b"v11", b"ring", &hashed("f.test", b"y")),
            "",
            FUTURE,
            2,
        );
        drop(conn);
        let keyring = FakeKeyring::holding(b"ring");
        let read = read_profile(&dir, &Decryptor::new(&keyring), NOW).unwrap();
        let got: Vec<(&str, &str, &str, SameSite)> = read
            .items
            .iter()
            .map(|c| {
                (
                    c.domain.as_str(),
                    c.name.as_str(),
                    c.value.as_str(),
                    c.same_site,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (".a.test", "sid", "s3cret", SameSite::Lax),
                ("b.test", "pref", "plain", SameSite::Unspecified),
                ("f.test", "v11", "y", SameSite::Strict),
            ]
        );
        assert_eq!(read.items[0].expires, Some(1_893_456_000));
        assert!(read.items[0].secure && read.items[0].http_only);
        assert_eq!(read.skipped.len(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn before_version_24_values_carry_no_domain_hash() {
        let dir = temp_dir("cookies23");
        let path = file_with(&dir, "Cookies", &SCHEMA.replace("'24'", "'23'"));
        let conn = Connection::open(&path).unwrap();
        add(
            &conn,
            "a.test",
            "n",
            "",
            &seal(b"v10", b"peanuts", b"raw"),
            "",
            FUTURE,
            0,
        );
        drop(conn);
        let keyring = FakeKeyring::holding(b"x");
        let read = read_profile(&dir, &Decryptor::new(&keyring), NOW).unwrap();
        assert_eq!(read.items[0].value.as_str(), "raw");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unknown_schema_is_an_error_and_no_database_is_nothing() {
        let dir = temp_dir("cookies-bad");
        let keyring = FakeKeyring::holding(b"x");
        assert!(
            read_profile(&dir, &Decryptor::new(&keyring), NOW)
                .unwrap()
                .items
                .is_empty()
        );
        file_with(&dir, "Cookies", "CREATE TABLE cookies(host_key TEXT);");
        assert!(read_profile(&dir, &Decryptor::new(&keyring), NOW).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
