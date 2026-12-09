//! Encrypted export and import of the profile's state (ADR 0049): collecting the files,
//! sealing them into a backup file, opening one, staging what it holds, and putting the
//! staged files in place at the next start.
//!
//! Sealing reuses the vault: a backup is a keyring of its own, created for it, with one
//! slot (a passphrase or a generated recovery code, Argon2id at the vault's costs), and
//! one blob sealed under it. No new cryptography, and the keyring file's parser and cost
//! limits apply to a hostile file as they do to the profile's keyrings.
//!
//! An import is checked whole before anything changes: authenticated, every name in
//! the grammar, every file accepted by the parser the browser reads it with. It is then
//! staged in `backups/import/` and applied at the next start, before anything reads
//! the profile: no thread holds a keyring, a store or a container open then. The stage
//! is in the profile, which other programs can write, so it is checked again then.
//! What it replaces is moved to `backups/replaced/<time>/`, never deleted.

use super::format::{self, Archive, EntryName, FormatError, ROOT_DIRS, ROOT_FILES};
use super::inventory::{self, Kind};
use super::snapshots::{DIR, path_of};
use crate::installed::read_no_follow;
use crate::passwords::logins::store::{private_dir, write_private};
use std::fs;
use std::path::{Path, PathBuf};
use vault::{Keyring, MethodKind, Password, Random, RecoveryCode, Zeroizing};

/// Shortest passphrase a backup takes, in characters. A backup is meant to leave the
/// machine (a USB stick, a cloud folder), where it can be guessed offline at Argon2id's
/// cost per guess and nothing else; a recovery code (140 bits) is the stronger choice.
pub const MIN_PASSPHRASE_CHARS: usize = 12;
/// The staged import, in [`DIR`].
const STAGE: &str = "import";
/// What imports replaced, in [`DIR`].
const REPLACED: &str = "replaced";
/// Stages that failed their check at start, in [`DIR`].
const REFUSED: &str = "refused-import";
/// The files of a stage, in [`STAGE`].
const STAGE_FILES: &str = "files";
/// The time naming the directory an applied stage moves the old files to, written
/// before the first move so a start interrupted while applying uses the same one.
const STAGE_TARGET: &str = "replaced-at";

/// How a backup is protected.
pub enum Protection {
    /// A passphrase of at least [`MIN_PASSPHRASE_CHARS`] characters.
    Passphrase(Zeroizing<String>),
    /// A recovery code generated for the backup and shown once.
    RecoveryCode,
}

/// The browser version written into backups.
pub const BROWSER: &str = env!("CARGO_PKG_VERSION");

/// Seals `archive` into a backup file. Returns the file and, for
/// [`Protection::RecoveryCode`], the code, which exists nowhere else.
///
/// # Errors
/// A passphrase that is too short, a limit of the format, or a vault failure.
pub fn seal(
    archive: &Archive,
    protection: Protection,
    random: &mut dyn Random,
) -> Result<(Vec<u8>, Option<RecoveryCode>), String> {
    let vault_error = |e: vault::Error| format!("cannot seal the backup: {e}");
    let (keyring, code) = match protection {
        Protection::Passphrase(passphrase) => {
            if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
                return Err(format!(
                    "the passphrase needs at least {MIN_PASSPHRASE_CHARS} characters"
                ));
            }
            let mut method = Password::new(passphrase);
            (
                Keyring::create(random, &mut method).map_err(vault_error)?,
                None,
            )
        }
        Protection::RecoveryCode => {
            // The keyring is created with a random passphrase that is dropped at once,
            // then the code's slot replaces that one's.
            let mut first = Zeroizing::new([0u8; 32]);
            random
                .fill(first.as_mut())
                .map_err(|e| format!("cannot seal the backup: {e}"))?;
            let text: String = first.iter().map(|b| format!("{b:02x}")).collect();
            let mut method = Password::new(Zeroizing::new(text));
            let mut keyring = Keyring::create(random, &mut method).map_err(vault_error)?;
            let first_slot = keyring.slots()[0].id;
            let (_, code) = keyring.add_recovery_code(random).map_err(vault_error)?;
            keyring
                .remove_slot(random, first_slot)
                .map_err(vault_error)?;
            (keyring, Some(code))
        }
    };
    let keyring_bytes = keyring.to_bytes();
    let header = format::header(keyring_bytes.len()).map_err(|e| e.to_string())?;
    let plain = Zeroizing::new(archive.encode().map_err(|e| e.to_string())?);
    let sealed = keyring
        .seal(random, &format::seal_context(&header), &plain)
        .map_err(vault_error)?;
    let file = format::encode_outer(&header, &keyring_bytes, &sealed).map_err(|e| e.to_string())?;
    Ok((file, code))
}

