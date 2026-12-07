//! The sync keyring on the vault's thread (ADR 0057, `docs/sync.md`).
//!
//! The sync key is the master secret of a keyring of its own. It never leaves this
//! thread: the `sync` thread (`syncing::worker`) does the storage I/O and hands every
//! file here to be opened, or to be signed and sealed. The device's signing key, the
//! storage connection (a WebDAV app password) and the merge state are sealed under the
//! same keyring in the profile's `sync` directory, so nothing about sync can be read
//! or written while the keyring is locked, and nothing falls back to plaintext.
//!
//! Setting up is two jobs: [`SyncJob::Begin`] says where the storage is (and, to join,
//! [`SyncJob::Join`] opens the storage copy of the group's keyring with its recovery
//! code), then [`Job::Create`] with [`Purpose::Sync`] adds this device's own way to
//! unlock and writes the sealed files.

use super::*;
use ::sync::{Connection, DeviceId, FileError, Header, Opened, Secrets, file, group};

/// The profile's directory of sync files.
pub const SYNC_DIR: &str = "sync";
/// The sync keyring's id, as text.
const KEYRING_ID_FILE: &str = "keyring";
/// The device's secrets ([`Secrets`]), sealed.
const SECRETS_FILE: &str = "secrets";
/// The merge state (`sync::State`), sealed.
const STATE_FILE: &str = "state";
/// Seal contexts, so that one sealed file cannot be passed off as another. Frozen: they
/// spell the browser's earlier working name, and files sealed with them must stay
/// readable (ADR 0071).
const SECRETS_CONTEXT: &[u8] = b"northlight sync secrets v1";
const STATE_CONTEXT: &[u8] = b"northlight sync state v1";
/// The largest sealed state read; the merged records are bounded by the format's
/// limits, far below this.
const MAX_STATE_BYTES: u64 = 256 * 1024 * 1024;

/// What the `sync` thread needs to run a round, without any key.
#[derive(Debug, Clone)]
pub struct Session {
    pub group: KeyringId,
    pub device: DeviceId,
    pub public: [u8; 32],
    pub name: String,
    pub connection: Connection,
}

/// Why a sync job could not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    /// Sync is not set up in this profile.
    NotSetUp,
    /// The sync keyring is locked: nothing is read or written.
    Locked,
    Failed(String),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::NotSetUp => f.write_str("sync is not set up"),
            SyncError::Locked => f.write_str("the sync keyring is locked"),
            SyncError::Failed(e) => f.write_str(e),
        }
    }
}

/// Files opened in a round: each name with the file or why it was refused.
pub type OpenedFiles = Vec<(String, Result<Opened, FileError>)>;

/// A sealed sync file and its chain hash.
pub type Sealed = (Vec<u8>, [u8; 32]);

/// Sync work for the vault's thread. The jobs with a `reply` answer on it and send no
/// event; the others end with [`Event::Done`].
pub enum SyncJob {
    /// Where the next [`Job::Create`] with [`Purpose::Sync`] connects, and the name this
    /// device shows to the others. Drops a storage copy opened by an earlier `Join`.
    Begin {
        connection: Connection,
        name: String,
    },
    /// Opens `copy`, the storage copy of a group's keyring, with its recovery code
    /// (throttled like any typed secret) and keeps it for the next `Create`.
    Join {
        op: u32,
        copy: Vec<u8>,
        code: Secret,
    },
    /// The connection and device of the set-up sync group.
    Session {
        reply: Sender<Result<Session, SyncError>>,
    },
    /// Opens and verifies files read from the storage.
    Open {
        files: Vec<(String, Vec<u8>)>,
        reply: Sender<Result<OpenedFiles, SyncError>>,
    },
    /// Signs `payload` under `header` with the device's key and seals it: answered with
    /// the sealed file and its chain hash.
    Seal {
        header: Header,
        payload: Vec<u8>,
        reply: Sender<Result<Sealed, SyncError>>,
    },
    /// The sealed merge state, opened; `None` before the first round.
    LoadState {
        reply: Sender<Result<Option<Plain>, SyncError>>,
    },
    SaveState {
        plain: Plain,
        reply: Sender<Result<(), SyncError>>,
    },
    /// Deletes the sync keyring and every sync file of the profile.
    Forget { reply: Sender<Result<(), String>> },
}

