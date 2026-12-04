//! Chromium's saved passwords: the `logins` table of `Login Data` (and of
//! `Login Data For Account`, the passwords kept for the signed-in account), with
//! passwords encrypted as `crypt` describes.

use super::crypt::{Decryptor, Failure};
use crate::{Error, Login, Read, db};
use rusqlite::Connection;
use std::path::Path;
use zeroize::Zeroizing;

/// The password databases of a profile, in the order they are read.
pub const FILES: &[&str] = &["Login Data", "Login Data For Account"];

/// `PasswordForm::Scheme::kHtml`: a login from a web form. The others (HTTP basic and
/// digest authentication, Android apps' credentials) have no equivalent here.
const SCHEME_HTML: i64 = 0;

/// Reads the logins of every password database of `profile` into `read`.
///
/// # Errors
/// A database cannot be opened, or the key its passwords need cannot be had.
pub fn read_profile(
    profile: &Path,
    decryptor: &Decryptor,
    read: &mut Read<Login>,
) -> Result<(), Error> {
    for name in FILES {
        let path = profile.join(name);
        if !path.exists() {
            continue;
        }
        let database = db::open(&path, name)?;
        read_db(database.conn(), decryptor, read)?;
    }
    Ok(())
}

fn columns(conn: &Connection, table: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return Vec::new();
    };
    stmt.query_map([], |r| r.get::<_, String>(1))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// Reads the logins of one database.
