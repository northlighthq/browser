//! User-name hints: what the login dropdown shows while the saved passwords are locked
//! (`joh•••••@gmail.com`), when the user turned them on.
//!
//! Design constraints:
//! - A hint must be readable without the keyring, yet the hint files must not tell an
//!   infostealer which sites have logins. Each site's hints are one file whose name and
//!   key come from Argon2id over the site (`vault::LookupKey`, input
//!   `<scope>|<origin>`) and a random per-keyring salt: reading one needs the origin,
//!   and finding which origins have files needs one Argon2id run per guess. That only
//!   slows a dictionary attack over popular sites; it does not stop one. The number of
//!   files says how many sites have logins.
//! - Only what is shown is stored: at most the first three characters of the user name
//!   (of its part before the last `@` for an email address), a mask length drawn at
//!   random when the hint is written ([`MASK_LENGTHS`]), independent of the real length,
//!   and the email address's domain. The full user name and its length are never on
//!   disk. A user name of three characters or fewer (or such a part before `@`) shows no
//!   characters at all, only the mask: three characters of a three-character name are
//!   the name.
//! - Each hint carries its login's id, so choosing it fills exactly that login after the
//!   unlock. The id is checked against the store and the field's origin then; a hint
//!   file proves nothing (anyone who knows the salt and an origin can write one).
//! - Files are padded to [`BUCKET`] bytes. Turning hints off deletes the directory,
//!   salt included, so hints turned on again use a new salt.
//!
//! ```text
//! salt file (<keyring>.hints/salt), 54 bytes
//!   magic        8   "NLHSALT\0"
//!   version      2   1
//!   m_cost_kib   4   Argon2id parameters, bounded by the vault
//!   t_cost       4
//!   p_cost       4
//!   salt        32
//!
//! hint file (<keyring>.hints/<32 hex digits of the record name>.hint)
//!   magic        8   "NLHINT\0\0"
//!   version      2   1
//!   sealed       24 + n + 16   XChaCha20-Poly1305 under the record key
//!   AAD          = magic | version | record name
//!
//! hint plaintext, a multiple of BUCKET bytes
//!   count        1   1..=MAX_HINTS
//!   hint × count
//!     login     16   the login's id
//!     prefix     1 + n   UTF-8, at most 3 characters (12 bytes), no control characters
//!     mask       1   MASK_LENGTHS
//!     domain     1 + n   UTF-8, at most MAX_DOMAIN_LEN bytes, no control characters
//!                        or `@`; empty when the user name is not an email address
//!   padding          zero bytes
//! ```

use std::fmt;

use vault::{
    KdfParams, LOOKUP_NAME_LEN, LOOKUP_PARAMS, LOOKUP_SALT_LEN, LookupKey, Random, Zeroizing,
};

use super::origin::Origin;
use super::record::{LoginId, Reader};
use super::store::Scope;

const SALT_MAGIC: &[u8; 8] = b"NLHSALT\0";
const HINT_MAGIC: &[u8; 8] = b"NLHINT\0\0";
const VERSION: u16 = 1;

/// Length of the salt file.
pub const SALT_FILE_LEN: usize = 8 + 2 + 12 + LOOKUP_SALT_LEN;
/// Hint plaintexts are padded to a multiple of this many bytes.
pub const BUCKET: usize = 1024;
/// Most hints one site shows.
pub const MAX_HINTS: usize = 16;
/// Longest domain kept, in bytes (a DNS name's maximum).
pub const MAX_DOMAIN_LEN: usize = 253;
/// Characters of the user name a hint shows at most.
pub const PREFIX_CHARS: usize = 3;
/// The mask lengths drawn from, uniformly: wide enough that a length suggests nothing,
/// short enough for a dropdown row. The real length plays no part.
pub const MASK_LENGTHS: std::ops::RangeInclusive<u8> = 4..=8;
/// Largest hint file accepted.
pub const MAX_HINT_FILE_LEN: usize = 10 + 24 + 16 + 5 * BUCKET;

/// What one hint shows.
#[derive(Clone, PartialEq, Eq)]
pub struct Hint {
    pub login: LoginId,
    pub prefix: String,
    pub mask: u8,
    pub domain: String,
}

