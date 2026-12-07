//! The browser's side of the update check (`updates`): when it runs, the setting that
//! turns it off, and what the window shows.
//!
//! Checks run on short-lived worker threads, started by a UI-thread task scheduled for
//! when the next check is due (a day after the last, never sooner than a delay after
//! the start, with jitter); files are read and written on those threads only. The
//! setting is read again when the task fires and when the result arrives, so turning it
//! off stops every request that has not started. A newer release is shown once, in a
//! quiet sheet in the sidebar; an update this copy must take (below a release's
//! minimum) is shown after every check and at every start, until this copy is updated.
//! When no manifest could be accepted for `Source::stale_after`, a sheet says so once.
//! Why a check failed or a manifest was refused is in Settings, Privacy, and on stderr.

use super::*;
use crate::updates::{self, InstallKind, Notice, Source, State};
use package::releases::{Manifest, Seen};
use package::version::Version;

/// The update check's state on the UI thread.
#[derive(Default)]
pub(super) struct UpdateCheck {
    profile: std::path::PathBuf,
    /// The user's setting (`Settings::update_check`).
    pub(super) enabled: bool,
    kind: Option<InstallKind>,
    /// Where the manifest comes from; `None` when the check cannot run (`off` says why).
    source: Option<Source>,
    running: Option<Version>,
    off: Option<String>,
    /// The stored state was read and the first check scheduled.
    loaded: bool,
    state: State,
    /// The last manifest accepted, while it is current.
    manifest: Option<(Manifest, Seen)>,
    /// Why the last check failed, if it did.
    error: Option<String>,
    checking: bool,
    /// Raised when the setting changes, so a scheduled check of before does nothing.
    generation: u32,
    notice: Option<Notice>,
    /// No manifest was accepted for too long: why the last check failed.
    stale: Option<String>,
}

/// The update check as Settings, Privacy shows it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiUpdates {
    /// The check can run in this copy: the release key and the manifest's address are
    /// configured, and it is not a developer build.
    available: bool,
    /// The user's setting.
    enabled: bool,
    /// Why the check cannot run, when it cannot.
    off: Option<String>,
    /// The host the manifest is fetched from, when the check can run.
    host: Option<String>,
    /// This copy's version, the release channel it follows and how it was installed.
    version: &'static str,
    channel: &'static str,
    kind: Option<InstallKind>,
    /// The newest release the last accepted manifest lists.
    newest: Option<String>,
    /// When the last check ran (seconds since the epoch).
    #[cfg_attr(test, ts(type = "number | null"))]
    checked: Option<i64>,
    /// Why the last check failed or its manifest was refused.
    error: Option<String>,
}

/// The sheet telling the user that no current release manifest could be had.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiUpdateStale {
    /// Since when no manifest was accepted (seconds since the epoch).
    #[cfg_attr(test, ts(type = "number"))]
    since: i64,
    /// Why the last check failed.
    why: String,
}

/// The sheet telling the user about a release.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiUpdateNotice {
    /// The newest release, and this copy's version.
    version: String,
    running: &'static str,
    /// The release notes' address (an `https` URL of a public host).
    notes: String,
    /// This copy has a security problem the release fixes.
    required: bool,
    /// What the user does to update this copy.
    pub(super) how: &'static str,
}

impl UiUpdateNotice {
    /// This copy has a security problem the release fixes.
    pub(super) fn required(&self) -> bool {
        self.required
    }
}

impl UpdateCheck {
    pub(super) fn ui(&self) -> UiUpdates {
        UiUpdates {
            available: self.source.is_some(),
            enabled: self.enabled,
            off: self.off.clone(),
            host: self
                .source
                .as_ref()
                .map(|s| updates::host_of(&s.url).to_string()),
            version: updates::VERSION,
            channel: updates::CHANNEL_NAME,
            kind: self.kind,
            newest: self
                .manifest
                .as_ref()
                .map(|(m, _)| m.newest().version.to_string()),
            checked: self.state.checked,
            error: self.error.clone(),
        }
    }

    pub(super) fn notice_ui(&self) -> Option<UiUpdateNotice> {
        let notice = self.notice.as_ref().filter(|_| self.enabled)?;
        Some(UiUpdateNotice {
            version: notice.version.clone(),
            running: updates::VERSION,
            notes: notice.notes.clone(),
            required: notice.required,
            how: notice.how,
        })
    }

    pub(super) fn stale_ui(&self) -> Option<UiUpdateStale> {
        let why = self.stale.as_ref().filter(|_| self.enabled)?;
        Some(UiUpdateStale {
            since: self.state.fresh.unwrap_or_default(),
            why: why.clone(),
        })
    }
}

/// Seconds since the epoch.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A random number for the jitter; without randomness the delays have none.
fn random() -> u64 {
    let mut bytes = [0u8; 8];
    match getrandom::fill(&mut bytes) {
        Ok(()) => u64::from_le_bytes(bytes),
        Err(e) => {
            eprintln!(
                "warning: no randomness for the update check's timing ({e}); it runs without jitter"
            );
            0
        }
    }
}

