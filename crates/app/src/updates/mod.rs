//! The update check: once a day the browser fetches the project's signed release
//! manifest (`package::releases`, `docs/adr/0056-distribution-and-updates.md`) and tells
//! the user when a newer release exists, and more firmly when this copy is older than a
//! release's minimum (a security fix).
//!
//! It never downloads or runs a release: installing is the package manager's job, or a
//! root-owned installer's, which checks the files itself. Every install kind, a
//! package manager's included, is only told (notify-only): the notice says how to
//! update this kind of copy ([`install_kind`]), and a developer build shows none and
//! makes no request.
//!
//! The check is off in a build without the release root key and the manifest's
//! address ([`RELEASE_ROOT_KEY`], [`RELEASE_MANIFEST_URL`]); such a build makes no
//! request at all. Once configured it is on by default and the user can turn
//! it off (Settings, Privacy; `docs/privacy.md`). Each check is two plain HTTPS GET
//! requests (the manifest and its signature), outside Chromium's network stack: no
//! cookie, no user agent, no referrer, no version, nothing about the user or this copy
//! beyond what the URL itself names (the channel and architecture, one manifest each).
//!
//! The manifest is hostile input until its signatures verify ([`check`]): the root key
//! compiled in signs the delegation to the release key, which signs the manifest. What
//! makes a manifest the last accepted (its serial, hash and delegation serial, [`Seen`])
//! is kept in the profile's state and enforced whatever becomes of the manifest, so an
//! older or revoked one is refused with a warning and changes nothing. When no manifest
//! could be accepted for [`STALE_AFTER`], the user is told once, since a host or network
//! that withholds manifests would otherwise hide a release silently. All of this lives
//! in the user's profile, which programs running as the user can write: they can hide
//! the notices; checks that such programs cannot undo need a root-owned installer.

pub mod install;

use package::key::PublicKey;
use package::releases::{Advice, Arch, Channel, MAX_MANIFEST, Manifest, Seen};
use package::version::Version;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Component, Path};
use std::sync::OnceLock;
use std::time::Duration;

/// The project's offline Ed25519 release root key, as 64 hex digits, which signs the
/// delegation to the release key (`package::releases::Delegation`); `None` keeps
/// the update check off (no request is made). See
/// `docs/adr/0056-*` and `maintainer release delegate`.
pub const RELEASE_ROOT_KEY: Option<&str> =
    Some("ea5209265885e32febbe807d800e8ee4864e3e93fffd2d2caa8cf7bdf8e197cf");
/// The release channel this build follows, chosen when it is built (ADR 0077):
/// `NYZURI_CHANNEL`, `stable` when unset, `beta` or `nightly`; `build.rs` refuses any
/// other value. A copy never changes channel; another channel is another build.
pub const CHANNEL_NAME: &str = env!("NYZURI_BUILD_CHANNEL");

/// Where this architecture's signed release manifest for this build's channel is
/// fetched from (its signature at the same URL with `.sig` added); HTTPS. `None` keeps
/// the update check off. Written out whole so that the release script can find it in
/// the executable.
pub const RELEASE_MANIFEST_URL: Option<&str> = Some(concat!(
    "https://updates.uqlock.com/",
    env!("NYZURI_BUILD_CHANNEL"),
    "/x86_64/manifest.json"
));

/// The release channel this build follows ([`CHANNEL_NAME`]).
pub fn channel() -> Result<Channel, String> {
    Channel::from_name(CHANNEL_NAME).ok_or_else(|| {
        format!("the update check is off: this build's release channel {CHANNEL_NAME:?} is unknown")
    })
}

/// This copy's version, compared with the manifest's releases.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The first check waits this long after the browser started (plus [`JITTER`]), so it
/// never competes with the start, and a short session makes no request.
pub const FIRST_DELAY: Duration = Duration::from_secs(10 * 60);
/// Time between checks; also the least time since the last check (kept in the
/// profile) before the first check of a run.
pub const PERIOD: Duration = Duration::from_secs(24 * 60 * 60);
/// Up to this much is added at random to each delay, so that copies started at the
/// same time do not all ask at once.
pub const JITTER: Duration = Duration::from_secs(60 * 60);
/// When no manifest could be accepted for this long (checks failing or refused), the
/// user is told. With a manifest's longest lifetime (14 days) a host serving an old
/// manifest hides a release for at most 28 days before the user hears of it.
pub const STALE_AFTER: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Longest a fetch may take, connection included.
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// The directory of the update check's files, in the profile.
const DIR: &str = "updates";
/// The last manifest accepted and its signature, inside [`DIR`].
const MANIFEST_FILE: &str = "releases.json";
const SIGNATURE_FILE: &str = "releases.json.sig";
/// When the last check ran, the last manifest accepted and what the user was told,
/// inside [`DIR`].
const STATE_FILE: &str = "state.json";

