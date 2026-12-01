//! Logins saved while their keyring is locked: sealed to the keyring's inbox key
//! (`vault::InboxKey`, RFC 9180 HPKE) and kept in a queue until the next unlock, when
//! they are merged into the store (`review`).
//!
//! Design constraints:
//! - Nothing in a queued item is readable without the keyring: the origin, the user
//!   name, the scope (which container) and the time are all inside the ciphertext, the
//!   file name is random, and every item has the same size ([`ITEM_FILE_LEN`]), so the
//!   files show only how many logins wait and, through their times, when they were
//!   saved. Hiding the origin costs the browser nothing it could use while locked: it
//!   cannot tell whether a login is new before the unlock anyway.
//! - The inbox public key is kept beside the keyring in the clear (`<keyring>.inbox`),
//!   since sealing happens while locked. It cannot be authenticated without the
//!   keyring; it is compared with the key derived from the master secret at every
//!   unlock, and a difference rejects the queue (see `keys`).
//! - Anyone who can write the profile can seal items of their own choosing to the
//!   public key: an item is only as trustworthy as the profile directory. Items are
//!   therefore merged without ever replacing a saved password (`review`), and every
//!   merged item is listed for the user.
//! - Parsing is strict and bounded, as for the store: exact sizes, versions, canonical
//!   origins, zero padding.
//!
//! ```text
//! inbox key file (<keyring>.inbox), 58 bytes
//!   magic        8   "NLINBOX\0"
//!   version      2   1
//!   keyring     16   the keyring's id
//!   public      32   X25519 public key
//!
//! queued item (<keyring>.queue/<32 hex digits>.item), ITEM_FILE_LEN bytes
//!   magic        8   "NLQUEUE\0"
//!   version      2   1
//!   sealed      48 + ITEM_PLAIN_LEN   HPKE enc (32), ciphertext, tag (16)
//!   AAD (HPKE)   = magic | version | the item's id (from its file name)
//!
//! item plaintext, ITEM_PLAIN_LEN bytes
//!   scope        1 + 4   0 = default tabs (then 0), 1 = container (then its id)
//!   saved_at     8   i64, seconds since the Unix epoch
//!   origin       2 + n   canonical origin, 1..=MAX_ORIGIN_LEN
//!   username     2 + n   as in the store
//!   password     2 + n   as in the store
//!   padding          zero bytes up to ITEM_PLAIN_LEN
//! ```
//!
//! All integers are little-endian.

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use vault::{
    INBOX_KEY_LEN, INBOX_OVERHEAD, InboxKey, KeyringId, Random, UnlockedKeyring, Zeroizing,
};

use super::origin::Origin;
use super::record::{
    MAX_ORIGIN_LEN, MAX_PASSWORD_LEN, MAX_USERNAME_LEN, Reader, check_login, put_text,
};
use super::store::{Scope, write_private};

const KEY_MAGIC: &[u8; 8] = b"NLINBOX\0";
const ITEM_MAGIC: &[u8; 8] = b"NLQUEUE\0";
const VERSION: u16 = 1;

/// Length of the inbox key file.
pub const KEY_FILE_LEN: usize = 8 + 2 + 16 + INBOX_KEY_LEN;
/// Length of every item's plaintext: the largest login (origin, user name and password at
/// their maximum lengths) fits, so the size never depends on the login.
pub const ITEM_PLAIN_LEN: usize = 6144;
// Every field at the format's maximum length fits, so the size never depends on a login.
const _: () = assert!(
    5 + 8 + 2 + MAX_ORIGIN_LEN + 2 + MAX_USERNAME_LEN + 2 + MAX_PASSWORD_LEN <= ITEM_PLAIN_LEN
);
/// Length of every queued item file.
pub const ITEM_FILE_LEN: usize = 8 + 2 + INBOX_OVERHEAD + ITEM_PLAIN_LEN;
/// Most items a queue holds: what a hostile directory can make an unlock open, and how
/// many logins can wait. More are refused while locked, with a message.
pub const MAX_QUEUE: usize = 200;

/// An item's id: random, its file name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId(pub [u8; 16]);

