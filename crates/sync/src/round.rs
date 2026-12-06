//! One sync round, as steps between the caller's I/O.
//!
//! The caller lists the storage, reads the files [`State::to_read`] names, opens them
//! under the sync keyring (`file::open`) and passes the results to [`State::ingest`],
//! which applies each device's files in counter order and reports what it refused.
//! [`State::record_local`] turns the browser's current values into stamped changes, which
//! the caller writes as the next file ([`State::next_header`], [`State::wrote`]); the
//! records to show are [`State::projection`], and once the browser applied them the
//! caller reports what it now holds with [`State::confirm`].
//!
//! Nothing here performs I/O or reads a clock: the caller passes the time, so rounds are
//! deterministic in tests.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::file::{EPOCH, FileError, FileKind, Header, Opened};
use crate::hlc::Stamp;
use crate::id::DeviceId;
use crate::payload;
use crate::replica::{Change, Key, Kind, Op, Register, Replica};
use crate::state::{Local, Peer, Seen, State};

/// Own change files after which a device writes a snapshot and deletes its older files.
pub const SNAPSHOT_EVERY: u32 = 32;

/// Characters of a file name before its extension: 16 random bytes in hex.
const NAME_HEX: usize = 32;
/// The extension of every file a device writes.
pub const EXTENSION: &str = ".nls";

/// A new random file name.
///
/// # Errors
/// The random generator failed.
pub fn file_name(random: &mut dyn vault::Random) -> Result<String, vault::RandomError> {
    let mut bytes = [0u8; 16];
    random.fill(&mut bytes)?;
    Ok(format!("{}{EXTENSION}", crate::id::hex(&bytes)))
}

