//! Saved-password tags: what lets the browser tell, while the saved passwords are
//! locked, that a typed or submitted password may be one saved for another site
//! (`docs/adr/0033-scam-prevention.md`, section 7).
//!
//! Design constraints:
//! - A tag is the first [`TAG_BITS`] bits of Argon2id over the password under a random
//!   per-profile salt (`vault::LookupKey`, the hints' derivation, with its own input
//!   prefix). So short a tag is shared by about one string in 65 536: cracking the file
//!   narrows a password down but never singles it out, and a match is only a "may be".
//! - The file is read while the keyring is locked, so it is outside the seal and an
//!   infostealer can copy it. It names no site in plain form: each login's site
//!   (registrable domain) is kept as a [`SiteId`], the same derivation over the site
//!   with another prefix, as hints keep their sites (ADR 0027). The check only needs to
//!   know whether a match is the page's own site; the warning names the page alone.
//!   User names and passwords are never in the file.
//! - Everything read from the file is checked before use, and the parameters must be
//!   exactly [`LOOKUP_PARAMS`]: a planted file cannot make a derivation slow or large,
//!   or lower its cost. A refused file is never partly used.
//!
//! ```text
//! tags file (<keyring>.tags in the logins directory)
//!   magic        8   "NLPWTAG\0"
//!   version      2   1
//!   m_cost_kib   4   Argon2id parameters; must equal LOOKUP_PARAMS
//!   t_cost       4
//!   p_cost       4
//!   salt        32
//!   count        4   0..=MAX_TAGS
//!   tag × count, 39 bytes each
//!     scope      1 + 4   0 and 0: main store; 1 and the container id
//!     login     16       the login's id
//!     site      16       the site's id: Argon2id over the registrable domain
//!     tag        2       the first 16 bits of Argon2id over the password
//! ```

use std::path::{Path, PathBuf};

use vault::{KdfParams, LOOKUP_PARAMS, LOOKUP_SALT_LEN, LookupKey, Random, Zeroizing};

use super::record::LoginId;
use super::store::Scope;
use crate::security::reuse::MIN_PASSWORD;

const MAGIC: &[u8; 8] = b"NLPWTAG\0";
const VERSION: u16 = 1;

/// Bits of Argon2id's output a tag keeps (see the module documentation and ADR 0033 for
/// the arithmetic).
pub const TAG_BITS: u32 = 16;
const TAG_LEN: usize = (TAG_BITS / 8) as usize;
const SITE_ID_LEN: usize = 16;

/// What precedes the password in the derivation's input, so that a tag never equals a
/// hint record's name or a site's id for the same text under the same salt.
const TAG_PREFIX: &str = "saved password tag v1|";
/// What precedes the site in the derivation of its id.
const SITE_PREFIX: &str = "saved password site v1|";

/// Most tags a file holds: the logins of a few full stores.
pub const MAX_TAGS: usize = 20_000;
const HEADER_LEN: usize = 8 + 2 + 12 + LOOKUP_SALT_LEN + 4;
const ENTRY_LEN: usize = 5 + 16 + SITE_ID_LEN + TAG_LEN;
/// Largest tags file accepted.
pub const MAX_FILE_LEN: usize = HEADER_LEN + MAX_TAGS * ENTRY_LEN;

/// A 16-bit tag.
pub type Tag = [u8; TAG_LEN];
/// A site as the file keeps it: Argon2id's first 16 bytes over its registrable domain.
pub type SiteId = [u8; SITE_ID_LEN];

/// The tags file of `keyring` in the logins directory `dir`.
pub fn path(dir: &Path, keyring: vault::KeyringId) -> PathBuf {
    dir.join(format!("{keyring}.tags"))
}

/// Whether a password (saved or typed) is long enough to be tagged and compared.
pub fn taggable(password: &str) -> bool {
    password.chars().count() >= MIN_PASSWORD
}

/// Whether a password whose tag matched the logins of `matching` (their sites' ids) may
/// be one saved for another site than the page's (`page`): never when the page's own
/// site has that tag too (the user reuses it there on purpose, or saved it for this
/// site, as `reuse::sites_to_warn` decides while unlocked).
pub fn may_be_foreign(matching: &[SiteId], page: &SiteId) -> bool {
    !matching.is_empty() && !matching.contains(page)
}

