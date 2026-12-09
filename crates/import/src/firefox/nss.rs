//! Firefox's saved passwords: `logins.json`, whose user names and passwords are
//! encrypted with a key kept in the NSS key database `key4.db`, itself encrypted with
//! the user's primary password (empty when none is set).
//!
//! The formats are NSS's, read here directly instead of loading NSS: the browser's own
//! NSS (linked by libcef) is initialized on Chromium's database, and opening another
//! profile's database with it would mix the two. The steps are those of NSS's
//! `sftkdb_DecryptAttribute` and `nsspkcs5_CipherData`:
//! - `metaData` row `password`: `item1` is the global salt; `item2` is the string
//!   `password-check` encrypted with the primary password, which tells a wrong password
//!   from a right one.
//! - `nssPrivate`: `a11` is the encrypted key, `a102` its id.
//! - Both are PKCS #5 encrypted data: PBES2 (PBKDF2 with HMAC-SHA-256, AES-256-CBC;
//!   NSS stores only 14 bytes of the IV, which is completed with the DER header `04 0e`)
//!   in current profiles, or NSS's PBE with SHA-1 and Triple DES in old ones. The
//!   password fed to the key derivation is SHA-1(global salt || primary password).
//! - Each login field is base64 of DER: key id, cipher (Triple DES or AES-256, CBC)
//!   with its IV, and the ciphertext.

use super::der::{self, NULL, OCTET_STRING, OID, Reader};
use crate::decrypt::{self, Cipher};
use crate::{Error, Login, Read, db, web_url};
use base64::Engine;
use ring::{digest, hmac, pbkdf2};
use serde::Deserialize;
use std::num::NonZeroU32;
use std::path::Path;
use zeroize::Zeroizing;

const CHECK: &[u8] = b"password-check";
/// Most PBKDF2 iterations accepted; NSS uses 10 000 (1 without a primary password).
const MAX_ITERATIONS: u32 = 10_000_000;
/// Most logins read.
pub const MAX_LOGINS: usize = 100_000;
/// Largest `logins.json` read.
const MAX_LOGINS_BYTES: u64 = 64 * 1024 * 1024;

fn oid_pbes2() -> Vec<u8> {
    der::oid(&[1, 2, 840, 113_549, 1, 5, 13])
}
fn oid_pbkdf2() -> Vec<u8> {
    der::oid(&[1, 2, 840, 113_549, 1, 5, 12])
}
fn oid_hmac_sha256() -> Vec<u8> {
    der::oid(&[1, 2, 840, 113_549, 2, 9])
}
fn oid_hmac_sha1() -> Vec<u8> {
    der::oid(&[1, 2, 840, 113_549, 2, 7])
}
fn oid_aes256_cbc() -> Vec<u8> {
    der::oid(&[2, 16, 840, 1, 101, 3, 4, 1, 42])
}
fn oid_des3_cbc() -> Vec<u8> {
    der::oid(&[1, 2, 840, 113_549, 3, 7])
}
fn oid_pbe_sha1_3des() -> Vec<u8> {
    der::oid(&[1, 2, 840, 113_549, 1, 12, 5, 1, 3])
}

/// Why the key database did not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnlockError {
    /// The primary password is wrong (or one is set and none was given).
    WrongPassword,
    Other(Error),
}

/// A profile's key database, read but not yet unlocked.
pub struct KeyDb {
    global_salt: Vec<u8>,
    check: Vec<u8>,
    keys: Vec<(Vec<u8>, Vec<u8>)>,
}

/// The unlocked keys of a profile, by id. Zeroed when dropped.
pub struct Keys(Vec<(Vec<u8>, Zeroizing<Vec<u8>>)>);

impl KeyDb {
    /// Reads `key4.db` of `profile`.
    pub fn read(profile: &Path) -> Result<KeyDb, Error> {
        let path = profile.join("key4.db");
        if !path.exists() {
            return Err(Error(
                "the profile has no key database (key4.db); profiles from Firefox 57 and \
                 earlier are not supported"
                    .into(),
            ));
        }
        let database = db::open(&path, "the key database")?;
        Self::from_db(database.conn())
    }