/// Why a backup file could not be opened.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    /// The file is not a backup, another format version, or damaged.
    Format(FormatError),
    /// The passphrase or recovery code does not open it (or the file was changed: the
    /// two cannot be told apart).
    Wrong,
    /// It opened but holds something the browser does not accept.
    Refused(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Format(e) => write!(f, "the file cannot be imported: {e}"),
            OpenError::Wrong => {
                f.write_str("the passphrase or recovery code is wrong, or the file was changed")
            }
            OpenError::Refused(e) => write!(f, "the backup cannot be imported: {e}"),
        }
    }
}

/// Opens backup file `bytes` with `secret` (a passphrase or a recovery code) and checks
/// everything it holds. Nothing outside the returned archive is touched.
pub fn open(bytes: &[u8], secret: &str) -> Result<Archive, OpenError> {
    let outer = format::parse_outer(bytes).map_err(OpenError::Format)?;
    let keyring = Keyring::parse(outer.keyring)
        .map_err(|e| OpenError::Format(FormatError::Malformed(e.to_string())))?;
    // A backup has one or two password slots. Checked before any key derivation, so a
    // hostile file cannot make the browser run sixteen derivations at the vault's
    // highest cost.
    let slots = keyring.slots();
    if slots.is_empty() || slots.len() > 2 || slots.iter().any(|s| s.method != MethodKind::PASSWORD)
    {
        return Err(OpenError::Format(FormatError::Malformed(
            "its keyring is not a backup's".into(),
        )));
    }
    if secret.is_empty() {
        return Err(OpenError::Wrong);
    }
    let mut attempts: Vec<Password> = Vec::with_capacity(2);
    // Text that reads as a recovery code is tried as one first; a passphrase that
    // happens to read as one is still tried as typed.
    if let Ok(code) = RecoveryCode::parse(secret) {
        attempts.push(code.to_password());
    }
    attempts.push(Password::new(Zeroizing::new(secret.to_string())));
    let mut unlocked = None;
    for mut attempt in attempts {
        match keyring.unlock(&mut attempt) {
            Ok(k) => {
                unlocked = Some(k);
                break;
            }
            Err(vault::Error::UnlockFailed) => continue,
            Err(vault::Error::Tampered(_)) => return Err(OpenError::Wrong),
            Err(e) => {
                return Err(OpenError::Format(FormatError::Malformed(e.to_string())));
            }
        }
    }
    let keyring = unlocked.ok_or(OpenError::Wrong)?;
    let plain = keyring
        .open(&outer.context(), outer.sealed)
        .map_err(|_| OpenError::Wrong)?;
    let archive = Archive::decode(&plain).map_err(OpenError::Format)?;
    for (name, bytes) in &archive.entries {
        inventory::check(name, bytes).map_err(OpenError::Refused)?;
    }
    Ok(archive)
}

