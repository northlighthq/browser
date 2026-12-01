//! The sealed state of a protected container at level "cookies": its cookies and its
//! tab session, kept on disk only as one blob sealed under the container's keyring
//! (see `docs/adr/0025-protected-container-encryption-levels.md`).
//!
//! Design constraints:
//! - Nothing about the container may be readable without its keyring: which sites it
//!   has cookies for, which tabs were open, how many. Everything is inside one sealed
//!   plaintext, padded to [`BUCKET`] bytes so the file size gives only a coarse idea of
//!   its contents.
//! - A blob opens only for the container and keyring it was sealed for: the vault binds
//!   it to the keyring, the sealing context ([`context`]) names the container.
//! - The plaintext is read only after the vault authenticated it, and still parsed
//!   strictly (bounded counts and lengths, zero padding, no trailing bytes), so a bug or
//!   a future version can never be half-read.
//! - Pure: CEF types are converted at the edge (`shell::sealed`), so the format and the
//!   rules for setting a cookie again are tested without CEF.
//!
//! ```text
//! magic         8   "NLCSTATE"
//! version       2   1
//! cookie count  4   0..=MAX_COOKIES
//! cookie × count
//!   name        2 + n   UTF-8, 1..=MAX_COOKIE_TEXT (name and value together)
//!   value       2 + n   UTF-8
//!   domain      2 + n   UTF-8, 1..=MAX_DOMAIN_LEN; a leading dot marks a domain cookie
//!   path        2 + n   UTF-8, starts with "/", ..=MAX_PATH_LEN
//!   flags       1   bit 0 secure, bit 1 HttpOnly, bit 2 has an expiry; others zero
//!   same_site   1   cef_cookie_same_site_t, 0..=3
//!   priority    1   cef_cookie_priority_t + 1, 0..=2 (low, medium, high)
//!   creation    8   i64, CEF base time (microseconds since 1601-01-01 UTC)
//!   last_access 8   i64, CEF base time
//!   expires     8   i64, CEF base time; 0 without an expiry
//! group count   2   0..=MAX_GROUPS
//! group × count
//!   name        2 + n   UTF-8, ..=MAX_TITLE_LEN
//!   color       1   index into `spaces::COLORS`
//! tab count     2   0..=MAX_TABS
//! tab × count
//!   url         2 + n   UTF-8, 1..=MAX_URL_LEN
//!   title       2 + n   UTF-8, ..=MAX_TITLE_LEN
//!   pinned      1   0 or 1
//!   group       2   index into the groups, 0xFFFF for none
//! active        2   index into the tabs, 0xFFFF for none
//! padding       4 + n   zero bytes, so the whole is a multiple of BUCKET
//! ```
//!
//! All integers are little-endian.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use vault::{Error, KeyringId, OsRandom, UnlockedKeyring, Vault, Zeroizing};

use crate::passwords::logins::store::{read_private, write_private};
use crate::workspace::session::ContainerId;
use crate::workspace::spaces::{COLORS, Color};

const MAGIC: &[u8; 8] = b"NLCSTATE";
const VERSION: u16 = 1;

/// The plaintext is padded to a multiple of this many bytes.
pub const BUCKET: usize = 4096;
/// Most cookies kept; Chromium keeps at most 3300 per profile (`CookieMonster`).
pub const MAX_COOKIES: usize = 10_000;
/// Longest cookie name and value together, in bytes; Chromium's limit is 4096.
pub const MAX_COOKIE_TEXT: usize = 4096;
/// Longest cookie domain, in bytes.
pub const MAX_DOMAIN_LEN: usize = 255;
/// Longest cookie path, in bytes; Chromium's limit is 1024.
pub const MAX_PATH_LEN: usize = 1024;
/// Most tabs and groups kept.
pub const MAX_TABS: usize = 1000;
pub const MAX_GROUPS: usize = 200;
/// Longest tab address, in bytes; longer ones are not kept (a `data:` page, say).
pub const MAX_URL_LEN: usize = 8192;
/// Longest tab title or group name, in bytes; longer ones are cut.
pub const MAX_TITLE_LEN: usize = 1024;
/// Largest plaintext accepted, in bytes.
pub const MAX_PLAINTEXT_LEN: usize = crate::passwords::logins::record::MAX_PLAINTEXT_LEN;