    pub fn from_db(conn: &rusqlite::Connection) -> Result<KeyDb, Error> {
        let failed = |e: rusqlite::Error| Error(format!("cannot read the key database: {e}"));
        let (global_salt, check): (Vec<u8>, Vec<u8>) = conn
            .query_row(
                "SELECT item1, item2 FROM metaData WHERE id = 'password'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(failed)?;
        let mut stmt = conn
            .prepare("SELECT a11, a102 FROM nssPrivate")
            .map_err(failed)?;
        let keys = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Option<Vec<u8>>>(1)?.unwrap_or_default(),
                    r.get::<_, Option<Vec<u8>>>(0)?.unwrap_or_default(),
                ))
            })
            .map_err(failed)?
            .filter_map(Result::ok)
            .filter(|(_, sealed)| !sealed.is_empty())
            .take(64)
            .collect();
        Ok(KeyDb {
            global_salt,
            check,
            keys,
        })
    }

    /// Whether the profile has a primary password (the empty one does not unlock it).
    pub fn has_primary_password(&self) -> bool {
        matches!(self.unlock(""), Err(UnlockError::WrongPassword))
    }

    /// The keys, unlocked with the primary password `password` (`""` for none).
    pub fn unlock(&self, password: &str) -> Result<Keys, UnlockError> {
        let mut seed = Zeroizing::new(self.global_salt.clone());
        seed.extend_from_slice(password.as_bytes());
        let password_key = Zeroizing::new(
            digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, &seed)
                .as_ref()
                .to_vec(),
        );
        let check = pbe_decrypt(
            &self.check,
            &password_key,
            &self.global_salt,
            password.as_bytes(),
        )
        .map_err(UnlockError::Other)?;
        if check.as_deref().map(|c| &c[..]) != Some(CHECK) {
            return Err(UnlockError::WrongPassword);
        }
        let mut keys = Vec::new();
        for (id, sealed) in &self.keys {
            match pbe_decrypt(
                sealed,
                &password_key,
                &self.global_salt,
                password.as_bytes(),
            ) {
                Ok(Some(key)) => keys.push((id.clone(), key)),
                _ => {
                    return Err(UnlockError::Other(Error(
                        "a key of the key database does not decrypt".into(),
                    )));
                }
            }
        }
        if keys.is_empty() {
            return Err(UnlockError::Other(Error(
                "the key database holds no key".into(),
            )));
        }
        Ok(Keys(keys))
    }
}