/// Reads a backup file the user chose (a link the user chose is followed), refusing one
/// larger than any backup before reading it.
pub fn read_backup_file(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > format::MAX_FILE {
        return Err(format!(
            "{} is larger than any backup ({} MiB)",
            path.display(),
            format::MAX_FILE / (1024 * 1024)
        ));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(format::MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > format::MAX_FILE {
        return Err(format!("{} is larger than any backup", path.display()));
    }
    Ok(bytes)
}

/// A file found in a profile or a stage: its name in a backup and where it is.
type Found = (EntryName, PathBuf);

/// The files of a backup with their bytes.
pub type Files = Vec<(EntryName, Vec<u8>)>;

/// The regular files under `dir` (the profile root or a stage's files), by the name
/// they have in a backup, for the roots a backup holds. Links are never followed.
/// Temporary files of atomic writes are skipped; any other file whose name is outside
/// the grammar is reported in the second list.
fn walk(dir: &Path) -> Result<(Vec<Found>, Vec<String>), String> {
    let mut found = Vec::new();
    let mut strays = Vec::new();
    for file in ROOT_FILES {
        let path = dir.join(file);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => {
                if let Ok(name) = EntryName::parse(file) {
                    found.push((name, path));
                }
            }
            // A link or anything else in a state file's place is never taken.
            Ok(_) => strays.push(format!("{file} is not a regular file")),
            Err(_) => {}
        }
    }
    for root in ROOT_DIRS {
        walk_dir(&dir.join(root), root, 1, &mut found, &mut strays)?;
    }
    found.sort();
    Ok((found, strays))
}

fn walk_dir(
    dir: &Path,
    prefix: &str,
    depth: usize,
    found: &mut Vec<Found>,
    strays: &mut Vec<String>,
) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            strays.push(format!("{prefix} is not a directory"));
            return Ok(());
        }
        Err(_) => return Ok(()),
    }
    let listed = fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in listed {
        let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let file_name = entry.file_name();
        let Some(component) = file_name.to_str() else {
            strays.push(format!("a file in {prefix} whose name is not text"));
            continue;
        };
        let rel = format!("{prefix}/{component}");
        let meta = fs::symlink_metadata(entry.path())
            .map_err(|e| format!("cannot read {}: {e}", entry.path().display()))?;
        if meta.is_dir() && depth < 2 {
            walk_dir(&entry.path(), &rel, depth + 1, found, strays)?;
        } else if meta.is_file() {
            if component.ends_with(".tmp") {
                continue;
            }
            match EntryName::parse(&rel) {
                Ok(name) => found.push((name, entry.path())),
                Err(_) => strays.push(rel),
            }
        } else {
            strays.push(rel);
        }
    }
    Ok(())
}

/// The profile's state files under `root`, for a backup, and the files left out with
/// the reason (a file a backup could not hold, or one that fails its check and would
/// make the backup refused at import). The caller holds the threads that write them.
pub fn collect(root: &Path) -> Result<(Files, Vec<String>), String> {
    let (found, strays) = walk(root)?;
    let mut left_out: Vec<String> = strays
        .into_iter()
        .map(|s| format!("{s}: not a file a backup holds"))
        .collect();
    let mut files = Vec::with_capacity(found.len());
    for (name, path) in found {
        let kind = match inventory::kind_of(&name) {
            Ok(kind) => kind,
            Err(e) => {
                left_out.push(e);
                continue;
            }
        };
        let bytes = match read_no_follow(&path, kind.max_len() as usize) {
            Ok(bytes) => bytes,
            Err(e) => {
                left_out.push(format!("{name}: {e}"));
                continue;
            }
        };
        match inventory::validate(&name, kind, &bytes) {
            Ok(()) => files.push((name, bytes)),
            Err(e) => left_out.push(format!("{name}: {e}")),
        }
    }
    Ok((files, left_out))
}

/// What a backup holds, as the import card shows it before anything is replaced.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct BackupSummary {
    /// When it was made, `2026-12-04 10:00 UTC`.
    pub created: String,
    /// The browser version that made it.
    pub browser: String,
    pub bookmarks: u32,
    pub workspaces: u32,
    pub containers: u32,
    /// Containers protected by a keyring of their own.
    pub protected_containers: u32,
    pub search_engines: u32,
    pub site_permissions: u32,
    /// Installed plugins' ids.
    pub plugins: Vec<String>,
    pub keyrings: u32,
    /// Files of saved logins (one per keyring and scope).
    pub login_stores: u32,
    /// Sealed files of protected containers (state and site data).
    pub sealed_files: u32,
    pub files: u32,
    pub bytes: u64,
}