/// Whether `name` is one a device could have written: 32 lowercase hex digits and the
/// extension. Everything else in the directory is left alone.
pub fn is_file_name(name: &str) -> bool {
    name.strip_suffix(EXTENSION).is_some_and(|stem| {
        stem.len() == NAME_HEX && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// What a round found that the user should know about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Files that do not open or verify, with why. Never applied.
    pub damaged: Vec<(String, String)>,
    /// Files sealed for other synced data. Never applied.
    pub foreign: usize,
    /// Devices whose newest files the storage no longer holds: the storage went back
    /// to an older state, or files were removed. This device included.
    pub rollback: BTreeSet<DeviceId>,
    /// Devices with two different files at one place in their chain.
    pub forked: BTreeSet<DeviceId>,
    /// Devices whose key changed since their first file.
    pub key_changed: BTreeSet<DeviceId>,
    /// A file in this device's name that it did not write.
    pub impostor: bool,
    /// Devices with files missing before newer ones, and how many are missing; their
    /// newer files wait (another program may still be copying them).
    pub waiting: BTreeMap<DeviceId, u64>,
    /// Devices whose stamps are too far ahead of this device's clock; their files wait.
    pub ahead: BTreeSet<DeviceId>,
    /// Old files seen again under another name; ignored.
    pub replayed: usize,
    /// Changes of kinds this build does not know, or a device record written by another
    /// device; ignored.
    pub skipped: usize,
    /// Files applied.
    pub applied: usize,
}

impl Report {
    /// Whether anything happened that means the storage or a device cannot be trusted
    /// as before.
    pub fn alarming(&self) -> bool {
        !self.damaged.is_empty()
            || self.foreign > 0
            || !self.rollback.is_empty()
            || !self.forked.is_empty()
            || !self.key_changed.is_empty()
            || self.impostor
    }
}

/// A file's changes once decoded.
enum Content {
    Ops(Vec<Op>),
    Snapshot(Replica),
}

/// Keeps only the operations a device may write: records of a kind that belongs to one
/// device (`Kind::per_device`) only about itself.
fn allowed(device: DeviceId, op: &Op) -> bool {
    !op.key.kind.per_device() || op.key.id == device.to_string()
}

impl State {
    /// The names in `listing` to read: files of the format not read or refused before.
    pub fn to_read(&self, listing: &[String]) -> Vec<String> {
        listing
            .iter()
            .filter(|name| is_file_name(name))
            .filter(|name| !self.seen.contains_key(*name) && !self.bad.contains(*name))
            .cloned()
            .collect()
    }

    /// Applies the files read this round. `listing` is every name the storage listed;
    /// `opened` the result of opening each name from [`State::to_read`].
    pub fn ingest(
        &mut self,
        listing: &[String],
        opened: Vec<(String, Result<Opened, FileError>)>,
        now_ms: u64,
    ) -> Report {
        let mut report = Report::default();
        let listed: BTreeSet<&String> = listing.iter().collect();
        self.seen.retain(|name, _| listed.contains(name));
        self.bad.retain(|name| listed.contains(name));

        let mut by_device: BTreeMap<DeviceId, Vec<(String, Opened)>> = BTreeMap::new();
        for (name, result) in opened {
            match result {
                Err(FileError::Foreign) => {
                    report.foreign += 1;
                    self.bad.insert(name);
                }
                Err(e) => {
                    report.damaged.push((name.clone(), e.to_string()));
                    self.bad.insert(name);
                }
                Ok(file) => by_device
                    .entry(file.header.device)
                    .or_default()
                    .push((name, file)),
            }
        }

        // Highest counter listed per device, applied or not, for the rollback check.
        let mut highest: BTreeMap<DeviceId, u64> = BTreeMap::new();
        for seen in self.seen.values() {
            let h = highest.entry(seen.device).or_default();
            *h = (*h).max(seen.counter);
        }
        for (device, files) in &by_device {
            for (_, file) in files {
                let h = highest.entry(*device).or_default();
                *h = (*h).max(file.header.counter);
            }
        }

        for (device, files) in by_device {
            if device == self.device {
                self.ingest_own(files, &mut report);
            } else {
                self.ingest_peer(device, files, now_ms, &mut report);
            }
        }

        for (device, peer) in &self.peers {
            if peer.counter > 0 && highest.get(device).copied().unwrap_or(0) < peer.counter {
                report.rollback.insert(*device);
            }
        }
        if self.counter > 0 && highest.get(&self.device).copied().unwrap_or(0) < self.counter {
            report.rollback.insert(self.device);
        }
        report
    }

    /// Files in this device's name that it does not remember writing: the one file it
    /// wrote just before its state was last saved is taken back (the state may have
    /// been lost with the browser); anything else is an impostor.
    fn ingest_own(&mut self, mut files: Vec<(String, Opened)>, report: &mut Report) {
        files.sort_by_key(|(_, f)| f.header.counter);
        for (name, file) in files {
            let h = &file.header;
            let next = h.public == self.public
                && h.counter == self.counter + 1
                && h.prev == self.hash
                && h.kind == FileKind::Change;
            let content = if next { decode(&file) } else { None };
            match content {
                Some((Content::Ops(ops), skipped)) => {
                    report.skipped += skipped;
                    let device = self.device;
                    for op in ops.iter().filter(|op| allowed(device, op)) {
                        self.clock.observe(op.stamp);
                        self.apply_own(op);
                    }
                    self.counter = h.counter;
                    self.hash = file.hash;
                    self.since_snapshot += 1;
                    report.applied += 1;
                    self.seen.insert(name, seen_of(&file));
                }
                _ => {
                    report.impostor = true;
                    self.bad.insert(name);
                }
            }
        }
    }

    fn ingest_peer(
        &mut self,
        device: DeviceId,
        mut files: Vec<(String, Opened)>,
        now_ms: u64,
        report: &mut Report,
    ) {
        let mut peer = match self.peers.get(&device) {
            Some(peer) => peer.clone(),
            None => Peer {
                public: files[0].1.header.public,
                counter: 0,
                hash: [0; 32],
                last_ms: 0,
            },
        };
        files.retain(|(name, file)| {
            if file.header.public == peer.public {
                true
            } else {
                report.key_changed.insert(device);
                self.bad.insert(name.clone());
                false
            }
        });
        if files.is_empty() {
            return;
        }
        // Newest first among snapshots; changes in counter order.
        files.sort_by_key(|(_, f)| (f.header.counter, f.header.kind == FileKind::Change));

        // Start from the newest snapshot past what was applied: it holds everything the
        // device wrote before it.
        if let Some(index) = files.iter().rposition(|(_, f)| {
            f.header.kind == FileKind::Snapshot && f.header.counter > peer.counter
        }) {
            let (name, file) = files[index].clone();
            match decode(&file) {
                Some((Content::Snapshot(replica), skipped)) => {
                    if newest_stamp(&replica).is_some_and(|s| s.too_far_ahead(now_ms)) {
                        report.ahead.insert(device);
                        self.peers.insert(device, peer);
                        return;
                    }
                    report.skipped += skipped;
                    let replica = filtered(device, replica, report);
                    for record in replica.records().values() {
                        for register in record.fields.values() {
                            self.clock.observe(register.stamp);
                            peer.last_ms = peer.last_ms.max(register.stamp.ms);
                        }
                        if let Some(d) = record.deleted {
                            self.clock.observe(d);
                        }
                    }
                    self.merged.join(&replica);
                    peer.counter = file.header.counter;
                    peer.hash = file.hash;
                    report.applied += 1;
                    self.seen.insert(name, seen_of(&file));
                }
                _ => {
                    report
                        .damaged
                        .push((name.clone(), "the snapshot is not readable".into()));
                    self.bad.insert(name);
                }
            }
        }

        let mut pending = Vec::new();
        for (name, file) in files {
            if self.seen.contains_key(&name) || self.bad.contains(&name) {
                continue;
            }
            let h = &file.header;
            if h.counter <= peer.counter {
                if h.counter == peer.counter && file.hash != peer.hash && h.kind == FileKind::Change
                {
                    report.forked.insert(device);
                    self.bad.insert(name);
                } else {
                    // Covered by a snapshot, or an old file under a new name.
                    if h.kind == FileKind::Change && h.counter < peer.counter {
                        report.replayed +=
                            usize::from(!self.covered_by_snapshot(device, h.counter));
                    }
                    self.seen.insert(name, seen_of(&file));
                }
                continue;
            }
            pending.push((name, file));
        }

        for (name, file) in pending {
            let h = &file.header;
            if h.counter != peer.counter + 1 {
                let missing = h.counter - peer.counter - 1;
                let entry = report.waiting.entry(device).or_default();
                *entry = (*entry).max(missing);
                break;
            }
            if h.kind == FileKind::Change && h.prev != peer.hash {
                report.forked.insert(device);
                self.bad.insert(name);
                break;
            }
            match decode(&file) {
                Some((Content::Ops(ops), skipped)) => {
                    if ops.iter().any(|op| op.stamp.too_far_ahead(now_ms)) {
                        report.ahead.insert(device);
                        break;
                    }
                    report.skipped += skipped;
                    for op in &ops {
                        if !allowed(device, op) {
                            report.skipped += 1;
                            continue;
                        }
                        self.clock.observe(op.stamp);
                        peer.last_ms = peer.last_ms.max(op.stamp.ms);
                        self.merged.apply(op);
                    }
                }
                Some((Content::Snapshot(replica), skipped)) => {
                    report.skipped += skipped;
                    let replica = filtered(device, replica, report);
                    self.merged.join(&replica);
                }
                None => {
                    report
                        .damaged
                        .push((name.clone(), "the changes are not readable".into()));
                    self.bad.insert(name);
                    break;
                }
            }
            peer.counter = h.counter;
            peer.hash = file.hash;
            report.applied += 1;
            self.seen.insert(name, seen_of(&file));
        }
        self.peers.insert(device, peer);
    }

    fn covered_by_snapshot(&self, device: DeviceId, counter: u64) -> bool {
        self.seen
            .values()
            .any(|s| s.device == device && s.kind == FileKind::Snapshot && s.counter > counter)
    }

    /// Turns the browser's current values into stamped changes, for the kinds in
    /// `enabled`; applies them to the state and returns them for the next file.
    ///
    /// A kind turned on (or synced for the first time) takes the synced values where
    /// there are any: the browser's values are only written for records the synced data
    /// does not hold. A kind turned off is forgotten here and no longer compared. Kinds
    /// whose records belong to one device are the exception both ways: this device's
    /// own record is always written from the browser's value, and turning such a kind
    /// off deletes this device's record, so the others stop showing it.
    pub fn record_local(
        &mut self,
        local: &Local,
        enabled: &BTreeSet<Kind>,
        now_ms: u64,
    ) -> Vec<Op> {
        let mut changes: Vec<(Key, Change)> = Vec::new();
        let dropped: Vec<Kind> = self.based.difference(enabled).copied().collect();
        for kind in dropped {
            self.based.remove(&kind);
            self.base.retain(|key, _| key.kind != kind);
            if kind.per_device() {
                let mine = self.device.to_string();
                for key in self.own.live().into_keys() {
                    if key.kind == kind && key.id == mine {
                        changes.push((key, Change::Delete));
                    }
                }
            }
        }
        let live = self.merged.live();
        for kind in enabled.difference(&self.based.clone()) {
            for (key, fields) in local.iter().filter(|(k, _)| k.kind == *kind) {
                if live.contains_key(key) && !kind.per_device() {
                    self.base.insert(key.clone(), fields.clone());
                }
            }
            self.based.insert(*kind);
        }

        let mut present = BTreeSet::new();
        for (key, fields) in local.iter().filter(|(k, _)| enabled.contains(&k.kind)) {
            present.insert(key.clone());
            let base = self.base.get(key);
            for (field, value) in fields {
                if base.and_then(|b| b.get(field)) != Some(value) {
                    changes.push((
                        key.clone(),
                        Change::Set {
                            field: field.clone(),
                            value: value.clone(),
                        },
                    ));
                }
            }
            if let Some(base) = base {
                for field in base.keys().filter(|f| !fields.contains_key(*f)) {
                    changes.push((
                        key.clone(),
                        Change::Set {
                            field: field.clone(),
                            value: Value::Null,
                        },
                    ));
                }
            }
        }
        for key in self.base.keys() {
            if enabled.contains(&key.kind) && !present.contains(key) {
                changes.push((key.clone(), Change::Delete));
            }
        }

        let mut ops = Vec::with_capacity(changes.len());
        for (key, change) in changes {
            let stamp = self.clock.tick(now_ms);
            let op = Op { key, stamp, change };
            self.apply_own(&op);
            ops.push(op);
        }
        self.base.retain(|key, _| !enabled.contains(&key.kind));
        for (key, fields) in local.iter().filter(|(k, _)| enabled.contains(&k.kind)) {
            self.base.insert(key.clone(), fields.clone());
        }
        ops
    }

    /// The header of the next file this device writes.
    pub fn next_header(&self, kind: FileKind) -> Header {
        Header {
            kind,
            epoch: EPOCH,
            group: self.group,
            device: self.device,
            public: self.public,
            counter: self.counter + 1,
            prev: self.hash,
        }
    }

    /// Records that the file with `header` and `hash` was written as `name`.
    pub fn wrote(&mut self, name: String, header: &Header, hash: [u8; 32]) {
        self.counter = header.counter;
        self.hash = hash;
        match header.kind {
            FileKind::Change => self.since_snapshot += 1,
            FileKind::Snapshot => self.since_snapshot = 0,
        }
        self.seen.insert(
            name,
            Seen {
                device: self.device,
                counter: header.counter,
                kind: header.kind,
            },
        );
    }

    /// Whether the device should write a snapshot now.
    pub fn needs_snapshot(&self) -> bool {
        self.since_snapshot >= SNAPSHOT_EVERY
    }

    /// The snapshot's payload: this device's own records, without hidden fields.
    ///
    /// # Errors
    /// A record breaks a limit of the format.
    pub fn snapshot_payload(&self) -> Result<Vec<u8>, payload::PayloadError> {
        payload::encode_snapshot(self.device, &self.own.compacted())
    }

    /// This device's files older than its snapshot at `counter`, to delete.
    pub fn superseded(&self, counter: u64) -> Vec<String> {
        self.seen
            .iter()
            .filter(|(_, s)| s.device == self.device && s.counter < counter)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Forgets a file this device deleted.
    pub fn deleted(&mut self, name: &str) {
        self.seen.remove(name);
    }

    /// The live records of the kinds in `enabled`, with their fields' stamps.
    pub fn projection(
        &self,
        enabled: &BTreeSet<Kind>,
    ) -> BTreeMap<Key, BTreeMap<String, Register>> {
        let mut live = self.merged.live();
        live.retain(|key, _| enabled.contains(&key.kind));
        live
    }

    /// Records what the browser holds after applying [`State::projection`], so its
    /// differences from the synced values (values the browser refused or cut) are not
    /// taken for local changes. Kinds whose records belong to one device are not applied
    /// to the browser, so their base stays what this device last wrote: a value that
    /// changed since is still written by the next round.
    pub fn confirm(&mut self, actual: &Local, enabled: &BTreeSet<Kind>) {
        let confirmed = |kind: Kind| {
            enabled.contains(&kind) && self.based.contains(&kind) && !kind.per_device()
        };
        self.base.retain(|key, _| !confirmed(key.kind));
        for (key, fields) in actual {
            if confirmed(key.kind) {
                self.base.insert(key.clone(), fields.clone());
            }
        }
    }
}

fn seen_of(file: &Opened) -> Seen {
    Seen {
        device: file.header.device,
        counter: file.header.counter,
        kind: file.header.kind,
    }
}

fn decode(file: &Opened) -> Option<(Content, usize)> {
    let device = file.header.device;
    match file.header.kind {
        FileKind::Change => payload::decode_changes(device, &file.payload)
            .ok()
            .map(|d| (Content::Ops(d.items), d.skipped)),
        FileKind::Snapshot => payload::decode_snapshot(device, &file.payload)
            .ok()
            .map(|d| (Content::Snapshot(d.items), d.skipped)),
    }
}

fn newest_stamp(replica: &Replica) -> Option<Stamp> {
    replica
        .records()
        .values()
        .flat_map(|r| r.fields.values().map(|f| f.stamp).chain(r.deleted))
        .max()
}

/// The snapshot without records of per-device kinds about other devices.
fn filtered(device: DeviceId, replica: Replica, report: &mut Report) -> Replica {
    let mut out = Replica::default();
    for (key, record) in replica.records() {
        if key.kind.per_device() && key.id != device.to_string() {
            report.skipped += 1;
            continue;
        }
        out.merge_record(key.clone(), record.clone());
    }
    out
}

#[cfg(test)]
mod tests;
