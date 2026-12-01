//! What the user reviews after logins saved while locked were merged at an unlock: the
//! ones that were added, the ones that clash with a saved login, the ones rejected
//! because the inbox key had been replaced, and the ones that could not be opened.
//!
//! Design constraints:
//! - Merging never replaces or removes anything saved (`merge`): a queued login whose
//!   site and user name are saved with another password is a conflict for the user to
//!   decide, since a queued item may have been written by someone else (see `queue`).
//! - The list lives sealed under the keyring (`<keyring>.review`, context
//!   [`CONTEXT`]), so the queue is empty whenever the keyring is unlocked and a key
//!   rotation re-seals the list with the stores.
//! - Strict, bounded parsing as for the store.
//!
//! ```text
//! magic        8   "NLREVIEW"
//! version      2   1
//! count        4   0..=MAX_REVIEW
//! entry × count
//!   id        16   the queued item's id, unique
//!   kind       1   1 added, 2 conflict, 3 rejected, 4 unreadable
//!   scope      1 + 4   as in a queued item
//!   saved_at   8   i64
//!   login     16   added: the login's id in its store; otherwise zero
//!   origin     2 + n   canonical origin; empty only for "unreadable"
//!   username   2 + n
//!   password   2 + n   conflict and rejected: the queued password; otherwise empty
//!   reason     2 + n   rejected and unreadable: why, at most MAX_REASON_LEN bytes
//! padding      4 + n   zero bytes, so the whole is a multiple of BUCKET
//! ```

use std::fmt;

use vault::Zeroizing;

use super::origin::Origin;
use super::queue::{ItemId, Pending, put_scope, read_scope};
use super::record::{
    BUCKET, Login, LoginId, Logins, MAX_LOGINS, MAX_ORIGIN_LEN, MAX_PASSWORD_LEN, MAX_USERNAME_LEN,
    Reader, check_login, put_text,
};
use super::store::Scope;

const MAGIC: &[u8; 8] = b"NLREVIEW";
const VERSION: u16 = 1;

/// The sealing context of the review list.
pub const CONTEXT: &[u8] = b"locked saves review v1";
/// Most entries kept: a full queue twice over.
pub const MAX_REVIEW: usize = 2 * super::queue::MAX_QUEUE;
/// Longest reason, in bytes.
pub const MAX_REASON_LEN: usize = 300;

/// What happened to a login saved while locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Added to its store as a new login.
    Added,
    /// Its site and user name are saved with another password; nothing was changed.
    Conflict,
    /// Opened, but not merged: the inbox key had been replaced (`reason` says so).
    Rejected,
    /// Could not be opened; its file is kept as `<id>.unreadable` until discarded.
    Unreadable,
}

impl Kind {
    fn code(self) -> u8 {
        match self {
            Kind::Added => 1,
            Kind::Conflict => 2,
            Kind::Rejected => 3,
            Kind::Unreadable => 4,
        }
    }

    fn of(code: u8) -> Option<Kind> {
        match code {
            1 => Some(Kind::Added),
            2 => Some(Kind::Conflict),
            3 => Some(Kind::Rejected),
            4 => Some(Kind::Unreadable),
            _ => None,
        }
    }
}

