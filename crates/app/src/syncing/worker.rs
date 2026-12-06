//! The `sync` thread: storage I/O and sync rounds (ADR 0057).
//!
//! The thread never holds a key. Every file is opened, or signed and sealed, by the
//! vault's thread through [`SyncJob`]s, which answer only while the sync keyring is
//! unlocked; locked, a round stops before its first request. The merge state is kept
//! here between rounds and saved, sealed, after each one. A round that fails part way
//! forgets the state it changed, so the next round starts again from the saved one and
//! nothing recorded is lost.
//!
//! The vault and the clock are injected, so the tests run whole rounds between devices
//! against a folder, with a vault of their own.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use ::sync::group::KEYRING_FILE;
use ::sync::{Connection, DeviceId, FileKind, Key, Kind, Local, Register, Report, State, payload};

use super::storage::{self, Storage, StorageError};
use super::tabs::{self, DeviceTabs};
use crate::passwords::keys::{Plain, SyncError, SyncJob, SyncSession};

/// Longest the thread waits for the vault's thread, which may be waiting for the user
/// (a security key's touch for another keyring).
const VAULT_WAIT: Duration = Duration::from_secs(120);

/// Hands a job to the vault's thread.
pub type Vault = Box<dyn Fn(SyncJob) -> Result<(), String> + Send>;
/// Milliseconds since the Unix epoch.
pub type Now = Box<dyn Fn() -> u64 + Send>;

/// Work for the `sync` thread.
pub enum Control {
    /// Checks `connection` before sync is set up: creates the sync folder if needed and
    /// reads the group's keyring copy if there is one.
    Probe { connection: Connection },
    /// Writes a new group's keyring copy, unless the folder has one already.
    Upload { bytes: Vec<u8> },
    /// A round with the browser's records, as they were at `generation`, and this
    /// device's open tabs (`syncing::tabs`) when `kinds` holds them.
    Round {
        local: Local,
        kinds: BTreeSet<Kind>,
        generation: u64,
        tabs: Option<serde_json::Value>,
    },
    /// What the browser holds after applying the last round's records.
    Confirm {
        actual: Local,
        kinds: BTreeSet<Kind>,
    },
    /// Stops sync on this device; with `delete_data`, deletes the synced files from the
    /// storage first.
    Stop { delete_data: bool },
    /// Answers once everything sent before has run.
    Flush { done: Sender<()> },
}

/// What a probe found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The group's keyring copy, to join with its recovery code; `None`: no group yet.
    pub copy: Option<Vec<u8>>,
}

/// A device of the group, as the settings list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    pub this: bool,
    /// When its newest file was written (its clock), ms since the epoch.
    pub last_ms: Option<u64>,
}

/// Another device's open tabs, as its record says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTabs {
    pub device: DeviceId,
    /// Its name; empty when it has no device record yet.
    pub name: String,
    /// When its newest file was written (its clock), ms since the epoch.
    pub last_ms: Option<u64>,
    /// Its tabs, or why its record was refused (`tabs::parse`).
    pub tabs: Result<DeviceTabs, String>,
}

/// A round that ran.
#[derive(Debug)]
pub struct Done {
    pub report: Report,
    /// The synced records of the round's kinds, to apply.
    pub records: BTreeMap<Key, BTreeMap<String, Register>>,
    pub kinds: BTreeSet<Kind>,
    pub devices: Vec<Device>,
    /// The other devices' open tabs, when the round's kinds hold them; by device name.
    pub remote_tabs: Vec<RemoteTabs>,
    /// How the upload menu names the storage, without secrets.
    pub storage: storage::Label,
}

/// Why a round did not run or stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoundError {
    NotSetUp,
    /// The sync keyring is locked: nothing was read or written.
    Locked,
    /// The sync folder or the group's keyring copy is gone from the storage.
    Gone,
    Failed(String),
}

impl std::fmt::Display for RoundError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RoundError::NotSetUp => f.write_str("sync is not set up"),
            RoundError::Locked => f.write_str("the sync keyring is locked"),
            RoundError::Gone => f.write_str(
                "the synced data is gone from the storage: sync was stopped from another device, or the folder was deleted",
            ),
            RoundError::Failed(e) => f.write_str(e),
        }
    }
}

impl From<SyncError> for RoundError {
    fn from(e: SyncError) -> Self {
        match e {
            SyncError::NotSetUp => RoundError::NotSetUp,
            SyncError::Locked => RoundError::Locked,
            SyncError::Failed(e) => RoundError::Failed(e),
        }
    }
}

impl From<StorageError> for RoundError {
    fn from(e: StorageError) -> Self {
        RoundError::Failed(e.to_string())
    }
}

