//! An AppImage of the browser: where its file system image starts, which entries it
//! may hold, and unpacking the install tree from it into a staging directory, checked
//! file by file against the tree's `MANIFEST.sha256`.
//!
//! The AppImage is the AppImage runtime (an ELF executable) followed by a squashfs
//! image, followed by the signed release manifest ([`package::releases::split_embedded`]).
//! Its image holds what the AppImage runtime needs at the top (`AppRun`, `.DirIcon`,
//! the desktop file and icon, all regular files) and the install tree under `opt/` and
//! `usr/share/`, exactly as `packaging/stage.sh` staged it, minus the `/usr/bin`
//! symlink, which the installer makes. Anything else refuses the image: a file the
//! manifest does not list, a missing one, a path outside the few directories a tree
//! has, a wrong hash. The installer only unpacks an image whose hash a verified
//! release manifest names; these checks are the second line.

use crate::squashfs::{self, Entry, Image, Node, Source};
use crate::{APP_ID, NAME, quoted};
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// The executables and libraries of the tree, mode 0755 (as `stage.sh` lists them).
pub const EXECUTABLES: [&str; 8] = [
    NAME,
    "plugin-host",
    "plugin-host-js",
    "sealer",
    "updater",
    "libcef.so",
    "libvk_swiftshader.so",
    "libvulkan.so.1",
];

/// Chromium's setuid sandbox helper: the one file installed setuid root (4755).
pub const SANDBOX: &str = "chrome-sandbox";

/// Files the tree must hold, below `opt/<name>/`.
const REQUIRED: [&str; 6] = [
    NAME,
    SANDBOX,
    "updater",
    "libcef.so",
    "MANIFEST.sha256",
    "build-info.json",
];

/// The tree's list of every other file's SHA-256 (`sha256sum` format, paths relative
/// to `/`).
pub const MANIFEST: &str = "MANIFEST.sha256";

/// Largest `MANIFEST.sha256` and `build-info.json` read.
const MAX_LIST: u64 = 1 << 20;

/// Why an AppImage or its tree is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

impl From<squashfs::Refusal> for Refusal {
    fn from(r: squashfs::Refusal) -> Refusal {
        Refusal(r.to_string())
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(why.into()))
}

/// Where the image after an ELF executable starts: the end of its section header
/// table, as the AppImage runtime computes it (`e_shoff + e_shentsize * e_shnum`).
/// Only 64-bit little-endian executables are read.
pub fn elf_end(header: &[u8; 64], file_len: u64) -> Result<u64, Refusal> {
    if &header[..4] != b"\x7fELF" {
        return refuse("the file is not an AppImage: it does not start with an ELF header");
    }
    if header[4] != 2 || header[5] != 1 {
        return refuse("the AppImage's runtime is not a 64-bit little-endian executable");
    }
    let mut shoff = [0u8; 8];
    shoff.copy_from_slice(&header[0x28..0x30]);
    let shoff = u64::from_le_bytes(shoff);
    let shentsize = u64::from(u16::from_le_bytes([header[0x3a], header[0x3b]]));
    let shnum = u64::from(u16::from_le_bytes([header[0x3c], header[0x3d]]));
    let end = shentsize
        .checked_mul(shnum)
        .and_then(|table| table.checked_add(shoff))
        .filter(|&end| end >= 64 && end < file_len)
        .ok_or_else(|| Refusal("the AppImage's runtime header points past the file".to_string()))?;
    Ok(end)
}

/// The first `len` bytes of a source: the AppImage without its embedded manifest.
pub struct Prefix<'a, S: Source + ?Sized> {
    pub inner: &'a S,
    pub len: u64,
}

impl<S: Source + ?Sized> Source for Prefix<'_, S> {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > self.len)
        {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        self.inner.read_exact_at(buf, offset)
    }

    fn len(&self) -> u64 {
        self.len
    }
}

/// What the image's top directory may hold besides `opt` and `usr`: the AppImage
/// runtime's entry point, icon and desktop file, never installed.
fn scaffolding(name: &str) -> bool {
    name == "AppRun"
        || name == ".DirIcon"
        || name == format!("{APP_ID}.desktop")
        || name == format!("{APP_ID}.png")
}

/// Whether `path` (relative to `/`) is a file the tree may hold outside
/// `/opt/<name>`: the desktop file, icons and AppStream file under `/usr/share`.
pub fn is_shared_file(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["usr", "share", "applications", file] => *file == format!("{APP_ID}.desktop"),
        ["usr", "share", "metainfo", file] => *file == format!("{APP_ID}.metainfo.xml"),
        ["usr", "share", "icons", "hicolor", size, "apps", file] => {
            let sized = size.split_once('x').is_some_and(|(w, h)| {
                w == h && !w.is_empty() && w.len() <= 4 && w.bytes().all(|b| b.is_ascii_digit())
            });
            (sized && *file == format!("{APP_ID}.png"))
                || (*size == "scalable" && *file == format!("{APP_ID}.svg"))
        }
        _ => false,
    }
}

