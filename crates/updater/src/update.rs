//! The updater's verbs: install from an AppImage handed over on standard input, update
//! from the network, change the update mode.
//!
//! Before anything of an AppImage is parsed, its bytes are matched against a release
//! manifest whose delegation and signature verify with the release root key:
//!
//! - **From a file** (the first install, or a newer AppImage the user opens later) the
//!   manifest is the one the AppImage carries after its image (`split_embedded`). A
//!   first install trusts the download, as installing a package file does: the key it
//!   checks with is the one compiled into the very updater that runs, which came in the
//!   same download. The manifest's own expiry is not checked, since an AppImage keeps
//!   its manifest for as long as it is kept; its delegation's is, as is the highest
//!   delegation serial seen before, so a revoked release key installs nothing.
//! - **From the network** the manifest is fetched, and must be current and not older
//!   than the last one accepted (`check_fresh`), whose serials are kept in the
//!   root-owned state. The AppImage it names is downloaded from the release files'
//!   address ([`Source::file_url`]), following redirects there (ADR 0068), and must
//!   have the size and SHA-256 it lists.
//!
//! Either way only a release newer than the installed one is installed, and the tree's
//! own `build-info.json` must name the same version.

use crate::appimage::{self, Prefix};
use crate::install::{self, Host, Staging};
use crate::net::Net;
use crate::source::Source;
use crate::squashfs::{FileSource, Source as _};
use package::installation::{Mode, State};
use package::key::SIGNATURE_LEN;
use package::releases::{
    self, Kind, MAX_ARTIFACT_SIZE, MAX_DELEGATION_LIFETIME, MAX_EMBEDDED_TRAILER, MAX_MANIFEST,
    Manifest, Seen,
};
use package::version::Version;
use sha2::Digest;
use std::fs;
use std::io::Read;

/// What a verb did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `version` was installed (over `from`, if anything was installed).
    Installed {
        version: String,
        from: Option<String>,
    },
    /// The installed version is the newest.
    UpToDate { version: String },
    /// The timer ran in a mode that does not install by itself.
    NotSilent { mode: Mode },
}

/// SHA-256 of the first `len` bytes of `source`.
fn hash_prefix(source: &FileSource, len: u64) -> Result<[u8; 32], String> {
    let mut hash = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut at = 0u64;
    while at < len {
        let n = (len - at).min(buf.len() as u64) as usize;
        source
            .read_exact_at(&mut buf[..n], at)
            .map_err(|e| format!("cannot read the AppImage: {e}"))?;
        hash.update(&buf[..n]);
        at += n as u64;
    }
    Ok(hash.finalize().into())
}

fn version(text: &str) -> Result<Version, String> {
    Version::parse(text).map_err(|why| format!("the version {text} {why}"))
}

/// Unpacks the first `image_len` bytes of the AppImage in `staging`, checks that its
/// tree is `want`'s, and applies the fixed modes.
fn unpack(
    host: &Host<'_>,
    staging: &Staging,
    file: &FileSource,
    image_len: u64,
    want: &Version,
) -> Result<appimage::Unpacked, String> {
    let tree = staging.tree();
    fs::create_dir(&tree).map_err(|e| format!("cannot create {}: {e}", tree.display()))?;
    let unpacked = appimage::unpack(
        &Prefix {
            inner: file,
            len: image_len,
        },
        &tree,
    )
    .map_err(|e| e.0)?;
    if unpacked.version != want.to_string() {
        return Err(format!(
            "the AppImage's tree is version {}, but the manifest lists it as {want}",
            unpacked.version
        ));
    }
    appimage::apply_modes(&tree, &unpacked, host.as_root).map_err(|e| e.0)?;
    Ok(unpacked)
}

/// Runs `step` in a new staging directory, which is removed if it fails.
fn staged<T>(
    host: &Host<'_>,
    step: impl FnOnce(&Staging) -> Result<T, String>,
) -> Result<T, String> {
    let staging = Staging::create(&host.layout)?;
    let result = step(&staging);
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging.dir);
    }
    result
}