/// One login to review.
pub struct Entry {
    pub id: ItemId,
    pub kind: Kind,
    pub scope: Scope,
    pub saved_at: i64,
    /// [`Kind::Added`]: the login in its store.
    pub login: Option<LoginId>,
    /// `None` only for [`Kind::Unreadable`].
    pub origin: Option<Origin>,
    pub username: String,
    /// The queued password, for [`Kind::Conflict`] and [`Kind::Rejected`].
    pub password: Zeroizing<String>,
    pub reason: String,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl Entry {
    /// An entry for `pending` of `kind` (anything but [`Kind::Unreadable`]).
    pub fn of(
        id: ItemId,
        kind: Kind,
        pending: Pending,
        login: Option<LoginId>,
        reason: &str,
    ) -> Entry {
        let keeps_password = matches!(kind, Kind::Conflict | Kind::Rejected);
        Entry {
            id,
            kind,
            scope: pending.scope,
            saved_at: pending.saved_at,
            login,
            origin: Some(pending.origin),
            username: pending.username,
            password: if keeps_password {
                pending.password
            } else {
                Zeroizing::new(String::new())
            },
            reason: bounded_reason(reason),
        }
    }

    /// An entry for an item that could not be opened.
    pub fn unreadable(id: ItemId, reason: &str) -> Entry {
        Entry {
            id,
            kind: Kind::Unreadable,
            scope: Scope::Main,
            saved_at: 0,
            login: None,
            origin: None,
            username: String::new(),
            password: Zeroizing::new(String::new()),
            reason: bounded_reason(reason),
        }
    }
}

/// `reason` cut to [`MAX_REASON_LEN`] bytes at a character boundary.
fn bounded_reason(reason: &str) -> String {
    let mut end = reason.len().min(MAX_REASON_LEN);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    reason[..end].to_string()
}

/// The review list of one keyring.
#[derive(Debug, Default)]
pub struct Review {
    pub entries: Vec<Entry>,
}

impl Review {
    fn check(&self) -> Result<(), String> {
        if self.entries.len() > MAX_REVIEW {
            return Err(format!("more than {MAX_REVIEW} logins to review"));
        }
        let mut ids = std::collections::BTreeSet::new();
        for e in &self.entries {
            if !ids.insert(e.id) {
                return Err(format!("review entry {} appears twice", e.id));
            }
            let readable = e.kind != Kind::Unreadable;
            if e.origin.is_some() != readable {
                return Err("a review entry's origin does not match its kind".into());
            }
            if e.login.is_some() != (e.kind == Kind::Added) {
                return Err("a review entry's login does not match its kind".into());
            }
            let keeps_password = matches!(e.kind, Kind::Conflict | Kind::Rejected);
            if keeps_password {
                check_login(&e.username, &e.password, "")?;
            } else if !e.password.is_empty() {
                return Err("a review entry keeps a password it should not".into());
            }
            if e.username.len() > MAX_USERNAME_LEN || e.reason.len() > MAX_REASON_LEN {
                return Err("a review entry's text is too long".into());
            }
        }
        Ok(())
    }

    /// The plaintext to seal, padded to a multiple of [`BUCKET`].
    ///
    /// # Errors
    /// An entry outside the format's bounds, or duplicate ids.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, String> {
        self.check()?;
        let mut out = Zeroizing::new(Vec::with_capacity(BUCKET));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for e in &self.entries {
            out.extend_from_slice(&e.id.0);
            out.push(e.kind.code());
            put_scope(&mut out, e.scope);
            out.extend_from_slice(&e.saved_at.to_le_bytes());
            out.extend_from_slice(&e.login.map_or([0; 16], |id| id.0));
            put_text(
                &mut out,
                &e.origin.as_ref().map(Origin::to_string).unwrap_or_default(),
            );
            put_text(&mut out, &e.username);
            put_text(&mut out, &e.password);
            put_text(&mut out, &e.reason);
        }
        let unpadded = out.len() + 4;
        let padding = unpadded.div_ceil(BUCKET) * BUCKET - unpadded;
        out.extend_from_slice(&(padding as u32).to_le_bytes());
        let padded = out.len() + padding;
        out.resize(padded, 0);
        Ok(out)
    }