const NONE: u16 = u16::MAX;

/// A cookie as kept, with its value. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedCookie {
    pub name: String,
    pub value: Zeroizing<String>,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// `cef_cookie_same_site_t`: 0 unspecified, 1 None, 2 Lax, 3 Strict.
    pub same_site: u8,
    /// `cef_cookie_priority_t` + 1: 0 low, 1 medium, 2 high.
    pub priority: u8,
    /// CEF base times: microseconds since 1601-01-01 UTC.
    pub creation: i64,
    pub last_access: i64,
    /// `None` for a session cookie.
    pub expires: Option<i64>,
}

impl std::fmt::Debug for SavedCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SavedCookie([redacted])")
    }
}

/// A tab group as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedGroup {
    pub name: String,
    pub color: Color,
}

/// A tab as kept.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
    /// Index into [`State::groups`].
    pub group: Option<usize>,
}

impl std::fmt::Debug for SavedTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SavedTab([redacted])")
    }
}

/// Everything a container's state file holds. Printed as counts only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct State {
    pub cookies: Vec<SavedCookie>,
    pub groups: Vec<SavedGroup>,
    pub tabs: Vec<SavedTab>,
    /// Index into `tabs` of the tab that was active.
    pub active: Option<usize>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "State({} cookies, {} groups, {} tabs)",
            self.cookies.len(),
            self.groups.len(),
            self.tabs.len()
        )
    }
}

