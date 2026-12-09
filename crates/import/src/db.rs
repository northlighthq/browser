//! Opening another browser's SQLite database without writing a copy of it anywhere.
//!
//! A database is read whole into a buffer the importer owns and SQLite opens that
//! buffer read-only (`sqlite3_deserialize` without `FREEONCLOSE`), so the buffer is
//! zeroed when the database is closed. Copying it to a temporary directory instead would
//! leave the source's cookies, which Firefox and Chromium (with `v10`) keep readable, in
//! a file. A database whose write-ahead log or rollback journal holds data is refused:
//! the log is not in the main file, and reading the file without it would miss changes
//! or see a half-written transaction. Closing the source browser normally merges it.
//!
//! The file is another program's output, so SQLite runs in its defensive mode, with
//! functions in the schema untrusted and page sizes checked.

use crate::{Error, MAX_FILE_BYTES};
use rusqlite::{Connection, OpenFlags, config::DbConfig, ffi};
use std::io::Read;
use std::path::Path;
use zeroize::Zeroizing;

/// The first bytes of every SQLite database file.
const SQLITE_MAGIC: &[u8] = b"SQLite format 3\0";

/// An open database and the bytes it was read from. The connection is closed before the
/// bytes are zeroed (fields drop in declaration order).
pub struct Database {
    conn: Connection,
    _bytes: Zeroizing<Vec<u8>>,
}

impl Database {
    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// Opens the database at `path` from memory. `name` is how errors call it (a file name
/// of the profile, never a value).
///
/// # Errors
/// The file is missing, larger than `MAX_FILE_BYTES`, has a log or journal with data in
/// it, or SQLite cannot open it.
pub fn open(path: &Path, name: &str) -> Result<Database, Error> {
    for suffix in ["-wal", "-journal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        if std::fs::metadata(&side).is_ok_and(|m| m.len() > 0) {
            return Err(Error(format!(
                "{name} has unsaved changes in {}{suffix}; start the other browser once and \
                 close it normally, then try again",
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )));
        }
    }
    let bytes = read_file(path, name)?;
    from_bytes(bytes, name)
}

/// Reads `path` whole into a buffer that is zeroed when dropped, refusing files larger
/// than `MAX_FILE_BYTES` and anything but a regular file (a link is not followed).
pub fn read_file(path: &Path, name: &str) -> Result<Zeroizing<Vec<u8>>, Error> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| Error(format!("cannot read {name} ({}): {e}", path.display())))?;
    if !meta.file_type().is_file() {
        return Err(Error(format!(
            "{name} ({}) is not a regular file",
            path.display()
        )));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(Error(format!(
            "{name} ({}) is larger than {} MiB",
            path.display(),
            MAX_FILE_BYTES / (1024 * 1024)
        )));
    }
    let mut file = std::fs::File::open(path)
        .map_err(|e| Error(format!("cannot read {name} ({}): {e}", path.display())))?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
    // Bounded again in case the file grew since it was measured.
    (&mut file)
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error(format!("cannot read {name} ({}): {e}", path.display())))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error(format!(
            "{name} ({}) grew while it was read",
            path.display()
        )));
    }
    Ok(bytes)
}

