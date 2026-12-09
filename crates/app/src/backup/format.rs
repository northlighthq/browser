//! The backup file's format (ADR 0049): a vault keyring that only a passphrase or a
//! recovery code opens, and one blob sealed under it holding an archive of profile
//! files.
//!
//! The file comes from anywhere the user keeps it, so it is hostile input: every length
//! is bounded before anything is allocated, nothing may follow the last field, entry
//! names follow a closed grammar ([`EntryName`]) and arrive in strictly ascending order
//! (so no name repeats), and the outer header is part of the sealing context, so a
//! changed version or length fails authentication. Pure: no I/O, no clock.
//!
//! ```text
//! file     = MAGIC version:u16 keyring_len:u32 keyring sealed_len:u64 sealed
//! archive  = ARCHIVE_MAGIC created:u64 browser_len:u8 browser count:u32 entry*
//! entry    = name_len:u16 name data_len:u64 data
//! ```
//!
//! All integers are little-endian. `keyring` is a `vault` keyring file; `sealed` is
//! `UnlockedKeyring::seal` of the archive under [`seal_context`].

// This module reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

use std::fmt;

/// The first bytes of a backup file.
pub const MAGIC: &[u8; 8] = b"NLBACKUP";
/// The format version this build writes and reads.
pub const VERSION: u16 = 1;
/// Magic, version and the keyring's length.
pub const HEADER_LEN: usize = 8 + 2 + 4;
/// The first bytes of the archive inside the sealed blob.
pub const ARCHIVE_MAGIC: &[u8; 8] = b"NLBKLIST";
/// Most bytes of all entries' data together. A profile's own state is far smaller; the
/// bulk is protected containers' sealed site data (at most 64 MiB each). Export and
/// import hold the whole file in memory twice (sealed and open), so the limit is also
/// what an import of a hostile file can cost in memory.
pub const MAX_DATA: u64 = 256 * 1024 * 1024;
/// Most bytes of one entry: a container's sealed site data (64 MiB of plaintext) with
/// the vault's overhead, or a plugin's kept store.
pub const MAX_ENTRY: u64 = 64 * 1024 * 1024 + 64 * 1024;
/// Most entries in one backup.
pub const MAX_ENTRIES: u32 = 4096;
/// Longest entry name, in bytes.
pub const MAX_NAME: usize = 200;
/// Longest name of the browser version that wrote the backup.
pub const MAX_BROWSER: usize = 64;
/// Most bytes a sealed archive may take: the data, every entry's framing, the archive's
/// header and the vault's sealing overhead.
pub const MAX_SEALED: u64 =
    MAX_DATA + MAX_ENTRIES as u64 * (2 + MAX_NAME as u64 + 8) + 8 + 8 + 1 + 64 + 4 + 1024;
/// Most bytes a backup file may take; larger files are refused before they are read.
pub const MAX_FILE: u64 = (HEADER_LEN + vault::MAX_FILE_LEN + 8) as u64 + MAX_SEALED;

/// What a backup file failed on. Never names entry contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// Not a backup file of this browser.
    NotABackup,
    /// Written by another version of the format.
    Version(u16),
    /// Structurally invalid: truncated, a length out of bounds, trailing bytes, a bad name.
    Malformed(String),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::NotABackup => f.write_str("it is not a backup of this browser"),
            FormatError::Version(v) => write!(
                f,
                "it was written in backup format {v}; this browser reads format {VERSION}"
            ),
            FormatError::Malformed(why) => write!(f, "it is damaged: {why}"),
        }
    }
}

/// A backup file split into its parts, not yet opened.
#[derive(Debug, PartialEq, Eq)]
pub struct Outer<'a> {
    /// The keyring file the archive is sealed under.
    pub keyring: &'a [u8],
    /// The sealed archive.
    pub sealed: &'a [u8],
    /// Magic, version and the keyring's length: authenticated through the sealing context.
    header: &'a [u8],
}

impl Outer<'_> {
    /// The context the archive is sealed with, which binds it to this header.
    pub fn context(&self) -> Vec<u8> {
        seal_context(self.header)
    }
}

/// The sealing context of an archive whose file starts with `header`
/// ([`HEADER_LEN`] bytes).
pub fn seal_context(header: &[u8]) -> Vec<u8> {
    let mut context = b"profile backup v1|".to_vec();
    context.extend_from_slice(header);
    context
}