/// Cuts `text` to at most `max` bytes on a character boundary.
pub fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn color_index(color: Color) -> u8 {
    // `COLORS` lists every colour; a missing one would be a bug caught by the tests.
    COLORS.iter().position(|c| *c == color).unwrap_or(0) as u8
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    // Every text is checked against a bound below 65536 before it is stored.
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn check_cookie(c: &SavedCookie) -> Result<(), String> {
    if c.name.is_empty() && c.value.is_empty() {
        return Err("a cookie has neither name nor value".into());
    }
    if c.name.len() + c.value.len() > MAX_COOKIE_TEXT {
        return Err(format!(
            "a cookie's name and value are longer than {MAX_COOKIE_TEXT} bytes"
        ));
    }
    if c.domain.is_empty() || c.domain.len() > MAX_DOMAIN_LEN {
        return Err(format!(
            "a cookie's domain is empty or longer than {MAX_DOMAIN_LEN} bytes"
        ));
    }
    if !c.path.starts_with('/') || c.path.len() > MAX_PATH_LEN {
        return Err("a cookie's path does not start with / or is too long".into());
    }
    if c.same_site > 3 || c.priority > 2 {
        return Err("a cookie's SameSite or priority is out of range".into());
    }
    Ok(())
}

impl State {
    fn check(&self) -> Result<(), String> {
        if self.cookies.len() > MAX_COOKIES {
            return Err(format!("more than {MAX_COOKIES} cookies"));
        }
        if self.tabs.len() > MAX_TABS || self.groups.len() > MAX_GROUPS {
            return Err(format!("more than {MAX_TABS} tabs or {MAX_GROUPS} groups"));
        }
        for cookie in &self.cookies {
            check_cookie(cookie)?;
        }
        for group in &self.groups {
            if group.name.len() > MAX_TITLE_LEN {
                return Err("a group name is too long".into());
            }
        }
        for tab in &self.tabs {
            if tab.url.is_empty() || tab.url.len() > MAX_URL_LEN || tab.title.len() > MAX_TITLE_LEN
            {
                return Err("a tab's address is empty or too long, or its title too long".into());
            }
            if tab.group.is_some_and(|g| g >= self.groups.len()) {
                return Err("a tab names a group that is not kept".into());
            }
        }
        if self.active.is_some_and(|a| a >= self.tabs.len()) {
            return Err("the active tab is not kept".into());
        }
        Ok(())
    }

    /// The plaintext to seal, padded to a multiple of [`BUCKET`].
    ///
    /// # Errors
    /// A field or count outside the format's bounds.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, String> {
        self.check()?;
        let mut out = Zeroizing::new(Vec::with_capacity(BUCKET));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(self.cookies.len() as u32).to_le_bytes());
        for c in &self.cookies {
            put_text(&mut out, &c.name);
            put_text(&mut out, &c.value);
            put_text(&mut out, &c.domain);
            put_text(&mut out, &c.path);
            let flags = u8::from(c.secure)
                | u8::from(c.http_only) << 1
                | u8::from(c.expires.is_some()) << 2;
            out.extend_from_slice(&[flags, c.same_site, c.priority]);
            out.extend_from_slice(&c.creation.to_le_bytes());
            out.extend_from_slice(&c.last_access.to_le_bytes());
            out.extend_from_slice(&c.expires.unwrap_or(0).to_le_bytes());
        }
        out.extend_from_slice(&(self.groups.len() as u16).to_le_bytes());
        for g in &self.groups {
            put_text(&mut out, &g.name);
            out.push(color_index(g.color));
        }
        out.extend_from_slice(&(self.tabs.len() as u16).to_le_bytes());
        for t in &self.tabs {
            put_text(&mut out, &t.url);
            put_text(&mut out, &t.title);
            out.push(u8::from(t.pinned));
            let group = t.group.map_or(NONE, |g| g as u16);
            out.extend_from_slice(&group.to_le_bytes());
        }
        let active = self.active.map_or(NONE, |a| a as u16);
        out.extend_from_slice(&active.to_le_bytes());
        let unpadded = out.len() + 4;
        let padding = unpadded.div_ceil(BUCKET) * BUCKET - unpadded;
        out.extend_from_slice(&(padding as u32).to_le_bytes());
        let padded = out.len() + padding;
        out.resize(padded, 0);
        if out.len() > MAX_PLAINTEXT_LEN {
            return Err(format!(
                "the container's state would take {} bytes, more than {MAX_PLAINTEXT_LEN}",
                out.len()
            ));
        }
        Ok(out)
    }

    /// Parses a plaintext strictly (see the module documentation).
    ///
    /// # Errors
    /// Anything that does not follow the format, named by field; never the contents.
    pub fn decode(bytes: &[u8]) -> Result<State, String> {
        if bytes.len() > MAX_PLAINTEXT_LEN {
            return Err(format!(
                "the container's state takes {} bytes, more than {MAX_PLAINTEXT_LEN}",
                bytes.len()
            ));
        }
        if !bytes.len().is_multiple_of(BUCKET) {
            return Err(format!(
                "the container's state is not padded to {BUCKET} bytes"
            ));
        }
        let mut r = Reader { rest: bytes };
        if r.take(8, "magic")? != MAGIC {
            return Err("the container's state does not start with its magic".into());
        }
        let version = r.u16("version")?;
        if version != VERSION {
            return Err(format!(
                "the container's state has format version {version}, which this build does not read"
            ));
        }
        let mut state = State::default();
        let count = r.u32("cookie count")? as usize;
        if count > MAX_COOKIES {
            return Err(format!("{count} cookies, more than {MAX_COOKIES}"));
        }
        for _ in 0..count {
            let name = r.text(MAX_COOKIE_TEXT, "cookie name")?;
            let value = Zeroizing::new(r.text(MAX_COOKIE_TEXT, "cookie value")?);
            let domain = r.text(MAX_DOMAIN_LEN, "cookie domain")?;
            let path = r.text(MAX_PATH_LEN, "cookie path")?;
            let b = r.take(3, "cookie flags")?;
            let (flags, same_site, priority) = (b[0], b[1], b[2]);
            if flags & !0b111 != 0 {
                return Err("a cookie has unknown flags".into());
            }
            let creation = r.i64("cookie creation")?;
            let last_access = r.i64("cookie last access")?;
            let expires = r.i64("cookie expiry")?;
            let has_expiry = flags & 0b100 != 0;
            if !has_expiry && expires != 0 {
                return Err("a session cookie has an expiry".into());
            }
            let cookie = SavedCookie {
                name,
                value,
                domain,
                path,
                secure: flags & 1 != 0,
                http_only: flags & 2 != 0,
                same_site,
                priority,
                creation,
                last_access,
                expires: has_expiry.then_some(expires),
            };
            check_cookie(&cookie)?;
            state.cookies.push(cookie);
        }
        let count = r.u16("group count")? as usize;
        if count > MAX_GROUPS {
            return Err(format!("{count} groups, more than {MAX_GROUPS}"));
        }
        for _ in 0..count {
            let name = r.text(MAX_TITLE_LEN, "group name")?;
            let index = r.take(1, "group colour")?[0] as usize;
            let color = *COLORS
                .get(index)
                .ok_or("a group's colour is not a known colour")?;
            state.groups.push(SavedGroup { name, color });
        }
        let count = r.u16("tab count")? as usize;
        if count > MAX_TABS {
            return Err(format!("{count} tabs, more than {MAX_TABS}"));
        }
        for _ in 0..count {
            let url = r.text(MAX_URL_LEN, "tab address")?;
            let title = r.text(MAX_TITLE_LEN, "tab title")?;
            let pinned = match r.take(1, "pinned")?[0] {
                0 => false,
                1 => true,
                _ => return Err("a tab's pinned flag is neither 0 nor 1".into()),
            };
            let group = r.u16("tab group")?;
            state.tabs.push(SavedTab {
                url,
                title,
                pinned,
                group: (group != NONE).then_some(group as usize),
            });
        }
        let active = r.u16("active tab")?;
        state.active = (active != NONE).then_some(active as usize);
        let padding = r.u32("padding length")? as usize;
        let zeros = r.take(padding, "padding")?;
        if zeros.iter().any(|&b| b != 0) {
            return Err("the padding is not zero".into());
        }
        if !r.rest.is_empty() {
            return Err(format!("{} bytes after the padding", r.rest.len()));
        }
        state.check()?;
        Ok(state)
    }
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize, field: &str) -> Result<&'a [u8], String> {
        if self.rest.len() < len {
            return Err(format!("the container's state is truncated at {field}"));
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        Ok(head)
    }

    fn u16(&mut self, field: &str) -> Result<u16, String> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self, field: &str) -> Result<u32, String> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i64(&mut self, field: &str) -> Result<i64, String> {
        let b = self.take(8, field)?;
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(b);
        Ok(i64::from_le_bytes(bytes))
    }

    fn text(&mut self, max: usize, field: &str) -> Result<String, String> {
        let len = self.u16(field)? as usize;
        if len > max {
            return Err(format!("{field} is longer than {max} bytes"));
        }
        let bytes = self.take(len, field)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| format!("{field} is not UTF-8"))
    }
}