/// Decrypts PKCS #5 encrypted data; `Ok(None)` when it does not decrypt (wrong
/// password), `Err` when its format is unknown.
fn pbe_decrypt(
    data: &[u8],
    password_key: &[u8],
    global_salt: &[u8],
    password: &[u8],
) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
    let bad = || Error("the key database has a format the importer does not know".into());
    let mut outer = Reader::new(data).sequence().ok_or_else(bad)?;
    let mut algorithm = outer.sequence().ok_or_else(bad)?;
    let ciphertext = outer.expect(OCTET_STRING).ok_or_else(bad)?;
    let kind = algorithm.expect(OID).ok_or_else(bad)?;
    let mut params = algorithm.sequence().ok_or_else(bad)?;
    if kind == oid_pbes2() {
        let mut kdf = params.sequence().ok_or_else(bad)?;
        if kdf.expect(OID).ok_or_else(bad)? != oid_pbkdf2() {
            return Err(bad());
        }
        let mut kdf_params = kdf.sequence().ok_or_else(bad)?;
        let salt = kdf_params.expect(OCTET_STRING).ok_or_else(bad)?;
        let iterations = kdf_params.small_uint().ok_or_else(bad)?;
        let mut key_len = 32usize;
        let mut prf = pbkdf2::PBKDF2_HMAC_SHA1;
        while !kdf_params.is_empty() {
            let (tag, contents) = kdf_params.any().ok_or_else(bad)?;
            if tag == der::INTEGER {
                key_len = der::uint(contents).ok_or_else(bad)? as usize;
            } else if tag == der::SEQUENCE {
                let mut alg = Reader::new(contents);
                let id = alg.expect(OID).ok_or_else(bad)?;
                if id == oid_hmac_sha256() {
                    prf = pbkdf2::PBKDF2_HMAC_SHA256;
                } else if id != oid_hmac_sha1() {
                    return Err(bad());
                }
                if !alg.is_empty() {
                    alg.expect(NULL).ok_or_else(bad)?;
                }
            }
        }
        let mut enc = params.sequence().ok_or_else(bad)?;
        if enc.expect(OID).ok_or_else(bad)? != oid_aes256_cbc() || key_len != 32 {
            return Err(bad());
        }
        let iv_part = enc.expect(OCTET_STRING).ok_or_else(bad)?;
        let iv: Vec<u8> = match iv_part.len() {
            14 => [&[OCTET_STRING, 14][..], iv_part].concat(),
            16 => iv_part.to_vec(),
            _ => return Err(bad()),
        };
        let iterations = NonZeroU32::new(iterations)
            .filter(|n| n.get() <= MAX_ITERATIONS)
            .ok_or_else(bad)?;
        let mut key = Zeroizing::new([0u8; 32]);
        pbkdf2::derive(prf, iterations, salt, password_key, &mut *key);
        Ok(decrypt::cbc(Cipher::Aes256, &*key, &iv, ciphertext))
    } else if kind == oid_pbe_sha1_3des() {
        let salt = params.expect(OCTET_STRING).ok_or_else(bad)?;
        // NSS's PBE with SHA-1 for Triple DES (`nsspkcs5_PFXPBE`'s legacy branch).
        let mut padded = Zeroizing::new(salt.to_vec());
        padded.resize(salt.len().max(20), 0);
        let mut seed = Zeroizing::new(global_salt.to_vec());
        seed.extend_from_slice(password);
        let hp = digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, &seed);
        let chp = digest::digest(
            &digest::SHA1_FOR_LEGACY_USE_ONLY,
            &[hp.as_ref(), salt].concat(),
        );
        let mac = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, chp.as_ref());
        let k1 = hmac::sign(&mac, &[&padded[..], salt].concat());
        let tk = hmac::sign(&mac, &padded);
        let k2 = hmac::sign(&mac, &[tk.as_ref(), salt].concat());
        let k = Zeroizing::new([k1.as_ref(), k2.as_ref()].concat());
        let (Some(key), Some(iv)) = (k.first_chunk::<24>(), k.last_chunk::<8>()) else {
            return Err(bad());
        };
        Ok(decrypt::cbc(Cipher::TripleDes, key, iv, ciphertext))
    } else {
        Err(bad())
    }
}

impl Keys {
    /// Decrypts one base64 login field.
    fn field(&self, text: &str) -> Option<Zeroizing<String>> {
        let data = Zeroizing::new(
            base64::engine::general_purpose::STANDARD
                .decode(text.trim())
                .ok()?,
        );
        let mut outer = Reader::new(&data).sequence()?;
        let id = outer.expect(OCTET_STRING)?;
        let mut algorithm = outer.sequence()?;
        let ciphertext = outer.expect(OCTET_STRING)?;
        let cipher = match algorithm.expect(OID)? {
            o if o == oid_des3_cbc() => Cipher::TripleDes,
            o if o == oid_aes256_cbc() => Cipher::Aes256,
            _ => return None,
        };
        let iv = algorithm.expect(OCTET_STRING)?;
        let key = self
            .0
            .iter()
            .find(|(key_id, _)| key_id.as_slice() == id)
            .or(match self.0.as_slice() {
                [only] => Some(only),
                _ => None,
            })?;
        let key = key.1.get(..cipher.key_len())?;
        let plain = decrypt::cbc(cipher, key, iv, ciphertext)?;
        std::str::from_utf8(&plain)
            .ok()
            .map(|s| Zeroizing::new(s.to_string()))
    }
}