/// How this copy was installed, which says how it is updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    /// In `/opt/<name>/`, where the `.deb`, `.rpm` and AUR packages install it.
    System,
    /// Running from an AppImage.
    AppImage,
    /// Cargo's output directory: a developer's build.
    Developer,
    /// Anywhere else, such as the release tarball unpacked by hand.
    Other,
}

impl InstallKind {
    /// What the user does to update this copy; `None` for a developer build, which is
    /// never told.
    pub fn how_to_update(self) -> Option<&'static str> {
        match self {
            InstallKind::System => Some(
                "Update it with your system's updater (the software center, apt, dnf or \
                 your AUR helper).",
            ),
            InstallKind::AppImage => {
                Some("Download the new AppImage and use it in place of this one.")
            }
            InstallKind::Other => Some("Replace this copy with the new release's files."),
            InstallKind::Developer => None,
        }
    }

    fn from_name(name: &str) -> Option<InstallKind> {
        match name {
            "system" => Some(InstallKind::System),
            "appimage" => Some(InstallKind::AppImage),
            "developer" => Some(InstallKind::Developer),
            "other" => Some(InstallKind::Other),
            _ => None,
        }
    }
}

/// How the executable at `exe` (absolute, links resolved) was installed: from an
/// AppImage when `APPIMAGE` and `APPDIR` are set and `exe` is inside `APPDIR` (the
/// AppImage runtime sets both); a system install in `/opt/<name>/`; a developer build
/// in Cargo's `target/<profile>/` or `target/<triple>/<profile>/`; otherwise
/// [`InstallKind::Other`]. Only the notice's wording depends on it, so environment
/// variables the user can set are good enough.
pub fn install_kind(exe: &Path, appimage: Option<&OsStr>, appdir: Option<&OsStr>) -> InstallKind {
    if let (Some(image), Some(dir)) = (appimage, appdir)
        && !image.is_empty()
        && !dir.is_empty()
        && Path::new(dir).is_absolute()
        && exe.starts_with(dir)
    {
        return InstallKind::AppImage;
    }
    let Some(dir) = exe.parent() else {
        return InstallKind::Other;
    };
    if dir == Path::new("/opt").join(crate::system::profile::APP_DIR_NAME) {
        return InstallKind::System;
    }
    let names: Vec<&OsStr> = dir
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let in_target =
        |back: usize| names.len() > back && names[names.len() - 1 - back] == OsStr::new("target");
    // `target/<profile>`, or `target/<triple>/<profile>` when cross-compiling.
    if in_target(1) || in_target(2) {
        InstallKind::Developer
    } else {
        InstallKind::Other
    }
}

/// [`install_kind`] of this process: its executable and environment. Read before CEF
/// starts, in the browser process.
pub fn detect_install_kind() -> InstallKind {
    match std::env::current_exe() {
        Ok(exe) => install_kind(
            &exe,
            std::env::var_os("APPIMAGE").as_deref(),
            std::env::var_os("APPDIR").as_deref(),
        ),
        Err(e) => {
            eprintln!(
                "warning: cannot tell where the browser's executable is ({e}); an update \
                 notice will say to replace this copy"
            );
            InstallKind::Other
        }
    }
}

/// Where the manifest comes from and how often it is checked.
#[derive(Debug, Clone)]
pub struct Source {
    /// The manifest's URL; its signature is at the same URL with `.sig` added.
    pub url: String,
    /// The root key compiled in, which signs every manifest's delegation.
    pub root: PublicKey,
    /// This copy's architecture: manifests for another are refused.
    pub arch: Arch,
    /// The channel this copy follows ([`CHANNEL_NAME`]): manifests of another are refused.
    pub channel: Channel,
    /// Refuse anything but HTTPS (always, except for the end-to-end test's source).
    pub https_only: bool,
    pub first_delay: Duration,
    pub period: Duration,
    pub jitter: Duration,
    /// How long without an accepted manifest before the user is told.
    pub stale_after: Duration,
    /// The install kind to assume instead of the detected one (the test's source).
    pub kind: Option<InstallKind>,
}