/// Whether `path` (relative to `/`) is a directory the tree may hold.
fn is_tree_dir(path: &str) -> bool {
    let opt = format!("opt/{NAME}");
    path == "opt"
        || path == opt
        || path == format!("{opt}/locales")
        || [
            "usr",
            "usr/share",
            "usr/share/applications",
            "usr/share/metainfo",
            "usr/share/icons",
            "usr/share/icons/hicolor",
        ]
        .contains(&path)
        || {
            let parts: Vec<&str> = path.split('/').collect();
            matches!(
                parts.as_slice(),
                ["usr", "share", "icons", "hicolor", _]
                    | ["usr", "share", "icons", "hicolor", _, "apps"]
            )
        }
}

/// Whether `path` (relative to `/`) is a file the tree may hold: anything directly in
/// `/opt/<name>` or its `locales/`, or a shared file.
fn is_tree_file(path: &str) -> bool {
    let opt = format!("opt/{NAME}/");
    match path.strip_prefix(&opt) {
        Some(rest) => {
            let parts: Vec<&str> = rest.split('/').collect();
            matches!(parts.as_slice(), [_] | ["locales", _])
        }
        None => is_shared_file(path),
    }
}

/// The fixed mode of a file of the tree (`path` relative to `/`): 4755 for
/// `chrome-sandbox`, 0755 for the executables and libraries, 0644 for every other file.
pub fn mode_of(path: &str) -> u32 {
    let opt = format!("opt/{NAME}/");
    match path.strip_prefix(&opt) {
        Some(SANDBOX) => 0o4755,
        Some(name) if EXECUTABLES.contains(&name) => 0o755,
        _ => 0o644,
    }
}

/// What unpacking found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unpacked {
    /// The tree's version, from its `build-info.json` (`base_version`).
    pub version: String,
    /// Every file of the tree, relative to `/`, sorted.
    pub files: Vec<String>,
    /// Every directory of the tree, relative to `/`, parents first.
    pub dirs: Vec<String>,
}

/// Parses `MANIFEST.sha256`: one `<64 hex digits>  <path>` line per file, each path
/// once.
pub fn parse_manifest(text: &str) -> Result<BTreeMap<String, [u8; 32]>, Refusal> {
    let mut out = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let Some((hash, path)) = line.split_once("  ") else {
            return refuse(format!("{MANIFEST} line {}: not a hash and a path", n + 1));
        };
        if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return refuse(format!("{MANIFEST} line {}: not a SHA-256", n + 1));
        }
        let mut digest = [0u8; 32];
        for (i, pair) in hash.as_bytes().chunks(2).enumerate() {
            // Only lowercase hex digits passed the check above.
            let text = std::str::from_utf8(pair).unwrap_or("00");
            digest[i] = u8::from_str_radix(text, 16).unwrap_or(0);
        }
        if out.insert(path.to_string(), digest).is_some() {
            return refuse(format!("{MANIFEST} lists {} twice", quoted(path)));
        }
    }
    if out.is_empty() {
        return refuse(format!("{MANIFEST} is empty"));
    }
    Ok(out)
}

/// Writes a file while hashing it.
struct Hashing<W: Write> {
    out: W,
    hash: sha2::Sha256,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.out.write(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Checks the image's entries: the top level holds only the scaffolding, `opt` and
/// `usr`; scaffolding entries are regular files; every other entry is a directory or
/// file the tree may hold. Returns the tree's entries with their paths relative to `/`.
fn tree_entries(entries: Vec<Entry>) -> Result<Vec<(String, Entry)>, Refusal> {
    let mut out = Vec::new();
    for entry in entries {
        let path = entry.path_string();
        let top = entry.path[0].as_str();
        if entry.path.len() == 1 && scaffolding(top) {
            if !matches!(entry.node, Node::File(_)) {
                return refuse(format!("the AppImage's {} is not a file", quoted(top)));
            }
            continue;
        }
        let allowed = match &entry.node {
            Node::Directory => is_tree_dir(&path),
            Node::File(_) => is_tree_file(&path),
        };
        if !allowed {
            return refuse(format!(
                "the AppImage holds {}, which is not part of the browser's install tree",
                quoted(&path)
            ));
        }
        out.push((path, entry));
    }
    Ok(out)
}

/// Unpacks the install tree from the AppImage in `source` (without its embedded
/// manifest) into `dest`, which must exist, be empty and be reachable by root alone.
/// Directories are made 0700 and files 0600 here; [`apply_modes`] sets the fixed ones
/// once the tree is checked. Checks every file against `MANIFEST.sha256` and the set
/// of files against the set it lists, and reads the version from `build-info.json`.
pub fn unpack<S: Source + ?Sized>(source: &S, dest: &Path) -> Result<Unpacked, Refusal> {
    let mut header = [0u8; 64];
    source
        .read_exact_at(&mut header, 0)
        .or_else(|e| refuse(format!("cannot read the AppImage's header: {e}")))?;
    let base = elf_end(&header, source.len())?;
    let image = Image::open(source, base)?;
    let entries = tree_entries(image.entries(&squashfs::LIMITS)?)?;

    let mut hashes: BTreeMap<String, [u8; 32]> = BTreeMap::new();
    let mut dirs = Vec::new();
    for (path, entry) in &entries {
        let target = dest.join(path);
        match &entry.node {
            Node::Directory => {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&target)
                    .or_else(|e| refuse(format!("cannot create {}: {e}", target.display())))?;
                dirs.push(path.clone());
            }
            Node::File(data) => {
                let file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&target)
                    .or_else(|e| refuse(format!("cannot create {}: {e}", target.display())))?;
                let mut out = Hashing {
                    out: std::io::BufWriter::new(file),
                    hash: sha2::Sha256::new(),
                };
                image.read_file(data, &mut out)?;
                out.flush()
                    .or_else(|e| refuse(format!("cannot write {}: {e}", target.display())))?;
                hashes.insert(path.clone(), out.hash.finalize().into());
            }
        }
    }

