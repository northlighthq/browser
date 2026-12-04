//! Removing the imported secrets from the source profile, the only write the importer
//! makes there, and only after the user confirmed it.
//!
//! Saved passwords and cookies left in another browser's profile stay what infostealers
//! collect first: Chromium's are protected only by a key any program of the user can ask
//! the keyring for (or by the fixed `v10` key), Firefox's cookies are not encrypted at
//! all. Removal uses SQLite's `secure_delete` and `VACUUM`, so the rows are overwritten
//! in the database file and the free pages dropped; copies the file system or the disk
//! keeps elsewhere (snapshots, backups, flash wear levelling) are out of reach.

use crate::chromium::{cookies, logins};
use crate::lock::{self, Holder};
use crate::sources::{Family, Profile};
use crate::{Error, db};
use rusqlite::Connection;
use std::path::Path;

/// Which secrets to remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Remove {
    pub passwords: bool,
    pub cookies: bool,
}

/// Tables of Chromium's password databases that hold passwords or notes about them.
const CHROMIUM_PASSWORD_TABLES: &[&str] = &["logins", "password_notes", "insecure_credentials"];

/// Removes the secrets `what` names from `profile`, after checking again that the
/// browser does not hold it. Returns the files changed or removed, for the user.
pub fn remove(
    profile: &Profile,
    what: Remove,
    alive: &dyn Fn(u32) -> bool,
    hostname: &str,
) -> Result<Vec<String>, Error> {
    let holder = lock::holder(profile, alive, hostname);
    if holder != Holder::Nobody {
        return Err(Error(format!(
            "{} is open on this profile; close it and try again",
            profile.browser.name
        )));
    }
    let mut changed = Vec::new();
    let dir = &profile.dir;
    match profile.browser.family {
        Family::Chromium => {
            if what.passwords {
                for name in logins::FILES {
                    let path = dir.join(name);
                    if path.is_file() {
                        wipe_tables(&path, CHROMIUM_PASSWORD_TABLES)?;
                        changed.push((*name).to_string());
                    }
                }
            }
            if what.cookies
                && let Some(path) = cookies::path(dir)
            {
                wipe_tables(&path, &["cookies"])?;
                changed.push("Cookies".to_string());
            }
        }
        Family::Firefox => {
            if what.passwords {
                // Firefox keeps a backup of the logins; both go. It starts with an empty
                // list when the file is missing.
                for name in ["logins.json", "logins-backup.json"] {
                    let path = dir.join(name);
                    match std::fs::remove_file(&path) {
                        Ok(()) => changed.push(name.to_string()),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            return Err(Error(format!("cannot remove {}: {e}", path.display())));
                        }
                    }
                }
            }
            if what.cookies {
                let path = dir.join("cookies.sqlite");
                if path.is_file() {
                    wipe_tables(&path, &["moz_cookies"])?;
                    changed.push("cookies.sqlite".to_string());
                }
            }
        }
    }
    Ok(changed)
}