/// Set by [`use_test_source`] before the browser starts.
static TEST_SOURCE: OnceLock<Source> = OnceLock::new();

impl Source {
    /// The configured source: `Ok(None)` while neither the key nor the URL is set; an
    /// error if only one is, if they do not parse, or if the project builds no release
    /// for this architecture.
    pub fn configured() -> Result<Option<Source>, String> {
        Source::from_config(RELEASE_ROOT_KEY, RELEASE_MANIFEST_URL)
    }

    fn from_config(key: Option<&str>, url: Option<&str>) -> Result<Option<Source>, String> {
        let (key, url) = match (key, url) {
            (None, None) => return Ok(None),
            (Some(key), Some(url)) => (key, url),
            _ => {
                return Err(
                    "the update check is off: only one of the release root key and the \
                     manifest URL is configured"
                        .to_string(),
                );
            }
        };
        let root = PublicKey::from_hex(key).map_err(|e| {
            format!("the update check is off: the release root key is refused: {e}")
        })?;
        if !url.starts_with("https://") {
            return Err(format!(
                "the update check is off: the manifest URL {url} is not HTTPS"
            ));
        }
        Ok(Some(Source {
            url: url.to_string(),
            root,
            arch: this_arch()?,
            channel: channel()?,
            https_only: true,
            first_delay: FIRST_DELAY,
            period: PERIOD,
            jitter: JITTER,
            stale_after: STALE_AFTER,
            kind: None,
        }))
    }

    /// The source in use: the end-to-end test's, if set, otherwise the configured one.
    pub fn current() -> Result<Option<Source>, String> {
        match TEST_SOURCE.get() {
            Some(source) => Ok(Some(source.clone())),
            None => Source::configured(),
        }
    }

    /// Parses the end-to-end test's source,
    /// `<manifest URL>|<root key in hex>|<period in ms>|<stale after, in ms>|<install
    /// kind>`: plain HTTP allowed, the first check one period after the start and then
    /// every period, no jitter, the user told after the given time without an accepted
    /// manifest, and the given install kind (`system`, `appimage`, `developer` or
    /// `other`).
    pub fn test(value: &str) -> Result<Source, String> {
        let usage = "--test-update-check needs <manifest URL>|<root key hex>|<period ms>|\
                     <stale ms>|<install kind>";
        let parts: Vec<&str> = value.split('|').collect();
        let [url, key, period, stale, kind] = parts.as_slice() else {
            return Err(usage.to_string());
        };
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(usage.to_string());
        }
        let root = PublicKey::from_hex(key).map_err(|e| format!("{usage}: {e}"))?;
        let millis = |text: &str, what: &str| {
            text.parse::<u64>()
                .ok()
                .filter(|ms| (100..=86_400_000).contains(ms))
                .map(Duration::from_millis)
                .ok_or_else(|| format!("{usage}: the {what} is not 100 to 86400000 ms"))
        };
        let period = millis(period, "period")?;
        let stale_after = millis(stale, "stale time")?;
        let kind =
            InstallKind::from_name(kind).ok_or_else(|| format!("{usage}: unknown install kind"))?;
        Ok(Source {
            url: url.to_string(),
            root,
            arch: this_arch()?,
            channel: channel()?,
            https_only: false,
            first_delay: period,
            period,
            jitter: Duration::ZERO,
            stale_after,
            kind: Some(kind),
        })
    }
}

/// Uses the end-to-end test's source (`--test-update-check`, refused on the real
/// profile by `guard::check_switches`).
pub fn use_test_source(value: &str) -> Result<(), String> {
    let source = Source::test(value)?;
    TEST_SOURCE
        .set(source)
        .map_err(|_| "the update source is already set".to_string())
}

/// The host (with its port, if any) of `url`, as the settings name it.
pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())]
}

/// This copy's architecture among those the project builds releases for.
fn this_arch() -> Result<Arch, String> {
    Arch::from_name(std::env::consts::ARCH).ok_or_else(|| {
        format!(
            "the update check is off: the project builds no release for {}",
            std::env::consts::ARCH
        )
    })
}

