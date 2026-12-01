//! The saved-logins file format: every login and every "never save" site of one store,
//! as one plaintext that is sealed whole under a keyring.
//!
//! Design constraints:
//! - Nothing about saved sites may be readable without the keyring, so the list of
//!   sites (the index) is inside the sealed plaintext with the passwords, never beside
//!   it, and the plaintext is padded to a multiple of [`BUCKET`] bytes so the file's
//!   size gives only a coarse idea of how many logins it holds.
//! - The plaintext is read only after the vault authenticated it, but it is still
//!   parsed strictly (bounded counts and lengths, canonical origins, no duplicates, zero
//!   padding, no trailing bytes), so a bug or a future version can never be half-read.
//!
//! ```text
//! magic        8   "NLLOGIN\0"
//! version      2   1
//! count        4   number of logins, 0..=MAX_LOGINS
//! login × count
//!   id        16   random, unique
//!   created    8   i64, seconds since the Unix epoch
//!   used       8   i64, seconds since the Unix epoch, 0 = never filled
//!   origin     2 + n   canonical origin (`logins::origin`), 1..=MAX_ORIGIN_LEN
//!   username   2 + n   UTF-8 without control characters, 0..=MAX_USERNAME_LEN
//!   password   2 + n   UTF-8 without NUL, 1..=MAX_PASSWORD_LEN
//!   note       2 + n   UTF-8 without NUL, 0..=MAX_NOTE_LEN
//! never        4   number of sites never to offer saving on, 0..=MAX_NEVER
//!   origin     2 + n   canonical origin
//! padding      4 + n   zero bytes, so the whole is a multiple of BUCKET
//! ```
//!
//! All integers are little-endian. (origin, username) pairs and never-sites are unique.

use std::fmt;

use vault::Zeroizing;

use super::origin::Origin;

const MAGIC: &[u8; 8] = b"NLLOGIN\0";
const VERSION: u16 = 1;

/// The plaintext is padded to a multiple of this many bytes.
pub const BUCKET: usize = 4096;
/// Most logins in one store.
pub const MAX_LOGINS: usize = 5000;
/// Most never-save sites in one store.
pub const MAX_NEVER: usize = 5000;
/// Longest stored origin, in bytes.
pub const MAX_ORIGIN_LEN: usize = 300;
/// Longest user name, in bytes.
pub const MAX_USERNAME_LEN: usize = 1024;
/// Longest password, in bytes.
pub const MAX_PASSWORD_LEN: usize = 4096;
/// Longest note, in bytes.
pub const MAX_NOTE_LEN: usize = 4096;
/// Largest plaintext accepted, in bytes.
pub const MAX_PLAINTEXT_LEN: usize = 16 * 1024 * 1024;

/// A login's id: random, never reused within a store.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LoginId(pub [u8; 16]);

impl fmt::Display for LoginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for LoginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LoginId({self})")
    }
}

impl LoginId {
    /// Parses the 32 lowercase hex digits [`LoginId`]'s `Display` writes.
    pub fn from_hex(text: &str) -> Option<LoginId> {
        if text.len() != 32
            || !text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let mut id = [0u8; 16];
        for (i, byte) in id.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(LoginId(id))
    }
}

/// One saved login.
pub struct Login {
    pub id: LoginId,
    pub origin: Origin,
    pub username: String,
    pub password: Zeroizing<String>,
    pub note: Zeroizing<String>,
    pub created: i64,
    pub used: i64,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("id", &self.id)
            .field("origin", &self.origin)
            .field("created", &self.created)
            .field("used", &self.used)
            .finish_non_exhaustive()
    }
}

/// Everything one store holds.
#[derive(Debug, Default)]
pub struct Logins {
    pub logins: Vec<Login>,
    /// Sites where the user chose "Never" for saving.
    pub never: Vec<Origin>,
}