impl fmt::Debug for SyncJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the connection, the code or a payload.
        f.write_str(match self {
            SyncJob::Begin { .. } => "Begin",
            SyncJob::Join { .. } => "Join",
            SyncJob::Session { .. } => "Session",
            SyncJob::Open { .. } => "Open",
            SyncJob::Seal { .. } => "Seal",
            SyncJob::LoadState { .. } => "LoadState",
            SyncJob::SaveState { .. } => "SaveState",
            SyncJob::Forget { .. } => "Forget",
        })
    }
}

/// What the next sync keyring is created with.
pub struct PendingSync {
    connection: Connection,
    name: String,
    /// The group's keyring opened with its recovery code, to join instead of starting a
    /// group.
    joined: Option<UnlockedKeyring>,
}

impl SyncJob {
    /// Whether the job changes which keyrings exist.
    pub(super) fn changes_keyrings(&self) -> bool {
        matches!(self, SyncJob::Forget { .. })
    }

    pub(super) fn op(&self) -> Option<u32> {
        match self {
            SyncJob::Join { op, .. } => Some(*op),
            _ => None,
        }
    }
}

fn failed(e: impl fmt::Display) -> SyncError {
    SyncError::Failed(e.to_string())
}

impl Keys {
    fn sync_dir(&self) -> PathBuf {
        self.paths.root.join(SYNC_DIR)
    }

    /// The sync keyring's id, from the profile's `sync` directory.
    pub(super) fn read_sync_id(&self) -> Option<KeyringId> {
        let file = self.sync_dir().join(KEYRING_ID_FILE);
        let text = std::fs::read_to_string(&file).ok()?;
        let id = KeyringId::from_hex(text.trim());
        if id.is_none() {
            eprintln!(
                "warning: {} does not hold a keyring id; sync cannot run",
                file.display()
            );
        }
        id
    }

    /// Carries out a sync job; jobs with a reply answer on it and return `Ok`.
    pub(super) fn run_sync(&mut self, job: SyncJob) -> Result<(), Failure> {
        match job {
            SyncJob::Begin { connection, name } => {
                self.sync_pending = Some(PendingSync {
                    connection,
                    name,
                    joined: None,
                });
                Ok(())
            }
            SyncJob::Join { copy, code, .. } => self.join_sync(&copy, code),
            SyncJob::Session { reply } => {
                let _ = reply.send(self.sync_session());
                Ok(())
            }
            SyncJob::Open { files, reply } => {
                let opened = self.sync_keyring().map(|keyring| {
                    files
                        .into_iter()
                        .map(|(name, bytes)| {
                            let result = file::open(keyring, &bytes);
                            (name, result)
                        })
                        .collect()
                });
                let _ = reply.send(opened);
                Ok(())
            }
            SyncJob::Seal {
                header,
                payload,
                reply,
            } => {
                let _ = reply.send(self.seal_sync_file(&header, &payload));
                Ok(())
            }
            SyncJob::LoadState { reply } => {
                let _ = reply.send(self.load_sync_state());
                Ok(())
            }
            SyncJob::SaveState { plain, reply } => {
                let _ = reply.send(self.save_sync_state(&plain));
                Ok(())
            }
            SyncJob::Forget { reply } => {
                let _ = reply.send(self.forget_sync());
                Ok(())
            }
        }
    }

    fn join_sync(&mut self, copy: &[u8], code: Secret) -> Result<(), Failure> {
        let pending = self
            .sync_pending
            .as_mut()
            .ok_or_else(|| other("connect the storage first"))?;
        pending.joined = None;
        let keyring = group::read_storage_copy(copy).map_err(other)?;
        let id = keyring.id();
        if let Some(wait) = self.throttles.entry(id).or_default().wait(Instant::now()) {
            return Err(Failure::Throttled(wait));
        }
        let code = RecoveryCode::parse(code.as_str()).map_err(other)?;
        match keyring.unlock(&mut code.to_password()) {
            Ok(opened) => {
                self.throttles.entry(id).or_default().succeeded();
                if let Some(pending) = self.sync_pending.as_mut() {
                    pending.joined = Some(opened);
                }
                Ok(())
            }
            Err(Error::UnlockFailed) => {
                let throttle = self.throttles.entry(id).or_default();
                throttle.failed(Instant::now());
                Err(Failure::Wrong {
                    wait: throttle.wait(Instant::now()),
                })
            }
            Err(e) => Err(other(e)),
        }
    }