    /// Parses a plaintext strictly.
    ///
    /// # Errors
    /// Anything outside the format, named by field; never the contents.
    pub fn decode(bytes: &[u8]) -> Result<Review, String> {
        if !bytes.len().is_multiple_of(BUCKET) {
            return Err(format!("the review list is not padded to {BUCKET} bytes"));
        }
        let mut r = Reader {
            rest: bytes,
            what: "the review list",
        };
        if r.take(8, "magic")? != MAGIC {
            return Err("the review list does not start with its magic".into());
        }
        let version = r.u16("version")?;
        if version != VERSION {
            return Err(format!(
                "the review list has format version {version}, which this build does not read"
            ));
        }
        let count = r.u32("count")? as usize;
        if count > MAX_REVIEW {
            return Err(format!("{count} entries, more than {MAX_REVIEW}"));
        }
        let mut review = Review::default();
        for _ in 0..count {
            let mut id = [0u8; 16];
            id.copy_from_slice(r.take(16, "id")?);
            let kind = Kind::of(r.take(1, "kind")?[0])
                .ok_or_else(|| "an entry has an unknown kind".to_string())?;
            let scope = read_scope(&mut r)?;
            let saved_at = r.i64("time")?;
            let mut login = [0u8; 16];
            login.copy_from_slice(r.take(16, "login")?);
            let origin = r.text(MAX_ORIGIN_LEN, "origin")?;
            let origin = if origin.is_empty() {
                None
            } else {
                Some(
                    Origin::parse_canonical(&origin)
                        .map_err(|_| "an entry's origin is not canonical".to_string())?,
                )
            };
            let username = r.text(MAX_USERNAME_LEN, "user name")?;
            let password = Zeroizing::new(r.text(MAX_PASSWORD_LEN, "password")?);
            let reason = r.text(MAX_REASON_LEN, "reason")?;
            review.entries.push(Entry {
                id: ItemId(id),
                kind,
                scope,
                saved_at,
                login: (kind == Kind::Added).then_some(LoginId(login)),
                origin,
                username,
                password,
                reason,
            });
            if kind != Kind::Added && login != [0; 16] {
                return Err("an entry names a login it should not".into());
            }
        }
        let padding = r.u32("padding length")? as usize;
        if r.take(padding, "padding")?.iter().any(|&b| b != 0) {
            return Err("the padding is not zero".into());
        }
        if !r.rest.is_empty() {
            return Err(format!("{} bytes after the padding", r.rest.len()));
        }
        review.check()?;
        Ok(review)
    }
}

/// What merging a queued login into its store did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merged {
    /// Added as a new login with this id.
    Added(LoginId),
    /// Exactly this login is saved already; nothing to review.
    Duplicate,
    /// The site and user name are saved with another password; nothing changed.
    Conflict,
    /// The store holds the most logins it can; nothing changed.
    Full,
}

/// Merges `pending` into `logins` without replacing anything: a new (origin, user
/// name) is added with id `id` (unused in `logins`), and the site leaves the never-save
/// list, as a save from the save card does.
pub fn merge(logins: &mut Logins, pending: &Pending, id: LoginId) -> Merged {
    if let Some(saved) = logins
        .logins
        .iter()
        .find(|l| l.origin == pending.origin && l.username == pending.username)
    {
        return if saved.password.as_str() == pending.password.as_str() {
            Merged::Duplicate
        } else {
            Merged::Conflict
        };
    }
    if logins.logins.len() >= MAX_LOGINS {
        return Merged::Full;
    }
    logins.never.retain(|o| *o != pending.origin);
    logins.logins.push(Login {
        id,
        origin: pending.origin.clone(),
        username: pending.username.clone(),
        password: Zeroizing::new(pending.password.as_str().to_string()),
        note: Zeroizing::new(String::new()),
        created: pending.saved_at,
        used: 0,
    });
    Merged::Added(id)
}