/// Why a login cannot be stored as given.
pub fn check_login(username: &str, password: &str, note: &str) -> Result<(), String> {
    if username.len() > MAX_USERNAME_LEN {
        return Err(format!(
            "the user name is longer than {MAX_USERNAME_LEN} bytes"
        ));
    }
    if username.chars().any(char::is_control) {
        return Err("the user name contains control characters".into());
    }
    if password.is_empty() {
        return Err("the password is empty".into());
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(format!(
            "the password is longer than {MAX_PASSWORD_LEN} bytes"
        ));
    }
    if password.contains('\0') {
        return Err("the password contains a NUL character".into());
    }
    if note.len() > MAX_NOTE_LEN {
        return Err(format!("the note is longer than {MAX_NOTE_LEN} bytes"));
    }
    if note.contains('\0') {
        return Err("the note contains a NUL character".into());
    }
    Ok(())
}

pub(super) fn put_text(out: &mut Vec<u8>, text: &str) {
    // Every text is checked against a bound below 65536 before it is stored.
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

impl Logins {
    /// The plaintext to seal, padded to a multiple of [`BUCKET`].
    ///
    /// # Errors
    /// A login or count outside the format's bounds, or duplicates.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, String> {
        self.check()?;
        let mut out = Zeroizing::new(Vec::with_capacity(BUCKET));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(self.logins.len() as u32).to_le_bytes());
        for login in &self.logins {
            out.extend_from_slice(&login.id.0);
            out.extend_from_slice(&login.created.to_le_bytes());
            out.extend_from_slice(&login.used.to_le_bytes());
            put_text(&mut out, &login.origin.to_string());
            put_text(&mut out, &login.username);
            put_text(&mut out, &login.password);
            put_text(&mut out, &login.note);
        }
        out.extend_from_slice(&(self.never.len() as u32).to_le_bytes());
        for origin in &self.never {
            put_text(&mut out, &origin.to_string());
        }
        let unpadded = out.len() + 4;
        let padding = unpadded.div_ceil(BUCKET) * BUCKET - unpadded;
        out.extend_from_slice(&(padding as u32).to_le_bytes());
        let padded = out.len() + padding;
        out.resize(padded, 0);
        if out.len() > MAX_PLAINTEXT_LEN {
            return Err(format!(
                "the saved logins would take {} bytes, more than {MAX_PLAINTEXT_LEN}",
                out.len()
            ));
        }
        Ok(out)
    }

    fn check(&self) -> Result<(), String> {
        if self.logins.len() > MAX_LOGINS {
            return Err(format!("more than {MAX_LOGINS} saved logins"));
        }
        if self.never.len() > MAX_NEVER {
            return Err(format!("more than {MAX_NEVER} never-save sites"));
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut pairs = std::collections::BTreeSet::new();
        for login in &self.logins {
            check_login(&login.username, &login.password, &login.note)?;
            if login.origin.to_string().len() > MAX_ORIGIN_LEN {
                return Err(format!("an origin is longer than {MAX_ORIGIN_LEN} bytes"));
            }
            if !ids.insert(login.id) {
                return Err(format!("login id {} appears twice", login.id));
            }
            if !pairs.insert((login.origin.clone(), login.username.as_str())) {
                return Err("a site has the same user name twice".into());
            }
        }
        let mut never = std::collections::BTreeSet::new();
        for origin in &self.never {
            if !never.insert(origin) {
                return Err("a never-save site appears twice".into());
            }
        }
        Ok(())
    }

    /// Parses a plaintext strictly (see the module documentation).
    ///
    /// # Errors
    /// Anything that does not follow the format, named by field; never the contents.
    pub fn decode(bytes: &[u8]) -> Result<Logins, String> {
        if bytes.len() > MAX_PLAINTEXT_LEN {
            return Err(format!(
                "the saved logins take {} bytes, more than {MAX_PLAINTEXT_LEN}",
                bytes.len()
            ));
        }
        if !bytes.len().is_multiple_of(BUCKET) {
            return Err(format!("the saved logins are not padded to {BUCKET} bytes"));
        }
        let mut r = Reader {
            rest: bytes,
            what: "the saved logins",
        };
        if r.take(8, "magic")? != MAGIC {
            return Err("the saved logins do not start with their magic".into());
        }
        let version = r.u16("version")?;
        if version != VERSION {
            return Err(format!(
                "the saved logins have format version {version}, which this build does not read"
            ));
        }
        let count = r.u32("login count")? as usize;
        if count > MAX_LOGINS {
            return Err(format!("{count} logins, more than {MAX_LOGINS}"));
        }
        let mut logins = Logins::default();
        for _ in 0..count {
            let mut id = [0u8; 16];
            id.copy_from_slice(r.take(16, "login id")?);
            let created = r.i64("created")?;
            let used = r.i64("used")?;
            let origin = r.text(MAX_ORIGIN_LEN, "origin")?;
            let origin = Origin::parse_canonical(&origin)
                .map_err(|_| "a login's origin is not a canonical secure origin".to_string())?;
            let username = r.text(MAX_USERNAME_LEN, "user name")?;
            let password = Zeroizing::new(r.text(MAX_PASSWORD_LEN, "password")?);
            let note = Zeroizing::new(r.text(MAX_NOTE_LEN, "note")?);
            check_login(&username, &password, &note)?;
            logins.logins.push(Login {
                id: LoginId(id),
                origin,
                username,
                password,
                note,
                created,
                used,
            });
        }
        let count = r.u32("never count")? as usize;
        if count > MAX_NEVER {
            return Err(format!("{count} never-save sites, more than {MAX_NEVER}"));
        }
        for _ in 0..count {
            let origin = r.text(MAX_ORIGIN_LEN, "never-save origin")?;
            logins.never.push(
                Origin::parse_canonical(&origin).map_err(|_| {
                    "a never-save site is not a canonical secure origin".to_string()
                })?,
            );
        }
        let padding = r.u32("padding length")? as usize;
        let zeros = r.take(padding, "padding")?;
        if zeros.iter().any(|&b| b != 0) {
            return Err("the padding is not zero".into());
        }
        if !r.rest.is_empty() {
            return Err(format!("{} bytes after the padding", r.rest.len()));
        }
        logins.check()?;
        Ok(logins)
    }
}