/// What a control did, for the UI thread.
#[derive(Debug)]
pub enum Outcome {
    Probed(Result<Probe, String>),
    Uploaded(Result<(), String>),
    Round {
        generation: u64,
        result: Result<Box<Done>, RoundError>,
    },
    Confirmed(Result<(), String>),
    Stopped {
        delete_data: bool,
        result: Result<(), String>,
    },
}

/// The `sync` thread's state.
pub struct Worker {
    vault: Vault,
    now: Now,
    allow_http_loopback: bool,
    /// The merge state between rounds; `None` until loaded, and after a failure.
    state: Option<State>,
    /// The session of the last round, whose device record a confirmation adds.
    session: Option<SyncSession>,
}

impl Worker {
    pub fn new(vault: Vault, now: Now, allow_http_loopback: bool) -> Worker {
        Worker {
            vault,
            now,
            allow_http_loopback,
            state: None,
            session: None,
        }
    }

    /// Runs controls until the channel closes, handing each outcome to `out`.
    pub fn serve(mut self, controls: Receiver<Control>, out: impl Fn(Outcome)) {
        for control in controls {
            if let Some(outcome) = self.run(control) {
                out(outcome);
            }
        }
    }

    pub fn run(&mut self, control: Control) -> Option<Outcome> {
        Some(match control {
            Control::Probe { connection } => Outcome::Probed(self.probe(&connection)),
            Control::Upload { bytes } => Outcome::Uploaded(self.upload(&bytes)),
            Control::Round {
                local,
                kinds,
                generation,
                tabs,
            } => {
                let result = self.round(&local, &kinds, tabs).map(Box::new);
                if result.is_err() {
                    self.state = None;
                }
                Outcome::Round { generation, result }
            }
            Control::Confirm { actual, kinds } => {
                let result = self.confirm(&actual, &kinds);
                if result.is_err() {
                    self.state = None;
                }
                Outcome::Confirmed(result)
            }
            Control::Stop { delete_data } => {
                let result = self.stop(delete_data);
                self.state = None;
                Outcome::Stopped {
                    delete_data,
                    result,
                }
            }
            Control::Flush { done } => {
                let _ = done.send(());
                return None;
            }
        })
    }

    /// Sends `job` to the vault's thread and waits for its answer.
    fn ask<T>(&self, job: impl FnOnce(Sender<T>) -> SyncJob) -> Result<T, SyncError> {
        let (reply, answer) = mpsc::channel();
        (self.vault)(job(reply)).map_err(SyncError::Failed)?;
        answer.recv_timeout(VAULT_WAIT).map_err(|_| {
            SyncError::Failed(format!(
                "the key vault did not answer within {} s",
                VAULT_WAIT.as_secs()
            ))
        })
    }

    fn open(&self, connection: &Connection) -> Result<Box<dyn Storage>, StorageError> {
        storage::open(connection, self.allow_http_loopback)
    }

    fn probe(&self, connection: &Connection) -> Result<Probe, String> {
        let storage = self.open(connection).map_err(|e| e.to_string())?;
        storage.prepare().map_err(|e| e.to_string())?;
        let listing = storage.list().map_err(|e| e.to_string())?;
        let copy = if listing.iter().any(|n| n == KEYRING_FILE) {
            Some(storage.read(KEYRING_FILE).map_err(|e| e.to_string())?)
        } else {
            None
        };
        Ok(Probe { copy })
    }

    fn session(&self) -> Result<SyncSession, SyncError> {
        self.ask(|reply| SyncJob::Session { reply })?
    }

    fn upload(&self, bytes: &[u8]) -> Result<(), String> {
        let session = self.session().map_err(|e| e.to_string())?;
        let storage = self.open(&session.connection).map_err(|e| e.to_string())?;
        storage.prepare().map_err(|e| e.to_string())?;
        if storage
            .list()
            .map_err(|e| e.to_string())?
            .iter()
            .any(|n| n == KEYRING_FILE)
        {
            return Err(
                "another device turned sync on in this storage meanwhile; join it with its recovery code instead"
                    .into(),
            );
        }
        storage
            .write(KEYRING_FILE, bytes)
            .map_err(|e| e.to_string())
    }