/// The header of a file whose keyring file is `keyring_len` bytes long.
pub fn header(keyring_len: usize) -> Result<Vec<u8>, FormatError> {
    if keyring_len == 0 || keyring_len > vault::MAX_FILE_LEN {
        return Err(FormatError::Malformed(format!(
            "a keyring of {keyring_len} bytes"
        )));
    }
    let mut out = Vec::with_capacity(HEADER_LEN);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(keyring_len as u32).to_le_bytes());
    Ok(out)
}

/// The file made of `header` (from [`header`]), the keyring and the sealed archive.
pub fn encode_outer(header: &[u8], keyring: &[u8], sealed: &[u8]) -> Result<Vec<u8>, FormatError> {
    if sealed.is_empty() || sealed.len() as u64 > MAX_SEALED {
        return Err(FormatError::Malformed(format!(
            "a sealed archive of {} bytes is more than the {MAX_SEALED} a backup may hold",
            sealed.len()
        )));
    }
    let mut out = Vec::with_capacity(header.len() + keyring.len() + 8 + sealed.len());
    out.extend_from_slice(header);
    out.extend_from_slice(keyring);
    out.extend_from_slice(&(sealed.len() as u64).to_le_bytes());
    out.extend_from_slice(sealed);
    Ok(out)
}

/// Splits a backup file into its parts, checking every length.
pub fn parse_outer(bytes: &[u8]) -> Result<Outer<'_>, FormatError> {
    if !bytes.starts_with(MAGIC) {
        return Err(FormatError::NotABackup);
    }
    let mut r = Reader::new(bytes);
    r.take(MAGIC.len())?;
    let version = r.u16()?;
    if version != VERSION {
        return Err(FormatError::Version(version));
    }
    let keyring_len = r.u32()? as usize;
    if keyring_len == 0 || keyring_len > vault::MAX_FILE_LEN {
        return Err(FormatError::Malformed(format!(
            "its keyring would be {keyring_len} bytes"
        )));
    }
    let header = bytes
        .get(..HEADER_LEN)
        .ok_or_else(|| FormatError::Malformed("it is cut short".into()))?;
    let keyring = r.take(keyring_len)?;
    let sealed_len = r.u64()?;
    if sealed_len == 0 || sealed_len > MAX_SEALED {
        return Err(FormatError::Malformed(format!(
            "its sealed part would be {sealed_len} bytes"
        )));
    }
    let sealed = r.take(sealed_len as usize)?;
    r.end()?;
    Ok(Outer {
        keyring,
        sealed,
        header,
    })
}

/// The name of a file in a backup: a path relative to the profile root, of one to three
/// components, each of ASCII letters, digits, `.`, `_` and `-`, not starting with a dot.
/// The first component is one of the roots the backup may hold. Paths in the profile
/// are built from these components only, so no name can reach outside the profile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryName(String);

/// Files of the profile root a backup may hold.
pub const ROOT_FILES: &[&str] = &["settings.json", "site-permissions.json"];
/// Directories of the profile root a backup may hold files of. `session` holds the
/// open tabs sealed for the next start (ADR 0048): sealed like `sealed`, so it goes with
/// the keyrings that open it, and an import moves the old one aside with them.
pub const ROOT_DIRS: &[&str] = &["plugins", "vault", "passwords", "sealed", "session"];
/// Most components of a name: `plugins/<id>/config.json`, `passwords/<id>.queue/<item>`.
const MAX_DEPTH: usize = 3;
/// Longest component.
const MAX_COMPONENT: usize = 100;