/// Reads the little-endian fields of the logins' binary formats, strictly.
pub(super) struct Reader<'a> {
    pub(super) rest: &'a [u8],
    /// What is read, for errors: "the saved logins".
    pub(super) what: &'static str,
}

impl<'a> Reader<'a> {
    pub(super) fn take(&mut self, len: usize, field: &str) -> Result<&'a [u8], String> {
        if self.rest.len() < len {
            return Err(format!("{} are truncated at {field}", self.what));
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        Ok(head)
    }

    pub(super) fn u16(&mut self, field: &str) -> Result<u16, String> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub(super) fn u32(&mut self, field: &str) -> Result<u32, String> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(super) fn i64(&mut self, field: &str) -> Result<i64, String> {
        let mut b = [0u8; 8];
        b.copy_from_slice(self.take(8, field)?);
        Ok(i64::from_le_bytes(b))
    }

    /// A length-prefixed UTF-8 text of at most `max` bytes. Its bytes are copied into the
    /// returned string; the caller wraps secrets in `Zeroizing`.
    pub(super) fn text(&mut self, max: usize, field: &str) -> Result<String, String> {
        let len = usize::from(self.u16(field)?);
        if len > max {
            return Err(format!("{field} of {len} bytes is longer than {max}"));
        }
        let bytes = self.take(len, field)?;
        std::str::from_utf8(bytes)
            .map(str::to_string)
            .map_err(|_| format!("{field} is not UTF-8"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One login and one never-save site, written byte by byte from the format
    /// description above (not by `encode`).
    fn golden() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(b"NLLOGIN\0");
        b.extend([1, 0]); // version
        b.extend([1, 0, 0, 0]); // one login
        b.extend([0x11; 16]); // id
        b.extend([0x00, 0xb4, 0xf5, 0x67, 0, 0, 0, 0]); // created 1_744_155_648
        b.extend([0; 8]); // never used
        b.extend([19, 0]);
        b.extend(b"https://example.com");
        b.extend([5, 0]);
        b.extend(b"alice");
        b.extend([7, 0]);
        b.extend("p\u{e4}ss!1".as_bytes()); // 7 bytes: "ä" takes two
        b.extend([0, 0]); // no note
        b.extend([1, 0, 0, 0]); // one never-save site
        b.extend([22, 0]);
        b.extend(b"https://evil.test:8443");
        let unpadded = b.len() + 4;
        let padding = 4096 - unpadded;
        b.extend((padding as u32).to_le_bytes());
        b.extend(vec![0; padding]);
        b
    }

    #[test]
    fn the_golden_plaintext_reads_and_writes_back_byte_for_byte() {
        let bytes = golden();
        assert_eq!(bytes.len(), 4096);
        let logins = Logins::decode(&bytes).unwrap();
        assert_eq!(logins.logins.len(), 1);
        let login = &logins.logins[0];
        assert_eq!(login.id, LoginId([0x11; 16]));
        assert_eq!(login.origin.to_string(), "https://example.com");
        assert_eq!(login.username, "alice");
        assert_eq!(login.password.as_str(), "p\u{e4}ss!1");
        assert_eq!(login.note.as_str(), "");
        assert_eq!(login.created, 1_744_155_648);
        assert_eq!(login.used, 0);
        assert_eq!(logins.never.len(), 1);
        assert_eq!(logins.never[0].to_string(), "https://evil.test:8443");
        assert_eq!(logins.encode().unwrap().as_slice(), bytes.as_slice());
    }

    #[test]
    fn every_truncation_and_trailing_byte_is_refused() {
        let bytes = golden();
        // Cutting anywhere before the end breaks the padding rule or a field.
        for len in (0..bytes.len()).step_by(7).chain([bytes.len() - 1]) {
            assert!(Logins::decode(&bytes[..len]).is_err(), "cut at {len}");
        }
        let mut longer = bytes.clone();
        longer.extend(vec![0; BUCKET]);
        assert!(Logins::decode(&longer).is_err(), "a whole extra bucket");
    }

    #[test]
    fn every_byte_change_in_the_fields_is_refused_or_read_as_different_data() {
        let bytes = golden();
        let original = Logins::decode(&bytes).unwrap();
        let header_and_fields = 8 + 2 + 4 + 16 + 16 + 21 + 7 + 9 + 2 + 4 + 24 + 4;
        for i in 0..header_and_fields {
            let mut changed = bytes.clone();
            changed[i] ^= 0x01;
            if let Ok(parsed) = Logins::decode(&changed) {
                // Only the id, the times and the text bytes may change without breaking
                // the structure; then the data must differ.
                let a = &parsed.logins[0];
                let b = &original.logins[0];
                let same = a.id == b.id
                    && a.created == b.created
                    && a.used == b.used
                    && a.origin == b.origin
                    && a.username == b.username
                    && *a.password == *b.password
                    && parsed.never == original.never;
                assert!(!same, "byte {i} changed nothing");
            }
        }
        // Non-zero padding is refused.
        let mut padded = bytes.clone();
        padded[4095] = 1;
        assert!(Logins::decode(&padded).is_err());
    }

    #[test]
    fn hostile_contents_are_refused() {
        let replace = |from: &[u8], to: &[u8]| {
            let bytes = golden();
            let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
            let mut changed = bytes.clone();
            changed.splice(at..at + from.len(), to.iter().copied());
            changed
        };
        // Same length replacements keep every other field in place.
        for (from, to) in [
            (&b"https://example.com"[..], &b"http://example.com\0"[..]),
            (b"https://example.com", b"HTTPS://example.com"),
            (b"https://example.com", b"https://example.co/"),
            (b"https://example.com", b"file:///etc/passwd\0"),
            (b"alice", b"al\x07ce"),
            (b"alice", b"al\xffce"),
            (b"NLLOGIN\0", b"NLLOGIN\x01"),
        ] {
            assert!(Logins::decode(&replace(from, to)).is_err(), "{to:?}");
        }
        // Counts and lengths beyond the bounds.
        let mut bytes = golden();
        bytes[10..14].copy_from_slice(&((MAX_LOGINS + 1) as u32).to_le_bytes());
        assert!(Logins::decode(&bytes).is_err());
        let mut bytes = golden();
        bytes[8..10].copy_from_slice(&2u16.to_le_bytes());
        assert!(Logins::decode(&bytes).unwrap_err().contains("version 2"));
        assert!(Logins::decode(&vec![0; MAX_PLAINTEXT_LEN + BUCKET]).is_err());
    }

    fn login(id: u8, origin: &str, username: &str) -> Login {
        Login {
            id: LoginId([id; 16]),
            origin: Origin::from_url(origin).unwrap(),
            username: username.into(),
            password: Zeroizing::new("secret".into()),
            note: Zeroizing::new(String::new()),
            created: 1,
            used: 0,
        }
    }

    #[test]
    fn duplicates_and_out_of_bound_logins_are_not_written() {
        let twice_id = Logins {
            logins: vec![
                login(1, "https://a.test/", "x"),
                login(1, "https://b.test/", "y"),
            ],
            never: Vec::new(),
        };
        assert!(twice_id.encode().is_err());
        let twice_user = Logins {
            logins: vec![
                login(1, "https://a.test/", "x"),
                login(2, "https://a.test/", "x"),
            ],
            never: Vec::new(),
        };
        assert!(twice_user.encode().is_err());
        let mut empty_password = login(1, "https://a.test/", "x");
        empty_password.password = Zeroizing::new(String::new());
        assert!(
            Logins {
                logins: vec![empty_password],
                never: Vec::new()
            }
            .encode()
            .is_err()
        );
        assert!(check_login(&"u".repeat(MAX_USERNAME_LEN + 1), "p", "").is_err());
        assert!(check_login("u", &"p".repeat(MAX_PASSWORD_LEN + 1), "").is_err());
        assert!(check_login("u\n", "p", "").is_err());
        assert!(check_login("u", "p\0", "").is_err());
        assert!(
            check_login("", "p", "").is_ok(),
            "a login may have no user name"
        );
    }

    #[test]
    fn sizes_only_grow_in_buckets() {
        let mut logins = Logins::default();
        assert_eq!(logins.encode().unwrap().len(), BUCKET);
        for i in 0..20u8 {
            logins
                .logins
                .push(login(i, "https://a.test/", &format!("user{i}")));
        }
        assert_eq!(
            logins.encode().unwrap().len(),
            BUCKET,
            "20 short logins fit in one"
        );
        let round = Logins::decode(&logins.encode().unwrap()).unwrap();
        assert_eq!(round.logins.len(), 20);
        assert_eq!(round.logins[7].username, "user7");
    }

    #[test]
    fn ids_print_and_parse_as_32_hex_digits() {
        let id = LoginId([0xab; 16]);
        assert_eq!(LoginId::from_hex(&id.to_string()), Some(id));
        for bad in [
            "",
            "AB".repeat(16).as_str(),
            &"ab".repeat(15),
            &"zz".repeat(16),
            &"ab".repeat(17),
        ] {
            assert_eq!(LoginId::from_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn debug_output_shows_no_password_user_name_or_note() {
        let mut login = login(1, "https://a.test/", "alice");
        login.note = Zeroizing::new("pin 4242".into());
        let printed = format!("{login:?}");
        assert!(
            !printed.contains("secret") && !printed.contains("alice") && !printed.contains("4242")
        );
    }
}