    /// The merge state for `session`: kept, loaded, or new.
    fn state(&mut self, session: &SyncSession) -> Result<&mut State, RoundError> {
        let usable = |s: &State| {
            s.device == session.device && s.group == session.group && s.public == session.public
        };
        if !self.state.as_ref().is_some_and(usable) {
            let loaded = self.ask(|reply| SyncJob::LoadState { reply })??;
            let state = match loaded {
                Some(plain) => {
                    let state = State::decode(&plain.0).map_err(|e| {
                        RoundError::Failed(format!("the sync state is not readable: {e}"))
                    })?;
                    if !usable(&state) {
                        return Err(RoundError::Failed(
                            "the sync state belongs to another device or group".into(),
                        ));
                    }
                    state
                }
                None => State::new(session.device, session.public, session.group),
            };
            self.state = Some(state);
        }
        self.state
            .as_mut()
            .ok_or_else(|| RoundError::Failed("the sync state is missing".into()))
    }

    fn save_state(&mut self) -> Result<(), RoundError> {
        let state = self
            .state
            .as_ref()
            .ok_or_else(|| RoundError::Failed("the sync state is missing".into()))?;
        let plain = state
            .encode()
            .map_err(|e| RoundError::Failed(format!("cannot encode the sync state: {e}")))?;
        self.ask(|reply| SyncJob::SaveState {
            plain: Plain(vault::Zeroizing::new(plain)),
            reply,
        })??;
        Ok(())
    }