impl fmt::Debug for Hint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hint")
            .field("login", &self.login)
            .finish_non_exhaustive()
    }
}

impl Hint {
    /// The row's text: `joh•••••@gmail.com`.
    pub fn label(&self) -> String {
        let mut text = self.prefix.clone();
        text.extend(std::iter::repeat_n('•', usize::from(self.mask)));
        if !self.domain.is_empty() {
            text.push('@');
            text.push_str(&self.domain);
        }
        text
    }
}

/// The hint of `username` with a mask of `mask` characters (see the module
/// documentation for the rule).
pub fn hint_of(login: LoginId, username: &str, mask: u8) -> Hint {
    let (shown, domain) = match username.rsplit_once('@') {
        Some((local, domain)) if !local.is_empty() && !domain.is_empty() => {
            let domain = if domain.len() <= MAX_DOMAIN_LEN && !domain.chars().any(char::is_control)
            {
                domain.to_string()
            } else {
                String::new()
            };
            if domain.is_empty() {
                (username, String::new())
            } else {
                (local, domain)
            }
        }
        _ => (username, String::new()),
    };
    let prefix = if shown.chars().count() > PREFIX_CHARS {
        shown.chars().take(PREFIX_CHARS).collect()
    } else {
        String::new()
    };
    Hint {
        login,
        prefix,
        mask,
        domain,
    }
}

/// A mask length drawn uniformly from [`MASK_LENGTHS`].
///
/// # Errors
/// The random generator fails.
pub fn random_mask(random: &mut dyn Random) -> Result<u8, String> {
    let span = MASK_LENGTHS.end() - MASK_LENGTHS.start() + 1;
    // 255 - 255 % span values make every length equally likely.
    let limit = 255 - 255 % span;
    loop {
        let mut byte = [0u8];
        random.fill(&mut byte).map_err(|e| e.0)?;
        if byte[0] < limit {
            return Ok(MASK_LENGTHS.start() + byte[0] % span);
        }
    }
}

/// The lookup input of a site in a scope: what Argon2id hashes.
pub fn input(scope: Scope, origin: &Origin) -> String {
    match scope {
        Scope::Main => format!("main|{origin}"),
        Scope::Container(id) => format!("container-{id}|{origin}"),
    }
}

/// The salt and parameters of a keyring's hints.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Salt {
    pub params: KdfParams,
    pub salt: [u8; LOOKUP_SALT_LEN],
}