/// UI thread, at start: sets the check up for the profile at `profile`, with the
/// user's setting `enabled` and the install kind detected before CEF started. Nothing
/// is read or requested unless the check can run; then the stored state is read on a
/// worker thread, which schedules the first check.
pub(super) fn start(profile: std::path::PathBuf, enabled: bool, detected: InstallKind) {
    let source = Source::current();
    let kind = match &source {
        Ok(Some(s)) => s.kind.unwrap_or(detected),
        _ => detected,
    };
    let running = updates::running_version();
    // Why the check cannot run, and whether that is a fault worth a warning.
    let usable = match (source, running) {
        (Err(e), _) => Err((e, true)),
        (Ok(None), _) => Err((
            "Off in this build: no release key is configured, so no update check is made"
                .to_string(),
            false,
        )),
        (Ok(Some(_)), _) if kind == InstallKind::Developer => Err((
            "Off in a developer build: it makes no update check".to_string(),
            false,
        )),
        (Ok(Some(_)), Err(e)) => Err((format!("the update check is off: {e}"), true)),
        (Ok(Some(source)), Ok(running)) => Ok((source, running)),
    };
    with_shell(|s| {
        let u = &mut s.updates;
        u.profile = profile.clone();
        u.enabled = enabled;
        u.kind = Some(kind);
    });
    let (source, running) = match usable {
        Ok(usable) => usable,
        Err((why, fault)) => {
            if fault {
                eprintln!("warning: {why}");
            }
            with_shell(|s| s.updates.off = Some(why));
            return;
        }
    };
    if source.kind.is_some() {
        eprintln!(
            "warning: --test-update-check: release manifests come from {} and are checked with a test key",
            source.url
        );
    }
    let root = source.root;
    with_shell(|s| {
        s.updates.source = Some(source);
        s.updates.running = Some(running);
    });
    let spawned = std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            let state = updates::read_state(&profile).unwrap_or_else(|e| {
                eprintln!("warning: {e}");
                State::default()
            });
            let stored = updates::read_stored(&profile, &root).unwrap_or_else(|e| {
                eprintln!("warning: {e}");
                None
            });
            to_ui(Box::new(move || loaded(state, stored)));
        });
    if let Err(e) = spawned {
        eprintln!("error: cannot start the update check's thread: {e}; no update check is made");
    }
}

/// UI thread: the stored state and manifest were read. A required update the stored
/// manifest (still current, and of this copy's channel) names is shown again; then the
/// first check is scheduled. The stored manifest stands for the last one accepted if the
/// state lost it, expired or not, so that no older manifest is accepted after it.
fn loaded(mut state: State, stored: Option<(Manifest, Seen)>) {
    if state.seen.is_none() {
        state.seen = stored.as_ref().map(|(_, seen)| *seen);
    }
    let show = with_shell(|s| {
        let u = &mut s.updates;
        let current = u
            .source
            .as_ref()
            .and_then(|source| updates::current_stored(stored, source.channel, now_secs()));
        let notice = match (&current, &u.running, u.kind) {
            (Some((m, _)), Some(running), Some(kind)) => {
                updates::notice(m, running, kind, state.announced.as_deref()).filter(|n| n.required)
            }
            _ => None,
        };
        u.manifest = current;
        u.state = state;
        u.loaded = true;
        let show = notice.is_some() && u.enabled;
        u.notice = notice;
        show
    });
    if show {
        push_state();
    }
    schedule_first();
}

/// Schedules the first check of a run, or of the check turned on again.
fn schedule_first() {
    let scheduled = with_shell(|s| {
        let u = &s.updates;
        let source = u.source.as_ref().filter(|_| u.enabled && u.loaded)?;
        let delay = updates::first_delay(now_secs(), u.state.checked, source, random());
        Some((u.generation, delay))
    });
    if let Some((generation, delay)) = scheduled {
        schedule(CheckTask::new(generation), delay.as_millis() as i64);
    }
}

/// How long a check that finds another still running waits before trying again: longer
/// than a fetch may take (`updates::fetch`'s timeout).
const BUSY_RETRY_MS: i64 = 60_000;

wrap_task! {
    struct CheckTask {
        generation: u32,
    }

    impl Task {
        fn execute(&self) {
            run_check(self.generation);
        }
    }
}