impl fmt::Display for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ItemId({self})")
    }
}

impl ItemId {
    /// Parses the 32 lowercase hex digits `Display` writes, and nothing else.
    pub fn from_hex(text: &str) -> Option<ItemId> {
        super::record::LoginId::from_hex(text).map(|id| ItemId(id.0))
    }

    /// A new random id.
    ///
    /// # Errors
    /// The random generator fails.
    pub fn random(random: &mut dyn Random) -> Result<ItemId, String> {
        let mut bytes = [0u8; 16];
        random.fill(&mut bytes).map_err(|e| e.0)?;
        Ok(ItemId(bytes))
    }
}

/// A login saved while locked.
pub struct Pending {
    pub scope: Scope,
    pub saved_at: i64,
    pub origin: Origin,
    pub username: String,
    pub password: Zeroizing<String>,
}

impl fmt::Debug for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pending")
            .field("scope", &self.scope)
            .field("saved_at", &self.saved_at)
            .finish_non_exhaustive()
    }
}

pub(super) fn put_scope(out: &mut Vec<u8>, scope: Scope) {
    match scope {
        Scope::Main => {
            out.push(0);
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        Scope::Container(id) => {
            out.push(1);
            out.extend_from_slice(&id.to_le_bytes());
        }
    }
}

pub(super) fn read_scope(r: &mut Reader<'_>) -> Result<Scope, String> {
    let kind = r.take(1, "scope")?[0];
    let id = r.u32("container id")?;
    match (kind, id) {
        (0, 0) => Ok(Scope::Main),
        (1, id) => Ok(Scope::Container(id)),
        _ => Err("the scope is neither default tabs nor a container".into()),
    }
}

/// The inbox key file for `key`.
pub fn encode_key(key: &InboxKey) -> Vec<u8> {
    let mut out = Vec::with_capacity(KEY_FILE_LEN);
    out.extend_from_slice(KEY_MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(key.keyring().as_bytes());
    out.extend_from_slice(key.as_bytes());
    out
}

/// Parses an inbox key file, which must name `keyring`.
///
/// # Errors
/// Wrong size, magic, version or keyring.
pub fn decode_key(bytes: &[u8], keyring: KeyringId) -> Result<InboxKey, String> {
    if bytes.len() != KEY_FILE_LEN {
        return Err(format!(
            "the key for saving while locked has {} bytes, not {KEY_FILE_LEN}",
            bytes.len()
        ));
    }
    let mut r = Reader {
        rest: bytes,
        what: "the key for saving while locked",
    };
    if r.take(8, "magic")? != KEY_MAGIC {
        return Err("the key for saving while locked does not start with its magic".into());
    }
    let version = r.u16("version")?;
    if version != VERSION {
        return Err(format!(
            "the key for saving while locked has format version {version}, which this build does not read"
        ));
    }
    if r.take(16, "keyring")? != keyring.as_bytes() {
        return Err("the key for saving while locked belongs to another keyring".into());
    }
    let mut public = [0u8; INBOX_KEY_LEN];
    public.copy_from_slice(r.take(INBOX_KEY_LEN, "public key")?);
    Ok(InboxKey::from_bytes(keyring, public))
}

/// An item's plaintext, padded to [`ITEM_PLAIN_LEN`].
///
/// # Errors
/// The login is outside the store's bounds.
pub fn encode_pending(pending: &Pending) -> Result<Zeroizing<Vec<u8>>, String> {
    check_login(&pending.username, &pending.password, "")?;
    let origin = pending.origin.to_string();
    if origin.len() > MAX_ORIGIN_LEN {
        return Err(format!("the origin is longer than {MAX_ORIGIN_LEN} bytes"));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(ITEM_PLAIN_LEN));
    put_scope(&mut out, pending.scope);
    out.extend_from_slice(&pending.saved_at.to_le_bytes());
    put_text(&mut out, &origin);
    put_text(&mut out, &pending.username);
    put_text(&mut out, &pending.password);
    // At most 5 + 8 + 2 + 300 + 2 + 1024 + 2 + 4096 = 5439 bytes.
    out.resize(ITEM_PLAIN_LEN, 0);
    Ok(out)
}

/// Parses an item's plaintext strictly.
///
/// # Errors
/// Anything outside the format, named by field; never the contents.
pub fn decode_pending(bytes: &[u8]) -> Result<Pending, String> {
    if bytes.len() != ITEM_PLAIN_LEN {
        return Err(format!(
            "a login saved while locked has {} bytes, not {ITEM_PLAIN_LEN}",
            bytes.len()
        ));
    }
    let mut r = Reader {
        rest: bytes,
        what: "a login saved while locked",
    };
    let scope = read_scope(&mut r)?;
    let saved_at = r.i64("time")?;
    let origin = r.text(MAX_ORIGIN_LEN, "origin")?;
    let origin = Origin::parse_canonical(&origin)
        .map_err(|_| "its origin is not a canonical secure origin".to_string())?;
    let username = r.text(MAX_USERNAME_LEN, "user name")?;
    let password = Zeroizing::new(r.text(MAX_PASSWORD_LEN, "password")?);
    check_login(&username, &password, "")?;
    if r.rest.iter().any(|&b| b != 0) {
        return Err("its padding is not zero".into());
    }
    Ok(Pending {
        scope,
        saved_at,
        origin,
        username,
        password,
    })
}

fn item_header() -> [u8; 10] {
    let mut header = [0u8; 10];
    header[..8].copy_from_slice(ITEM_MAGIC);
    header[8..].copy_from_slice(&VERSION.to_le_bytes());
    header
}

/// The AAD of item `id`: its header and its id, so an item cannot be renamed.
fn item_context(id: ItemId) -> Vec<u8> {
    let mut context = item_header().to_vec();
    context.extend_from_slice(&id.0);
    context
}

/// The file of item `id`, sealed to `key`.
///
/// # Errors
/// The login is outside the format's bounds, or sealing fails.
pub fn seal_item(
    key: &InboxKey,
    random: &mut dyn Random,
    id: ItemId,
    pending: &Pending,
) -> Result<Vec<u8>, String> {
    let plain = encode_pending(pending)?;
    let sealed = key
        .seal(random, &item_context(id), &plain)
        .map_err(|e| format!("cannot seal the login: {e}"))?;
    let mut out = Vec::with_capacity(ITEM_FILE_LEN);
    out.extend_from_slice(&item_header());
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Opens item `id` under `keyring`.
///
/// # Errors
/// Why it cannot be read: wrong size or header, sealed to another key or renamed (the
/// two cannot be told apart), or a plaintext outside the format.
pub fn open_item(keyring: &UnlockedKeyring, id: ItemId, bytes: &[u8]) -> Result<Pending, String> {
    if bytes.len() != ITEM_FILE_LEN {
        return Err(format!("it has {} bytes, not {ITEM_FILE_LEN}", bytes.len()));
    }
    if bytes[..8] != *ITEM_MAGIC {
        return Err("it does not start with its magic".into());
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    if version != VERSION {
        return Err(format!(
            "it has format version {version}, which this build does not read"
        ));
    }
    let plain = keyring
        .open_inbox(&item_context(id), &bytes[10..])
        .map_err(|_| {
            "it does not open with this keyring's key: it was sealed to another key, renamed or modified"
                .to_string()
        })?;
    decode_pending(&plain)
}

/// The inbox key file of `keyring` in `dir`.
pub fn key_path(dir: &Path, keyring: KeyringId) -> PathBuf {
    dir.join(format!("{keyring}.inbox"))
}

/// Where a rotation stages the next inbox key file.
pub fn next_key_path(dir: &Path, keyring: KeyringId) -> PathBuf {
    dir.join(format!("{keyring}.inbox.next"))
}

/// The queue directory of `keyring` in `dir`.
pub fn queue_dir(dir: &Path, keyring: KeyringId) -> PathBuf {
    dir.join(format!("{keyring}.queue"))
}

/// The file of item `id` in `queue`.
pub fn item_path(queue: &Path, id: ItemId) -> PathBuf {
    queue.join(format!("{id}.item"))
}

/// Where an item that could not be opened is kept, out of the queue, until the user
/// discards it.
pub fn unreadable_path(queue: &Path, id: ItemId) -> PathBuf {
    queue.join(format!("{id}.unreadable"))
}

/// Reads a file of at most `limit` bytes; `None` when it does not exist.
///
/// # Errors
/// It cannot be read, is not a regular file private to the user, or is larger.
pub fn read_small(file: &Path, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let handle = match fs::File::open(file) {
        Ok(handle) => handle,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = handle.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a regular file", file.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} has mode {mode:o}, accessible to other users",
                    file.display()
                ),
            ));
        }
    }
    #[cfg(windows)]
    vault::acl::check_file(&handle, file)?;
    let mut bytes = Vec::new();
    handle.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is larger than {limit} bytes", file.display()),
        ));
    }
    Ok(Some(bytes))
}