impl Salt {
    /// A new random salt with the default parameters.
    ///
    /// # Errors
    /// The random generator fails.
    pub fn new(random: &mut dyn Random) -> Result<Salt, String> {
        let mut salt = [0u8; LOOKUP_SALT_LEN];
        random.fill(&mut salt).map_err(|e| e.0)?;
        Ok(Salt {
            params: LOOKUP_PARAMS,
            salt,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(SALT_FILE_LEN);
        out.extend_from_slice(SALT_MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.params.m_cost_kib.to_le_bytes());
        out.extend_from_slice(&self.params.t_cost.to_le_bytes());
        out.extend_from_slice(&self.params.p_cost.to_le_bytes());
        out.extend_from_slice(&self.salt);
        out
    }

    /// Parses a salt file. The parameters are bounded by the vault when they are used.
    ///
    /// # Errors
    /// Wrong size, magic or version.
    pub fn decode(bytes: &[u8]) -> Result<Salt, String> {
        if bytes.len() != SALT_FILE_LEN {
            return Err(format!(
                "the hints' salt file has {} bytes, not {SALT_FILE_LEN}",
                bytes.len()
            ));
        }
        let mut r = Reader {
            rest: bytes,
            what: "the hints' salt file",
        };
        if r.take(8, "magic")? != SALT_MAGIC {
            return Err("the hints' salt file does not start with its magic".into());
        }
        let version = r.u16("version")?;
        if version != VERSION {
            return Err(format!(
                "the hints' salt file has format version {version}, which this build does not read"
            ));
        }
        let params = KdfParams {
            m_cost_kib: r.u32("m_cost")?,
            t_cost: r.u32("t_cost")?,
            p_cost: r.u32("p_cost")?,
        };
        let mut salt = [0u8; LOOKUP_SALT_LEN];
        salt.copy_from_slice(r.take(LOOKUP_SALT_LEN, "salt")?);
        Ok(Salt { params, salt })
    }

    /// The record name and key of `input`; slow (Argon2id).
    ///
    /// # Errors
    /// The parameters are outside the vault's bounds, or Argon2id fails.
    pub fn key(&self, input: &str) -> Result<LookupKey, String> {
        LookupKey::derive(&self.params, &self.salt, input.as_bytes()).map_err(|e| e.to_string())
    }
}

/// The file name of record `name`.
pub fn file_name(name: &[u8; LOOKUP_NAME_LEN]) -> String {
    let mut text: String = name.iter().map(|b| format!("{b:02x}")).collect();
    text.push_str(".hint");
    text
}

fn hint_aad(name: &[u8; LOOKUP_NAME_LEN]) -> Vec<u8> {
    let mut aad = HINT_MAGIC.to_vec();
    aad.extend_from_slice(&VERSION.to_le_bytes());
    aad.extend_from_slice(name);
    aad
}

fn put_short(out: &mut Vec<u8>, text: &str) {
    // Bounded below 256 by the checks in `encode`.
    out.push(text.len() as u8);
    out.extend_from_slice(text.as_bytes());
}

fn check(hint: &Hint) -> Result<(), String> {
    if hint.prefix.chars().count() > PREFIX_CHARS || hint.prefix.chars().any(char::is_control) {
        return Err("a hint shows more than its prefix".into());
    }
    if !MASK_LENGTHS.contains(&hint.mask) {
        return Err(format!("a hint's mask of {} is out of range", hint.mask));
    }
    if hint.domain.len() > MAX_DOMAIN_LEN
        || hint.domain.contains('@')
        || hint.domain.chars().any(char::is_control)
    {
        return Err("a hint's domain is not a domain".into());
    }
    Ok(())
}

/// A site's hint plaintext, padded to a multiple of [`BUCKET`].
///
/// # Errors
/// No hints, too many, or a hint outside the format.
pub fn encode(hints: &[Hint]) -> Result<Zeroizing<Vec<u8>>, String> {
    if hints.is_empty() || hints.len() > MAX_HINTS {
        return Err(format!(
            "a site has 1 to {MAX_HINTS} hints, not {}",
            hints.len()
        ));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(BUCKET));
    out.push(hints.len() as u8);
    for hint in hints {
        check(hint)?;
        out.extend_from_slice(&hint.login.0);
        put_short(&mut out, &hint.prefix);
        out.push(hint.mask);
        put_short(&mut out, &hint.domain);
    }
    let padded = out.len().div_ceil(BUCKET) * BUCKET;
    out.resize(padded, 0);
    Ok(out)
}

/// Parses a site's hint plaintext strictly.
///
/// # Errors
/// Anything outside the format, named by field.
pub fn decode(bytes: &[u8]) -> Result<Vec<Hint>, String> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(BUCKET) {
        return Err(format!("the hints are not padded to {BUCKET} bytes"));
    }
    let mut r = Reader {
        rest: bytes,
        what: "the hints",
    };
    let count = usize::from(r.take(1, "count")?[0]);
    if count == 0 || count > MAX_HINTS {
        return Err(format!("{count} hints, not 1 to {MAX_HINTS}"));
    }
    let mut hints = Vec::with_capacity(count);
    let short = |r: &mut Reader<'_>, max: usize, field: &str| -> Result<String, String> {
        let len = usize::from(r.take(1, field)?[0]);
        if len > max {
            return Err(format!("{field} of {len} bytes is longer than {max}"));
        }
        std::str::from_utf8(r.take(len, field)?)
            .map(str::to_string)
            .map_err(|_| format!("{field} is not UTF-8"))
    };
    for _ in 0..count {
        let mut login = [0u8; 16];
        login.copy_from_slice(r.take(16, "login")?);
        let prefix = short(&mut r, 4 * PREFIX_CHARS, "prefix")?;
        let mask = r.take(1, "mask")?[0];
        let domain = short(&mut r, MAX_DOMAIN_LEN, "domain")?;
        let hint = Hint {
            login: LoginId(login),
            prefix,
            mask,
            domain,
        };
        check(&hint)?;
        hints.push(hint);
    }
    if r.rest.iter().any(|&b| b != 0) {
        return Err("the padding is not zero".into());
    }
    Ok(hints)
}

