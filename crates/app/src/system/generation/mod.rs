//! The profile's format generation: which builds may open a profile
//! (`docs/adr/0066-profile-format-generation.md`).
//!
//! Every state file of the profile has a strict reader (`settings.json` refuses
//! unknown fields, sealed files refuse versions they do not know), so a build that
//! opens a profile a newer build wrote does not merely ignore what it does not know:
//! it sets files aside, restores older snapshots or starts from defaults, and the
//! user's recent data is lost. Each profile therefore records in [`FILE`] the newest
//! format generation that wrote it, and a build whose [`GENERATION`] is lower refuses
//! to start on it.
//!
//! Design constraints:
//! - The check runs first: in the browser process's preflight, before the profile's
//!   directories are created, before the run lock is taken and before any state file,
//!   backup or snapshot is read or written. A refused start changes nothing.
//! - The stamp is written by the run that holds the profile's lock, before that run
//!   changes anything else, and only ever raised: whatever that run writes may be in
//!   this build's formats.
//! - The stamp is external input. Anything but a decimal number (a link, a directory,
//!   a large or empty file, other text) refuses the profile instead of counting as
//!   missing, so that no change to the stamp's own format could ever let an older
//!   build in. A number too large to represent is a newer build's.
//! - A profile without the file predates it ([`LEGACY`]) and opens.
//!
//! The rule: [`GENERATION`] goes up by one with every change after which a file this
//! build writes in the profile (its own or Chromium's, through a CEF update) is one the
//! previous build cannot read without losing data. `formats.golden` fingerprints the
//! formats the tests can see and fails when they change and the generation did not.

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The format generation of this build's profile files.
pub const GENERATION: u64 = 5;
/// The generation of a profile written before the stamp existed.
pub const LEGACY: u64 = 0;
/// The stamp, in the profile's root: the generation in decimal, and a newline.
pub const FILE: &str = "profile-generation";
/// Largest stamp read, in bytes: more than any number of [`GENERATION`]'s type.
const MAX_LEN: usize = 32;
/// Most bytes of a malformed stamp quoted in a message.
const QUOTED: usize = 24;

/// Why the browser does not open a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A newer build wrote the profile. `profile` is its generation as written (a
    /// number larger than any this build can hold stays text); `this` is
    /// [`GENERATION`].
    Newer { profile: String, this: u64 },
    /// The stamp is not one this build can read.
    Unreadable { file: PathBuf, why: String },
}

impl Refusal {
    /// A short title for a desktop notification.
    pub fn summary(&self) -> &'static str {
        match self {
            Refusal::Newer { .. } => "A newer version used this profile",
            Refusal::Unreadable { .. } => "The profile cannot be checked",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Newer { profile, this } => write!(
                f,
                "this profile was used by a newer version of the browser (profile format \
                 {profile}; this version reads up to format {this}); this version would \
                 lose its data, so it did not open it. Start the newer version, or use \
                 another profile with --user-data-dir."
            ),
            Refusal::Unreadable { file, why } => write!(
                f,
                "cannot read the profile's format stamp {}: {why}; the browser did not \
                 open the profile, so that no data a newer version wrote is lost. Start \
                 the newest version that used it, or use another profile with \
                 --user-data-dir.",
                file.display()
            ),
        }
    }
}

/// The generation of the profile at `root` when a build of generation `this` may open
/// it: [`LEGACY`] without a stamp.
///
/// # Errors
/// A newer build's stamp, or one that cannot be read or parsed.
pub fn check(root: &Path, this: u64) -> Result<u64, Refusal> {
    let file = root.join(FILE);
    decide(
        crate::installed::read_no_follow(&file, MAX_LEN),
        &file,
        this,
    )
}

/// What the stamp `found` at `file` (read without following a link) means for a build
/// of generation `this`: the profile's generation when it may open it.
///
/// # Errors
/// As [`check`].
pub fn decide(found: io::Result<Vec<u8>>, file: &Path, this: u64) -> Result<u64, Refusal> {
    let unreadable = |why: String| Refusal::Unreadable {
        file: file.to_path_buf(),
        why,
    };
    let bytes = match found {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LEGACY),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(unreadable("it is a symbolic link".to_string()));
        }
        Err(e) => return Err(unreadable(e.to_string())),
    };
    let digits = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        let quoted: String = String::from_utf8_lossy(&bytes)
            .chars()
            .take(QUOTED)
            .collect();
        return Err(unreadable(format!(
            "it holds {quoted:?}, not a generation number"
        )));
    }
    // Only ASCII digits, so the text is valid.
    let text = String::from_utf8_lossy(digits).into_owned();
    match text.parse::<u64>() {
        Ok(found) if found <= this => Ok(found),
        Ok(found) => Err(Refusal::Newer {
            profile: found.to_string(),
            this,
        }),
        // Digits that do not fit: larger than any generation this build knows.
        Err(_) => Err(Refusal::Newer {
            profile: text.trim_start_matches('0').to_string(),
            this,
        }),
    }
}

/// Records generation `generation` as the profile's at `root`, atomically: a
/// temporary file with mode 0600, synced, renamed over the stamp, and the directory
/// synced. The caller holds the profile's lock and has checked that the stamp is lower.
///
/// # Errors
/// The file cannot be written, with the path and the OS error.
pub fn write(root: &Path, generation: u64) -> Result<(), String> {
    let file = root.join(FILE);
    let temporary = root.join(format!("{FILE}.tmp"));
    let written = (|| -> io::Result<()> {
        match std::fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut handle = options.open(&temporary)?;
        handle.write_all(format!("{generation}\n").as_bytes())?;
        handle.sync_all()?;
        drop(handle);
        std::fs::rename(&temporary, &file)?;
        #[cfg(unix)]
        std::fs::File::open(root)?.sync_all()?;
        Ok(())
    })();
    written.map_err(|e| format!("cannot write {}: {e}", file.display()))
}

#[cfg(test)]
mod formats;
#[cfg(test)]
mod tests;