/// What `archive` holds, from files [`open`] already checked.
pub fn summary(archive: &Archive) -> BackupSummary {
    let mut s = BackupSummary {
        created: crate::security::certificate::format_utc(archive.created as i64)
            .unwrap_or_else(|| archive.created.to_string()),
        browser: archive.browser.clone(),
        files: archive.entries.len() as u32,
        ..BackupSummary::default()
    };
    for (name, bytes) in &archive.entries {
        s.bytes += bytes.len() as u64;
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        match inventory::kind_of(name) {
            Ok(Kind::Settings) => {
                if let Ok(settings) = std::str::from_utf8(bytes)
                    .map_err(|e| e.to_string())
                    .and_then(crate::settings::parse)
                {
                    s.bookmarks = count(settings.bookmarks.len());
                    s.workspaces = count(settings.workspaces.len());
                    s.containers = count(settings.containers.len());
                    s.protected_containers = count(
                        settings
                            .containers
                            .iter()
                            .filter(|c| c.keyring.is_some())
                            .count(),
                    );
                    s.search_engines = count(settings.custom_engines.len());
                }
            }
            Ok(Kind::SitePermissions) => {
                s.site_permissions = serde_json::from_slice::<serde_json::Value>(bytes)
                    .ok()
                    .and_then(|v| {
                        v.get("decisions")
                            .and_then(|d| d.as_array())
                            .map(|d| count(d.len()))
                    })
                    .unwrap_or(0);
            }
            Ok(Kind::Records) => {
                if let Ok(records) = plugins::install::records::parse(bytes) {
                    s.plugins = records.installed.into_iter().map(|i| i.record.id).collect();
                }
            }
            Ok(Kind::Keyring) => s.keyrings += 1,
            _ => {
                if name.root() == "passwords" && name.as_str().ends_with(".logins") {
                    s.login_stores += 1;
                } else if name.root() == "sealed" {
                    s.sealed_files += 1;
                }
            }
        }
    }
    s
}

fn stage_dir(root: &Path) -> PathBuf {
    root.join(DIR).join(STAGE)
}

/// Whether an import is staged for the next start.
pub fn staged(root: &Path) -> bool {
    fs::symlink_metadata(stage_dir(root)).is_ok_and(|m| m.is_dir())
}

/// Writes `archive`'s files as the import of the next start, replacing an import staged
/// before. Written beside and renamed into place, so a stage is never half there.
pub fn stage(root: &Path, archive: &Archive) -> Result<(), String> {
    let backups = root.join(DIR);
    private_dir(&backups).map_err(|e| format!("cannot create {}: {e}", backups.display()))?;
    let partial = backups.join(format!("{STAGE}.partial"));
    remove_tree(&partial)?;
    let written = (|| -> std::io::Result<()> {
        let files = partial.join(STAGE_FILES);
        private_dir(&files)?;
        for (name, bytes) in &archive.entries {
            let target = path_of(&files, name);
            if let Some(parent) = target.parent() {
                private_dir(parent)?;
            }
            write_private(&target, bytes)?;
        }
        Ok(())
    })();
    if let Err(e) = written {
        let _ = remove_tree(&partial);
        return Err(format!(
            "cannot stage the import in {}: {e}",
            partial.display()
        ));
    }
    cancel(root)?;
    fs::rename(&partial, stage_dir(root))
        .map_err(|e| format!("cannot stage the import in {}: {e}", backups.display()))
}

/// Removes the staged import, if any.
pub fn cancel(root: &Path) -> Result<(), String> {
    remove_tree(&stage_dir(root))
}

fn remove_tree(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => Err(e),
    }
    .map_err(|e| format!("cannot remove {}: {e}", path.display()))
}

/// The profile's items an import replaces: its state files and directories, and every
/// container's Chromium data, so that an imported container never takes the cookies of
/// this profile's container that had the same id.
fn replaced_items(root: &Path) -> Vec<String> {
    let mut items: Vec<String> = ROOT_FILES
        .iter()
        .chain(ROOT_DIRS)
        .map(|s| s.to_string())
        .collect();
    if let Ok(listed) = fs::read_dir(root) {
        let mut containers: Vec<String> = listed
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| {
                n == crate::workspace::session::LEGACY_CONTAINERS_DIR
                    || n.strip_prefix(crate::workspace::session::CONTAINER_DIR_PREFIX)
                        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            })
            .collect();
        containers.sort();
        items.extend(containers);
    }
    items
}