#[derive(Deserialize)]
struct LoginsFile {
    logins: Vec<LoginEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginEntry {
    #[serde(default)]
    hostname: String,
    #[serde(default)]
    http_realm: Option<String>,
    #[serde(default)]
    encrypted_username: String,
    #[serde(default)]
    encrypted_password: String,
}

/// Reads `logins.json` of `profile` with the unlocked `keys`.
pub fn read_logins(profile: &Path, keys: &Keys) -> Result<Read<Login>, Error> {
    let path = profile.join("logins.json");
    if !path.exists() {
        return Ok(Read::default());
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOGINS_BYTES) {
        return Err(Error("logins.json is too large".into()));
    }
    let bytes = db::read_file(&path, "logins.json")?;
    parse_logins(&bytes, keys)
}

pub fn parse_logins(json: &[u8], keys: &Keys) -> Result<Read<Login>, Error> {
    let file: LoginsFile = serde_json::from_slice(json)
        .map_err(|e| Error(format!("logins.json is not in the expected format: {e}")))?;
    let mut read = Read::default();
    for entry in file.logins {
        if read.items.len() >= MAX_LOGINS {
            read.skip("there were too many logins");
            continue;
        }
        if entry.http_realm.is_some() {
            read.skip("logins for HTTP authentication or apps");
            continue;
        }
        if !web_url(&entry.hostname) {
            read.skip("logins that are not for a web page");
            continue;
        }
        let (Some(username), Some(password)) = (
            keys.field(&entry.encrypted_username),
            keys.field(&entry.encrypted_password),
        ) else {
            read.skip("passwords that did not decrypt");
            continue;
        };
        read.items.push(Login {
            url: entry.hostname,
            username,
            password,
        });
    }
    Ok(read)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::der::tests::{int, seq, tlv};
    use super::*;
    use crate::decrypt::tests::encrypt;

    pub(crate) const KEY_ID: [u8; 16] = [0xf8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];

    /// PBES2-encrypts `plain` as NSS does for `password`.
    pub(crate) fn pbes2(global_salt: &[u8], password: &str, plain: &[u8]) -> Vec<u8> {
        let salt = [5u8; 32];
        let iterations = if password.is_empty() { 1 } else { 10_000 };
        let iv14 = [3u8; 14];
        let password_key = digest::digest(
            &digest::SHA1_FOR_LEGACY_USE_ONLY,
            &[global_salt, password.as_bytes()].concat(),
        );
        let mut key = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(iterations).unwrap(),
            &salt,
            password_key.as_ref(),
            &mut key,
        );
        let iv = [&[4u8, 14][..], &iv14].concat();
        let ciphertext = encrypt(Cipher::Aes256, &key, &iv, plain);
        seq(&[
            seq(&[
                tlv(OID, &oid_pbes2()),
                seq(&[
                    seq(&[
                        tlv(OID, &oid_pbkdf2()),
                        seq(&[
                            tlv(OCTET_STRING, &salt),
                            int(iterations),
                            int(32),
                            seq(&[tlv(OID, &oid_hmac_sha256()), tlv(NULL, &[])]),
                        ]),
                    ]),
                    seq(&[tlv(OID, &oid_aes256_cbc()), tlv(OCTET_STRING, &iv14)]),
                ]),
            ]),
            tlv(OCTET_STRING, &ciphertext),
        ])
    }

    /// A login field encrypted with `key` (AES-256 when 32 bytes, Triple DES with 24).
    pub(crate) fn field(key: &[u8], plain: &str) -> String {
        let (cipher, oid) = if key.len() == 32 {
            (Cipher::Aes256, oid_aes256_cbc())
        } else {
            (Cipher::TripleDes, oid_des3_cbc())
        };
        let iv = vec![6u8; cipher.iv_len()];
        let data = seq(&[
            tlv(OCTET_STRING, &KEY_ID),
            seq(&[tlv(OID, &oid), tlv(OCTET_STRING, &iv)]),
            tlv(
                OCTET_STRING,
                &encrypt(cipher, &key[..cipher.key_len()], &iv, plain.as_bytes()),
            ),
        ]);
        base64::engine::general_purpose::STANDARD.encode(data)
    }

    /// A key database whose key is `key`, protected by `password`.
    pub(crate) fn key_db(password: &str, key: &[u8]) -> KeyDb {
        let global_salt = b"global-salt-0123456789".to_vec();
        KeyDb {
            check: pbes2(&global_salt, password, b"password-check"),
            keys: vec![(KEY_ID.to_vec(), pbes2(&global_salt, password, key))],
            global_salt,
        }
    }

    #[test]
    fn without_a_primary_password_the_keys_open() {
        let db = key_db("", &[9u8; 32]);
        assert!(!db.has_primary_password());
        let keys = db.unlock("").unwrap();
        assert_eq!(&**keys.field(&field(&[9u8; 32], "pw")).unwrap(), "pw");
    }

    #[test]
    fn a_primary_password_is_required_and_checked() {
        let db = key_db("correct horse", &[7u8; 24]);
        assert!(db.has_primary_password());
        assert!(matches!(
            db.unlock("wrong"),
            Err(UnlockError::WrongPassword)
        ));
        let keys = db.unlock("correct horse").unwrap();
        // A Triple DES login, as older Firefox versions wrote them.
        assert_eq!(
            &**keys.field(&field(&[7u8; 24], "ünïcode")).unwrap(),
            "ünïcode"
        );
    }