    fn round(
        &mut self,
        local: &Local,
        kinds: &BTreeSet<Kind>,
        tabs: Option<serde_json::Value>,
    ) -> Result<Done, RoundError> {
        let session = self.session()?;
        self.session = Some(session.clone());
        let mut local = with_device(local, &session);
        if let Some(value) = tabs.filter(|_| kinds.contains(&Kind::Tabs)) {
            local.push((
                Key::new(Kind::Tabs, session.device.to_string()),
                BTreeMap::from([(tabs::FIELD.to_string(), value)]),
            ));
        }
        let storage = self.open(&session.connection)?;
        let listing = match storage.list() {
            Ok(listing) => listing,
            Err(StorageError::NotFound(_)) => return Err(RoundError::Gone),
            Err(e) => return Err(e.into()),
        };
        if !listing.iter().any(|n| n == KEYRING_FILE) {
            return Err(RoundError::Gone);
        }
        let now = (self.now)();
        let names = self.state(&session)?.to_read(&listing);
        let mut files = Vec::with_capacity(names.len());
        for name in names {
            match storage.read(&name) {
                Ok(bytes) => files.push((name, bytes)),
                // Deleted since the listing (a snapshot replaced it): read next time
                // if it comes back.
                Err(StorageError::NotFound(_)) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let opened = self.ask(|reply| SyncJob::Open { files, reply })??;
        let state = self.state(&session)?;
        let report = state.ingest(&listing, opened, now);
        let ops = state.record_local(&local, kinds, now);
        if !ops.is_empty() {
            let payload = payload::encode_changes(session.device, &ops)
                .map_err(|e| RoundError::Failed(format!("cannot encode the changes: {e}")))?;
            self.write(&*storage, &session, FileKind::Change, payload)?;
        }
        if self.state(&session)?.needs_snapshot() {
            let payload = self
                .state(&session)?
                .snapshot_payload()
                .map_err(|e| RoundError::Failed(format!("cannot encode the snapshot: {e}")))?;
            let counter = self.write(&*storage, &session, FileKind::Snapshot, payload)?;
            let state = self.state(&session)?;
            for old in state.superseded(counter) {
                match storage.delete(&old) {
                    Ok(()) => state.deleted(&old),
                    // Left for the next snapshot; the others read it as replayed.
                    Err(e) => eprintln!("warning: cannot delete an old sync file: {e}"),
                }
            }
        }
        self.save_state()?;
        let state = self.state(&session)?;
        let records = state.projection(kinds);
        let devices = devices(state, &session);
        let remote_tabs = remote_tabs(&records, &devices, session.device);
        Ok(Done {
            report,
            records,
            kinds: kinds.clone(),
            devices,
            remote_tabs,
            storage: storage::label(&session.connection),
        })
    }

    /// Signs, seals and writes one file; returns its counter.
    fn write(
        &mut self,
        storage: &dyn Storage,
        session: &SyncSession,
        kind: FileKind,
        payload: Vec<u8>,
    ) -> Result<u64, RoundError> {
        let header = self.state(session)?.next_header(kind);
        let (sealed, hash) = self.ask(|reply| SyncJob::Seal {
            header: header.clone(),
            payload,
            reply,
        })??;
        let name = ::sync::file_name(&mut vault::OsRandom)
            .map_err(|e| RoundError::Failed(format!("cannot name a sync file: {e}")))?;
        storage.write(&name, &sealed)?;
        self.state(session)?.wrote(name, &header, hash);
        Ok(header.counter)
    }

    fn confirm(&mut self, actual: &Local, kinds: &BTreeSet<Kind>) -> Result<(), String> {
        let Some(state) = self.state.as_mut() else {
            // Nothing to confirm against: the next round loads the state again.
            return Ok(());
        };
        let actual = match &self.session {
            Some(session) => with_device(actual, session),
            None => actual.clone(),
        };
        state.confirm(&actual, kinds);
        self.save_state().map_err(|e| e.to_string())
    }

    fn stop(&mut self, delete_data: bool) -> Result<(), String> {
        if !delete_data {
            self.withdraw_tabs();
        }
        if delete_data {
            let session = self.session().map_err(|e| match e {
                SyncError::Locked => {
                    "unlock the sync keyring to delete the synced data".to_string()
                }
                e => e.to_string(),
            })?;
            let storage = self.open(&session.connection).map_err(|e| e.to_string())?;
            match storage.list() {
                Ok(listing) => {
                    // The keyring copy last: while it is there, other devices still
                    // see a group whose files are going away, not a missing one.
                    for name in listing
                        .iter()
                        .filter(|n| storage::check_name(n).is_ok() && *n != KEYRING_FILE)
                    {
                        storage.delete(name).map_err(|e| e.to_string())?;
                    }
                    if listing.iter().any(|n| n == KEYRING_FILE) {
                        storage.delete(KEYRING_FILE).map_err(|e| e.to_string())?;
                    }
                    storage.remove_if_empty().map_err(|e| e.to_string())?;
                }
                Err(StorageError::NotFound(_)) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        self.ask(|reply| SyncJob::Forget { reply })
            .map_err(|e| e.to_string())?
    }
}

impl Worker {
    /// Before this device leaves the group: a round that deletes its open tabs record,
    /// if it has one, so the other devices stop listing them. Skipped while the sync
    /// keyring is locked; a failure is said and does not keep sync from stopping.
    fn withdraw_tabs(&mut self) {
        let Ok(session) = self.session() else {
            return;
        };
        let mine = session.device.to_string();
        let listed = self.state(&session).is_ok_and(|state| {
            state
                .own
                .live()
                .keys()
                .any(|key| key.kind == Kind::Tabs && key.id == mine)
        });
        if !listed {
            return;
        }
        if let Err(e) = self.round(&Vec::new(), &BTreeSet::from([Kind::Device]), None) {
            eprintln!("warning: sync: this device's open tabs stay listed on the others: {e}");
        }
    }
}

/// `local` with this device's own record: its name, which the others list.
fn with_device(local: &Local, session: &SyncSession) -> Local {
    let mut local = local.clone();
    local.push((
        Key::new(Kind::Device, session.device.to_string()),
        BTreeMap::from([("name".to_string(), serde_json::json!(session.name))]),
    ));
    local
}

/// The other devices' tabs records among `records`, checked, by device name.
fn remote_tabs(
    records: &BTreeMap<Key, BTreeMap<String, Register>>,
    devices: &[Device],
    this: DeviceId,
) -> Vec<RemoteTabs> {
    let mut out: Vec<RemoteTabs> = records
        .iter()
        .filter(|(key, _)| key.kind == Kind::Tabs)
        .filter_map(|(key, fields)| {
            let device = DeviceId::from_hex(&key.id).filter(|id| *id != this)?;
            let known = devices.iter().find(|d| d.id == device);
            Some(RemoteTabs {
                device,
                name: known.map(|d| d.name.clone()).unwrap_or_default(),
                last_ms: known.and_then(|d| d.last_ms),
                tabs: fields
                    .get(tabs::FIELD)
                    .ok_or_else(|| "no tabs in the record".to_string())
                    .and_then(|r| tabs::parse(&r.value)),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.device.cmp(&b.device)));
    out
}

/// The group's devices: those with a device record, this one first.
fn devices(state: &State, session: &SyncSession) -> Vec<Device> {
    let mut out: Vec<Device> = state
        .merged
        .live()
        .into_iter()
        .filter(|(key, _)| key.kind == Kind::Device)
        .filter_map(|(key, fields)| {
            let id = DeviceId::from_hex(&key.id)?;
            let name = fields
                .get("name")
                .and_then(|r| r.value.as_str())
                .unwrap_or("")
                .to_string();
            Some(Device {
                id,
                name,
                this: id == session.device,
                last_ms: state.peers.get(&id).map(|p| p.last_ms),
            })
        })
        .collect();
    if !out.iter().any(|d| d.this) {
        out.push(Device {
            id: session.device,
            name: session.name.clone(),
            this: true,
            last_ms: None,
        });
    }
    out.sort_by(|a, b| b.this.cmp(&a.this).then_with(|| a.name.cmp(&b.name)));
    out
}

#[cfg(test)]
mod tests;