/// One login's tag.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub scope: Scope,
    pub login: LoginId,
    pub site: SiteId,
    pub tag: Tag,
}

/// The salt and the tags of a keyring's saved passwords.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tags {
    pub params: KdfParams,
    pub salt: [u8; LOOKUP_SALT_LEN],
    pub entries: Vec<Entry>,
}

impl Tags {
    /// No tags yet, under a new random salt.
    ///
    /// # Errors
    /// The random generator fails.
    pub fn new(random: &mut dyn Random) -> Result<Tags, String> {
        let mut salt = [0u8; LOOKUP_SALT_LEN];
        random.fill(&mut salt).map_err(|e| e.0)?;
        Ok(Tags {
            params: LOOKUP_PARAMS,
            salt,
            entries: Vec::new(),
        })
    }

    /// Argon2id's first 16 bytes over `prefix` and `text` under this salt; slow (tens of
    /// milliseconds and [`LOOKUP_PARAMS`]' memory).
    fn derive(&self, prefix: &str, text: &str) -> Result<SiteId, String> {
        let mut input = Zeroizing::new(String::with_capacity(prefix.len() + text.len()));
        input.push_str(prefix);
        input.push_str(text);
        let key = LookupKey::derive(&self.params, &self.salt, input.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut out = [0u8; SITE_ID_LEN];
        out.copy_from_slice(&key.name()[..SITE_ID_LEN]);
        Ok(out)
    }

    /// The tag of `password` under this salt; slow (see `derive`).
    ///
    /// # Errors
    /// Argon2id cannot run (its memory cannot be allocated).
    pub fn tag(&self, password: &str) -> Result<Tag, String> {
        let name = Zeroizing::new(self.derive(TAG_PREFIX, password)?);
        let mut tag = [0u8; TAG_LEN];
        tag.copy_from_slice(&name[..TAG_LEN]);
        Ok(tag)
    }

    /// The id of `site` (a registrable domain, as `security::sites::site_of` gives it)
    /// under this salt; slow (see `derive`).
    ///
    /// # Errors
    /// Argon2id cannot run (its memory cannot be allocated).
    pub fn site_id(&self, site: &str) -> Result<SiteId, String> {
        self.derive(SITE_PREFIX, site)
    }

    /// The ids of the sites whose logins in `scope` have `tag`: where the password may be
    /// saved.
    pub fn sites_with(&self, scope: Scope, tag: Tag) -> Vec<SiteId> {
        self.entries
            .iter()
            .filter(|e| e.scope == scope && e.tag == tag)
            .map(|e| e.site)
            .collect()
    }

    /// Replaces the tag of `entry`'s login, or adds it.
    pub fn put(&mut self, entry: Entry) {
        self.entries
            .retain(|e| !(e.scope == entry.scope && e.login == entry.login));
        self.entries.push(entry);
    }

    /// Drops the tag of a login.
    pub fn remove(&mut self, scope: Scope, login: LoginId) {
        self.entries
            .retain(|e| !(e.scope == scope && e.login == login));
    }

    /// Whether a login has a tag.
    pub fn has(&self, scope: Scope, login: LoginId) -> bool {
        self.entries
            .iter()
            .any(|e| e.scope == scope && e.login == login)
    }

    /// The file's bytes.
    ///
    /// # Errors
    /// More than [`MAX_TAGS`] tags.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        if self.entries.len() > MAX_TAGS {
            return Err(format!(
                "{} saved-password tags, more than {MAX_TAGS}",
                self.entries.len()
            ));
        }
        let mut out = Vec::with_capacity(HEADER_LEN + self.entries.len() * ENTRY_LEN);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.params.m_cost_kib.to_le_bytes());
        out.extend_from_slice(&self.params.t_cost.to_le_bytes());
        out.extend_from_slice(&self.params.p_cost.to_le_bytes());
        out.extend_from_slice(&self.salt);
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for e in &self.entries {
            let (kind, id) = match e.scope {
                Scope::Main => (0u8, 0u32),
                Scope::Container(id) => (1, id),
            };
            out.push(kind);
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&e.login.0);
            out.extend_from_slice(&e.site);
            out.extend_from_slice(&e.tag);
        }
        Ok(out)
    }

    /// Parses a tags file; anything unexpected refuses the whole file.
    ///
    /// # Errors
    /// Why the file is refused.
    pub fn decode(bytes: &[u8]) -> Result<Tags, String> {
        if bytes.len() > MAX_FILE_LEN {
            return Err(format!("{} bytes, more than any tags file", bytes.len()));
        }
        let mut r = Bytes(bytes);
        if r.take(8, "magic")? != MAGIC {
            return Err("it does not start with the tags file's magic".into());
        }
        let version = u16::from_le_bytes(array(r.take(2, "version")?));
        if version != VERSION {
            return Err(format!(
                "format version {version}, which this build does not read"
            ));
        }
        let params = KdfParams {
            m_cost_kib: r.u32("m_cost")?,
            t_cost: r.u32("t_cost")?,
            p_cost: r.u32("p_cost")?,
        };
        if params != LOOKUP_PARAMS {
            return Err(format!(
                "Argon2id parameters {}/{}/{}, not this build's",
                params.m_cost_kib, params.t_cost, params.p_cost
            ));
        }
        let salt = array(r.take(LOOKUP_SALT_LEN, "salt")?);
        let count = r.u32("count")? as usize;
        if count > MAX_TAGS {
            return Err(format!("{count} tags, more than {MAX_TAGS}"));
        }
        // The count is checked against the bytes before anything is allocated for it.
        if r.0.len() != count * ENTRY_LEN {
            return Err(format!(
                "{} bytes of tags for a count of {count}",
                r.0.len()
            ));
        }
        let mut entries: Vec<Entry> = Vec::with_capacity(count);
        for _ in 0..count {
            let kind = r.take(1, "scope")?[0];
            let id = r.u32("container")?;
            let scope = match (kind, id) {
                (0, 0) => Scope::Main,
                (1, id) => Scope::Container(id),
                _ => return Err(format!("unknown scope {kind}/{id}")),
            };
            let login = LoginId(array(r.take(16, "login")?));
            let site = array(r.take(SITE_ID_LEN, "site")?);
            let tag = array(r.take(TAG_LEN, "tag")?);
            if entries.iter().any(|e| e.scope == scope && e.login == login) {
                return Err("the same login is tagged twice".into());
            }
            entries.push(Entry {
                scope,
                login,
                site,
                tag,
            });
        }
        Ok(Tags {
            params,
            salt,
            entries,
        })
    }
}

fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    let mut out = [0u8; N];
    out.copy_from_slice(bytes);
    out
}

/// A cursor over the file's bytes.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, len: usize, field: &str) -> Result<&'a [u8], String> {
        if self.0.len() < len {
            return Err(format!("it ends inside {field}"));
        }
        let (taken, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(taken)
    }

    fn u32(&mut self, field: &str) -> Result<u32, String> {
        Ok(u32::from_le_bytes(array(self.take(4, field)?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Counter(u8);

    impl Random for Counter {
        fn fill(&mut self, out: &mut [u8]) -> Result<(), vault::RandomError> {
            for b in out {
                self.0 = self.0.wrapping_add(1);
                *b = self.0;
            }
            Ok(())
        }
    }

    fn tags() -> Tags {
        Tags::new(&mut Counter(0)).unwrap()
    }

    fn entry(scope: Scope, n: u8, site: u8, tag: Tag) -> Entry {
        Entry {
            scope,
            login: LoginId([n; 16]),
            site: [site; 16],
            tag,
        }
    }

    #[test]
    fn a_tag_keeps_the_first_sixteen_bits_of_argon2id_and_depends_on_salt_and_password() {
        let t = tags();
        let tag = t.tag("Bank-pass-1").unwrap();
        // The same derivation by hand: the hints' function over the prefixed input.
        let key = LookupKey::derive(
            &LOOKUP_PARAMS,
            &t.salt,
            b"saved password tag v1|Bank-pass-1",
        )
        .unwrap();
        assert_eq!(tag, [key.name()[0], key.name()[1]]);
        assert_eq!(tag.len() * 8, TAG_BITS as usize);
        assert_eq!(t.tag("Bank-pass-1").unwrap(), tag);
        // Another salt gives an unrelated tag (the chance of an equal one is 1 in 65 536;
        // these fixed salts are checked not to collide).
        let mut other = tags();
        other.salt[0] ^= 0xff;
        assert_ne!(other.tag("Bank-pass-1").unwrap(), tag);
    }

    #[test]
    fn a_site_id_is_argon2id_over_the_site_apart_from_any_tag() {
        let t = tags();
        let id = t.site_id("bank.test").unwrap();
        let key = LookupKey::derive(&LOOKUP_PARAMS, &t.salt, b"saved password site v1|bank.test")
            .unwrap();
        assert_eq!(&id[..], &key.name()[..16]);
        assert_ne!(t.site_id("bank.tests").unwrap(), id);
        // A password equal to a site's name gives no part of that site's id.
        assert_ne!(t.tag("bank.test").unwrap(), [id[0], id[1]]);
        let mut other = tags();
        other.salt[0] ^= 0xff;
        assert_ne!(other.site_id("bank.test").unwrap(), id);
    }

    #[test]
    fn a_tag_match_warns_only_when_no_login_of_the_page_site_has_it() {
        let mut t = tags();
        t.put(entry(Scope::Main, 1, 0xb0, [1, 2]));
        t.put(entry(Scope::Main, 2, 0xb1, [1, 2]));
        t.put(entry(Scope::Main, 3, 0xb2, [9, 9]));
        t.put(entry(Scope::Container(4), 4, 0xb3, [1, 2]));
        // A colliding tag matches both sites: the browser cannot tell a false positive.
        let main = t.sites_with(Scope::Main, [1, 2]);
        assert_eq!(main, [[0xb0; 16], [0xb1; 16]]);
        assert!(may_be_foreign(&main, &[0xee; 16]));
        // On one of those sites: the user's own password there, no warning.
        assert!(!may_be_foreign(&main, &[0xb1; 16]));
        // Another scope's logins are not compared.
        assert_eq!(t.sites_with(Scope::Container(4), [1, 2]), [[0xb3; 16]]);
        // No match: nothing to warn about, whatever the page.
        assert!(t.sites_with(Scope::Main, [0, 0]).is_empty());
        assert!(!may_be_foreign(&[], &[0xee; 16]));
    }

    #[test]
    fn short_passwords_are_neither_tagged_nor_compared() {
        assert!(!taggable("1234567"));
        assert!(!taggable(""));
        assert!(taggable("12345678"));
        // Characters, not bytes.
        assert!(!taggable("ééééééé"));
        assert!(taggable("éééééééé"));
    }

    #[test]
    fn tags_are_put_replaced_and_removed_per_login() {
        let mut t = tags();
        t.put(entry(Scope::Main, 1, 0xb0, [1, 1]));
        t.put(entry(Scope::Main, 1, 0xb0, [2, 2]));
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.entries[0].tag, [2, 2]);
        t.put(entry(Scope::Container(7), 1, 0xb0, [3, 3]));
        assert!(t.has(Scope::Main, LoginId([1; 16])));
        t.remove(Scope::Main, LoginId([1; 16]));
        assert!(!t.has(Scope::Main, LoginId([1; 16])));
        assert!(t.has(Scope::Container(7), LoginId([1; 16])));
    }

    fn sample() -> Tags {
        let mut t = tags();
        t.put(entry(Scope::Main, 1, 0xb0, [0xab, 0xcd]));
        t.put(entry(Scope::Container(3), 2, 0xb1, [0, 1]));
        t.put(entry(Scope::Main, 5, 0xb2, [7, 7]));
        t
    }

    #[test]
    fn the_file_round_trips_and_holds_the_documented_layout() {
        let t = sample();
        let bytes = t.encode().unwrap();
        assert_eq!(Tags::decode(&bytes).unwrap(), t);
        assert_eq!(&bytes[..8], b"NLPWTAG\0");
        assert_eq!(&bytes[8..10], &1u16.to_le_bytes());
        assert_eq!(&bytes[10..14], &(32u32 * 1024).to_le_bytes());
        assert_eq!(&bytes[22..54], &t.salt);
        assert_eq!(&bytes[54..58], &3u32.to_le_bytes());
        // The first tag: main scope, login id, site id, tag.
        assert_eq!(bytes[58], 0);
        assert_eq!(&bytes[59..63], &[0; 4]);
        assert_eq!(&bytes[63..79], &[1u8; 16]);
        assert_eq!(&bytes[79..95], &[0xb0; 16]);
        assert_eq!(&bytes[95..97], &[0xab, 0xcd]);
        // The second: container 3.
        assert_eq!(bytes[97], 1);
        assert_eq!(&bytes[98..102], &3u32.to_le_bytes());
        assert_eq!(bytes.len(), 58 + 3 * 39);
    }

    #[test]
    fn the_file_never_holds_a_password_a_user_name_or_a_site() {
        let mut t = tags();
        let tag = t.tag("Bank-pass-1").unwrap();
        let site = t.site_id("bank.test").unwrap();
        t.put(Entry {
            scope: Scope::Main,
            login: LoginId([1; 16]),
            site,
            tag,
        });
        let bytes = t.encode().unwrap();
        for text in ["Bank-pass", "bank.test", "bank"] {
            assert!(
                !bytes.windows(text.len()).any(|w| w == text.as_bytes()),
                "{text}"
            );
        }
        // Header and one entry of fixed size: nothing else, whatever the site's length.
        assert_eq!(bytes.len(), HEADER_LEN + ENTRY_LEN);
    }

    #[test]
    fn hostile_or_corrupt_files_are_refused_whole() {
        let good = sample().encode().unwrap();
        let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();
        cases.push(("empty", Vec::new()));
        cases.push(("truncated header", good[..20].to_vec()));
        cases.push(("truncated entry", good[..good.len() - 1].to_vec()));
        let mut extra = good.clone();
        extra.push(0);
        cases.push(("trailing byte", extra));
        let mut magic = good.clone();
        magic[0] = b'X';
        cases.push(("magic", magic));
        let mut version = good.clone();
        version[8] = 2;
        cases.push(("version", version));
        // Cheaper parameters (a downgrade) and huge ones (a slow derivation).
        let mut cheap = good.clone();
        cheap[10..14].copy_from_slice(&8u32.to_le_bytes());
        cases.push(("cheap parameters", cheap));
        let mut huge = good.clone();
        huge[14..18].copy_from_slice(&u32::MAX.to_le_bytes());
        cases.push(("huge parameters", huge));
        let mut count = good.clone();
        count[54..58].copy_from_slice(&u32::MAX.to_le_bytes());
        cases.push(("huge count", count));
        let mut more = good.clone();
        more[54..58].copy_from_slice(&4u32.to_le_bytes());
        cases.push(("count past the end", more));
        let mut fewer = good.clone();
        fewer[54..58].copy_from_slice(&2u32.to_le_bytes());
        cases.push(("count short of the end", fewer));
        let mut scope = good.clone();
        scope[58] = 2;
        cases.push(("unknown scope", scope));
        let mut main_id = good.clone();
        main_id[59] = 1;
        cases.push(("main scope with an id", main_id));
        let mut twice = sample();
        twice.entries.push(twice.entries[0].clone());
        cases.push(("the same login twice", twice.encode().unwrap()));
        cases.push(("oversized", vec![0u8; MAX_FILE_LEN + 1]));
        for (what, bytes) in cases {
            assert!(Tags::decode(&bytes).is_err(), "{what} was accepted");
        }
    }

    #[test]
    fn decoding_survives_arbitrary_bytes() {
        let good = sample().encode().unwrap();
        // Every single-byte change either is refused or decodes to a valid file; none
        // panics.
        for i in 0..good.len() {
            for flip in [0x01u8, 0x80, 0xff] {
                let mut bytes = good.clone();
                bytes[i] ^= flip;
                if let Ok(t) = Tags::decode(&bytes) {
                    assert_eq!(t.encode().unwrap(), bytes);
                }
            }
        }
        for len in 0..good.len() {
            let _ = Tags::decode(&good[..len]);
        }
    }

    #[test]
    fn too_many_tags_are_not_written() {
        let mut t = tags();
        t.entries = (0..=MAX_TAGS)
            .map(|i| Entry {
                scope: Scope::Main,
                login: LoginId([0; 16]),
                site: [0; 16],
                tag: [(i % 256) as u8, 0],
            })
            .collect();
        assert!(t.encode().is_err());
    }
}