    #[test]
    fn the_legacy_triple_des_key_encryption_decrypts() {
        // The reverse of `pbe_decrypt`'s legacy branch, built from its definition.
        let global_salt = b"gs".to_vec();
        let salt = [1u8; 20];
        let seal = |password: &str, plain: &[u8]| {
            let hp = digest::digest(
                &digest::SHA1_FOR_LEGACY_USE_ONLY,
                &[&global_salt[..], password.as_bytes()].concat(),
            );
            let chp = digest::digest(
                &digest::SHA1_FOR_LEGACY_USE_ONLY,
                &[hp.as_ref(), &salt].concat(),
            );
            let mac = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, chp.as_ref());
            let k1 = hmac::sign(&mac, &[&salt[..], &salt].concat());
            let tk = hmac::sign(&mac, &salt);
            let k2 = hmac::sign(&mac, &[tk.as_ref(), &salt].concat());
            let k = [k1.as_ref(), k2.as_ref()].concat();
            let ct = encrypt(Cipher::TripleDes, &k[..24], &k[k.len() - 8..], plain);
            seq(&[
                seq(&[
                    tlv(OID, &oid_pbe_sha1_3des()),
                    seq(&[tlv(OCTET_STRING, &salt), int(1)]),
                ]),
                tlv(OCTET_STRING, &ct),
            ])
        };
        let db = KeyDb {
            check: seal("", b"password-check"),
            keys: vec![(KEY_ID.to_vec(), seal("", &[4u8; 24]))],
            global_salt: global_salt.clone(),
        };
        let keys = db.unlock("").unwrap();
        assert_eq!(&**keys.field(&field(&[4u8; 24], "old")).unwrap(), "old");
    }

    #[test]
    fn logins_json_is_read_and_unusable_entries_counted() {
        let key = [9u8; 32];
        let keys = key_db("", &key).unlock("").unwrap();
        let json = format!(
            r#"{{"nextId":5,"logins":[
                {{"hostname":"https://a.test","httpRealm":null,"formSubmitURL":"https://a.test",
                  "encryptedUsername":"{u}","encryptedPassword":"{p}"}},
                {{"hostname":"https://basic.test","httpRealm":"realm","encryptedUsername":"{u}","encryptedPassword":"{p}"}},
                {{"hostname":"chrome://FirefoxAccounts","encryptedUsername":"{u}","encryptedPassword":"{p}"}},
                {{"hostname":"https://bad.test","encryptedUsername":"!!!","encryptedPassword":"{p}"}}
            ],"potentiallyVulnerablePasswords":[]}}"#,
            u = field(&key, "ann"),
            p = field(&key, "s3cret"),
        );
        let read = parse_logins(json.as_bytes(), &keys).unwrap();
        assert_eq!(read.items.len(), 1);
        assert_eq!(read.items[0].url, "https://a.test");
        assert_eq!(read.items[0].username.as_str(), "ann");
        assert_eq!(read.items[0].password.as_str(), "s3cret");
        assert_eq!(read.skipped.values().sum::<usize>(), 3);
        assert!(parse_logins(b"{}", &keys).is_err());
    }

    #[test]
    fn hostile_key_data_is_refused_without_panicking() {
        let db = key_db("", &[9u8; 32]);
        for cut in 0..db.check.len() {
            let broken = KeyDb {
                check: db.check[..cut].to_vec(),
                keys: db.keys.clone(),
                global_salt: db.global_salt.clone(),
            };
            assert!(broken.unlock("").is_err(), "{cut}");
        }
        let keys = db.unlock("").unwrap();
        let good = base64::engine::general_purpose::STANDARD
            .decode(field(&[9u8; 32], "x"))
            .unwrap();
        for cut in 0..good.len() {
            let text = base64::engine::general_purpose::STANDARD.encode(&good[..cut]);
            assert!(keys.field(&text).is_none(), "{cut}");
        }
        // A key id that matches nothing, with more than one key.
        let two = Keys(vec![
            (vec![1], Zeroizing::new(vec![9u8; 32])),
            (vec![2], Zeroizing::new(vec![9u8; 32])),
        ]);
        assert!(two.field(&field(&[9u8; 32], "x")).is_none());
    }
}