/// How a kept cookie is handed to CEF's `SetCookie` again.
#[derive(Debug, PartialEq, Eq)]
pub struct Restore {
    /// The URL CEF checks the cookie against: the scheme follows `secure`.
    pub url: String,
    /// The domain to set: empty for a host-only cookie, which a domain would turn into
    /// a domain cookie, and for `__Host-` cookies, which Chromium refuses with one.
    pub domain: String,
}

/// How `cookie` is set again (see [`Restore`]).
pub fn restore(cookie: &SavedCookie) -> Restore {
    let host_only = !cookie.domain.starts_with('.');
    let host = cookie.domain.trim_start_matches('.');
    let scheme = if cookie.secure { "https" } else { "http" };
    Restore {
        url: format!("{scheme}://{host}{}", cookie.path),
        domain: if host_only || cookie.name.starts_with("__Host-") {
            String::new()
        } else {
            cookie.domain.clone()
        },
    }
}

/// The sealing context of a container's state: binds the blob to the container (the
/// vault binds it to the keyring).
pub fn context(container: ContainerId) -> Vec<u8> {
    format!("container state v1|container-{container}").into_bytes()
}

/// Directory of the profile root holding sealed container states.
pub const SEALED_DIR: &str = "sealed";

/// The state file of `container`, sealed under `keyring`.
pub fn path(root: &Path, keyring: KeyringId, container: ContainerId) -> PathBuf {
    root.join(SEALED_DIR)
        .join(format!("{keyring}.container-{container}.state"))
}

fn next_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".next");
    PathBuf::from(name)
}

