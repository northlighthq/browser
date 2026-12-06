//! What a device keeps sealed under its copy of the sync keyring: its identity and
//! signing key, and how to reach the storage (with the WebDAV password).
//!
//! The encoding is binary with length-prefixed fields, written into and read from
//! buffers that are zeroed when dropped, so the secrets never pass through a text
//! encoder's copies.

use std::fmt;

use zeroize::Zeroizing;

use crate::id::DeviceId;

const MAGIC: [u8; 8] = *b"NLSYNCS1";
/// Longest text field (path, address, user name, password, device name), in bytes.
pub const MAX_FIELD_BYTES: usize = 4096;

/// Where the synced files are kept.
#[derive(Clone, PartialEq, Eq)]
pub enum Connection {
    /// A directory on this computer, which another program may synchronise.
    Folder { path: String },
    /// A WebDAV collection (Nextcloud, ownCloud and others).
    WebDav {
        url: String,
        user: String,
        password: Zeroizing<String>,
    },
}

impl Connection {
    /// A description for the interface, without the password.
    pub fn describe(&self) -> String {
        match self {
            Connection::Folder { path } => path.clone(),
            Connection::WebDav { url, user, .. } => format!("{user} at {url}"),
        }
    }
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Connection::Folder { path } => write!(f, "Folder({path})"),
            Connection::WebDav { url, user, .. } => {
                write!(f, "WebDav({user} at {url}, password redacted)")
            }
        }
    }
}

/// A device's sealed secrets.
pub struct Secrets {
    pub device: DeviceId,
    /// The Ed25519 secret key that signs the device's files.
    pub seed: Zeroizing<[u8; 32]>,
    /// The device's name, as other devices list it.
    pub name: String,
    pub connection: Connection,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secrets")
            .field("device", &self.device)
            .field("name", &self.name)
            .field("connection", &self.connection)
            .finish_non_exhaustive()
    }
}

/// Why secrets could not be encoded or read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretsError(pub &'static str);

impl fmt::Display for SecretsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the sync secrets are not readable: {}", self.0)
    }
}

impl std::error::Error for SecretsError {}

fn put(out: &mut Zeroizing<Vec<u8>>, text: &str) -> Result<(), SecretsError> {
    if text.len() > MAX_FIELD_BYTES {
        return Err(SecretsError("a field is too long"));
    }
    // Checked above: at most 4096.
    out.extend_from_slice(&(text.len() as u16).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], SecretsError> {
        let end = self.at.checked_add(n).ok_or(SecretsError("truncated"))?;
        let out = self
            .bytes
            .get(self.at..end)
            .ok_or(SecretsError("truncated"))?;
        self.at = end;
        Ok(out)
    }

    fn text(&mut self) -> Result<Zeroizing<String>, SecretsError> {
        let len = self.take(2)?;
        let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
        if len > MAX_FIELD_BYTES {
            return Err(SecretsError("a field is too long"));
        }
        let bytes = self.take(len)?;
        let text = std::str::from_utf8(bytes).map_err(|_| SecretsError("a field is not UTF-8"))?;
        Ok(Zeroizing::new(text.to_string()))
    }
}

impl Secrets {
    /// The secrets as bytes, for the caller to seal.
    ///
    /// # Errors
    /// A field is longer than [`MAX_FIELD_BYTES`].
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, SecretsError> {
        let mut out = Zeroizing::new(Vec::with_capacity(512));
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(self.device.as_bytes());
        out.extend_from_slice(self.seed.as_ref());
        put(&mut out, &self.name)?;
        match &self.connection {
            Connection::Folder { path } => {
                out.push(1);
                put(&mut out, path)?;
            }
            Connection::WebDav {
                url,
                user,
                password,
            } => {
                out.push(2);
                put(&mut out, url)?;
                put(&mut out, user)?;
                put(&mut out, password)?;
            }
        }
        Ok(out)
    }

    /// Reads what [`Secrets::encode`] wrote.
    ///
    /// # Errors
    /// The bytes are not such secrets.
    pub fn decode(bytes: &[u8]) -> Result<Secrets, SecretsError> {
        let mut r = Reader { bytes, at: 0 };
        if r.take(8)? != MAGIC {
            return Err(SecretsError("bad magic"));
        }
        let mut device = [0u8; 16];
        device.copy_from_slice(r.take(16)?);
        let mut seed = Zeroizing::new([0u8; 32]);
        seed.copy_from_slice(r.take(32)?);
        let name = r.text()?.to_string();
        let connection = match r.take(1)? {
            [1] => Connection::Folder {
                path: r.text()?.to_string(),
            },
            [2] => Connection::WebDav {
                url: r.text()?.to_string(),
                user: r.text()?.to_string(),
                password: r.text()?,
            },
            _ => return Err(SecretsError("unknown storage kind")),
        };
        if r.at != bytes.len() {
            return Err(SecretsError("trailing bytes"));
        }
        Ok(Secrets {
            device: DeviceId::from_bytes(device),
            seed,
            name,
            connection,
        })
    }

    /// The device's Ed25519 key.
    pub fn signing_key(&self) -> package::key::SigningKey {
        package::key::SigningKey::from_seed(&self.seed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn webdav() -> Secrets {
        Secrets {
            device: DeviceId::from_bytes([1; 16]),
            seed: Zeroizing::new([2; 32]),
            name: "laptop".into(),
            connection: Connection::WebDav {
                url: "https://cloud.example/remote.php/dav/files/me/".into(),
                user: "me".into(),
                password: Zeroizing::new("app-pass-word".into()),
            },
        }
    }

    #[test]
    fn secrets_survive_a_round_trip() {
        let bytes = webdav().encode().unwrap();
        let back = Secrets::decode(&bytes).unwrap();
        assert_eq!(back.device, DeviceId::from_bytes([1; 16]));
        assert_eq!(*back.seed, [2; 32]);
        assert_eq!(back.name, "laptop");
        match back.connection {
            Connection::WebDav { password, .. } => assert_eq!(password.as_str(), "app-pass-word"),
            Connection::Folder { .. } => panic!("wrong kind"),
        }
        let folder = Secrets {
            connection: Connection::Folder {
                path: "/home/me/Sync".into(),
            },
            ..webdav()
        };
        let back = Secrets::decode(&folder.encode().unwrap()).unwrap();
        assert!(matches!(back.connection, Connection::Folder { path } if path == "/home/me/Sync"));
    }

    #[test]
    fn debug_output_never_shows_the_password_or_key() {
        let text = format!("{:?}", webdav());
        assert!(!text.contains("app-pass-word"));
        assert!(!text.contains("[2, 2"));
    }

    #[test]
    fn hostile_secrets_are_refused() {
        let good = webdav().encode().unwrap();
        for len in 0..good.len() {
            assert!(Secrets::decode(&good[..len]).is_err(), "len {len}");
        }
        let mut longer = good.to_vec();
        longer.push(0);
        assert!(Secrets::decode(&longer).is_err());
        let mut kind = good.to_vec();
        let at = 8 + 16 + 32 + 2 + "laptop".len();
        kind[at] = 9;
        assert!(Secrets::decode(&kind).is_err());
        let mut not_utf8 = good.to_vec();
        not_utf8[8 + 16 + 32 + 2] = 0xff;
        assert!(Secrets::decode(&not_utf8).is_err());
        let long = Secrets {
            name: "n".repeat(MAX_FIELD_BYTES + 1),
            ..webdav()
        };
        assert!(long.encode().is_err());
    }
}
