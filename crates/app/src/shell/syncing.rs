//! Settings, Sync (ADR 0057, `docs/sync.md`): connecting storage, turning sync on or
//! joining a group, the rounds' triggers, and applying what other devices synced.
//!
//! The rounds run on the `sync` thread (`syncing::worker`), which asks the vault's
//! thread to open and seal every file; nothing runs while the sync keyring is locked,
//! and the settings say so. A round starts after a synced setting changed (once the
//! changes settle), every few minutes, when the keyring is unlocked and when the user
//! asks. Its records are applied here, through the same setters the settings use, and
//! only if nothing synced changed while it ran: otherwise the next round, which carries
//! that change, applies them.
//!
//! Open tabs (`syncing::tabs`), when the user turned them on, are not settings: this
//! device's are captured when a round starts, and a round runs once they have stayed
//! changed for a while; the other devices' are kept here for the history sheet and are
//! never applied to the windows.

use super::*;
use crate::input::vim::VimMap;
use crate::syncing::records::{self, Choices};
use crate::syncing::worker::{self, Control, Outcome, RoundError, Worker};
use crate::ui::commands::{SecretText, SyncAction};
use ::sync::{Connection, Kind, Local};
use std::collections::BTreeSet;
use std::sync::mpsc;
use vault::{KeyringId, Zeroizing};

/// How long synced settings must stay unchanged before a round carries them.
const SETTLE_MS: i64 = 3_000;
/// How often a round runs while sync is on and unlocked.
const PERIOD_MS: i64 = 5 * 60 * 1000;
/// How long after a round another one runs when a change arrived meanwhile.
const AGAIN_MS: i64 = 1_000;
/// How long after the open tabs changed a round carries them: tabs change all the time,
/// and the storage should not get a file for each.
const TABS_SETTLE_MS: i64 = 30_000;
/// Longest the browser waits at exit for a round in progress.
const FINISH_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
/// Longest device name.
const MAX_NAME_CHARS: usize = 64;

/// Sync as the UI thread knows it.
#[derive(Default)]
pub(super) struct SyncShell {
    /// What the user chose to sync (kept in the settings file).
    pub(super) choices: Choices,
    /// The sync keyring, when sync is set up (`keys::Event::SyncKeyring`).
    pub(super) keyring: Option<KeyringId>,
    setup: Setup,
    busy: Option<Busy>,
    last_sync: Option<u64>,
    error: Option<String>,
    /// What rounds reported that the user must see, until dismissed.
    alerts: Vec<String>,
    /// What the last round reported that needs no action.
    notes: Vec<String>,
    devices: Vec<worker::Device>,
    /// Counts changes of the synced records; a round's records are applied only if it
    /// is the same as when the round started.
    generation: u64,
    /// The synced records when they last changed.
    last_local: Option<Local>,
    /// Records are being applied: their saves are not changes of this device.
    applying: bool,
    /// A round was asked for while one ran.
    again: bool,
    /// A round waits for the changes to settle.
    settling: bool,
    started: bool,
    /// A short name of the storage, without secrets, once a round reached it: what the
    /// upload menu offers files from.
    storage: Option<crate::syncing::storage::Label>,
    /// The end-to-end test's switch, for the upload menu's requests too.
    pub(super) allow_http_loopback: bool,
    /// This device's open tabs as the last round carried them (`None`: tabs off).
    last_tabs: Option<serde_json::Value>,
    /// The other devices' open tabs, from the last round, while tabs sync.
    remote_tabs: Vec<worker::RemoteTabs>,
}

/// Where setting sync up is.
#[derive(Default)]
enum Setup {
    #[default]
    None,
    /// The storage is being checked.
    Connecting(Connection),
    /// The storage holds no group: sync can be turned on.
    New(Connection),
    /// The storage holds a group: it can be joined with its recovery code.
    Join {
        connection: Connection,
        copy: Vec<u8>,
    },
    /// The recovery code is being checked.
    Joining {
        connection: Connection,
        copy: Vec<u8>,
    },
    /// The vault card creates the sync keyring.
    Creating,
}

/// What the `sync` thread is doing for the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "SyncBusy"))]
#[serde(rename_all = "snake_case")]
pub(super) enum Busy {
    Round,
    Upload,
    Stop,
}

/// Which step of Settings, Sync shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(super) enum SyncPhase {
    /// Nothing set up: connect storage.
    Off,
    Connecting,
    /// Connected storage without a group: turn sync on.
    New,
    /// Connected storage with a group: join it.
    Join,
    Joining,
    /// The vault card is open.
    Creating,
    /// Sync is set up.
    On,
}

/// A device of the group as the settings list it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSyncDevice {
    id: String,
    name: String,
    this: bool,
    /// When its newest file was written, ms since the epoch (its own clock).
    last_seen: Option<f64>,
}