/// Why a state file could not be read or written.
#[derive(Debug)]
pub enum StateError {
    Io(io::Error),
    /// The file does not open under this keyring and container: modified, copied from
    /// another container or keyring, or the keyring was replaced.
    Vault(Error),
    Format(String),
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateError::Io(e) => write!(f, "cannot read or write the container's saved state: {e}"),
            StateError::Vault(e) => write!(f, "the container's saved state cannot be opened: {e}"),
            StateError::Format(e) => write!(f, "the container's saved state is damaged: {e}"),
        }
    }
}

/// Opens the state in `file`; `None` when there is none. If a rotation of the keyring
/// was interrupted, the file that opens under the keyring now is kept and the other
/// removed.
///
/// # Errors
/// See [`StateError`]. A file that fails to open is never replaced or removed.
pub fn load(
    file: &Path,
    keyring: &UnlockedKeyring,
    container: ContainerId,
) -> Result<Option<State>, StateError> {
    load_rotated(file, read_private, StateError::Io, |bytes: &[u8]| {
        let plain = keyring
            .open(&context(container), bytes)
            .map_err(StateError::Vault)?;
        State::decode(&plain).map_err(StateError::Format)
    })
}

/// Reads a sealed file of a container with `read` and opens it with `open`; `None`
/// when there is none. If a rotation of the keyring was interrupted (a `.next` file
/// beside it), the file that opens under the keyring now is kept and the other
/// removed.
///
/// # Errors
/// What `read` and `open` fail with; I/O errors are turned into `E` with `io_error`.
/// A file that fails to open is never replaced or removed.
pub(crate) fn load_rotated<T, E>(
    file: &Path,
    read: impl Fn(&Path) -> io::Result<Vec<u8>>,
    io_error: impl Fn(io::Error) -> E,
    open: impl Fn(&[u8]) -> Result<T, E>,
) -> Result<Option<T>, E> {
    let read = |file: &Path| match read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(e)),
    };
    let next = next_path(file);
    match (read(file)?, read(&next)?) {
        (None, None) => Ok(None),
        (Some(bytes), None) => open(&bytes).map(Some),
        (current, Some(next_bytes)) => {
            // An interrupted rotation: before its commit the current file opens and the
            // next one is stale; after it, only the next one opens.
            if let Some(bytes) = &current
                && let Ok(state) = open(bytes)
            {
                fs::remove_file(&next).map_err(&io_error)?;
                return Ok(Some(state));
            }
            let state = open(&next_bytes)?;
            fs::rename(&next, file).map_err(&io_error)?;
            Ok(Some(state))
        }
    }
}

/// Seals an encoded state under `keyring` for `container` and writes it to `file`.
///
/// # Errors
/// See [`StateError`].
pub fn save(
    file: &Path,
    vault: &mut Vault<vault::DirStore, OsRandom>,
    keyring: &UnlockedKeyring,
    container: ContainerId,
    plain: &[u8],
) -> Result<(), StateError> {
    let sealed = vault
        .seal(keyring, &context(container), plain)
        .map_err(StateError::Vault)?;
    write_private(file, &sealed).map_err(StateError::Io)
}

/// Every state file of `keyring` in `root` as (container, file, sealed bytes), for a
/// rekey. The re-sealed files are staged and finished beside the old ones like the
/// saved-logins files (`logins::store::stage`, the same `.next` name [`load`] reads).
///
/// # Errors
/// The directory or a file cannot be read.
pub fn sealed_states(
    root: &Path,
    keyring: KeyringId,
) -> io::Result<Vec<(ContainerId, PathBuf, Vec<u8>)>> {
    sealed_files(root, keyring, ".state", read_private)
}