/// This copy's version.
pub fn running_version() -> Result<Version, String> {
    Version::parse(VERSION).map_err(|why| format!("this copy's version {VERSION} {why}"))
}

/// Up to the source's jitter, from `random`.
fn jitter(source: &Source, random: u64) -> Duration {
    let ms = source.jitter.as_millis() as u64;
    if ms == 0 {
        Duration::ZERO
    } else {
        Duration::from_millis(random % ms)
    }
}

/// How long to wait before the first check of a run, at `now` (seconds since the
/// epoch): the first delay, or longer if the last check was less than a period ago;
/// plus jitter from `random`. A last check in the future (a clock set back) counts
/// as one a period ago at most.
pub fn first_delay(now: i64, last_checked: Option<i64>, source: &Source, random: u64) -> Duration {
    let period = source.period.as_secs() as i64;
    let since = last_checked.map_or(period, |t| (now - t).clamp(0, period));
    let until_due = Duration::from_secs((period - since) as u64);
    until_due.max(source.first_delay) + jitter(source, random)
}

/// How long to wait after a check before the next one: a period plus jitter.
pub fn next_delay(source: &Source, random: u64) -> Duration {
    source.period + jitter(source, random)
}

/// What the update check keeps between runs, besides the manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    /// When the last check ran, successful or not (seconds since the epoch).
    pub checked: Option<i64>,
    /// The newest release the user was told about, so that a newer release is shown
    /// once rather than every day.
    pub announced: Option<String>,
    /// The last manifest accepted: no older one is accepted after it, even when the
    /// stored manifest expired or is gone.
    pub seen: Option<Seen>,
    /// Since when no manifest was accepted: when the last one was, or when a check
    /// first failed if none was since the check was turned on.
    pub fresh: Option<i64>,
    /// The user was told that no manifest could be accepted since `fresh`.
    #[serde(default)]
    pub stale_told: bool,
}

impl State {
    /// Records a check at `now` that accepted the manifest `seen`.
    pub fn accepted(&mut self, now: i64, seen: Seen) {
        self.checked = Some(now);
        self.seen = Some(seen);
        self.fresh = Some(now);
        self.stale_told = false;
    }

    /// Records a check at `now` that failed or was refused, and returns whether the user
    /// is now to be told that no manifest was accepted for `stale_after`: once per
    /// such stretch.
    pub fn failed(&mut self, now: i64, stale_after: Duration) -> bool {
        self.checked = Some(now);
        let since = *self.fresh.get_or_insert(now);
        let stale = now.saturating_sub(since) >= stale_after.as_secs() as i64;
        let tell = stale && !self.stale_told;
        self.stale_told |= stale;
        tell
    }

    /// Restarts the stale clock: the check was turned on again, so time it was off does
    /// not count.
    pub fn restart_stale_clock(&mut self) {
        self.fresh = None;
        self.stale_told = false;
    }
}