/// Settings, Sync as the UI page shows it: sent only while the settings are open.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSync<'a> {
    phase: SyncPhase,
    busy: Option<Busy>,
    /// The storage being set up, without its password.
    connection: Option<String>,
    /// The sync keyring is locked: sync is paused.
    locked: bool,
    choices: Choices,
    /// When the last round ended, ms since the epoch.
    last_sync: Option<f64>,
    error: Option<&'a str>,
    alerts: &'a [String],
    notes: &'a [String],
    devices: Vec<UiSyncDevice>,
    /// A name for this device to start from.
    suggested_name: String,
}

pub(super) fn ui_sync(s: &Shell) -> UiSync<'_> {
    let y = &s.sync;
    let (phase, connection) = match &y.setup {
        Setup::Connecting(c) => (SyncPhase::Connecting, Some(c.describe())),
        Setup::New(c) => (SyncPhase::New, Some(c.describe())),
        Setup::Join { connection, .. } => (SyncPhase::Join, Some(connection.describe())),
        Setup::Joining { connection, .. } => (SyncPhase::Joining, Some(connection.describe())),
        Setup::Creating => (SyncPhase::Creating, None),
        Setup::None if y.keyring.is_some() => (SyncPhase::On, None),
        Setup::None => (SyncPhase::Off, None),
    };
    UiSync {
        phase,
        busy: y.busy,
        connection,
        locked: y
            .keyring
            .is_some_and(|id| !passwords::keyring_unlocked(s, id)),
        choices: y.choices,
        last_sync: y.last_sync.map(|t| t as f64),
        error: y.error.as_deref(),
        alerts: &y.alerts,
        notes: &y.notes,
        devices: y
            .devices
            .iter()
            .map(|d| UiSyncDevice {
                id: d.id.to_string(),
                name: d.name.clone(),
                this: d.this,
                last_seen: d.last_ms.map(|t| t as f64),
            })
            .collect(),
        suggested_name: host_name().unwrap_or_else(|| "This computer".to_string()),
    }
}

/// The computer's name, to suggest as the device's.
fn host_name() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is valid for writes of its length, which is passed; the call
        // writes at most that many bytes and reads nothing.
        let r = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if r != 0 {
            return None;
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        let name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
        (!name.is_empty()).then_some(name)
    }
    #[cfg(not(unix))]
    None
}

/// Milliseconds since the epoch on the wall clock; 0 if the clock is before it.
pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

static CONTROLS: Mutex<Option<mpsc::Sender<Control>>> = Mutex::new(None);

/// Starts the `sync` thread and the periodic rounds. `allow_http_loopback`: the
/// end-to-end test's switch (`--sync-allow-http-loopback`, throwaway profiles only).
pub(super) fn start(allow_http_loopback: bool) {
    if allow_http_loopback {
        eprintln!(
            "warning: --sync-allow-http-loopback: sync may use WebDAV over plain http to loopback addresses"
        );
    }
    let (sender, receiver) = mpsc::channel::<Control>();
    let started = std::thread::Builder::new()
        .name("sync".into())
        .spawn(move || {
            let worker = Worker::new(
                Box::new(passwords::submit_sync),
                Box::new(now_ms),
                allow_http_loopback,
            );
            worker.serve(receiver, to_ui);
        });
    match started {
        Ok(_) => {
            if let Ok(mut controls) = CONTROLS.lock() {
                *controls = Some(sender);
            }
            with_shell(|s| {
                s.sync.started = true;
                s.sync.allow_http_loopback = allow_http_loopback;
            });
            schedule_periodic();
        }
        Err(e) => eprintln!("error: cannot start the sync thread: {e}; sync cannot run"),
    }
}

fn control(control: Control) -> Result<(), String> {
    CONTROLS
        .lock()
        .ok()
        .and_then(|c| c.as_ref().map(|c| c.send(control).is_ok()))
        .filter(|sent| *sent)
        .map(|_| ())
        .ok_or_else(|| "the sync thread is not running".to_string())
}

/// Waits a little for a round in progress, at exit.
pub fn finish_sync() {
    let (done, finished) = mpsc::channel();
    if control(Control::Flush { done }).is_ok() && finished.recv_timeout(FINISH_WAIT).is_err() {
        eprintln!(
            "warning: a sync round did not end within {} s; the next start repeats it",
            FINISH_WAIT.as_secs()
        );
    }
}

wrap_task! {
    struct SyncOutcomeTask {
        // Taken when the task runs.
        outcome: Arc<Mutex<Option<Outcome>>>,
    }

    impl Task {
        fn execute(&self) {
            let outcome = self.outcome.lock().ok().and_then(|mut o| o.take());
            if let Some(outcome) = outcome {
                arrived(outcome);
            }
        }
    }
}