/// Every file of `keyring` in `root`'s sealed directory named
/// `<keyring>.container-<id><suffix>`, as (container, file, bytes read with `read`).
///
/// # Errors
/// The directory or a file cannot be read.
pub(crate) fn sealed_files(
    root: &Path,
    keyring: KeyringId,
    suffix: &str,
    read: impl Fn(&Path) -> io::Result<Vec<u8>>,
) -> io::Result<Vec<(ContainerId, PathBuf, Vec<u8>)>> {
    let dir = root.join(SEALED_DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let prefix = format!("{keyring}.container-");
    let mut out = Vec::new();
    for entry in entries {
        let name = entry?.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_prefix(&prefix))
            .and_then(|n| n.strip_suffix(suffix))
            .and_then(|digits| {
                digits
                    .parse::<ContainerId>()
                    .ok()
                    .filter(|id| *id != 0 && id.to_string() == digits)
            })
        else {
            continue;
        };
        let file = dir.join(format!("{prefix}{id}{suffix}"));
        let bytes = read(&file)?;
        out.push((id, file, bytes));
    }
    out.sort_by_key(|(id, _, _)| *id);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, domain: &str) -> SavedCookie {
        SavedCookie {
            name: name.into(),
            value: Zeroizing::new("v".into()),
            domain: domain.into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: 2,
            priority: 1,
            creation: 1,
            last_access: 2,
            expires: Some(3),
        }
    }

    fn sample() -> State {
        State {
            cookies: vec![cookie("sid", "bank.test"), {
                let mut c = cookie("pref", ".bank.test");
                c.expires = None;
                c.secure = false;
                c
            }],
            groups: vec![SavedGroup {
                name: "Taxes".into(),
                color: Color::Green,
            }],
            tabs: vec![
                SavedTab {
                    url: "https://bank.test/a".into(),
                    title: "A".into(),
                    pinned: true,
                    group: None,
                },
                SavedTab {
                    url: "https://bank.test/b".into(),
                    title: "B".into(),
                    pinned: false,
                    group: Some(0),
                },
            ],
            active: Some(1),
        }
    }

    #[test]
    fn a_state_round_trips_padded_to_a_bucket() {
        let plain = sample().encode().unwrap();
        assert_eq!(plain.len(), BUCKET);
        assert_eq!(State::decode(&plain).unwrap(), sample());
        let empty = State::default().encode().unwrap();
        assert_eq!(
            empty.len(),
            BUCKET,
            "an empty state is as large as a small one"
        );
        assert_eq!(State::decode(&empty).unwrap(), State::default());
    }

    #[test]
    fn the_encoding_matches_the_documented_layout() {
        // Written by hand from the module documentation.
        let state = State {
            cookies: vec![SavedCookie {
                name: "a".into(),
                value: Zeroizing::new("b".into()),
                domain: "x".into(),
                path: "/".into(),
                secure: true,
                http_only: false,
                same_site: 3,
                priority: 2,
                creation: 1,
                last_access: 2,
                expires: Some(3),
            }],
            groups: vec![],
            tabs: vec![SavedTab {
                url: "u".into(),
                title: "".into(),
                pinned: true,
                group: None,
            }],
            active: Some(0),
        };
        let mut expected: Vec<u8> = b"NLCSTATE".to_vec();
        expected.extend([1, 0]); // version
        expected.extend([1, 0, 0, 0]); // one cookie
        expected.extend([1, 0, b'a', 1, 0, b'b', 1, 0, b'x', 1, 0, b'/']);
        expected.extend([0b101, 3, 2]); // secure, has an expiry; Strict; high
        expected.extend([1, 0, 0, 0, 0, 0, 0, 0]);
        expected.extend([2, 0, 0, 0, 0, 0, 0, 0]);
        expected.extend([3, 0, 0, 0, 0, 0, 0, 0]);
        expected.extend([0, 0]); // no groups
        expected.extend([1, 0]); // one tab
        expected.extend([1, 0, b'u', 0, 0, 1, 0xff, 0xff]);
        expected.extend([0, 0]); // active: the first tab
        let padding = BUCKET - expected.len() - 4;
        expected.extend((padding as u32).to_le_bytes());
        expected.resize(BUCKET, 0);
        assert_eq!(&*state.encode().unwrap(), &expected);
    }

    #[test]
    fn every_truncation_and_trailing_byte_is_refused() {
        let plain = sample().encode().unwrap();
        // Anything but a whole bucket is refused before parsing; a bucket cut inside
        // the content is caught by the reader.
        for len in [0, 1, 100, BUCKET - 1] {
            assert!(State::decode(&plain[..len]).is_err(), "{len}");
        }
        let mut longer = plain.to_vec();
        longer.extend(vec![0; BUCKET]);
        assert!(
            State::decode(&longer).is_err(),
            "a bucket after the padding"
        );
    }

    #[test]
    fn hostile_fields_are_refused() {
        let plain = sample().encode().unwrap();
        let refused = |at: usize, value: u8| {
            let mut bytes = plain.to_vec();
            bytes[at] = value;
            State::decode(&bytes).is_err()
        };
        assert!(refused(0, b'X'), "magic");
        assert!(refused(8, 2), "unknown version");
        assert!(refused(10, 0xff), "too many cookies");
        // The first cookie's flags: name "sid" (2+3), value "v" (2+1), domain
        // "bank.test" (2+9), path "/" (2+1) after the 14-byte header.
        let flags = 14 + 5 + 3 + 11 + 3;
        assert!(refused(flags, 0b1000), "unknown flag");
        assert!(refused(flags + 1, 4), "SameSite out of range");
        assert!(refused(flags + 2, 3), "priority out of range");
        assert!(refused(BUCKET - 1, 1), "padding not zero");
        // A session cookie with an expiry: one cookie "a"="b" on "x", path "/", so its
        // flags are at 14 + 4 × 3 and its expiry 3 + 16 bytes later.
        let mut c = cookie("a", "x");
        c.value = Zeroizing::new("b".into());
        c.expires = None;
        let mut bytes = State {
            cookies: vec![c],
            ..State::default()
        }
        .encode()
        .unwrap()
        .to_vec();
        assert_eq!(bytes[26], 0b011, "secure, HttpOnly, no expiry");
        assert!(State::decode(&bytes).is_ok());
        bytes[26 + 3 + 16] = 9;
        assert!(
            State::decode(&bytes).is_err(),
            "an expiry on a session cookie"
        );
    }

    #[test]
    fn states_outside_the_bounds_are_not_encoded() {
        let mut s = sample();
        s.active = Some(2);
        assert!(s.encode().is_err(), "active tab not kept");
        let mut s = sample();
        s.tabs[0].group = Some(1);
        assert!(s.encode().is_err(), "group not kept");
        let mut s = sample();
        s.cookies[0].path = "nope".into();
        assert!(s.encode().is_err(), "path");
        let mut s = sample();
        s.cookies[0].value = Zeroizing::new("x".repeat(MAX_COOKIE_TEXT));
        assert!(s.encode().is_err(), "name and value too long together");
        let mut s = sample();
        s.cookies[0].domain.clear();
        assert!(s.encode().is_err(), "no domain");
        let mut s = sample();
        s.tabs[0].url.clear();
        assert!(s.encode().is_err(), "no address");
    }

    #[test]
    fn nothing_is_printed() {
        let text = format!("{:?}", sample());
        assert!(
            !text.contains("bank.test") && !text.contains("sid"),
            "{text}"
        );
    }

    #[test]
    fn cookies_are_set_again_as_host_only_or_domain_cookies() {
        let host_only = restore(&cookie("sid", "bank.test"));
        assert_eq!(host_only.url, "https://bank.test/");
        assert_eq!(host_only.domain, "", "a domain would widen it");
        let domain = restore(&cookie("sid", ".bank.test"));
        assert_eq!(domain.url, "https://bank.test/");
        assert_eq!(domain.domain, ".bank.test");
        let mut plain = cookie("p", "localhost");
        plain.secure = false;
        plain.path = "/app".into();
        assert_eq!(restore(&plain).url, "http://localhost/app");
        // Chromium refuses a __Host- cookie that names a domain.
        assert_eq!(restore(&cookie("__Host-id", ".bank.test")).domain, "");
    }

    #[test]
    fn the_context_names_the_container() {
        assert_eq!(context(7), b"container state v1|container-7");
        assert_ne!(context(7), context(70));
        let root = Path::new("/p");
        let keyring = KeyringId::from_hex("0123456789abcdef0123456789abcdef").unwrap();
        assert_eq!(
            path(root, keyring, 7),
            root.join("sealed/0123456789abcdef0123456789abcdef.container-7.state")
        );
    }

    #[test]
    fn titles_are_cut_on_a_character_boundary() {
        assert_eq!(cut("héllo", 2), "h");
        assert_eq!(cut("abc", 10), "abc");
    }
}