impl EntryName {
    /// Checks `name` against the grammar.
    pub fn parse(name: &str) -> Result<EntryName, FormatError> {
        let bad = |why: &str| FormatError::Malformed(format!("an entry name {why}"));
        if name.is_empty() || name.len() > MAX_NAME {
            return Err(bad("has the wrong length"));
        }
        let parts: Vec<&str> = name.split('/').collect();
        if parts.len() > MAX_DEPTH {
            return Err(bad("is nested too deeply"));
        }
        for part in &parts {
            if part.is_empty()
                || part.len() > MAX_COMPONENT
                || part.starts_with('.')
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                return Err(bad("has a component that is not allowed"));
            }
        }
        // Temporary files of an atomic write are never part of a profile's state.
        if name.ends_with(".tmp") {
            return Err(bad("names a temporary file"));
        }
        let allowed = match parts.as_slice() {
            [file] => ROOT_FILES.contains(file),
            [dir, _, ..] => ROOT_DIRS.contains(dir),
            [] => false,
        };
        if !allowed {
            return Err(bad("is outside what a backup holds"));
        }
        Ok(EntryName(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name's components, for building a path under the profile root.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }

    /// The first component: a root file or directory.
    pub fn root(&self) -> &str {
        self.components().next().unwrap_or_default()
    }
}

impl fmt::Display for EntryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The files of a backup, by name in ascending order, and where they come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
    /// When the backup was made, in Unix seconds.
    pub created: u64,
    /// The browser version that made it (printable ASCII).
    pub browser: String,
    pub entries: Vec<(EntryName, Vec<u8>)>,
}

impl Archive {
    /// The archive's bytes. Entries are written sorted by name.
    ///
    /// # Errors
    /// A name repeats, or a limit is exceeded (the message says which).
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        let mut entries: Vec<&(EntryName, Vec<u8>)> = self.entries.iter().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        if entries
            .windows(2)
            .any(|w| matches!(w, [a, b] if a.0 == b.0))
        {
            return Err(FormatError::Malformed("a file is named twice".into()));
        }
        if entries.len() > MAX_ENTRIES as usize {
            return Err(FormatError::Malformed(format!(
                "{} files are more than the {MAX_ENTRIES} a backup may hold",
                entries.len()
            )));
        }
        check_browser(&self.browser)?;
        let mut total: u64 = 0;
        for (name, data) in &entries {
            if data.len() as u64 > MAX_ENTRY {
                return Err(FormatError::Malformed(format!(
                    "{name} is {} bytes, more than the {MAX_ENTRY} a file in a backup may have",
                    data.len()
                )));
            }
            total += data.len() as u64;
        }
        if total > MAX_DATA {
            return Err(FormatError::Malformed(format!(
                "the files take {total} bytes, more than the {MAX_DATA} a backup may hold"
            )));
        }
        let mut out = Vec::with_capacity(total as usize + entries.len() * 64 + 128);
        out.extend_from_slice(ARCHIVE_MAGIC);
        out.extend_from_slice(&self.created.to_le_bytes());
        out.push(self.browser.len() as u8);
        out.extend_from_slice(self.browser.as_bytes());
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for (name, data) in entries {
            out.extend_from_slice(&(name.0.len() as u16).to_le_bytes());
            out.extend_from_slice(name.0.as_bytes());
            out.extend_from_slice(&(data.len() as u64).to_le_bytes());
            out.extend_from_slice(data);
        }
        Ok(out)
    }

    /// Reads an archive, refusing anything [`Archive::encode`] would not write.
    pub fn decode(bytes: &[u8]) -> Result<Archive, FormatError> {
        let mut r = Reader::new(bytes);
        if r.take(ARCHIVE_MAGIC.len())? != ARCHIVE_MAGIC {
            return Err(FormatError::Malformed("its archive has no header".into()));
        }
        let created = r.u64()?;
        let browser_len = r.u8()? as usize;
        let browser = std::str::from_utf8(r.take(browser_len)?)
            .map_err(|_| FormatError::Malformed("its browser version is not text".into()))?
            .to_string();
        check_browser(&browser)?;
        let count = r.u32()?;
        if count > MAX_ENTRIES {
            return Err(FormatError::Malformed(format!(
                "it lists {count} files, more than {MAX_ENTRIES}"
            )));
        }
        let mut entries: Vec<(EntryName, Vec<u8>)> = Vec::new();
        let mut total: u64 = 0;
        for _ in 0..count {
            let name_len = r.u16()? as usize;
            let name = std::str::from_utf8(r.take(name_len)?)
                .map_err(|_| FormatError::Malformed("an entry name is not text".into()))?;
            let name = EntryName::parse(name)?;
            if entries.last().is_some_and(|(last, _)| *last >= name) {
                return Err(FormatError::Malformed(
                    "its files are out of order or named twice".into(),
                ));
            }
            let len = r.u64()?;
            if len > MAX_ENTRY {
                return Err(FormatError::Malformed(format!("{name} is too large")));
            }
            total += len;
            if total > MAX_DATA {
                return Err(FormatError::Malformed("its files are too large".into()));
            }
            entries.push((name, r.take(len as usize)?.to_vec()));
        }
        r.end()?;
        Ok(Archive {
            created,
            browser,
            entries,
        })
    }
}