/// UI thread: runs a check on a worker thread if the setting is still on and nothing
/// changed since it was scheduled.
fn run_check(generation: u32) {
    let job = with_shell(|s| {
        let u = &mut s.updates;
        if generation != u.generation || !u.enabled {
            return Ok(None);
        }
        if u.checking {
            return Err(());
        }
        let (Some(source), Some(running), Some(kind)) =
            (u.source.clone(), u.running.clone(), u.kind)
        else {
            return Ok(None);
        };
        u.checking = true;
        Ok(Some((
            u.profile.clone(),
            source,
            running,
            kind,
            u.state.clone(),
        )))
    });
    let (profile, source, running, kind, mut state) = match job {
        Ok(Some(job)) => job,
        Ok(None) => return,
        Err(()) => {
            // A check started before the setting was turned off and on again is still
            // running, and its result schedules nothing (its generation is old): try
            // again once it has had time to end.
            schedule(CheckTask::new(generation), BUSY_RETRY_MS);
            return;
        }
    };
    let spawned = std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            let now = now_secs();
            let https_only = source.https_only;
            let result = updates::check(&profile, &source, state.seen.as_ref(), now, &|url| {
                updates::fetch(url, https_only)
            });
            let stale = match &result {
                Ok((_, seen)) => {
                    state.accepted(now, *seen);
                    false
                }
                Err(_) => state.failed(now, source.stale_after),
            };
            let notice = result
                .as_ref()
                .ok()
                .and_then(|(m, _)| updates::notice(m, &running, kind, state.announced.as_deref()));
            if let Some(notice) = &notice {
                state.announced = Some(notice.version.clone());
            }
            if let Err(e) = updates::write_state(&profile, &state) {
                eprintln!("warning: {e}; the next start may check again sooner");
            }
            to_ui(Box::new(move || {
                checked(generation, result, state, notice, stale)
            }));
        });
    if let Err(e) = spawned {
        eprintln!("error: cannot start an update check: {e}");
        with_shell(|s| s.updates.checking = false);
    }
}

/// UI thread: a check ended. Its result is kept for Settings; its notice, and the
/// sheet saying that no manifest was accepted for too long (`stale`), are shown only
/// while the setting is on; the next check is scheduled unless the setting changed
/// meanwhile.
fn checked(
    generation: u32,
    result: Result<(Manifest, Seen), String>,
    state: State,
    notice: Option<Notice>,
    stale: bool,
) {
    let next = with_shell(|s| {
        let u = &mut s.updates;
        u.checking = false;
        u.state = state;
        match result {
            Ok(accepted) => {
                u.manifest = Some(accepted);
                u.error = None;
                u.stale = None;
            }
            Err(e) => {
                eprintln!("warning: update check: {e}");
                if stale && u.enabled {
                    eprintln!(
                        "warning: update check: no current release manifest since {}",
                        package::index::format_time(u.state.fresh.unwrap_or_default())
                    );
                    u.stale = Some(e.clone());
                }
                u.error = Some(e);
            }
        }
        if u.enabled && notice.is_some() {
            u.notice = notice;
        }
        let source = u.source.as_ref();
        (generation == u.generation && u.enabled)
            .then(|| source.map(|s| updates::next_delay(s, random())))
            .flatten()
    });
    push_state();
    if let Some(delay) = next {
        schedule(CheckTask::new(generation), delay.as_millis() as i64);
    }
}

/// Turns the update check on or off (Settings, Privacy). Off stops every check that
/// has not started and hides the notice; on schedules the next check as at a start.
pub(super) fn set_update_check(enabled: bool) -> Result<(), String> {
    let changed = with_shell(|s| {
        let u = &mut s.updates;
        if u.enabled == enabled {
            return false;
        }
        u.enabled = enabled;
        u.generation = u.generation.wrapping_add(1);
        if enabled {
            // Time the check was off does not count towards telling the user that no
            // manifest could be had.
            u.state.restart_stale_clock();
        } else {
            u.notice = None;
            u.stale = None;
        }
        true
    });
    if changed && enabled {
        schedule_first();
    }
    settings_changed(Setting::Privacy)
}

/// Checks now (Settings, "Check now"), whatever the schedule said; the next check is
/// scheduled from this one. A check scheduled before does nothing (its generation is
/// old).
pub(super) fn check_now() -> Result<(), String> {
    let generation = with_shell(|s| {
        let u = &mut s.updates;
        if !u.enabled {
            return Err("the update check is off (Settings, Privacy)".to_string());
        }
        if u.source.is_none() {
            return Err(u
                .off
                .clone()
                .unwrap_or_else(|| "the update check cannot run".to_string()));
        }
        u.generation = u.generation.wrapping_add(1);
        Ok(u.generation)
    })?;
    run_check(generation);
    Ok(())
}

/// Hides the update notice (or the sheet saying no manifest could be had) until the
/// next check or start shows it again.
pub(super) fn dismiss_update_notice() -> Result<(), String> {
    with_shell(|s| {
        s.updates.notice = None;
        s.updates.stale = None;
    });
    push_state();
    Ok(())
}

type Job = Box<dyn FnOnce() + Send>;

wrap_task! {
    struct OnUi {
        job: Arc<Mutex<Option<Job>>>,
    }

    impl Task {
        fn execute(&self) {
            let job = self.job.lock().ok().and_then(|mut j| j.take());
            if let Some(job) = job {
                job();
            }
        }
    }
}

fn to_ui(job: Job) {
    let mut task = OnUi::new(Arc::new(Mutex::new(Some(job))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot hand the update check's result to the UI thread");
    }
}