/// The file of a site's hints under `key`.
///
/// # Errors
/// The hints are outside the format, or sealing fails.
pub fn seal(key: &LookupKey, random: &mut dyn Random, hints: &[Hint]) -> Result<Vec<u8>, String> {
    let plain = encode(hints)?;
    let aad = hint_aad(key.name());
    let sealed = key
        .seal(random, &aad, &plain)
        .map_err(|e| format!("cannot seal the hints: {e}"))?;
    let mut out = aad[..10].to_vec();
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Opens a site's hint file under `key`.
///
/// # Errors
/// Wrong size or header, sealed under another key or name, or a plaintext outside the
/// format.
pub fn open(key: &LookupKey, bytes: &[u8]) -> Result<Vec<Hint>, String> {
    if bytes.len() < 10 || bytes.len() > MAX_HINT_FILE_LEN {
        return Err(format!("a hint file of {} bytes", bytes.len()));
    }
    let aad = hint_aad(key.name());
    if bytes[..10] != aad[..10] {
        return Err("a hint file has another magic or version".into());
    }
    let plain = key
        .open(&aad, &bytes[10..])
        .map_err(|_| "a hint file does not open under its site's key".to_string())?;
    decode(&plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault::OsRandom;

    const ID: LoginId = LoginId([7; 16]);

    fn label(username: &str, mask: u8) -> String {
        hint_of(ID, username, mask).label()
    }

    #[test]
    fn an_email_address_shows_three_characters_a_mask_and_its_domain() {
        assert_eq!(label("john.doe@gmail.com", 5), "joh•••••@gmail.com");
        // The last @ separates the domain.
        assert_eq!(label("ann@b@example.org", 4), "ann••••@example.org");
        assert_eq!(label("a@b@example.org", 4), "••••@example.org");
        // Characters, not bytes.
        assert_eq!(label("Jürgen@example.de", 4), "Jür••••@example.de");
    }

    #[test]
    fn short_names_show_only_the_mask() {
        assert_eq!(label("bob@example.com", 6), "••••••@example.com");
        assert_eq!(label("abc", 4), "••••");
        assert_eq!(label("", 5), "•••••");
        assert_eq!(label("abcd", 4), "abc••••");
    }

    #[test]
    fn a_name_without_a_usable_domain_is_not_treated_as_an_email_address() {
        assert_eq!(label("alice", 4), "ali••••");
        assert_eq!(label("alice@", 4), "ali••••");
        assert_eq!(label("@example.com", 4), "@ex••••");
        let long_domain = format!("someone@{}", "d".repeat(MAX_DOMAIN_LEN + 1));
        assert_eq!(label(&long_domain, 4), "som••••");
    }

    #[test]
    fn the_mask_does_not_depend_on_the_names_length() {
        let short = hint_of(ID, "abcd", 6);
        let long = hint_of(ID, &"a".repeat(1000), 6);
        assert_eq!(short.label().chars().count(), long.label().chars().count());
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..500 {
            let mask = random_mask(&mut OsRandom).unwrap();
            assert!(MASK_LENGTHS.contains(&mask));
            seen.insert(mask);
        }
        assert_eq!(seen.len(), MASK_LENGTHS.count());
    }

    #[test]
    fn only_the_shown_parts_are_stored() {
        let hint = hint_of(ID, "john.doe.secret@gmail.com", 5);
        let plain = encode(std::slice::from_ref(&hint)).unwrap();
        let text = String::from_utf8_lossy(&plain);
        assert!(text.contains("joh") && text.contains("gmail.com"));
        assert!(!text.contains("john") && !text.contains("secret"));
        assert_eq!(plain.len(), BUCKET);
    }

    #[test]
    fn hints_round_trip_through_their_file() {
        let salt = Salt::new(&mut OsRandom).unwrap();
        let origin = Origin::parse_canonical("https://example.com").unwrap();
        let key = salt.key(&input(Scope::Main, &origin)).unwrap();
        let hints = vec![
            hint_of(ID, "alice@example.com", 5),
            hint_of(LoginId([8; 16]), "bob", 4),
        ];
        let file = seal(&key, &mut OsRandom, &hints).unwrap();
        assert_eq!(&file[..10], b"NLHINT\0\0\x01\x00");
        assert_eq!(file.len(), 10 + 24 + BUCKET + 16);
        assert_eq!(open(&key, &file).unwrap(), hints);

        // Another scope or origin finds another record and cannot open this one.
        let other = salt.key(&input(Scope::Container(1), &origin)).unwrap();
        assert_ne!(file_name(other.name()), file_name(key.name()));
        assert!(open(&other, &file).is_err());
        let text = String::from_utf8_lossy(&file);
        assert!(!text.contains("example") && !text.contains("ali"));
    }

    #[test]
    fn hostile_hint_files_are_refused() {
        let salt = Salt::new(&mut OsRandom).unwrap();
        let key = salt.key("main|https://example.com").unwrap();
        let file = seal(&key, &mut OsRandom, &[hint_of(ID, "alice", 5)]).unwrap();
        assert!(open(&key, &file[..file.len() - 1]).is_err());
        assert!(open(&key, &file[..9]).is_err());
        assert!(open(&key, &vec![0; MAX_HINT_FILE_LEN + 1]).is_err());
        let mut version = file.clone();
        version[8] = 2;
        assert!(open(&key, &version).is_err());
        let mut flipped = file.clone();
        flipped[40] ^= 1;
        assert!(open(&key, &flipped).is_err());
    }

    #[test]
    fn hostile_hint_plaintexts_are_refused() {
        let good = encode(&[hint_of(ID, "alice@example.com", 5)])
            .unwrap()
            .to_vec();
        assert!(decode(&good).is_ok());
        assert!(decode(&good[..BUCKET - 1]).is_err());
        assert!(decode(&[]).is_err());
        let mut none = good.clone();
        none[0] = 0;
        assert!(decode(&none).is_err());
        let mut many = good.clone();
        many[0] = MAX_HINTS as u8 + 1;
        assert!(decode(&many).is_err());
        let mut dirty = good.clone();
        *dirty.last_mut().unwrap() = 1;
        assert!(decode(&dirty).is_err());
        // A prefix longer than three characters, a mask out of range, an @ in the domain.
        let mut b = vec![1];
        b.extend([0; 16]);
        b.extend([4]);
        b.extend(b"alic");
        b.extend([5, 0]);
        b.resize(BUCKET, 0);
        assert!(decode(&b).is_err());
        let mut b = vec![1];
        b.extend([0; 16]);
        b.extend([0, 9, 0]);
        b.resize(BUCKET, 0);
        assert!(decode(&b).is_err());
        let mut b = vec![1];
        b.extend([0; 16]);
        b.extend([0, 5, 3]);
        b.extend(b"a@b");
        b.resize(BUCKET, 0);
        assert!(decode(&b).is_err());
        assert!(encode(&[]).is_err());
        let too_many: Vec<Hint> = (0..=MAX_HINTS)
            .map(|i| hint_of(LoginId([i as u8; 16]), "x", 4))
            .collect();
        assert!(encode(&too_many).is_err());
    }

    #[test]
    fn the_salt_file_round_trips_and_refuses_hostile_input() {
        let salt = Salt::new(&mut OsRandom).unwrap();
        let bytes = salt.encode();
        assert_eq!(bytes.len(), SALT_FILE_LEN);
        assert_eq!(Salt::decode(&bytes).unwrap(), salt);
        assert!(Salt::decode(&bytes[..SALT_FILE_LEN - 1]).is_err());
        let mut long = bytes.clone();
        long.push(0);
        assert!(Salt::decode(&long).is_err());
        let mut version = bytes.clone();
        version[8] = 2;
        assert!(Salt::decode(&version).is_err());
        // Parameters below the floor parse but cannot be used (a downgrade).
        let weak = Salt {
            params: KdfParams {
                m_cost_kib: 8,
                t_cost: 1,
                p_cost: 1,
            },
            ..salt
        };
        let parsed = Salt::decode(&weak.encode()).unwrap();
        assert!(parsed.key("main|https://example.com").is_err());
    }
}