fn check_browser(browser: &str) -> Result<(), FormatError> {
    if browser.len() > MAX_BROWSER || !browser.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(FormatError::Malformed(
            "its browser version is not a version".into(),
        ));
    }
    Ok(())
}

/// Reads fields from a byte slice, failing on a short read.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, at: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], FormatError> {
        let end = self
            .at
            .checked_add(len)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| FormatError::Malformed("it is cut short".into()))?;
        let out = self
            .bytes
            .get(self.at..end)
            .ok_or_else(|| FormatError::Malformed("it is cut short".into()))?;
        self.at = end;
        Ok(out)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], FormatError> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, FormatError> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, FormatError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, FormatError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, FormatError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn end(&self) -> Result<(), FormatError> {
        if self.at == self.bytes.len() {
            Ok(())
        } else {
            Err(FormatError::Malformed(format!(
                "{} bytes follow its end",
                self.bytes.len() - self.at
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> EntryName {
        EntryName::parse(n).unwrap()
    }

    fn sample() -> Archive {
        Archive {
            created: 1_764_849_000,
            browser: "0.0.1".into(),
            entries: vec![
                (name("vault/abc.keyring"), vec![1, 2, 3]),
                (name("settings.json"), b"{}".to_vec()),
                (name("plugins/org.example.a/config.json"), Vec::new()),
            ],
        }
    }

    #[test]
    fn an_archive_reads_back_sorted_by_name() {
        let archive = sample();
        let decoded = Archive::decode(&archive.encode().unwrap()).unwrap();
        let names: Vec<&str> = decoded.entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "plugins/org.example.a/config.json",
                "settings.json",
                "vault/abc.keyring"
            ]
        );
        assert_eq!(decoded.created, archive.created);
        assert_eq!(decoded.browser, "0.0.1");
        assert_eq!(decoded.entries[1].1, b"{}");
    }

    #[test]
    fn the_golden_archive_is_byte_for_byte_the_specified_layout() {
        // Written by hand from the grammar in the module documentation.
        let archive = Archive {
            created: 0x0102,
            browser: "v1".into(),
            entries: vec![(name("settings.json"), b"{}".to_vec())],
        };
        let mut expected = b"NLBKLIST".to_vec();
        expected.extend_from_slice(&[0x02, 0x01, 0, 0, 0, 0, 0, 0]);
        expected.extend_from_slice(&[2, b'v', b'1']);
        expected.extend_from_slice(&[1, 0, 0, 0]);
        expected.extend_from_slice(&[13, 0]);
        expected.extend_from_slice(b"settings.json");
        expected.extend_from_slice(&[2, 0, 0, 0, 0, 0, 0, 0]);
        expected.extend_from_slice(b"{}");
        assert_eq!(archive.encode().unwrap(), expected);
        assert_eq!(Archive::decode(&expected).unwrap(), archive);
    }

    #[test]
    fn every_truncation_of_an_archive_is_refused() {
        let bytes = sample().encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                Archive::decode(&bytes[..len]).is_err(),
                "accepted {len} bytes"
            );
        }
    }

    #[test]
    fn trailing_bytes_after_an_archive_are_refused() {
        let mut bytes = sample().encode().unwrap();
        bytes.push(0);
        assert!(matches!(
            Archive::decode(&bytes),
            Err(FormatError::Malformed(_))
        ));
    }

    #[test]
    fn names_out_of_order_or_repeated_are_refused() {
        let encode = |names: &[&str]| {
            let mut out = b"NLBKLIST".to_vec();
            out.extend_from_slice(&0u64.to_le_bytes());
            out.push(0);
            out.extend_from_slice(&(names.len() as u32).to_le_bytes());
            for n in names {
                out.extend_from_slice(&(n.len() as u16).to_le_bytes());
                out.extend_from_slice(n.as_bytes());
                out.extend_from_slice(&0u64.to_le_bytes());
            }
            out
        };
        assert!(Archive::decode(&encode(&["sealed/a", "settings.json"])).is_ok());
        assert!(Archive::decode(&encode(&["settings.json", "sealed/a"])).is_err());
        assert!(Archive::decode(&encode(&["sealed/a", "sealed/a"])).is_err());
        // Encoding refuses a repeated name too, rather than writing one of them.
        let twice = Archive {
            created: 0,
            browser: String::new(),
            entries: vec![(name("sealed/a"), vec![1]), (name("sealed/a"), vec![2])],
        };
        assert!(twice.encode().is_err());
    }

    #[test]
    fn names_that_could_leave_the_profile_are_refused() {
        for hostile in [
            "",
            "/etc/passwd",
            "../settings.json",
            "vault/../../x",
            "vault/..",
            "vault/.",
            "vault//a",
            "vault/a/",
            "vault\\..\\x",
            "vault/.hidden",
            "vault/a b",
            "vault/a\0b",
            "vault/caf\u{e9}",
            "sealed/a/b/c",
            "Default/Cookies",
            "container-3/Cookies",
            "backups/x",
            "SETTINGS.JSON",
            "settings.json/x",
            "vault",
            "plugins",
            "settings.json.tmp",
            "vault/a.keyring.tmp",
            "x.json",
        ] {
            assert!(EntryName::parse(hostile).is_err(), "accepted {hostile:?}");
        }
        assert!(EntryName::parse(&format!("vault/{}", "a".repeat(101))).is_err());
        for fine in [
            "settings.json",
            "site-permissions.json",
            "vault/0123456789abcdef0123456789abcdef.keyring",
            "passwords/0123.queue/0001.item",
            "plugins/org.example.a/1.0.0.package",
            "sealed/k.container-3.state.next",
        ] {
            assert!(EntryName::parse(fine).is_ok(), "refused {fine:?}");
        }
    }

    #[test]
    fn oversized_entries_and_counts_are_refused_before_allocating() {
        let mut bytes = b"NLBKLIST".to_vec();
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(Archive::decode(&bytes).is_err(), "a huge count");
        let mut bytes = b"NLBKLIST".to_vec();
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&13u16.to_le_bytes());
        bytes.extend_from_slice(b"settings.json");
        bytes.extend_from_slice(&u64::MAX.to_le_bytes());
        assert!(Archive::decode(&bytes).is_err(), "a huge entry");
        let big = Archive {
            created: 0,
            browser: String::new(),
            entries: vec![(name("sealed/a"), vec![0; MAX_ENTRY as usize + 1])],
        };
        assert!(big.encode().is_err());
    }

    #[test]
    fn a_browser_version_that_is_not_printable_is_refused() {
        let mut archive = sample();
        archive.browser = "1.0\n".into();
        assert!(archive.encode().is_err());
        archive.browser = "x".repeat(MAX_BROWSER + 1);
        assert!(archive.encode().is_err());
    }

    fn outer() -> Vec<u8> {
        let head = header(5).unwrap();
        encode_outer(&head, b"KEYRG", b"sealed-bytes").unwrap()
    }

    #[test]
    fn the_outer_file_splits_into_its_parts() {
        let bytes = outer();
        let parsed = parse_outer(&bytes).unwrap();
        assert_eq!(parsed.keyring, b"KEYRG");
        assert_eq!(parsed.sealed, b"sealed-bytes");
        // The header is bound into the context.
        let mut context = b"profile backup v1|NLBACKUP".to_vec();
        context.extend_from_slice(&[1, 0, 5, 0, 0, 0]);
        assert_eq!(parsed.context(), context);
    }

    #[test]
    fn every_truncation_of_the_outer_file_is_refused() {
        let bytes = outer();
        for len in 0..bytes.len() {
            assert!(parse_outer(&bytes[..len]).is_err(), "accepted {len} bytes");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(parse_outer(&longer).is_err());
    }

    #[test]
    fn other_files_and_versions_are_told_apart() {
        assert_eq!(parse_outer(b"PK\x03\x04"), Err(FormatError::NotABackup));
        assert_eq!(parse_outer(b""), Err(FormatError::NotABackup));
        let mut newer = outer();
        newer[8..10].copy_from_slice(&2u16.to_le_bytes());
        assert_eq!(parse_outer(&newer), Err(FormatError::Version(2)));
        let mut older = outer();
        older[8..10].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(parse_outer(&older), Err(FormatError::Version(0)));
    }

    #[test]
    fn outer_lengths_out_of_bounds_are_refused() {
        let mut huge_keyring = outer();
        huge_keyring[10..14].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            parse_outer(&huge_keyring),
            Err(FormatError::Malformed(_))
        ));
        let mut empty_keyring = outer();
        empty_keyring[10..14].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse_outer(&empty_keyring).is_err());
        let mut huge_sealed = outer();
        huge_sealed[19..27].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(parse_outer(&huge_sealed).is_err());
        assert!(header(0).is_err());
        assert!(header(vault::MAX_FILE_LEN + 1).is_err());
    }
}