fn to_ui(outcome: Outcome) {
    let mut task = SyncOutcomeTask::new(Arc::new(Mutex::new(Some(outcome))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot hand the sync thread's result to the UI thread");
    }
}

wrap_task! {
    struct SyncRoundTask {
        // Whether this is the periodic round, which schedules the next one.
        periodic: bool,
        // Whether this is the round after the changes settled.
        settled: bool,
    }

    impl Task {
        fn execute(&self) {
            if self.settled {
                with_shell(|s| s.sync.settling = false);
            }
            round_now();
            if self.periodic {
                schedule_periodic();
            }
        }
    }
}

fn schedule_round(delay_ms: i64, periodic: bool, settled: bool) {
    let mut task = SyncRoundTask::new(periodic, settled);
    if post_delayed_task(ThreadId::UI, Some(&mut task), delay_ms) != 1 {
        eprintln!("error: cannot schedule a sync round");
    }
}

fn schedule_periodic() {
    schedule_round(PERIOD_MS, true, false);
}

/// The kinds the user's choices sync.
fn kinds(s: &Shell) -> BTreeSet<Kind> {
    s.sync.choices.kinds()
}

/// Called by every save of the settings: a change of a synced record starts a round
/// once the changes settle.
pub(super) fn settings_saved() {
    let schedule = with_shell(|s| {
        if s.sync.applying || s.sync.keyring.is_none() {
            return false;
        }
        let local = records::local(&current_settings(s), &kinds(s));
        if s.sync.last_local.as_ref() == Some(&local) {
            return false;
        }
        s.sync.last_local = Some(local);
        s.sync.generation += 1;
        !std::mem::replace(&mut s.sync.settling, true)
    });
    if schedule {
        schedule_round(SETTLE_MS, false, true);
    }
}

/// This device's open tabs as its record's value, while the user syncs them.
fn own_tabs(s: &Shell) -> Option<serde_json::Value> {
    if !s.sync.choices.tabs {
        return None;
    }
    let (workspaces, groups, tabs) = session_restore::facts(s);
    match crate::syncing::tabs::encode(&crate::syncing::tabs::capture(&workspaces, &groups, &tabs))
    {
        Ok(value) => Some(value),
        Err(e) => {
            eprintln!("error: sync: {e}");
            None
        }
    }
}

thread_local! {
    // UI thread only: a check of the open tabs is scheduled.
    static TABS_SCHEDULED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The windows changed (called by `push_state`, which may run while the shell is
/// borrowed: nothing here borrows it). Once the tabs have had time to settle, a round
/// carries them if they changed and the user syncs them.
pub(super) fn tabs_changed() {
    if !TABS_SCHEDULED.with(|s| s.replace(true)) {
        let mut task = SyncTabsTask::new();
        if post_delayed_task(ThreadId::UI, Some(&mut task), TABS_SETTLE_MS) != 1 {
            TABS_SCHEDULED.with(|s| s.set(false));
            eprintln!("error: cannot schedule sending the open tabs");
        }
    }
}

wrap_task! {
    struct SyncTabsTask {}

    impl Task {
        fn execute(&self) {
            TABS_SCHEDULED.with(|s| s.set(false));
            let changed = with_shell(|s| {
                s.sync.choices.tabs
                    && s.sync.keyring.is_some()
                    && own_tabs(s) != s.sync.last_tabs
            });
            if changed {
                round_now();
            }
        }
    }
}

/// The other devices' open tabs as the history sheet shows them.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiRemoteTabs {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"remote_tabs\""))]
    kind: &'static str,
    /// Sync is on and the user syncs open tabs.
    on: bool,
    devices: Vec<UiRemoteDevice>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiRemoteDevice {
    /// The device's id, to tell devices with the same name apart.
    id: String,
    /// Its name; empty when it has not said one yet.
    name: String,
    /// When its newest file was written, ms since the epoch (its own clock).
    last_seen: Option<f64>,
    /// Why its tabs are not shown: its record breaks a rule of the format.
    error: Option<String>,
    workspaces: Vec<UiRemoteWorkspace>,
    /// Tabs it did not send (too many or too long).
    more: u32,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiRemoteWorkspace {
    name: String,
    tabs: Vec<UiRemoteTab>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiRemoteTab {
    url: String,
    title: String,
    pinned: bool,
    group: Option<UiRemoteGroup>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiRemoteGroup {
    name: String,
    color: crate::workspace::spaces::Color,
}

/// Sends window `w`'s UI page the other devices' open tabs, by workspace.
pub(super) fn list_remote_tabs(w: WindowId) -> Result<(), String> {
    let message = with_shell(|s| {
        let on = s.sync.choices.tabs && s.sync.keyring.is_some();
        let devices = s
            .sync
            .remote_tabs
            .iter()
            .filter(|_| on)
            .map(|remote| {
                let mut device = UiRemoteDevice {
                    id: remote.device.to_string(),
                    name: remote.name.clone(),
                    last_seen: remote.last_ms.map(|t| t as f64),
                    error: None,
                    workspaces: Vec::new(),
                    more: 0,
                };
                match &remote.tabs {
                    Ok(tabs) => {
                        device.more = tabs.more;
                        device.workspaces = tabs
                            .workspaces
                            .iter()
                            .enumerate()
                            .map(|(i, name)| UiRemoteWorkspace {
                                name: name.clone(),
                                tabs: tabs
                                    .tabs
                                    .iter()
                                    .filter(|t| t.workspace == i)
                                    .map(|t| UiRemoteTab {
                                        url: t.url.clone(),
                                        title: t.title.clone(),
                                        pinned: t.pinned,
                                        group: t.group.and_then(|g| tabs.groups.get(g)).map(|g| {
                                            UiRemoteGroup {
                                                name: g.name.clone(),
                                                color: g.color,
                                            }
                                        }),
                                    })
                                    .collect(),
                            })
                            .filter(|w| !w.tabs.is_empty())
                            .collect();
                    }
                    Err(e) => {
                        device.error = Some(format!("Its open tabs were not shown: {e}."));
                    }
                }
                device
            })
            .collect();
        UiRemoteTabs {
            kind: "remote_tabs",
            on,
            devices,
        }
    });
    send_to_ui(w, &message);
    Ok(())
}

/// The storage the upload menu can take a file from: the sync connection's, while sync
/// is set up and its keyring unlocked, once a round reached it.
pub(super) fn remote_storage(s: &Shell) -> Option<crate::syncing::storage::Label> {
    let y = &s.sync;
    let unlocked = y
        .keyring
        .is_some_and(|id| passwords::keyring_unlocked(s, id));
    (unlocked && matches!(y.setup, Setup::None))
        .then(|| y.storage.clone())
        .flatten()
}

/// Starts a round if sync is set up and unlocked, or after the one running.
fn round_now() {
    let ready = with_shell(|s| {
        let y = &s.sync;
        let unlocked = y
            .keyring
            .is_some_and(|id| passwords::keyring_unlocked(s, id));
        if !unlocked || !y.started || !matches!(y.setup, Setup::None) {
            return None;
        }
        if s.sync.busy.is_some() {
            s.sync.again = true;
            return None;
        }
        s.sync.busy = Some(Busy::Round);
        let kinds = kinds(s);
        let local = records::local(&current_settings(s), &kinds);
        s.sync.last_local = Some(local.clone());
        let tabs = own_tabs(s);
        s.sync.last_tabs = tabs.clone();
        Some((local, kinds, s.sync.generation, tabs))
    });
    let Some((local, kinds, generation, tabs)) = ready else {
        return;
    };
    if let Err(e) = control(Control::Round {
        local,
        kinds,
        generation,
        tabs,
    }) {
        with_shell(|s| {
            s.sync.busy = None;
            s.sync.error = Some(passwords::capitalized(&e));
        });
    }
    push_state();
}

/// The vault's thread created the sync keyring: a new group's copy goes to the
/// storage first; a joined group syncs at once.
pub(super) fn created(keyring: KeyringId, upload: Option<Vec<u8>>) {
    with_shell(|s| {
        s.sync.keyring = Some(keyring);
        s.sync.setup = Setup::None;
        s.sync.error = None;
        s.sync.last_local = None;
    });
    match upload {
        Some(bytes) => {
            with_shell(|s| s.sync.busy = Some(Busy::Upload));
            if let Err(e) = control(Control::Upload { bytes }) {
                with_shell(|s| {
                    s.sync.busy = None;
                    s.sync.error = Some(passwords::capitalized(&e));
                });
            }
        }
        None => round_now(),
    }
    push_state();
}

/// Which keyring sync uses, from the vault's thread.
pub(super) fn keyring_known(keyring: Option<KeyringId>) {
    let changed = with_shell(|s| {
        let changed = s.sync.keyring != keyring;
        s.sync.keyring = keyring;
        if keyring.is_none() {
            s.sync.devices.clear();
            s.sync.last_sync = None;
            s.sync.last_local = None;
            s.sync.storage = None;
            s.sync.last_tabs = None;
            s.sync.remote_tabs.clear();
        }
        changed
    });
    if changed {
        push_state();
    }
}

/// Keyrings were unlocked: the sync keyring's unlock starts a round.
pub(super) fn keyrings_unlocked(opened: &[KeyringId]) {
    if with_shell(|s| s.sync.keyring.is_some_and(|id| opened.contains(&id))) {
        round_now();
    }
}

/// What the `sync` thread did, on the UI thread.
fn arrived(outcome: Outcome) {
    match outcome {
        Outcome::Probed(result) => with_shell(|s| {
            let Setup::Connecting(connection) = std::mem::take(&mut s.sync.setup) else {
                return;
            };
            match result {
                Ok(probe) => {
                    s.sync.error = None;
                    s.sync.setup = match probe.copy {
                        None => Setup::New(connection),
                        Some(copy) => Setup::Join { connection, copy },
                    };
                }
                Err(e) => {
                    eprintln!("warning: sync: cannot connect: {e}");
                    s.sync.error = Some(format!("Cannot connect: {e}."));
                }
            }
        }),
        Outcome::Uploaded(result) => {
            with_shell(|s| s.sync.busy = None);
            match result {
                Ok(()) => round_now(),
                Err(e) => {
                    eprintln!("warning: sync: cannot write the group's keyring: {e}");
                    with_shell(|s| {
                        s.sync.error = Some(format!(
                            "Sync was not turned on: the storage did not take its first file: {e}."
                        ));
                        s.sync.busy = Some(Busy::Stop);
                    });
                    // The keyring nobody else can join is not kept.
                    if let Err(e) = control(Control::Stop { delete_data: false }) {
                        eprintln!("error: {e}");
                    }
                }
            }
        }
        Outcome::Round { generation, result } => round_arrived(generation, result),
        Outcome::Confirmed(result) => {
            if let Err(e) = result {
                eprintln!("warning: sync: {e}");
                with_shell(|s| s.sync.error = Some(passwords::capitalized(&e)));
            }
        }
        Outcome::Stopped {
            delete_data,
            result,
        } => with_shell(|s| {
            s.sync.busy = None;
            match result {
                Ok(()) => {
                    s.sync.keyring = None;
                    s.sync.storage = None;
                    s.sync.last_tabs = None;
                    s.sync.remote_tabs.clear();
                    s.sync.devices.clear();
                    s.sync.alerts.clear();
                    s.sync.notes.clear();
                    s.sync.last_sync = None;
                    s.sync.last_local = None;
                    if delete_data {
                        s.sync.error = None;
                    }
                }
                Err(e) => {
                    eprintln!("warning: sync: cannot stop: {e}");
                    s.sync.error = Some(format!("Sync was not stopped: {e}."));
                }
            }
        }),
    }
    push_state();
}

fn round_arrived(generation: u64, result: Result<Box<worker::Done>, RoundError>) {
    with_shell(|s| s.sync.busy = None);
    match result {
        Ok(done) => {
            let (names, again) = with_shell(|s| {
                let names: Vec<(::sync::DeviceId, String)> = done
                    .devices
                    .iter()
                    .map(|d| (d.id, d.name.clone()))
                    .collect();
                (names, s.sync.generation != generation)
            });
            let (alerts, notes) = report_words(&done.report, &names);
            for alert in &alerts {
                eprintln!("warning: sync: {alert}");
            }
            if !alerts.is_empty() {
                with_shell(|s| {
                    s.notices.push(
                        Level::Security,
                        Topic::Passwords,
                        format!("Sync: {}", alerts[0].trim_end_matches('.')),
                    )
                });
            }
            let mut warnings = Vec::new();
            if again {
                // Something synced changed while the round ran: the next round carries
                // it, and applies what this one brought then.
                with_shell(|s| s.sync.again = true);
            } else {
                warnings = apply(&done.records, &done.kinds);
                let actual = with_shell(|s| records::local(&current_settings(s), &done.kinds));
                with_shell(|s| s.sync.last_local = Some(actual.clone()));
                if let Err(e) = control(Control::Confirm {
                    actual,
                    kinds: done.kinds.clone(),
                }) {
                    eprintln!("error: {e}");
                }
            }
            with_shell(|s| {
                s.sync.last_sync = Some(now_ms());
                s.sync.error = None;
                s.sync.devices = done.devices;
                s.sync.remote_tabs = if s.sync.choices.tabs {
                    done.remote_tabs
                } else {
                    Vec::new()
                };
                s.sync.storage = Some(done.storage);
                s.sync.alerts.extend(alerts);
                s.sync.notes = notes;
                s.sync.notes.extend(warnings);
            });
        }
        Err(RoundError::Locked | RoundError::NotSetUp) => {}
        Err(e) => {
            eprintln!("warning: sync: {e}");
            with_shell(|s| s.sync.error = Some(passwords::capitalized(&format!("{e}."))));
        }
    }
    if with_shell(|s| std::mem::take(&mut s.sync.again)) {
        schedule_round(AGAIN_MS, false, false);
    }
}

/// What a round's report says, in words: what the user must see, and what needs no
/// action.
fn report_words(
    report: &::sync::Report,
    names: &[(::sync::DeviceId, String)],
) -> (Vec<String>, Vec<String>) {
    let name = |id: &::sync::DeviceId| {
        names.iter().find(|(d, _)| d == id).map_or_else(
            || format!("device {}", &id.to_string()[..8]),
            |(_, n)| format!("“{n}”"),
        )
    };
    let list = |ids: &std::collections::BTreeSet<::sync::DeviceId>| {
        ids.iter().map(name).collect::<Vec<_>>().join(", ")
    };
    let mut alerts = Vec::new();
    if !report.damaged.is_empty() {
        alerts.push(format!(
            "{} synced {} could not be opened or did not verify (damaged, or changed by someone without the key); {} not applied.",
            report.damaged.len(),
            if report.damaged.len() == 1 { "file" } else { "files" },
            if report.damaged.len() == 1 { "it was" } else { "they were" },
        ));
    }
    if report.foreign > 0 {
        alerts.push(format!(
            "{} {} in the sync folder belong to another sync group and were ignored.",
            report.foreign,
            if report.foreign == 1 { "file" } else { "files" },
        ));
    }
    if !report.rollback.is_empty() {
        alerts.push(format!(
            "The storage went back to an older state for {}: newer files are missing (restored from a backup, or removed). Nothing older was applied.",
            list(&report.rollback)
        ));
    }
    if !report.forked.is_empty() {
        alerts.push(format!(
            "{} wrote two different versions of the same change; the second was not applied.",
            list(&report.forked)
        ));
    }
    if !report.key_changed.is_empty() {
        alerts.push(format!(
            "Files in the name of {} were signed with another key and were not applied.",
            list(&report.key_changed)
        ));
    }
    if report.impostor {
        alerts.push(
            "A file in the sync folder claims to come from this device, which did not write it; it was not applied."
                .to_string(),
        );
    }
    let mut notes = Vec::new();
    for (id, missing) in &report.waiting {
        notes.push(format!(
            "Waiting for {missing} earlier {} from {} before applying its newer ones.",
            if *missing == 1 { "file" } else { "files" },
            name(id)
        ));
    }
    if !report.ahead.is_empty() {
        notes.push(format!(
            "The clock of {} is more than an hour ahead of this one; its changes wait until the clocks agree.",
            list(&report.ahead)
        ));
    }
    if report.skipped > 0 {
        notes.push(format!(
            "{} synced {} from a newer version of the browser {} ignored.",
            report.skipped,
            if report.skipped == 1 {
                "change"
            } else {
                "changes"
            },
            if report.skipped == 1 { "was" } else { "were" },
        ));
    }
    (alerts, notes)
}

/// Applies synced records through the settings' own setters; returns what could not
/// be used.
fn apply(
    projection: &std::collections::BTreeMap<
        ::sync::Key,
        std::collections::BTreeMap<String, ::sync::Register>,
    >,
    kinds: &BTreeSet<Kind>,
) -> Vec<String> {
    let before = with_shell(|s| current_settings(s));
    let (next, mut warnings) = records::apply(&before, projection, kinds);
    if next == before {
        return warnings;
    }
    with_shell(|s| s.sync.applying = true);
    let mut failed = |what: &str, e: String| warnings.push(format!("{what} was not applied: {e}"));
    if next.compact != before.compact
        && let Err(e) = set_compact(next.compact)
    {
        failed("the sidebar's width", e);
    }
    if next.address_bar != before.address_bar
        && let Err(e) = set_address_bar(next.address_bar)
    {
        failed("the address bar's place", e);
    }
    if next.sidebar_side != before.sidebar_side
        && let Err(e) = set_sidebar_side(next.sidebar_side)
    {
        failed("the sidebar's side", e);
    }
    if next.new_tab_position != before.new_tab_position
        && let Err(e) = set_new_tab_position(next.new_tab_position)
    {
        failed("the new tab row's place", e);
    }
    if next.link_tabs != before.link_tabs
        && let Err(e) = set_link_tabs(next.link_tabs)
    {
        failed("where links open", e);
    }
    if next.address_colours != before.address_colours
        && let Err(e) = set_address_colours(next.address_colours)
    {
        failed("the address's colours", e);
    }
    if next.custom_engines != before.custom_engines || next.search != before.search {
        with_shell(|s| {
            s.custom_engines = next.custom_engines.clone();
            if search::engine(next.search, &s.custom_engines).is_some() {
                s.search = next.search;
            }
        });
    }
    if next.restore_session != before.restore_session
        && let Err(e) = session_restore::set_mode(next.restore_session)
    {
        failed("when tabs are restored", e);
    }
    if next.caret_browsing != before.caret_browsing
        && let Err(e) = set_caret_browsing(next.caret_browsing)
    {
        failed("caret browsing", e);
    }
    if next.light != before.light
        && let Err(e) = set_theme(next.light)
    {
        failed("light or dark", e);
    }
    if next.follow_system != before.follow_system
        && let Err(e) = set_follow_system_theme(next.follow_system)
    {
        failed("following the system's theme", e);
    }
    if next.follow_system_contrast != before.follow_system_contrast
        && let Err(e) = set_follow_system_contrast(next.follow_system_contrast)
    {
        failed("following the system's contrast", e);
    }
    if next.theme != before.theme || next.theme_overrides != before.theme_overrides {
        with_shell(|s| {
            s.theme = next.theme.clone();
            s.theme_overrides = next.theme_overrides.clone();
        });
        // A theme not installed here is kept and shows as the default, as in the
        // settings file; one installed must fit the overrides.
        let installed = with_shell(|s| looks::find(&s.themes, &next.theme).is_some());
        if installed && let Some(refusal) = theme_refusal(&next.theme) {
            with_shell(|s| {
                s.theme = before.theme.clone();
                s.theme_overrides = before.theme_overrides.clone();
            });
            failed("the synced theme", refusal);
        }
        apply_look();
        rearrange_everywhere();
    }
    with_shell(|s| {
        if next.shortcuts != before.shortcuts {
            s.keymap = Keymap::restore(&next.shortcuts).0;
        }
        if next.gestures != before.gestures {
            s.gestures = Gestures::restore(&next.gestures).0;
        }
        if next.vim_keys != before.vim_keys {
            s.vim = VimMap::restore(&next.vim_keys).0;
        }
        if next.bookmarks != before.bookmarks {
            s.bookmarks = next.bookmarks.clone();
        }
        if next.bookmark_folders != before.bookmark_folders {
            s.bookmark_folders = next.bookmark_folders.clone();
        }
    });
    if next.vim_mode != before.vim_mode
        && let Err(e) = set_vim_mode(next.vim_mode)
    {
        failed("Vim mode", e);
    }
    save_settings();
    with_shell(|s| s.sync.applying = false);
    push_state();
    for warning in &warnings {
        eprintln!("warning: sync: {warning}");
    }
    warnings
}

/// Settings, Sync: what the user did.
pub(super) fn run(w: WindowId, action: SyncAction) -> Result<(), String> {
    let result = act(w, action);
    if let Err(e) = &result {
        with_shell(|s| s.sync.error = Some(passwords::capitalized(&format!("{e}."))));
    }
    push_state();
    result
}

fn act(w: WindowId, action: SyncAction) -> Result<(), String> {
    match action {
        SyncAction::ChooseFolder { path } => match path {
            Some(path) => {
                if !with_shell(|s| s.throwaway) {
                    return Err(
                        "a folder path is taken only on throwaway profiles; choose the folder instead"
                            .to_string(),
                    );
                }
                connect(Connection::Folder { path })
            }
            None => open_folder_chooser(w),
        },
        SyncAction::ConnectWebDav {
            url,
            user,
            password,
        } => connect(Connection::WebDav {
            url: url.trim().to_string(),
            user: user.trim().to_string(),
            password: Zeroizing::new(password.into_secret().as_str().to_string()),
        }),
        SyncAction::Cancel => {
            with_shell(|s| {
                s.sync.setup = Setup::None;
                s.sync.error = None;
            });
            Ok(())
        }
        SyncAction::TurnOn { name } => {
            let name = device_name(&name)?;
            let connection = with_shell(|s| match std::mem::take(&mut s.sync.setup) {
                Setup::New(connection) => Some(connection),
                other => {
                    s.sync.setup = other;
                    None
                }
            })
            .ok_or("connect a storage without synced data first")?;
            passwords::submit_sync(crate::passwords::keys::SyncJob::Begin { connection, name })?;
            with_shell(|s| {
                s.sync.setup = Setup::Creating;
                s.sync.error = None;
            });
            create_keyring(w)
        }
        SyncAction::Join { name, code } => join(w, &name, code),
        SyncAction::SetChoices { choices } => {
            let tabs_changed = with_shell(|s| {
                let changed = s.sync.choices.tabs != choices.tabs;
                s.sync.choices = choices;
                if !choices.tabs {
                    s.sync.remote_tabs.clear();
                }
                changed && s.sync.keyring.is_some()
            });
            save_settings();
            // Open tabs are no setting: turned on, this device's go out and the others'
            // come in; turned off, this device's record is deleted from the group.
            if tabs_changed {
                round_now();
            }
            Ok(())
        }
        SyncAction::SyncNow => {
            if with_shell(|s| s.sync.keyring.is_none()) {
                return Err("sync is not on".into());
            }
            round_now();
            Ok(())
        }
        SyncAction::Unlock => {
            let id = with_shell(|s| s.sync.keyring).ok_or("sync is not on")?;
            passwords::unlock_sync(w, id, Box::new(round_now))
        }
        SyncAction::DismissAlerts => {
            with_shell(|s| s.sync.alerts.clear());
            Ok(())
        }
        SyncAction::Stop { delete_data } => {
            if with_shell(|s| s.sync.busy == Some(Busy::Stop)) {
                return Ok(());
            }
            with_shell(|s| {
                s.sync.busy = Some(Busy::Stop);
                s.sync.error = None;
            });
            control(Control::Stop { delete_data }).inspect_err(|_| {
                with_shell(|s| s.sync.busy = None);
            })
        }
    }
}

/// The device name the user typed, checked.
fn device_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("give this device a name the other devices will show".into());
    }
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(format!(
            "a device name has at most {MAX_NAME_CHARS} characters and no control characters"
        ));
    }
    Ok(name.to_string())
}

fn connect(connection: Connection) -> Result<(), String> {
    if with_shell(|s| s.sync.keyring.is_some()) {
        return Err("sync is on already; stop it to connect other storage".into());
    }
    with_shell(|s| {
        s.sync.setup = Setup::Connecting(connection.clone());
        s.sync.error = None;
    });
    control(Control::Probe { connection }).inspect_err(|_| {
        with_shell(|s| s.sync.setup = Setup::None);
    })
}

fn open_folder_chooser(w: WindowId) -> Result<(), String> {
    let host = with_shell(|s| s.win(w).ui_browser.clone())
        .and_then(|b| b.host())
        .ok_or("the browser's interface has no host to show a folder chooser")?;
    let mut callback = SyncFolderChosen::new();
    // An empty list, never none: libcef reads the list without checking for null (its
    // C++ wrapper always passes one), and a null list crashed the browser.
    let mut no_filters = CefStringList::new();
    host.run_file_dialog(
        FileDialogMode::OPEN_FOLDER,
        Some(&CefString::from("Choose the folder to sync through")),
        None,
        Some(&mut no_filters),
        Some(&mut callback),
    );
    Ok(())
}

wrap_run_file_dialog_callback! {
    struct SyncFolderChosen {}

    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            let picked = file_paths.and_then(|list| {
                let raw: *mut sys::_cef_string_list_t = list.into();
                CefStringList::from(raw).into_iter().next()
            });
            if let Some(path) = picked {
                if let Err(e) = connect(Connection::Folder { path }) {
                    with_shell(|s| s.sync.error = Some(passwords::capitalized(&format!("{e}."))));
                }
                push_state();
            }
        }
    }
}

fn create_keyring(w: WindowId) -> Result<(), String> {
    passwords::create_sync_keyring(w, Box::new(|| {})).inspect_err(|_| {
        with_shell(|s| s.sync.setup = Setup::None);
    })
}

fn join(w: WindowId, name: &str, code: SecretText) -> Result<(), String> {
    let name = device_name(name)?;
    let (connection, copy) = with_shell(|s| match std::mem::take(&mut s.sync.setup) {
        Setup::Join { connection, copy } => {
            s.sync.setup = Setup::Joining {
                connection: connection.clone(),
                copy: copy.clone(),
            };
            Some((connection, copy))
        }
        other => {
            s.sync.setup = other;
            None
        }
    })
    .ok_or("connect the storage that holds the synced data first")?;
    with_shell(|s| s.sync.error = None);
    passwords::submit_sync(crate::passwords::keys::SyncJob::Begin { connection, name })?;
    passwords::join_sync(
        copy,
        code,
        Box::new(move |result| {
            let back = with_shell(|s| match std::mem::take(&mut s.sync.setup) {
                Setup::Joining { connection, copy } => Some(Setup::Join { connection, copy }),
                other => {
                    s.sync.setup = other;
                    None
                }
            });
            let Some(back) = back else { return };
            match result {
                Ok(()) => {
                    with_shell(|s| s.sync.setup = Setup::Creating);
                    if let Err(e) = create_keyring(w) {
                        with_shell(|s| {
                            s.sync.error = Some(passwords::capitalized(&format!("{e}.")))
                        });
                    }
                }
                Err(e) => {
                    let text = match e {
                        crate::passwords::keys::Failure::Wrong { .. } => {
                            "That recovery code does not open the synced data. Check it and try again.".to_string()
                        }
                        e => passwords::capitalized(&format!("{e}.")),
                    };
                    with_shell(|s| {
                        s.sync.setup = back;
                        s.sync.error = Some(text);
                    });
                }
            }
            push_state();
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::sync::{DeviceId, Report};

    #[test]
    fn device_names_are_checked() {
        assert_eq!(device_name("  laptop "), Ok("laptop".to_string()));
        assert!(device_name("   ").is_err());
        assert!(device_name(&"x".repeat(65)).is_err());
        assert!(device_name("a\nb").is_err());
    }

    #[test]
    fn every_alarming_finding_is_said_and_quiet_ones_are_notes() {
        let a = DeviceId::from_bytes([1; 16]);
        let report = Report {
            damaged: vec![("x.nls".into(), "signature".into())],
            foreign: 2,
            rollback: [a].into(),
            forked: [a].into(),
            key_changed: [a].into(),
            impostor: true,
            ..Report::default()
        };
        assert!(report.alarming());
        let (alerts, notes) = report_words(&report, &[(a, "desktop".into())]);
        assert_eq!(alerts.len(), 6, "{alerts:?}");
        assert!(notes.is_empty());
        assert!(alerts[2].contains("“desktop”"));
        let quiet = Report {
            waiting: [(a, 2)].into(),
            ahead: [a].into(),
            skipped: 1,
            replayed: 3,
            applied: 4,
            ..Report::default()
        };
        assert!(!quiet.alarming());
        let (alerts, notes) = report_words(&quiet, &[]);
        assert!(alerts.is_empty());
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].contains("device 01010101"));
    }
}