/// Deletes every row of the `tables` that exist in the database at `path`, overwriting
/// them, and compacts the file.
fn wipe_tables(path: &Path, tables: &[&str]) -> Result<(), Error> {
    let failed = |e: rusqlite::Error| Error(format!("cannot change {}: {e}", path.display()));
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| Error(format!("cannot read {}: {e}", path.display())))?;
    if !meta.file_type().is_file() {
        return Err(Error(format!("{} is not a regular file", path.display())));
    }
    let conn = Connection::open(path).map_err(failed)?;
    conn.busy_timeout(std::time::Duration::from_secs(2))
        .map_err(failed)?;
    conn.execute_batch("PRAGMA secure_delete = ON;")
        .map_err(failed)?;
    for table in tables {
        if db::has_table(&conn, table) {
            // Table names come from the constants above, never from the file.
            conn.execute_batch(&format!("DELETE FROM \"{table}\";"))
                .map_err(failed)?;
        }
    }
    conn.execute_batch("VACUUM;").map_err(failed)?;
    // Merges a write-ahead log back into the file and empties it.
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    conn.close().map_err(|(_, e)| failed(e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chromium::cookies::tests as ccookies;
    use crate::chromium::crypt::tests::seal;
    use crate::db::tests::{file_with, temp_dir};
    use crate::sources::{BROWSERS, Install};

    fn profile(id: &str, root: &Path) -> Profile {
        Profile {
            browser: BROWSERS.iter().find(|b| b.id == id).unwrap(),
            install: Install::System,
            root: root.to_path_buf(),
            dir: root.join("Default"),
            name: String::new(),
        }
    }

    fn contains(path: &Path, needle: &[u8]) -> bool {
        std::fs::read(path)
            .unwrap()
            .windows(needle.len())
            .any(|w| w == needle)
    }

    #[test]
    fn chromium_passwords_and_cookies_are_wiped_from_the_files() {
        let root = temp_dir("clean-c");
        let dir = root.join("Default");
        std::fs::create_dir_all(&dir).unwrap();
        let logins = file_with(
            &dir,
            "Login Data",
            "CREATE TABLE logins (origin_url TEXT, username_value TEXT, password_value BLOB);
             CREATE TABLE password_notes (value BLOB);
             CREATE TABLE stats (origin_domain TEXT);
             INSERT INTO stats VALUES ('kept.test');",
        );
        let conn = Connection::open(&logins).unwrap();
        conn.execute(
            "INSERT INTO logins VALUES ('https://a.test', 'MARKER-USER', ?1)",
            [b"MARKER-SEALED".to_vec()],
        )
        .unwrap();
        drop(conn);
        let cookies = file_with(&dir, "Cookies", ccookies::SCHEMA);
        let conn = Connection::open(&cookies).unwrap();
        ccookies::add(
            &conn,
            "a.test",
            "MARKER-NAME",
            "",
            &seal(b"v10", b"peanuts", b"x"),
            "",
            0,
            0,
        );
        drop(conn);
        assert!(contains(&logins, b"MARKER-USER"));

        let p = profile("chrome", &root);
        let changed = remove(
            &p,
            Remove {
                passwords: true,
                cookies: true,
            },
            &|_| false,
            "h",
        )
        .unwrap();
        assert_eq!(changed, ["Login Data", "Cookies"]);
        assert!(!contains(&logins, b"MARKER-USER") && !contains(&logins, b"MARKER-SEALED"));
        assert!(!contains(&cookies, b"MARKER-NAME"));
        // Other tables stay.
        let conn = Connection::open(&logins).unwrap();
        let kept: i64 = conn
            .query_row("SELECT count(*) FROM stats", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nothing_is_removed_while_the_browser_runs() {
        let root = temp_dir("clean-run");
        let dir = root.join("Default");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("logins.json"), b"{}").unwrap();
        std::os::unix::fs::symlink("127.0.0.1:+77", dir.join("lock")).unwrap();
        let p = profile("firefox", &root);
        let all = Remove {
            passwords: true,
            cookies: true,
        };
        assert!(remove(&p, all, &|pid| pid == 77, "h").is_err());
        assert!(dir.join("logins.json").exists());
        // Once it exited (a stale lock), the files go.
        let changed = remove(&p, all, &|_| false, "h").unwrap();
        assert_eq!(changed, ["logins.json"]);
        assert!(!dir.join("logins.json").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn firefox_cookies_are_wiped_and_only_what_was_chosen_changes() {
        let root = temp_dir("clean-f");
        let dir = root.join("Default");
        std::fs::create_dir_all(&dir).unwrap();
        let cookies = file_with(
            &dir,
            "cookies.sqlite",
            crate::firefox::cookies::tests::SAMPLE,
        );
        std::fs::write(dir.join("logins.json"), b"{}").unwrap();
        std::fs::write(dir.join("logins-backup.json"), b"{}").unwrap();
        let p = profile("firefox", &root);
        let changed = remove(
            &p,
            Remove {
                passwords: false,
                cookies: true,
            },
            &|_| false,
            "h",
        )
        .unwrap();
        assert_eq!(changed, ["cookies.sqlite"]);
        assert!(!contains(&cookies, b"s3cret"));
        assert!(dir.join("logins.json").exists());
        let changed = remove(
            &p,
            Remove {
                passwords: true,
                cookies: false,
            },
            &|_| false,
            "h",
        )
        .unwrap();
        assert_eq!(changed, ["logins.json", "logins-backup.json"]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