/// The files in a queue directory, sorted: items to open, items kept as unreadable, and
/// the names of anything else (reported, never touched).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub items: Vec<ItemId>,
    pub unreadable: Vec<ItemId>,
    pub other: Vec<String>,
}

/// Sorts the names of a queue directory's entries; a pure function of the names.
pub fn classify(names: impl IntoIterator<Item = String>) -> Listing {
    let mut listing = Listing::default();
    for name in names {
        let parsed = name
            .strip_suffix(".item")
            .and_then(ItemId::from_hex)
            .map(|id| (id, true))
            .or_else(|| {
                name.strip_suffix(".unreadable")
                    .and_then(ItemId::from_hex)
                    .map(|id| (id, false))
            });
        match parsed {
            Some((id, true)) => listing.items.push(id),
            Some((id, false)) => listing.unreadable.push(id),
            None => listing.other.push(name),
        }
    }
    listing.items.sort();
    listing.unreadable.sort();
    listing.other.sort();
    listing
}

/// Lists queue `queue` (empty when it does not exist).
///
/// # Errors
/// The directory cannot be read.
pub fn list(queue: &Path) -> io::Result<Listing> {
    let entries = match fs::read_dir(queue) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Listing::default()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    Ok(classify(names))
}

/// Seals `pending` to `key` and adds it to `queue`.
///
/// # Errors
/// The queue is full, or the item cannot be sealed or written.
pub fn push(
    queue: &Path,
    key: &InboxKey,
    random: &mut dyn Random,
    pending: &Pending,
) -> Result<ItemId, String> {
    let listing = list(queue).map_err(|e| format!("cannot read {}: {e}", queue.display()))?;
    if listing.items.len() >= MAX_QUEUE {
        return Err(format!(
            "{MAX_QUEUE} logins are already waiting for an unlock; unlock saved passwords to save more"
        ));
    }
    let id = ItemId::random(random)?;
    let bytes = seal_item(key, random, id, pending)?;
    write_private(&item_path(queue, id), &bytes)
        .map_err(|e| format!("cannot write the login: {e}"))?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault::{MemoryStore, OsRandom, Password, Vault};

    fn vault() -> Vault<MemoryStore, OsRandom> {
        Vault::new(MemoryStore::default(), OsRandom)
    }

    fn new_keyring(vault: &mut Vault<MemoryStore, OsRandom>) -> UnlockedKeyring {
        // The production KDF cost; one keyring per test.
        vault
            .create(&mut Password::new(Zeroizing::new("queue test".into())))
            .unwrap()
    }

    fn pending() -> Pending {
        Pending {
            scope: Scope::Container(7),
            saved_at: 1_744_155_648,
            origin: Origin::parse_canonical("https://example.com").unwrap(),
            username: "alice@example.com".into(),
            password: Zeroizing::new("p\u{e4}ss!1".into()),
        }
    }

    /// The plaintext written byte by byte from the format description above.
    fn golden_plain() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend([1, 7, 0, 0, 0]); // container 7
        b.extend([0x00, 0xb4, 0xf5, 0x67, 0, 0, 0, 0]); // 1_744_155_648
        b.extend([19, 0]);
        b.extend(b"https://example.com");
        b.extend([17, 0]);
        b.extend(b"alice@example.com");
        b.extend([7, 0]);
        b.extend("p\u{e4}ss!1".as_bytes());
        b.resize(ITEM_PLAIN_LEN, 0);
        b
    }

    #[test]
    fn an_item_plaintext_matches_the_format_description() {
        assert_eq!(
            encode_pending(&pending()).unwrap().as_slice(),
            golden_plain()
        );
        let back = decode_pending(&golden_plain()).unwrap();
        assert_eq!(back.scope, Scope::Container(7));
        assert_eq!(back.saved_at, 1_744_155_648);
        assert_eq!(back.origin.to_string(), "https://example.com");
        assert_eq!(back.username, "alice@example.com");
        assert_eq!(back.password.as_str(), "p\u{e4}ss!1");
    }

    #[test]
    fn the_largest_login_fits_the_fixed_size() {
        // The longest origin a page can have: a 253-character host and a port.
        let host = format!("{}.{}", vec!["a".repeat(63); 3].join("."), "b".repeat(61));
        assert_eq!(host.len(), 253);
        let big = Pending {
            scope: Scope::Container(u32::MAX),
            saved_at: i64::MAX,
            origin: Origin::parse_canonical(&format!("https://{host}:65535")).unwrap(),
            username: "u".repeat(MAX_USERNAME_LEN),
            password: Zeroizing::new("p".repeat(MAX_PASSWORD_LEN)),
        };
        let plain = encode_pending(&big).unwrap();
        assert_eq!(plain.len(), ITEM_PLAIN_LEN);
        assert_eq!(
            decode_pending(&plain).unwrap().username.len(),
            MAX_USERNAME_LEN
        );
    }

    #[test]
    fn hostile_item_plaintexts_are_refused() {
        let good = golden_plain();
        // Truncated and oversized.
        assert!(decode_pending(&good[..ITEM_PLAIN_LEN - 1]).is_err());
        let mut long = good.clone();
        long.push(0);
        assert!(decode_pending(&long).is_err());
        // Non-zero padding.
        let mut dirty = good.clone();
        *dirty.last_mut().unwrap() = 1;
        assert!(decode_pending(&dirty).is_err());
        // Unknown scope kind, and default tabs with a container id.
        let mut scope = good.clone();
        scope[0] = 2;
        assert!(decode_pending(&scope).is_err());
        let mut main_with_id = good.clone();
        main_with_id[0] = 0;
        assert!(decode_pending(&main_with_id).is_err());
        // A length running past the end.
        let mut length = good.clone();
        length[13] = 0xff;
        length[14] = 0xff;
        assert!(decode_pending(&length).is_err());
        // A non-canonical or insecure origin.
        for origin in ["HTTPS://EXAMPLE.COM", "http://example.com/"] {
            let mut b = vec![0, 0, 0, 0, 0];
            b.extend([0; 8]);
            b.extend((origin.len() as u16).to_le_bytes());
            b.extend(origin.as_bytes());
            b.extend([1, 0, b'u', 1, 0, b'p']);
            b.resize(ITEM_PLAIN_LEN, 0);
            assert!(decode_pending(&b).is_err(), "{origin}");
        }
        // An empty password.
        let mut b = vec![0, 0, 0, 0, 0];
        b.extend([0; 8]);
        b.extend([19, 0]);
        b.extend(b"https://example.com");
        b.extend([1, 0, b'u', 0, 0]);
        b.resize(ITEM_PLAIN_LEN, 0);
        assert!(decode_pending(&b).is_err());
    }

    #[test]
    fn an_item_opens_only_under_its_keyring_and_id() {
        let mut vault = vault();
        let keyring = new_keyring(&mut vault);
        let other = new_keyring(&mut vault);
        let key = keyring.inbox_key();
        let id = ItemId([1; 16]);
        let file = seal_item(&key, &mut OsRandom, id, &pending()).unwrap();
        assert_eq!(file.len(), ITEM_FILE_LEN);
        assert_eq!(&file[..10], b"NLQUEUE\0\x01\x00");

        let opened = open_item(&keyring, id, &file).unwrap();
        assert_eq!(opened.username, "alice@example.com");
        // Renamed, another keyring, truncated, oversized, wrong version, modified.
        assert!(open_item(&keyring, ItemId([2; 16]), &file).is_err());
        assert!(open_item(&other, id, &file).is_err());
        assert!(open_item(&keyring, id, &file[..ITEM_FILE_LEN - 1]).is_err());
        let mut long = file.clone();
        long.push(0);
        assert!(open_item(&keyring, id, &long).is_err());
        let mut version = file.clone();
        version[8] = 2;
        assert!(open_item(&keyring, id, &version).is_err());
        let mut magic = file.clone();
        magic[0] = b'X';
        assert!(open_item(&keyring, id, &magic).is_err());
        let mut flipped = file.clone();
        flipped[ITEM_FILE_LEN / 2] ^= 1;
        assert!(open_item(&keyring, id, &flipped).is_err());
    }

    #[test]
    fn an_item_sealed_to_a_swapped_key_does_not_open() {
        let mut vault = vault();
        let keyring = new_keyring(&mut vault);
        let attacker = new_keyring(&mut vault);
        // The public key file names the right keyring but holds another key.
        let swapped = InboxKey::from_bytes(keyring.id(), *attacker.inbox_key().as_bytes());
        let file = seal_item(&swapped, &mut OsRandom, ItemId([3; 16]), &pending()).unwrap();
        assert!(open_item(&keyring, ItemId([3; 16]), &file).is_err());
    }

    #[test]
    fn the_key_file_round_trips_and_refuses_hostile_input() {
        let mut vault = vault();
        let keyring = new_keyring(&mut vault);
        let key = keyring.inbox_key();
        let bytes = encode_key(&key);
        assert_eq!(bytes.len(), KEY_FILE_LEN);
        assert_eq!(&bytes[..10], b"NLINBOX\0\x01\x00");
        assert_eq!(decode_key(&bytes, keyring.id()).unwrap(), key);

        assert!(decode_key(&bytes[..KEY_FILE_LEN - 1], keyring.id()).is_err());
        let mut long = bytes.clone();
        long.push(0);
        assert!(decode_key(&long, keyring.id()).is_err());
        let mut version = bytes.clone();
        version[8] = 9;
        assert!(decode_key(&version, keyring.id()).is_err());
        let mut magic = bytes.clone();
        magic[1] = b'X';
        assert!(decode_key(&magic, keyring.id()).is_err());
        let other = KeyringId::from_hex("00112233445566778899aabbccddeeff").unwrap();
        assert!(decode_key(&bytes, other).is_err());
    }

    #[test]
    fn queue_names_are_classified_strictly() {
        let id = "00112233445566778899aabbccddeeff";
        let listing = classify([
            format!("{id}.item"),
            format!("{id}.unreadable"),
            format!("{}.item", id.to_uppercase()),
            format!("{id}.item.tmp"),
            "notes.txt".to_string(),
            format!("{}.item", &id[..31]),
        ]);
        assert_eq!(listing.items, vec![ItemId::from_hex(id).unwrap()]);
        assert_eq!(listing.unreadable, vec![ItemId::from_hex(id).unwrap()]);
        assert_eq!(listing.other.len(), 4);
    }

    #[test]
    fn a_full_queue_refuses_more() {
        let dir = std::env::temp_dir().join(format!("nl-queue-test-{}", std::process::id()));
        let queue = queue_dir(&dir, KeyringId::from_hex(&"ab".repeat(16)).unwrap());
        let mut vault = vault();
        let keyring = new_keyring(&mut vault);
        let key = keyring.inbox_key();
        let first = push(&queue, &key, &mut OsRandom, &pending()).unwrap();
        let file = fs::read(item_path(&queue, first)).unwrap();
        assert_eq!(file.len(), ITEM_FILE_LEN);
        // No plaintext in the file or its name.
        let text = String::from_utf8_lossy(&file);
        assert!(!text.contains("example.com") && !text.contains("alice"));
        for i in 1..MAX_QUEUE {
            fs::write(queue.join(format!("{:032x}.item", i)), b"x").unwrap();
        }
        assert!(push(&queue, &key, &mut OsRandom, &pending()).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