/// Keeps a conflicting or rejected entry's login in `logins`, as the user decided:
/// the saved login of that site and user name gets the entry's password, or a new
/// login with id `id` is added. Returns the login's id.
///
/// # Errors
/// The store is full.
pub fn keep(
    logins: &mut Logins,
    origin: &Origin,
    username: &str,
    password: &str,
    saved_at: i64,
    id: LoginId,
) -> Result<LoginId, String> {
    if let Some(saved) = logins
        .logins
        .iter_mut()
        .find(|l| l.origin == *origin && l.username == username)
    {
        saved.password = Zeroizing::new(password.to_string());
        return Ok(saved.id);
    }
    if logins.logins.len() >= MAX_LOGINS {
        return Err(format!("the store holds {MAX_LOGINS} logins already"));
    }
    logins.never.retain(|o| o != origin);
    logins.logins.push(Login {
        id,
        origin: origin.clone(),
        username: username.to_string(),
        password: Zeroizing::new(password.to_string()),
        note: Zeroizing::new(String::new()),
        created: saved_at,
        used: 0,
    });
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(text: &str) -> Origin {
        Origin::parse_canonical(text).unwrap()
    }

    fn pending(site: &str, user: &str, password: &str) -> Pending {
        Pending {
            scope: Scope::Main,
            saved_at: 100,
            origin: origin(site),
            username: user.into(),
            password: Zeroizing::new(password.into()),
        }
    }

    fn saved(id: u8, site: &str, user: &str, password: &str) -> Login {
        Login {
            id: LoginId([id; 16]),
            origin: origin(site),
            username: user.into(),
            password: Zeroizing::new(password.into()),
            note: Zeroizing::new(String::new()),
            created: 1,
            used: 2,
        }
    }

    #[test]
    fn a_new_login_is_added_and_leaves_the_never_list() {
        let mut logins = Logins {
            logins: vec![saved(1, "https://a.test", "ann", "one")],
            never: vec![origin("https://b.test")],
        };
        let outcome = merge(
            &mut logins,
            &pending("https://b.test", "bob", "two"),
            LoginId([9; 16]),
        );
        assert_eq!(outcome, Merged::Added(LoginId([9; 16])));
        assert_eq!(logins.logins.len(), 2);
        assert_eq!(logins.logins[1].created, 100);
        assert_eq!(logins.logins[1].used, 0);
        assert!(logins.never.is_empty());
    }

    #[test]
    fn merging_never_replaces_a_saved_password() {
        let mut logins = Logins {
            logins: vec![saved(1, "https://a.test", "ann", "one")],
            never: Vec::new(),
        };
        assert_eq!(
            merge(
                &mut logins,
                &pending("https://a.test", "ann", "changed"),
                LoginId([9; 16])
            ),
            Merged::Conflict
        );
        assert_eq!(logins.logins[0].password.as_str(), "one");
        assert_eq!(logins.logins.len(), 1);
        // The same login again changes nothing either.
        assert_eq!(
            merge(
                &mut logins,
                &pending("https://a.test", "ann", "one"),
                LoginId([9; 16])
            ),
            Merged::Duplicate
        );
        // Another user name or another origin is a new login.
        assert!(matches!(
            merge(
                &mut logins,
                &pending("https://a.test", "Ann", "one"),
                LoginId([8; 16])
            ),
            Merged::Added(_)
        ));
        assert!(matches!(
            merge(
                &mut logins,
                &pending("https://a.test:8443", "ann", "one"),
                LoginId([7; 16])
            ),
            Merged::Added(_)
        ));
    }

    #[test]
    fn a_duplicated_queue_item_merges_once_and_a_clash_within_the_queue_is_a_conflict() {
        let mut logins = Logins::default();
        let item = pending("https://a.test", "ann", "one");
        assert!(matches!(
            merge(&mut logins, &item, LoginId([1; 16])),
            Merged::Added(_)
        ));
        assert_eq!(
            merge(&mut logins, &item, LoginId([2; 16])),
            Merged::Duplicate
        );
        assert_eq!(
            merge(
                &mut logins,
                &pending("https://a.test", "ann", "two"),
                LoginId([3; 16])
            ),
            Merged::Conflict
        );
        assert_eq!(logins.logins.len(), 1);
    }

    #[test]
    fn a_full_store_takes_nothing_more() {
        let mut logins = Logins {
            logins: (0..MAX_LOGINS)
                .map(|i| Login {
                    id: LoginId((i as u128).to_le_bytes()),
                    ..saved(0, "https://a.test", &format!("u{i}"), "p")
                })
                .collect(),
            never: Vec::new(),
        };
        assert_eq!(
            merge(
                &mut logins,
                &pending("https://b.test", "new", "p"),
                LoginId([0xee; 16])
            ),
            Merged::Full
        );
        assert!(
            keep(
                &mut logins,
                &origin("https://b.test"),
                "new",
                "p",
                1,
                LoginId([0xee; 16])
            )
            .is_err()
        );
        // Replacing a saved password still works when full.
        assert!(
            keep(
                &mut logins,
                &origin("https://a.test"),
                "u1",
                "q",
                1,
                LoginId([0xee; 16])
            )
            .is_ok()
        );
    }

    #[test]
    fn keeping_a_conflict_replaces_the_saved_password_only_then() {
        let mut logins = Logins {
            logins: vec![saved(1, "https://a.test", "ann", "one")],
            never: Vec::new(),
        };
        let id = keep(
            &mut logins,
            &origin("https://a.test"),
            "ann",
            "two",
            5,
            LoginId([9; 16]),
        )
        .unwrap();
        assert_eq!(id, LoginId([1; 16]));
        assert_eq!(logins.logins[0].password.as_str(), "two");
        // Kept under an edited user name: a new login.
        let id = keep(
            &mut logins,
            &origin("https://a.test"),
            "ann2",
            "two",
            5,
            LoginId([9; 16]),
        )
        .unwrap();
        assert_eq!(id, LoginId([9; 16]));
        assert_eq!(logins.logins.len(), 2);
    }

    fn sample() -> Review {
        Review {
            entries: vec![
                Entry::of(
                    ItemId([1; 16]),
                    Kind::Added,
                    pending("https://a.test", "ann", "one"),
                    Some(LoginId([5; 16])),
                    "",
                ),
                Entry::of(
                    ItemId([2; 16]),
                    Kind::Conflict,
                    pending("https://a.test", "ann", "two"),
                    None,
                    "",
                ),
                Entry::of(
                    ItemId([3; 16]),
                    Kind::Rejected,
                    pending("https://c.test", "cy", "three"),
                    None,
                    "the key had been replaced",
                ),
                Entry::unreadable(ItemId([4; 16]), "it does not open"),
            ],
        }
    }

    #[test]
    fn the_review_list_round_trips_and_drops_added_passwords() {
        let review = sample();
        // An added login's password lives in the store, not here.
        assert!(review.entries[0].password.is_empty());
        let plain = review.encode().unwrap();
        assert_eq!(plain.len() % BUCKET, 0);
        assert_eq!(&plain[..10], b"NLREVIEW\x01\x00");
        let back = Review::decode(&plain).unwrap();
        assert_eq!(back.entries.len(), 4);
        assert_eq!(back.entries[0].login, Some(LoginId([5; 16])));
        assert_eq!(back.entries[1].password.as_str(), "two");
        assert_eq!(back.entries[2].reason, "the key had been replaced");
        assert!(back.entries[3].origin.is_none());
        assert_eq!(back.entries[3].kind, Kind::Unreadable);
    }

    #[test]
    fn hostile_review_lists_are_refused() {
        let good = sample().encode().unwrap().to_vec();
        assert!(Review::decode(&good[..good.len() - 1]).is_err());
        let mut long = good.clone();
        long.extend([0; BUCKET]);
        assert!(Review::decode(&long).is_err());
        let mut version = good.clone();
        version[8] = 2;
        assert!(Review::decode(&version).is_err());
        let mut magic = good.clone();
        magic[0] = b'X';
        assert!(Review::decode(&magic).is_err());
        let mut count = good.clone();
        count[10..14].copy_from_slice(&(MAX_REVIEW as u32 + 1).to_le_bytes());
        assert!(Review::decode(&count).is_err());
        // An unknown kind.
        let mut kind = good.clone();
        kind[14 + 16] = 9;
        assert!(Review::decode(&kind).is_err());
        // Non-zero padding.
        let mut padding = good.clone();
        *padding.last_mut().unwrap() = 1;
        assert!(Review::decode(&padding).is_err());
        // Duplicate entries are refused when encoding and decoding.
        let mut twice = sample();
        twice.entries[1].id = twice.entries[0].id;
        assert!(twice.encode().is_err());
        // A conflict that names a login.
        let mut named = sample().encode().unwrap().to_vec();
        let second = 14 + entry_len(&sample().entries[0]);
        named[second + 16 + 1 + 5 + 8] = 1;
        assert!(Review::decode(&named).is_err());
    }

    fn entry_len(e: &Entry) -> usize {
        16 + 1
            + 5
            + 8
            + 16
            + 2
            + e.origin.as_ref().map_or(0, |o| o.to_string().len())
            + 2
            + e.username.len()
            + 2
            + e.password.len()
            + 2
            + e.reason.len()
    }

    #[test]
    fn reasons_are_cut_at_a_character_boundary() {
        let long = "é".repeat(MAX_REASON_LEN);
        let entry = Entry::unreadable(ItemId([1; 16]), &long);
        assert!(entry.reason.len() <= MAX_REASON_LEN);
        assert!(entry.reason.chars().all(|c| c == 'é'));
    }
}