    /// Creates the sync keyring: a new group's (with a recovery code, shown once) or the
    /// copy of the group `Join` opened, with `method` as this device's way to unlock it.
    pub(super) fn create_sync(
        &mut self,
        op: u32,
        method: Method,
        secret: Option<Secret>,
        asker: &mut dyn Prompter,
        out: &dyn Fn(Event),
    ) -> Result<(), Failure> {
        if method == Method::RecoveryCode {
            return Err(other(
                "a keyring starts with a password, a security key or the TPM",
            ));
        }
        if self.sync.is_some() {
            return Err(other("sync is set up already"));
        }
        let pending = self
            .sync_pending
            .take()
            .ok_or_else(|| other("connect the storage first"))?;
        let (mut keyring, code) = match pending.joined {
            Some(keyring) => (keyring, None),
            None => {
                let code = RecoveryCode::generate(&mut OsRandom).map_err(other)?;
                (
                    group::create(&mut OsRandom, &code).map_err(other)?,
                    Some(code),
                )
            }
        };
        let id = keyring.id();
        if self.vault.load(id).is_ok() {
            return Err(other("this group's keyring is in the profile already"));
        }
        // The storage copy: only the recovery code's slot, before this device's own.
        let upload = code.as_ref().map(|_| keyring.to_bytes());
        let code_slot = keyring.slots().first().map(|s| s.id);
        self.vault.adopt(&keyring).map_err(other)?;
        let mut unlock_method = match self.method(method, secret, asker) {
            Ok(m) => m,
            Err(e) => {
                let _ = self.vault.delete(id);
                return Err(e);
            }
        };
        let added = self.vault.add_slot(&mut keyring, unlock_method.as_mut());
        drop(unlock_method);
        match added {
            Ok(_) => {}
            Err(e) => {
                let _ = self.vault.delete(id);
                return Err(match e {
                    Error::Method(MethodError::Canceled) => Failure::Canceled,
                    e => other(e),
                });
            }
        }
        if let Some(slot) = code_slot {
            self.labels(id).mark_recovery_code(slot);
        }
        if let Err(e) = self.write_sync_files(&keyring, pending.connection, pending.name) {
            let _ = self.vault.delete(id);
            self.remove_sync_files();
            return Err(other(format!("cannot set up sync: {e}")));
        }
        if let Some(code) = code {
            out(Event::RecoveryCode {
                op,
                code: Secret(code.to_display()),
            });
        }
        self.sync = Some(id);
        self.unlocked.insert(id, keyring);
        self.save_labels(id);
        out(Event::SyncCreated {
            keyring: id,
            upload,
        });
        out(Event::Created {
            keyring: id,
            purpose: Purpose::Sync,
        });
        Ok(())
    }

    /// Writes this device's secrets and the keyring's id; a merge state left from an
    /// earlier group is removed.
    fn write_sync_files(
        &mut self,
        keyring: &UnlockedKeyring,
        connection: Connection,
        name: String,
    ) -> Result<(), String> {
        let mut seed = Zeroizing::new([0u8; 32]);
        vault::Random::fill(&mut OsRandom, seed.as_mut()).map_err(|e| e.to_string())?;
        let secrets = Secrets {
            device: DeviceId::generate(&mut OsRandom).map_err(|e| e.to_string())?,
            seed,
            name,
            connection,
        };
        let plain = secrets.encode().map_err(|e| e.0.to_string())?;
        let sealed = keyring
            .seal(&mut OsRandom, SECRETS_CONTEXT, &plain)
            .map_err(|e| e.to_string())?;
        let dir = self.sync_dir();
        let _ = std::fs::remove_file(dir.join(STATE_FILE));
        store::write_private(&dir.join(SECRETS_FILE), &sealed)
            .map_err(|e| format!("cannot write {}: {e}", dir.join(SECRETS_FILE).display()))?;
        store::write_private(
            &dir.join(KEYRING_ID_FILE),
            keyring.id().to_string().as_bytes(),
        )
        .map_err(|e| format!("cannot write {}: {e}", dir.join(KEYRING_ID_FILE).display()))?;
        self.sync_secrets = Some(secrets);
        Ok(())
    }

    fn remove_sync_files(&mut self) {
        let dir = self.sync_dir();
        for name in [KEYRING_ID_FILE, SECRETS_FILE, STATE_FILE] {
            let path = dir.join(name);
            if let Err(e) = std::fs::remove_file(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("warning: cannot delete {}: {e}", path.display());
            }
        }
        self.sync_secrets = None;
    }