    let opt = format!("opt/{NAME}");
    for name in REQUIRED {
        if !hashes.contains_key(&format!("{opt}/{name}")) {
            return refuse(format!("the AppImage's tree has no {name}"));
        }
    }
    let manifest_path = format!("{opt}/{MANIFEST}");
    let listed = parse_manifest(&read_small(&dest.join(&manifest_path))?)?;
    let mut files: Vec<String> = hashes.keys().cloned().collect();
    files.sort();
    let unlisted: BTreeSet<&String> = hashes
        .keys()
        .filter(|p| **p != manifest_path && !listed.contains_key(*p))
        .collect();
    if let Some(path) = unlisted.first() {
        return refuse(format!(
            "the AppImage holds {}, which {MANIFEST} does not list",
            quoted(path)
        ));
    }
    for (path, want) in &listed {
        match hashes.get(path) {
            None => {
                return refuse(format!(
                    "{MANIFEST} lists {}, which the AppImage does not hold",
                    quoted(path)
                ));
            }
            Some(have) if have != want => {
                return refuse(format!(
                    "{} does not match its SHA-256 in {MANIFEST}",
                    quoted(path)
                ));
            }
            Some(_) => {}
        }
    }
    let version = build_version(&read_small(&dest.join(format!("{opt}/build-info.json")))?)?;
    Ok(Unpacked {
        version,
        files,
        dirs,
    })
}

fn read_small(path: &Path) -> Result<String, Refusal> {
    let bytes =
        fs::read(path).or_else(|e| refuse(format!("cannot read {}: {e}", path.display())))?;
    if bytes.len() as u64 > MAX_LIST {
        return refuse(format!(
            "{} is larger than {MAX_LIST} bytes",
            path.display()
        ));
    }
    String::from_utf8(bytes).or_else(|_| refuse(format!("{} is not UTF-8", path.display())))
}

/// The version `build-info.json` names, after checking it names this product.
pub fn build_version(text: &str) -> Result<String, Refusal> {
    let value: serde_json::Value = serde_json::from_str(text)
        .or_else(|e| refuse(format!("build-info.json is not valid JSON: {e}")))?;
    if value.get("name").and_then(|n| n.as_str()) != Some(NAME) {
        return refuse(format!("build-info.json does not name {NAME}"));
    }
    let version = value
        .get("base_version")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Refusal("build-info.json has no base_version".to_string()))?;
    package::releases::release_version(version).map_err(Refusal)?;
    Ok(version.to_string())
}

/// Sets the fixed owners and modes on the unpacked tree in `dest`: root:root when
/// `as_root` (the tests run as a user), 0755 for directories, [`mode_of`] for files.
/// The owner is set before the mode, since changing the owner clears the setuid bit.
pub fn apply_modes(dest: &Path, unpacked: &Unpacked, as_root: bool) -> Result<(), Refusal> {
    let set = |path: &str, mode: u32| -> Result<(), Refusal> {
        let target = dest.join(path);
        if as_root {
            std::os::unix::fs::lchown(&target, Some(0), Some(0))
                .or_else(|e| refuse(format!("cannot give {} to root: {e}", target.display())))?;
        }
        fs::set_permissions(&target, fs::Permissions::from_mode(mode))
            .or_else(|e| refuse(format!("cannot set the mode of {}: {e}", target.display())))
    };
    for file in &unpacked.files {
        set(file, mode_of(file))?;
    }
    for dir in &unpacked.dirs {
        set(dir, 0o755)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