/// Puts a staged import in place: run at start, before anything reads the profile.
/// The stage is checked again first; one that fails is moved to `backups/` under
/// [`REFUSED`] and nothing else changes. A stage whose writing was interrupted was
/// never confirmed and is removed. Returns where the replaced files went, `None` when
/// nothing was staged.
///
/// # Errors
/// The stage fails its check, or a file cannot be moved; the message says which and
/// where the files are, so nothing is lost.
pub fn apply_staged(root: &Path, now: u64) -> Result<Option<PathBuf>, String> {
    if let Err(e) = remove_tree(&root.join(DIR).join(format!("{STAGE}.partial"))) {
        eprintln!("warning: {e}");
    }
    let stage = stage_dir(root);
    if !staged(root) {
        return Ok(None);
    }
    let files = stage.join(STAGE_FILES);
    let target_file = stage.join(STAGE_TARGET);
    let resumed = target_file.exists();
    // Checked again even when resumed: the mark of an interrupted start is a file any
    // program of the user can write as well. What an earlier start moved is no longer
    // in the stage; the rest must pass as a whole stage does.
    if let Err(e) = check_stage(&files) {
        let refused = root.join(DIR).join(format!("{REFUSED}-{now}"));
        let moved = fs::rename(&stage, &refused);
        let mut message = match moved {
            Ok(()) => format!(
                "the staged import was not applied: {e}; it is kept in {}",
                refused.display()
            ),
            Err(m) => format!(
                "the staged import was not applied: {e}; it stays in {} ({m})",
                stage.display()
            ),
        };
        if resumed {
            let replaced = fs::read_to_string(&target_file)
                .ok()
                .or_else(|| fs::read_to_string(refused.join(STAGE_TARGET)).ok())
                .and_then(|t| t.trim().parse::<u64>().ok())
                .map(|time| root.join(DIR).join(REPLACED).join(time.to_string()))
                .filter(|replaced| replaced.is_dir());
            if let Some(replaced) = replaced {
                message.push_str(&format!(
                    "; an earlier start applied part of it, and what that part replaced is in {}",
                    replaced.display()
                ));
            }
        }
        return Err(message);
    }
    let time = if resumed {
        fs::read_to_string(&target_file)
            .ok()
            .and_then(|t| t.trim().parse::<u64>().ok())
            .ok_or_else(|| {
                format!(
                    "{} is damaged; the import stops here",
                    target_file.display()
                )
            })?
    } else {
        write_private(&target_file, now.to_string().as_bytes())
            .map_err(|e| format!("cannot write {}: {e}", target_file.display()))?;
        now
    };
    let replaced = root.join(DIR).join(REPLACED).join(time.to_string());
    private_dir(&replaced).map_err(|e| format!("cannot create {}: {e}", replaced.display()))?;
    for item in replaced_items(root) {
        let live = root.join(&item);
        let aside = replaced.join(&item);
        let incoming = files.join(&item);
        // Each step is skipped when it is done, so a start interrupted here resumes.
        if fs::symlink_metadata(&live).is_ok() && fs::symlink_metadata(&aside).is_err() {
            fs::rename(&live, &aside).map_err(|e| {
                format!(
                    "cannot move {} to {}: {e}; the import stopped and resumes at the next start",
                    live.display(),
                    replaced.display()
                )
            })?;
        }
        if fs::symlink_metadata(&incoming).is_ok() {
            fs::rename(&incoming, &live).map_err(|e| {
                format!(
                    "cannot move the imported {item} into place: {e}; the import stopped and resumes at the next start"
                )
            })?;
        }
    }
    #[cfg(unix)]
    if let Err(e) = fs::File::open(root).and_then(|d| d.sync_all()) {
        eprintln!("warning: cannot flush {}: {e}", root.display());
    }
    remove_tree(&stage)?;
    Ok(Some(replaced))
}

/// Checks every file of a stage as an import is checked.
fn check_stage(files: &Path) -> Result<(), String> {
    let (found, strays) = walk(files)?;
    if let Some(stray) = strays.first() {
        return Err(format!("{stray} is not a file a backup holds"));
    }
    let mut total: u64 = 0;
    for (name, path) in found {
        let kind = inventory::kind_of(&name)?;
        let bytes =
            read_no_follow(&path, kind.max_len() as usize).map_err(|e| format!("{name}: {e}"))?;
        total += bytes.len() as u64;
        if total > format::MAX_DATA {
            return Err("its files are larger than a backup holds".to_string());
        }
        inventory::validate(&name, kind, &bytes).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