/// Opens a database held in `bytes`, read-only.
pub fn from_bytes(mut bytes: Zeroizing<Vec<u8>>, name: &str) -> Result<Database, Error> {
    let failed = |e: rusqlite::Error| Error(format!("cannot open {name}: {e}"));
    let conn = Connection::open_in_memory_with_flags(
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(failed)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(failed)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
        .map_err(failed)?;
    let size = i64::try_from(bytes.len()).map_err(|_| Error(format!("{name} is too large")))?;
    // A database in write-ahead-log mode (Firefox keeps all of its own in it) says so in
    // its header's read and write versions (bytes 18 and 19, value 2). SQLite cannot keep
    // a log for an in-memory database and refuses to open one marked so ("unable to open
    // database file"). Its log is empty (`open` checks), so the file alone is the whole
    // database: marking this copy as a rollback-journal database (value 1) reads the same
    // pages. Only the importer's buffer changes, never the file.
    if bytes.starts_with(SQLITE_MAGIC)
        && let Some(versions) = bytes.get_mut(18..20)
        && versions == [2, 2]
    {
        versions.copy_from_slice(&[1, 1]);
    }
    // SAFETY: `conn` is a live connection and "main" a NUL-terminated name. Without
    // `SQLITE_DESERIALIZE_FREEONCLOSE` and `RESIZEABLE` SQLite neither frees nor
    // reallocates the buffer, and with `READONLY` never writes it; the buffer is kept
    // in the returned `Database`, which closes the connection before dropping it, so it
    // outlives every use SQLite makes of it.
    let rc = unsafe {
        ffi::sqlite3_deserialize(
            conn.handle(),
            c"main".as_ptr(),
            bytes.as_mut_ptr(),
            size,
            size,
            ffi::SQLITE_DESERIALIZE_READONLY,
        )
    };
    if rc != ffi::SQLITE_OK {
        return Err(Error(format!("cannot open {name}: SQLite error {rc}")));
    }
    conn.execute_batch("PRAGMA cell_size_check = ON; PRAGMA query_only = ON;")
        .map_err(failed)?;
    // Reading the schema here turns a file that is no database into an error now.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(|e| Error(format!("{name} is not a readable database: {e}")))?;
    Ok(Database {
        conn,
        _bytes: bytes,
    })
}

/// Whether table `table` exists in `db`.
pub fn has_table(db: &Connection, table: &str) -> bool {
    db.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |_| Ok(()),
    )
    .is_ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A database built by `setup` in a file under `dir`, as another browser would leave it.
    pub(crate) fn file_with(dir: &Path, name: &str, setup: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(setup).unwrap();
        drop(conn);
        path
    }

    pub(crate) fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "import-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_database_is_read_from_memory_and_never_written() {
        let dir = temp_dir("db");
        let path = file_with(
            &dir,
            "x.sqlite",
            "CREATE TABLE t(a); INSERT INTO t VALUES (7);",
        );
        let before = std::fs::read(&path).unwrap();
        let db = open(&path, "x").unwrap();
        let a: i64 = db
            .conn()
            .query_row("SELECT a FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(a, 7);
        assert!(db.conn().execute("INSERT INTO t VALUES (8)", []).is_err());
        drop(db);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["x.sqlite"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_database_with_a_pending_log_is_refused() {
        let dir = temp_dir("wal");
        let path = file_with(&dir, "y.sqlite", "CREATE TABLE t(a);");
        std::fs::write(dir.join("y.sqlite-wal"), b"pending").unwrap();
        let err = open(&path, "y").err().unwrap();
        assert!(err.0.contains("close it normally"), "{err}");
        // An empty log is what a clean close leaves.
        std::fs::write(dir.join("y.sqlite-wal"), b"").unwrap();
        assert!(open(&path, "y").is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_database_in_write_ahead_log_mode_is_read() {
        let dir = temp_dir("walmode");
        let path = file_with(
            &dir,
            "w.sqlite",
            "PRAGMA journal_mode = WAL; CREATE TABLE t(a); INSERT INTO t VALUES (5);",
        );
        let before = std::fs::read(&path).unwrap();
        assert_eq!(&before[18..20], &[2, 2], "the fixture is in WAL mode");
        let db = open(&path, "w").unwrap();
        let a: i64 = db
            .conn()
            .query_row("SELECT a FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(a, 5);
        drop(db);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn garbage_and_links_are_refused() {
        let dir = temp_dir("garbage");
        std::fs::write(dir.join("g"), b"not a database at all, just text").unwrap();
        assert!(open(&dir.join("g"), "g").is_err());
        assert!(
            from_bytes(Zeroizing::new(Vec::new()), "empty")
                .is_ok_and(|d| !has_table(d.conn(), "t"))
        );
        std::os::unix::fs::symlink(dir.join("g"), dir.join("link")).unwrap();
        assert!(
            open(&dir.join("link"), "link")
                .err()
                .unwrap()
                .0
                .contains("not a regular file")
        );
        assert!(open(&dir.join("missing"), "m").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_truncated_database_fails_without_panicking() {
        let dir = temp_dir("trunc");
        let path = file_with(
            &dir,
            "z.sqlite",
            "CREATE TABLE t(a TEXT); INSERT INTO t SELECT hex(randomblob(500)) FROM (WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c WHERE x < 200) SELECT x FROM c);",
        );
        let bytes = std::fs::read(&path).unwrap();
        for cut in [100, 4096, bytes.len() / 2, bytes.len() - 1] {
            let result = from_bytes(Zeroizing::new(bytes[..cut].to_vec()), "z").and_then(|db| {
                let mut stmt = db
                    .conn()
                    .prepare("SELECT a FROM t")
                    .map_err(|e| Error(e.to_string()))?;
                let rows: Result<Vec<String>, _> = stmt
                    .query_map([], |r| r.get(0))
                    .map_err(|e| Error(e.to_string()))?
                    .collect();
                rows.map(|_| ()).map_err(|e| Error(e.to_string()))
            });
            // Either an error or a partial read; never a crash.
            let _ = result;
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