/// Installs the AppImage read from `input` with update mode `mode`, at `now`: the
/// first install, or a newer release over the updater's own installation.
pub fn install_from(
    host: &Host<'_>,
    source: &Source,
    input: &mut dyn Read,
    mode: Mode,
    now: i64,
) -> Result<(Outcome, Vec<String>), String> {
    let previous = install::read_state(&host.layout)?;
    staged(host, |staging| {
        let len = staging.copy_image(input, MAX_ARTIFACT_SIZE + MAX_EMBEDDED_TRAILER as u64)?;
        let file = FileSource::new(
            fs::File::open(staging.image()).map_err(|e| format!("cannot open the copy: {e}"))?,
        )
        .map_err(|e| format!("cannot open the copy: {e}"))?;
        let tail_len = releases::embedded_tail_len(len);
        let mut tail = vec![0u8; tail_len];
        file.read_exact_at(&mut tail, len - tail_len as u64)
            .map_err(|e| format!("cannot read the AppImage: {e}"))?;
        let embedded = releases::split_embedded(len, &tail)
            .map_err(|e| e.to_string())?
            .ok_or("the AppImage carries no signed release manifest: it is not a release of the project")?;
        let manifest = releases::open(embedded.manifest, embedded.signature, &source.root)
            .map_err(|e| format!("refusing the AppImage's release manifest: {e}"))?;
        if manifest.arch != source.arch {
            return Err(format!(
                "the AppImage is for {}, and this system is {}",
                manifest.arch.name(),
                source.arch.name()
            ));
        }
        if manifest.delegation.expires <= now {
            return Err(
                "the AppImage's release key is no longer delegated: download the current release"
                    .to_string(),
            );
        }
        if manifest.delegation.expires - now > MAX_DELEGATION_LIFETIME {
            return Err(format!(
                "the AppImage's release key is delegated for more than {} days",
                MAX_DELEGATION_LIFETIME / 86_400
            ));
        }
        if let Some(prev) = &previous
            && manifest.delegation.serial < prev.delegation
        {
            return Err(format!(
                "the AppImage was signed by a release key that was replaced (delegation {} \
                 before {})",
                manifest.delegation.serial, prev.delegation
            ));
        }
        let image_len = embedded.image_len;
        let hash = hash_prefix(&file, image_len)?;
        let release = manifest
            .release_of(Kind::AppImage, image_len, &hash)
            .ok_or("the AppImage is not a release its manifest lists: it was changed after it was signed")?;
        if let Some(prev) = &previous
            && release.version <= version(&prev.version)?
        {
            return Err(format!(
                "the AppImage is version {}, and {} is installed: only a newer release is installed",
                release.version, prev.version
            ));
        }
        let unpacked = unpack(host, staging, &file, image_len, &release.version)?;
        let new_state = match &previous {
            Some(prev) => State {
                version: release.version.to_string(),
                installed: now,
                delegation: prev.delegation.max(manifest.delegation.serial),
                ..prev.clone()
            },
            None => State {
                version: release.version.to_string(),
                installed: now,
                seen: None,
                delegation: manifest.delegation.serial,
                checked: None,
                error: None,
                newest: None,
            },
        };
        let warnings = install::place(
            host,
            staging,
            &unpacked,
            previous.as_ref(),
            Some(mode),
            &new_state,
        )?;
        Ok((
            Outcome::Installed {
                version: release.version.to_string(),
                from: previous.map(|p| p.version),
            },
            warnings,
        ))
    })
}

/// Fetches and checks the release manifest: signed under `source.root`, for this
/// architecture, current at `now`, not older than `last`, and delegated with a serial
/// of at least `delegation_floor` (the highest seen, also in AppImages installed since
/// `last`, or before any manifest was fetched).
pub fn fetch_manifest(
    source: &Source,
    net: &dyn Net,
    last: Option<&Seen>,
    delegation_floor: u64,
    now: i64,
) -> Result<(Manifest, Seen), String> {
    let bytes = net.get(&source.url, MAX_MANIFEST as u64)?;
    let signature = net.get(&format!("{}.sig", source.url), SIGNATURE_LEN as u64)?;
    let refuse = |e: releases::ManifestError| format!("refusing the release manifest: {e}");
    let manifest = releases::open(&bytes, &signature, &source.root).map_err(refuse)?;
    let seen = Seen::of(&manifest, crate::sha256(&bytes));
    // Every build follows the stable channel.
    releases::check_fresh(
        &manifest,
        &seen.sha256,
        last,
        source.arch,
        releases::Channel::Stable,
        now,
    )
    .map_err(refuse)?;
    if manifest.delegation.serial < delegation_floor {
        return Err(format!(
            "refusing the release manifest: its release key's delegation has serial {}, \
             older than serial {delegation_floor} seen before: that key was replaced",
            manifest.delegation.serial
        ));
    }
    Ok((manifest, seen))
}