pub fn read_db(
    conn: &Connection,
    decryptor: &Decryptor,
    read: &mut Read<Login>,
) -> Result<(), Error> {
    if !db::has_table(conn, "logins") {
        return Err(Error("the password database has no logins table".into()));
    }
    let present = columns(conn, "logins");
    let optional = |name: &str, fallback: &str| {
        if present.iter().any(|c| c == name) {
            name.to_string()
        } else {
            fallback.to_string()
        }
    };
    let sql = format!(
        "SELECT origin_url, username_value, password_value, {}, {}, {} FROM logins",
        optional("blacklisted_by_user", "0"),
        optional("scheme", "0"),
        optional("federation_url", "''"),
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| Error(format!("cannot read the saved passwords: {e}")))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| Error(format!("cannot read the saved passwords: {e}")))?;
    loop {
        let row = match rows.next() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(e) => return Err(Error(format!("cannot read the saved passwords: {e}"))),
        };
        let url: String = row.get(0).unwrap_or_default();
        let username: Zeroizing<String> = Zeroizing::new(row.get(1).unwrap_or_default());
        let sealed: Zeroizing<Vec<u8>> = Zeroizing::new(row.get(2).unwrap_or_default());
        let never: i64 = row.get(3).unwrap_or(0);
        let scheme: i64 = row.get(4).unwrap_or(SCHEME_HTML);
        let federation: String = row.get(5).unwrap_or_default();
        if never != 0 {
            read.skip("sites where saving was turned off");
            continue;
        }
        if scheme != SCHEME_HTML {
            read.skip("logins for HTTP authentication or apps");
            continue;
        }
        if !federation.is_empty() || sealed.is_empty() {
            read.skip("sign-ins through another site, without a password");
            continue;
        }
        let plain = match decryptor.decrypt(&sealed) {
            Ok(plain) => plain,
            Err(Failure::Key(e)) => return Err(e),
            Err(Failure::Value) => {
                read.skip("passwords that did not decrypt");
                continue;
            }
        };
        let Ok(password) = std::str::from_utf8(&plain) else {
            read.skip("passwords that are not text");
            continue;
        };
        read.items.push(Login {
            url,
            username,
            password: Zeroizing::new(password.to_string()),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::crypt::tests::{FakeKeyring, seal};
    use super::*;
    use crate::db::tests::{file_with, temp_dir};

    /// A `logins` table as Chromium creates it (the columns read here and a few more).
    pub(crate) const SCHEMA: &str = "CREATE TABLE logins (origin_url VARCHAR NOT NULL, \
        action_url VARCHAR, username_element VARCHAR, username_value VARCHAR, \
        password_element VARCHAR, password_value BLOB, submit_element VARCHAR, \
        signon_realm VARCHAR NOT NULL, date_created INTEGER NOT NULL, \
        blacklisted_by_user INTEGER NOT NULL, scheme INTEGER NOT NULL, \
        federation_url VARCHAR, id INTEGER PRIMARY KEY AUTOINCREMENT);";

    pub(crate) fn add(
        conn: &Connection,
        url: &str,
        user: &str,
        value: &[u8],
        never: i64,
        scheme: i64,
        federation: &str,
    ) {
        conn.execute(
            "INSERT INTO logins (origin_url, username_value, password_value, signon_realm, \
             date_created, blacklisted_by_user, scheme, federation_url) \
             VALUES (?1, ?2, ?3, ?1, 0, ?4, ?5, ?6)",
            rusqlite::params![url, user, value, never, scheme, federation],
        )
        .unwrap();
    }

    #[test]
    fn logins_of_both_databases_are_decrypted_and_others_counted() {
        let dir = temp_dir("logins");
        let path = file_with(&dir, "Login Data", SCHEMA);
        let conn = Connection::open(&path).unwrap();
        add(
            &conn,
            "https://a.test/login",
            "ann",
            &seal(b"v10", b"peanuts", b"pw-a"),
            0,
            0,
            "",
        );
        add(
            &conn,
            "https://b.test/",
            "bob",
            &seal(b"v11", b"ring", b"pw-b"),
            0,
            0,
            "",
        );
        add(&conn, "https://never.test/", "", b"", 1, 0, "");
        add(
            &conn,
            "https://basic.test/",
            "u",
            &seal(b"v10", b"peanuts", b"x"),
            0,
            1,
            "",
        );
        add(
            &conn,
            "https://fed.test/",
            "u",
            b"",
            0,
            0,
            "https://idp.test",
        );
        add(
            &conn,
            "https://bad.test/",
            "u",
            b"v10garbagegarbage",
            0,
            0,
            "",
        );
        drop(conn);
        let account = file_with(&dir, "Login Data For Account", SCHEMA);
        let conn = Connection::open(&account).unwrap();
        add(
            &conn,
            "https://c.test/",
            "cy",
            &seal(b"v10", b"peanuts", b"pw-c"),
            0,
            0,
            "",
        );
        drop(conn);

        let keyring = FakeKeyring::holding(b"ring");
        let decryptor = Decryptor::new(&keyring);
        let mut read = Read::default();
        read_profile(&dir, &decryptor, &mut read).unwrap();
        let got: Vec<(&str, &str, &str)> = read
            .items
            .iter()
            .map(|l| (l.url.as_str(), l.username.as_str(), l.password.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("https://a.test/login", "ann", "pw-a"),
                ("https://b.test/", "bob", "pw-b"),
                ("https://c.test/", "cy", "pw-c"),
            ]
        );
        assert_eq!(read.skipped.len(), 4);
        assert!(read.skipped.values().all(|n| *n == 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_keyring_key_fails_the_passwords_with_its_reason() {
        let dir = temp_dir("logins-key");
        let path = file_with(&dir, "Login Data", SCHEMA);
        let conn = Connection::open(&path).unwrap();
        add(
            &conn,
            "https://b.test/",
            "bob",
            &seal(b"v11", b"ring", b"pw-b"),
            0,
            0,
            "",
        );
        drop(conn);
        let keyring = FakeKeyring {
            secret: None,
            asked: Default::default(),
        };
        let err = read_profile(&dir, &Decryptor::new(&keyring), &mut Read::default()).unwrap_err();
        assert!(err.0.contains("no key"), "{err}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_old_schema_without_optional_columns_is_read() {
        let dir = temp_dir("logins-old");
        let path = file_with(
            &dir,
            "Login Data",
            "CREATE TABLE logins (origin_url VARCHAR, username_value VARCHAR, password_value BLOB);",
        );
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO logins VALUES ('https://o.test/', 'old', ?1)",
            [seal(b"v10", b"peanuts", b"pw")],
        )
        .unwrap();
        drop(conn);
        let keyring = FakeKeyring::holding(b"x");
        let mut read = Read::default();
        read_profile(&dir, &Decryptor::new(&keyring), &mut read).unwrap();
        assert_eq!(read.items.len(), 1);
        // A database without the table is an error, not an empty import.
        file_with(&dir, "Login Data For Account", "CREATE TABLE other(a);");
        assert!(read_profile(&dir, &Decryptor::new(&keyring), &mut Read::default()).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
