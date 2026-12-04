//! Firefox's cookies: the `moz_cookies` table of `cookies.sqlite`. Values are stored
//! unencrypted. Cookies of Firefox's containers and partitioned cookies (a non-empty
//! `originAttributes`) are left out: importing them into one cookie jar would join
//! identities the user kept apart.

use crate::{Cookie, Error, Read, SameSite, db};
use std::path::Path;
use zeroize::Zeroizing;

/// Most cookies read.
pub const MAX_COOKIES: usize = 200_000;
/// Expiry values above this are milliseconds (newer Firefox versions), below it
/// seconds: 10^11 seconds is in the year 5138.
const MILLISECONDS_FROM: i64 = 100_000_000_000;

/// Reads the cookies of `profile` that have not expired at `now` (Unix seconds).
pub fn read_profile(profile: &Path, now: i64) -> Result<Read<Cookie>, Error> {
    let path = profile.join("cookies.sqlite");
    if !path.exists() {
        return Ok(Read::default());
    }
    let database = db::open(&path, "the cookie database")?;
    read_db(database.conn(), now)
}

pub fn read_db(conn: &rusqlite::Connection, now: i64) -> Result<Read<Cookie>, Error> {
    let failed = |e: rusqlite::Error| Error(format!("cannot read the cookies: {e}"));
    let mut stmt = conn
        .prepare(
            "SELECT host, name, value, path, expiry, isSecure, isHttpOnly, sameSite, \
             creationTime, originAttributes FROM moz_cookies",
        )
        .map_err(failed)?;
    let mut rows = stmt.query([]).map_err(failed)?;
    let mut read = Read::default();
    while let Some(row) = rows.next().map_err(failed)? {
        if read.items.len() >= MAX_COOKIES {
            read.skip("there were too many cookies");
            continue;
        }
        let attributes: String = row.get(9).unwrap_or_default();
        if !attributes.is_empty() {
            read.skip("cookies of containers or partitioned by site");
            continue;
        }
        let domain: String = row.get(0).unwrap_or_default();
        if domain.is_empty() || domain.chars().any(|c| c.is_control() || c == ' ') {
            read.skip("cookies without a valid domain");
            continue;
        }
        let expiry: i64 = row.get(4).unwrap_or(0);
        let expires = if expiry > MILLISECONDS_FROM {
            expiry / 1000
        } else {
            expiry
        };
        if expires <= now {
            read.skip("cookies that had expired");
            continue;
        }
        let path: String = row.get(3).unwrap_or_default();
        read.items.push(Cookie {
            domain,
            name: row.get(1).unwrap_or_default(),
            value: Zeroizing::new(row.get(2).unwrap_or_default()),
            path: if path.is_empty() { "/".into() } else { path },
            secure: row.get::<_, i64>(5).unwrap_or(0) != 0,
            http_only: row.get::<_, i64>(6).unwrap_or(0) != 0,
            same_site: match row.get::<_, i64>(7).unwrap_or(0) {
                0 => SameSite::None,
                1 => SameSite::Lax,
                2 => SameSite::Strict,
                _ => SameSite::Unspecified,
            },
            expires: Some(expires),
            created: row.get::<_, i64>(8).unwrap_or(0) / 1_000_000,
        });
    }
    Ok(read)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::tests::{file_with, temp_dir};

    pub(crate) const SAMPLE: &str = "CREATE TABLE moz_cookies (id INTEGER PRIMARY KEY,
        originAttributes TEXT NOT NULL DEFAULT '', name TEXT, value TEXT, host TEXT, path TEXT,
        expiry INTEGER, lastAccessed INTEGER, creationTime INTEGER, isSecure INTEGER,
        isHttpOnly INTEGER, inBrowserElement INTEGER DEFAULT 0, sameSite INTEGER DEFAULT 0,
        schemeMap INTEGER DEFAULT 0, isPartitionedAttributeSet INTEGER DEFAULT 0);
        INSERT INTO moz_cookies (originAttributes, name, value, host, path, expiry, creationTime, isSecure, isHttpOnly, sameSite) VALUES
        ('', 'sid', 's3cret', '.a.test', '/', 1893456000, 1600000000000000, 1, 1, 1),
        ('', 'ms', 'v', 'b.test', '', 1893456000000, 1600000000000000, 0, 0, 2),
        ('', 'old', 'v', 'c.test', '/', 1500000000, 1, 0, 0, 0),
        ('^userContextId=2', 'work', 'v', 'd.test', '/', 1893456000, 1, 0, 0, 0),
        ('^partitionKey=%28https%2Ctop.test%29', 'chips', 'v', 'e.test', '/', 1893456000, 1, 1, 0, 0);";

    #[test]
    fn cookies_of_the_default_jar_are_read() {
        let dir = temp_dir("ffcookies");
        file_with(&dir, "cookies.sqlite", SAMPLE);
        let read = read_profile(&dir, 1_767_225_600).unwrap();
        let got: Vec<(&str, &str, &str, Option<i64>, SameSite)> = read
            .items
            .iter()
            .map(|c| {
                (
                    c.domain.as_str(),
                    c.name.as_str(),
                    c.value.as_str(),
                    c.expires,
                    c.same_site,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    ".a.test",
                    "sid",
                    "s3cret",
                    Some(1_893_456_000),
                    SameSite::Lax
                ),
                ("b.test", "ms", "v", Some(1_893_456_000), SameSite::Strict),
            ]
        );
        assert_eq!(read.items[1].path, "/");
        assert_eq!(
            read.skipped
                .get("cookies of containers or partitioned by site"),
            Some(&2)
        );
        assert_eq!(read.skipped.get("cookies that had expired"), Some(&1));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