/// Checks for a newer release and installs it, at `now`. With `timer`, only in the
/// silent mode (the systemd timer's run); without, in any mode (the user asked).
pub fn update(
    host: &Host<'_>,
    source: &Source,
    net: &dyn Net,
    now: i64,
    timer: bool,
) -> Result<(Outcome, Vec<String>), String> {
    let previous = install::read_state(&host.layout)?.ok_or_else(|| {
        format!(
            "{} was not installed by this updater: a package manager updates it",
            host.layout.opt().display()
        )
    })?;
    let mode = install::read_mode(&host.layout)?;
    if timer && mode != Mode::Silent {
        return Ok((Outcome::NotSilent { mode }, Vec::new()));
    }
    let mut state = previous.clone();
    state.checked = Some(now);
    let (manifest, seen) = match fetch_manifest(
        source,
        net,
        previous.seen.as_ref(),
        previous.delegation,
        now,
    ) {
        Ok(found) => found,
        Err(e) => {
            state.error = Some(e.clone());
            install::write_state(host, &state)?;
            return Err(e);
        }
    };
    state.seen = Some(seen);
    state.delegation = state.delegation.max(manifest.delegation.serial);
    state.error = None;
    state.newest = Some(manifest.newest().version.to_string());
    install::write_state(host, &state)?;

    let installed = version(&previous.version)?;
    let newest = manifest.newest();
    if newest.version <= installed {
        return Ok((
            Outcome::UpToDate {
                version: previous.version,
            },
            Vec::new(),
        ));
    }
    let artifact = newest
        .artifacts
        .iter()
        .find(|a| a.kind == Kind::AppImage)
        .ok_or_else(|| format!("release {} has no AppImage", newest.version))?;
    let result = staged(host, |staging| {
        let path = staging.image();
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        let url = source.file_url(&newest.version, &artifact.file);
        let len = net.get_to(&url, artifact.size + MAX_EMBEDDED_TRAILER as u64, &mut out)?;
        drop(out);
        if len < artifact.size {
            return Err(format!(
                "{} is {len} bytes, not the {} the manifest lists",
                artifact.file, artifact.size
            ));
        }
        let file = FileSource::new(
            fs::File::open(&path).map_err(|e| format!("cannot open {}: {e}", path.display()))?,
        )
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        if hash_prefix(&file, artifact.size)? != artifact.sha256 {
            return Err(format!(
                "{} does not match the SHA-256 the manifest lists: it was changed or damaged",
                artifact.file
            ));
        }
        let unpacked = unpack(host, staging, &file, artifact.size, &newest.version)?;
        let new_state = State {
            version: newest.version.to_string(),
            installed: now,
            ..state.clone()
        };
        install::place(host, staging, &unpacked, Some(&previous), None, &new_state)
    });
    match result {
        Ok(warnings) => Ok((
            Outcome::Installed {
                version: newest.version.to_string(),
                from: Some(previous.version),
            },
            warnings,
        )),
        Err(e) => {
            state.error = Some(e.clone());
            let _ = install::write_state(host, &state);
            Err(e)
        }
    }
}

/// Changes the update mode of the updater's own installation.
pub fn set_mode(host: &Host<'_>, mode: Mode) -> Result<(), String> {
    if install::read_state(&host.layout)?.is_none() {
        return Err(format!(
            "{} was not installed by this updater",
            host.layout.opt().display()
        ));
    }
    install::write_mode(host, mode)
}

#[cfg(test)]
mod tests;