/// Reads the state from the profile at `profile`: the default when there is none.
pub fn read_state(profile: &Path) -> Result<State, String> {
    let path = profile.join(DIR).join(STATE_FILE);
    match std::fs::read(&path) {
        Ok(bytes) if bytes.len() <= 4096 => {
            serde_json::from_slice(&bytes).map_err(|e| format!("ignoring {}: {e}", path.display()))
        }
        Ok(_) => Err(format!(
            "ignoring {}: it is larger than 4096 bytes",
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Writes the state into the profile at `profile`.
pub fn write_state(profile: &Path, state: &State) -> Result<(), String> {
    let json =
        serde_json::to_vec(state).map_err(|e| format!("cannot encode the update state: {e}"))?;
    write_file(&profile.join(DIR), STATE_FILE, &json)
}

/// The stored manifest of the profile at `profile`, if one is stored and still opens
/// with the root key `root`, with what makes it the last accepted one. One that no
/// longer opens is returned as an error, to be reported and ignored.
pub fn read_stored(profile: &Path, root: &PublicKey) -> Result<Option<(Manifest, Seen)>, String> {
    let dir = profile.join(DIR);
    let read = |name: &str| match std::fs::read(dir.join(name)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", dir.join(name).display())),
    };
    let (Some(bytes), Some(signature)) = (read(MANIFEST_FILE)?, read(SIGNATURE_FILE)?) else {
        return Ok(None);
    };
    let manifest = package::releases::open(&bytes, &signature, root)
        .map_err(|e| format!("ignoring the stored release manifest: {e}"))?;
    let seen = Seen::of(&manifest, sha256(&bytes));
    Ok(Some((manifest, seen)))
}

/// The stored manifest ([`read_stored`]) that may be shown before the first check:
/// only while it is current at `now` and for `channel`. A profile last used by a copy
/// of another channel keeps that channel's manifest, whose releases are not this
/// copy's to announce.
pub fn current_stored(
    stored: Option<(Manifest, Seen)>,
    channel: Channel,
    now: i64,
) -> Option<(Manifest, Seen)> {
    stored.filter(|(m, _)| m.expires > now && m.channel == channel)
}

/// Fetches the manifest and its signature through `fetch`, checks them against the
/// source's root key, its architecture, its channel and the `last` manifest accepted at `now`
/// (seconds since the epoch), and stores them in the profile at `profile`. Nothing is
/// stored when anything is refused.
pub fn check(
    profile: &Path,
    source: &Source,
    last: Option<&Seen>,
    now: i64,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<(Manifest, Seen), String> {
    let bytes = fetch(&source.url)?;
    let signature = fetch(&format!("{}.sig", source.url))?;
    let refuse =
        |e: package::releases::ManifestError| format!("refusing the release manifest: {e}");
    let manifest = package::releases::open(&bytes, &signature, &source.root).map_err(refuse)?;
    let seen = Seen::of(&manifest, sha256(&bytes));
    package::releases::check_fresh(
        &manifest,
        &seen.sha256,
        last,
        source.arch,
        source.channel,
        now,
    )
    .map_err(refuse)?;
    let dir = profile.join(DIR);
    write_file(&dir, SIGNATURE_FILE, &signature)?;
    write_file(&dir, MANIFEST_FILE, &bytes)?;
    Ok((manifest, seen))
}

/// What the user is told about a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The newest release.
    pub version: String,
    /// Its release notes (an `https` URL the manifest's checks accepted).
    pub notes: String,
    /// This copy is older than a release's minimum: it has a security problem.
    pub required: bool,
    /// What the user does to update.
    pub how: &'static str,
}

/// What `manifest` means for this copy (version `running`, installed as `kind`), given
/// the release the user was last told about (`announced`): the notice to show, if
/// any, and the release to record as told. A newer release is shown once; a required
/// update every time; a developer build never.
pub fn notice(
    manifest: &Manifest,
    running: &Version,
    kind: InstallKind,
    announced: Option<&str>,
) -> Option<Notice> {
    let how = kind.how_to_update()?;
    let (release, required) = match manifest.advice(running) {
        Advice::UpToDate => return None,
        Advice::Newer(release) => (release, false),
        Advice::Required(release) => (release, true),
    };
    let version = release.version.to_string();
    if !required && announced == Some(version.as_str()) {
        return None;
    }
    Some(Notice {
        version,
        notes: release.notes.clone(),
        required,
        how,
    })
}

/// Fetches `url` with nothing but the request line and `Host`: no user agent, no
/// `Accept` or `Accept-Encoding`, no cookie, no redirect followed; HTTPS unless
/// `https_only` is false (the test's source). Blocking: run it on a worker thread.
pub fn fetch(url: &str, https_only: bool) -> Result<Vec<u8>, String> {
    use ureq::config::AutoHeaderValue;
    if https_only && !url.starts_with("https://") {
        return Err(format!("refusing {url}: not HTTPS"));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(FETCH_TIMEOUT))
        .https_only(https_only)
        .max_redirects(0)
        .user_agent(AutoHeaderValue::None)
        .accept(AutoHeaderValue::None)
        .accept_encoding(AutoHeaderValue::None)
        .build()
        .into();
    agent
        .get(url)
        .call()
        .map_err(|e| format!("cannot download {url}: {e}"))?
        .body_mut()
        .with_config()
        .limit(MAX_MANIFEST as u64)
        .read_to_vec()
        .map_err(|e| format!("cannot read {url}: {e}"))
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, dir.join(name))
        .map_err(|e| format!("cannot rename {}: {e}", tmp.display()))
}

#[cfg(test)]
mod tests;