    fn sync_keyring(&self) -> Result<&UnlockedKeyring, SyncError> {
        let id = self.sync.ok_or(SyncError::NotSetUp)?;
        self.unlocked.get(&id).ok_or(SyncError::Locked)
    }

    /// The device's secrets, opened once per unlock.
    fn sync_secrets(&mut self) -> Result<&Secrets, SyncError> {
        if self.sync_secrets.is_none() {
            let keyring = self.sync_keyring()?;
            let path = self.sync_dir().join(SECRETS_FILE);
            let sealed = read_bounded(&path, 64 * 1024)
                .map_err(failed)?
                .ok_or_else(|| failed(format!("{} is missing", path.display())))?;
            let plain = keyring
                .open(SECRETS_CONTEXT, &sealed)
                .map_err(|e| failed(format!("cannot open {}: {e}", path.display())))?;
            let secrets = Secrets::decode(&plain)
                .map_err(|e| failed(format!("{} is not readable: {}", path.display(), e.0)))?;
            self.sync_secrets = Some(secrets);
        }
        self.sync_secrets.as_ref().ok_or(SyncError::Locked)
    }

    fn sync_session(&mut self) -> Result<Session, SyncError> {
        let group = self.sync.ok_or(SyncError::NotSetUp)?;
        let secrets = self.sync_secrets()?;
        Ok(Session {
            group,
            device: secrets.device,
            public: *secrets.signing_key().public_key().as_bytes(),
            name: secrets.name.clone(),
            connection: secrets.connection.clone(),
        })
    }

    fn seal_sync_file(&mut self, header: &Header, payload: &[u8]) -> Result<Sealed, SyncError> {
        let key = self.sync_secrets()?.signing_key();
        let plain = file::encode(header, payload, &key).map_err(failed)?;
        let hash = file::decode(&plain).map_err(failed)?.hash;
        let sealed = file::seal(self.sync_keyring()?, &mut OsRandom, &plain).map_err(failed)?;
        Ok((sealed, hash))
    }

    fn load_sync_state(&mut self) -> Result<Option<Plain>, SyncError> {
        let keyring = self.sync_keyring()?;
        let path = self.sync_dir().join(STATE_FILE);
        let Some(sealed) = read_bounded(&path, MAX_STATE_BYTES).map_err(failed)? else {
            return Ok(None);
        };
        let plain = keyring
            .open(STATE_CONTEXT, &sealed)
            .map_err(|e| failed(format!("cannot open {}: {e}", path.display())))?;
        Ok(Some(Plain(plain)))
    }

    fn save_sync_state(&mut self, plain: &Plain) -> Result<(), SyncError> {
        let keyring = self.sync_keyring()?;
        let sealed = keyring
            .seal(&mut OsRandom, STATE_CONTEXT, &plain.0)
            .map_err(failed)?;
        let path = self.sync_dir().join(STATE_FILE);
        store::write_private(&path, &sealed)
            .map_err(|e| failed(format!("cannot write {}: {e}", path.display())))
    }

    fn forget_sync(&mut self) -> Result<(), String> {
        self.sync_pending = None;
        if let Some(id) = self.sync.take() {
            self.unlocked.remove(&id);
            if let Err(e) = self.vault.delete(id) {
                // Without its id file the keyring is no longer used for sync; it stays
                // listed in Passwords & keys, where it can be seen.
                eprintln!("warning: cannot delete the sync keyring {id}: {e}");
            }
            let labels = self.paths.vault.join(format!("{id}.labels"));
            let _ = std::fs::remove_file(labels);
            self.labels.remove(&id);
        }
        self.remove_sync_files();
        let dir = self.sync_dir();
        match std::fs::remove_dir(&dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("cannot delete {}: {e}", dir.display())),
        }
    }

    /// Forgets the opened secrets when the sync keyring locks.
    pub(super) fn sync_locked(&mut self) {
        if self.sync.is_some_and(|id| !self.unlocked.contains_key(&id)) {
            self.sync_secrets = None;
        }
    }
}

/// Reads `path` if it exists, refusing a symbolic link and more than `limit` bytes.
fn read_bounded(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > limit {
        return Err(format!(
            "{} is {} bytes, more than {limit}",
            path.display(),
            meta.len()
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{} grew past {limit} bytes", path.display()));
    }
    Ok(Some(bytes))
}
