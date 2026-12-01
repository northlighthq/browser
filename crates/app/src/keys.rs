//! The browser's keyrings: the "Passwords" keyring for saved logins and one keyring per
//! protected container, unlocked with any of their methods (password, recovery code,
//! security key, TPM with a PIN).
//!
//! Design constraints:
//! - Every vault call runs on one worker thread that owns the vault and every unlocked
//!   keyring; nothing else ever holds a master secret. Unlock methods block (Argon2id,
//!   a touch on a security key, a PIN), so they never run on CEF's UI or IO thread. The
//!   browser sends [`Job`]s and receives [`Event`]s, which it reads on the UI thread.
//! - Methods ask the user through [`Asker`], which turns each question into an event
//!   and blocks the worker until the UI answers ([`answer`]) or the user cancels
//!   ([`cancel`]).
//! - Passwords, PINs and recovery codes travel as [`Secret`]s, which are zeroed when
//!   dropped and never printed.
//! - Failed password attempts are throttled in memory (`throttle`); nothing here can
//!   stop offline guessing against a copied keyring file.

mod policy;
mod throttle;
mod tpm;

pub use policy::{AUTO_LOCK_MINUTES, DEFAULT_AUTO_LOCK_MINUTES, Method, auto_lock_minutes};

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use vault::{
    DirStore, Error, Fido2, KeyringId, MethodError, OsRandom, Password, PinRequest, Prompter,
    RecoveryCode, SlotId, Status, Tpm, UnlockMethod, UnlockedKeyring, Vault, Zeroizing,
};

use crate::container_site_data::{self, SiteData};
use crate::container_state::{self, State};
use crate::logins::origin::Origin;
use crate::logins::record::{Login, LoginId, Logins, check_login};
use crate::logins::store::{self, Scope, StoreError};
use crate::session::ContainerId;
use policy::{AllLabels, Labels};
use throttle::Throttle;

/// A password, PIN or recovery code as typed: zeroed when dropped, never printed.
pub struct Secret(pub Zeroizing<String>);

impl Secret {
    pub fn new(text: String) -> Secret {
        Secret(Zeroizing::new(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

/// What a keyring is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// The keyring of saved logins.
    Passwords,
    /// The keyring of a new protected container.
    Container,
}

/// Which saved logins a request is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreRef {
    pub keyring: KeyringId,
    pub scope: Scope,
}

/// Work for the vault's thread. `op` identifies the operation in the events it causes.
#[derive(Debug)]
pub enum Job {
    /// Unlocks a keyring with one of its methods (`secret` for a password or a recovery
    /// code).
    Unlock {
        op: u32,
        keyring: KeyringId,
        method: Method,
        secret: Option<Secret>,
    },
    /// Checks a method again without changing the unlocked keyring: the fresh proof that
    /// revealing or copying a saved password needs.
    Verify {
        op: u32,
        keyring: KeyringId,
        method: Method,
        secret: Option<Secret>,
    },
    /// Creates a keyring with its first method; a hardware method also gets a recovery
    /// code.
    Create {
        op: u32,
        purpose: Purpose,
        method: Method,
        secret: Option<Secret>,
    },
    AddMethod {
        op: u32,
        keyring: KeyringId,
        method: Method,
        secret: Option<Secret>,
    },
    RemoveMethod {
        op: u32,
        keyring: KeyringId,
        slot: SlotId,
    },
    ChangePassword {
        op: u32,
        keyring: KeyringId,
        slot: SlotId,
        secret: Secret,
    },
    /// Rotates the master secret: re-encrypts every store and enrolls the methods again
    /// (a new password if one is given, the security key and the TPM if the keyring had
    /// them, and a new recovery code). Slots not enrolled again are gone.
    Rotate {
        op: u32,
        keyring: KeyringId,
        password: Option<Secret>,
    },
    /// Locks one keyring, or all of them.
    Lock { keyring: Option<KeyringId> },
    /// Seals the state of a protected container (`container_state`), already encoded,
    /// under its keyring and writes it.
    SealContainer {
        op: u32,
        keyring: KeyringId,
        container: ContainerId,
        plain: Plain,
    },
    /// Opens the sealed state of a protected container: answered with
    /// [`Event::ContainerState`].
    OpenContainer {
        op: u32,
        keyring: KeyringId,
        container: ContainerId,
    },
    /// Seals the site data of a protected container at level "everything"
    /// (`container_site_data`), already encoded, under its keyring and writes it.
    SealSiteData {
        op: u32,
        keyring: KeyringId,
        container: ContainerId,
        plain: Plain,
    },
    /// Opens the sealed site data of a protected container: answered with
    /// [`Event::SiteData`].
    OpenSiteData {
        op: u32,
        keyring: KeyringId,
        container: ContainerId,
    },
    /// Answers on `done` once every job sent before it has run (at exit, so the process
    /// does not end in the middle of writing).
    Flush { done: Sender<()> },
    /// Saved logins.
    Logins {
        op: u32,
        store: StoreRef,
        job: LoginJob,
    },
}

/// A plaintext to seal: zeroed when dropped, never printed.
pub struct Plain(pub Zeroizing<Vec<u8>>);

impl fmt::Debug for Plain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Plain([redacted])")
    }
}

/// Work on saved logins; the keyring must be unlocked.
#[derive(Debug)]
pub enum LoginJob {
    /// The user names saved for `origin`.
    Usernames {
        origin: Origin,
    },
    /// What saving this login would do.
    Check {
        origin: Origin,
        username: String,
        password: Secret,
    },
    Save {
        origin: Origin,
        username: String,
        password: Secret,
        now: i64,
    },
    /// Never offer saving on `origin` again.
    Never {
        origin: Origin,
    },
    /// One login's password; with `filled` at that time, it counts as used.
    Password {
        id: LoginId,
        filled: Option<i64>,
    },
    /// Every login, without passwords.
    List,
    Edit {
        id: LoginId,
        username: String,
        password: Option<Secret>,
        note: Option<Secret>,
    },
    Delete {
        id: LoginId,
    },
}

/// What saving a submitted login would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckOutcome {
    /// Nothing is saved for this user name.
    Save,
    /// A different password is saved for this user name.
    Update,
    /// This exact login is saved already.
    Saved,
    /// The user chose never to save on this site.
    Never,
}

/// A saved login without its password, for lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: LoginId,
    pub origin: Origin,
    pub username: String,
    pub created: i64,
    pub used: i64,
    pub has_note: bool,
}

/// A keyring as the browser shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyringView {
    pub id: KeyringId,
    pub unlocked: bool,
    /// Its methods; `None` for a kind this build does not know. Read from the file
    /// before unlocking, so only a hint until the keyring is unlocked.
    pub methods: Vec<(SlotId, Option<Method>)>,
    /// The master secret is locked in RAM and left out of core dumps (when unlocked).
    pub protected: bool,
}

/// Why an operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The password or recovery code is wrong; the next attempt waits `wait`.
    Wrong {
        wait: Option<Duration>,
    },
    /// Too many wrong attempts: try again after this long.
    Throttled(Duration),
    /// The keyring is locked.
    Locked,
    Canceled,
    Other(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Wrong { .. } => f.write_str("that is not the right password or recovery code"),
            Failure::Throttled(wait) => write!(
                f,
                "too many wrong attempts; try again in {} s",
                wait.as_secs().max(1)
            ),
            Failure::Locked => f.write_str("the keyring is locked"),
            Failure::Canceled => f.write_str("canceled"),
            Failure::Other(message) => f.write_str(message),
        }
    }
}

/// What the vault's thread reports.
#[derive(Debug)]
pub enum Event {
    /// A method waits for the user (connect or touch a security key).
    Status {
        op: u32,
        status: Status,
    },
    /// A method asks for a PIN; answer with [`answer`].
    Pin {
        op: u32,
        request: PinRequest,
    },
    /// A recovery code to show once.
    RecoveryCode {
        op: u32,
        code: Secret,
    },
    /// A keyring was created.
    Created {
        keyring: KeyringId,
        purpose: Purpose,
    },
    /// An operation ended.
    Done {
        op: u32,
        result: Result<(), Failure>,
    },
    /// Every keyring and which one holds saved logins.
    Keyrings {
        passwords: Option<KeyringId>,
        keyrings: Vec<KeyringView>,
    },
    Usernames {
        op: u32,
        logins: Vec<(LoginId, String)>,
    },
    Check {
        op: u32,
        outcome: CheckOutcome,
    },
    Password {
        op: u32,
        username: String,
        password: Secret,
    },
    List {
        store: StoreRef,
        entries: Vec<Entry>,
    },
    /// The sealed state of a protected container; `None` when it has none yet.
    ContainerState {
        op: u32,
        container: ContainerId,
        state: Option<State>,
    },
    /// The sealed site data of a protected container; `None` when it has none yet.
    SiteData {
        op: u32,
        container: ContainerId,
        data: Option<SiteData>,
    },
    /// Something the user should know that is not an operation's result.
    Warning(String),
}

/// What the UI thread is told when events are waiting.
pub type Notify = Box<dyn Fn() + Send + Sync>;

/// The vault thread's channels.
struct Channels {
    jobs: Sender<Job>,
    answers: Sender<(u32, Option<Secret>)>,
}

static CHANNELS: Mutex<Option<Channels>> = Mutex::new(None);
static EVENTS: Mutex<VecDeque<Event>> = Mutex::new(VecDeque::new());
/// The operation the user canceled last (0: none).
static CANCELED: AtomicU32 = AtomicU32::new(0);

/// Where the keyrings of a profile live.
#[derive(Debug, Clone)]
pub struct Paths {
    /// The profile root; protected containers' states are in its `sealed` directory.
    pub root: PathBuf,
    /// Keyring files and their labels.
    pub vault: PathBuf,
    /// Saved-logins files and the id of the Passwords keyring.
    pub logins: PathBuf,
}

impl Paths {
    pub fn of_profile(root: &Path) -> Paths {
        Paths {
            root: root.to_path_buf(),
            vault: root.join("vault"),
            logins: root.join("passwords"),
        }
    }
}

/// Starts the vault's thread for the profile at `paths`. `notify` is called (on the
/// vault's thread) whenever events are waiting; it must post a task to the UI thread
/// that calls [`take_events`].
///
/// # Errors
/// The keyring directory cannot be opened or the thread cannot start.
pub fn start(paths: Paths, notify: Notify) -> Result<(), String> {
    let store = DirStore::open(&paths.vault).map_err(|e| {
        format!(
            "cannot open the keyring directory {}: {e}",
            paths.vault.display()
        )
    })?;
    let (jobs, job_rx) = mpsc::channel();
    let (answers, answer_rx) = mpsc::channel();
    let out = move |event: Event| {
        if let Ok(mut events) = EVENTS.lock() {
            events.push_back(event);
        }
        notify();
    };
    std::thread::Builder::new()
        .name("vault".into())
        .spawn(move || {
            let mut keys = Keys::new(Vault::new(store, OsRandom), paths, Box::new(Devices));
            keys.describe(&out);
            while let Ok(job) = job_rx.recv() {
                keys.run(job, &out, &answer_rx);
            }
        })
        .map_err(|e| format!("cannot start the vault's thread: {e}"))?;
    let mut channels = CHANNELS
        .lock()
        .map_err(|_| "the vault's channels are poisoned".to_string())?;
    *channels = Some(Channels { jobs, answers });
    Ok(())
}

/// Sends `job` to the vault's thread.
///
/// # Errors
/// The thread is not running.
pub fn submit(job: Job) -> Result<(), String> {
    let channels = CHANNELS
        .lock()
        .map_err(|_| "the vault's channels are poisoned".to_string())?;
    let channels = channels.as_ref().ok_or("the key vault is not running")?;
    channels
        .jobs
        .send(job)
        .map_err(|_| "the key vault has stopped".to_string())
}

/// Waits until every job sent so far has run, at most `timeout`; at exit, so that the
/// process does not end while the vault's thread is writing. Returns at once when the
/// vault's thread does not run.
///
/// # Errors
/// The thread stopped, or did not finish in time.
pub fn flush(timeout: Duration) -> Result<(), String> {
    let (done, finished) = mpsc::channel();
    {
        let channels = CHANNELS
            .lock()
            .map_err(|_| "the vault's channels are poisoned".to_string())?;
        let Some(channels) = channels.as_ref() else {
            return Ok(());
        };
        channels
            .jobs
            .send(Job::Flush { done })
            .map_err(|_| "the key vault stopped before its last writes".to_string())?;
    }
    finished.recv_timeout(timeout).map_err(|_| {
        format!(
            "the key vault did not finish writing within {} s; the last state of a protected container may be lost",
            timeout.as_secs()
        )
    })
}

/// Answers the PIN request of operation `op`; `None` cancels it.
pub fn answer(op: u32, pin: Option<Secret>) {
    if let Ok(channels) = CHANNELS.lock()
        && let Some(channels) = channels.as_ref()
    {
        let _ = channels.answers.send((op, pin));
    }
}

/// Cancels operation `op`: a method waiting for a device stops at its next check, and a
/// PIN request returns.
pub fn cancel(op: u32) {
    CANCELED.store(op, Ordering::SeqCst);
    answer(op, None);
}

/// The events waiting, oldest first.
pub fn take_events() -> Vec<Event> {
    EVENTS
        .lock()
        .map(|mut events| events.drain(..).collect())
        .unwrap_or_default()
}

/// The hardware unlock methods, behind a trait so the logic can be tested with fakes.
pub trait Hardware: Send {
    fn security_key<'a>(&self, asker: &'a mut dyn Prompter) -> Box<dyn UnlockMethod + 'a>;
    fn tpm<'a>(&self, asker: &'a mut dyn Prompter) -> Box<dyn UnlockMethod + 'a>;
}

/// The real devices: libfido2 in this process, the TPM through the helper process.
struct Devices;

impl Hardware for Devices {
    fn security_key<'a>(&self, asker: &'a mut dyn Prompter) -> Box<dyn UnlockMethod + 'a> {
        Box::new(Fido2::new(asker))
    }

    fn tpm<'a>(&self, asker: &'a mut dyn Prompter) -> Box<dyn UnlockMethod + 'a> {
        Box::new(Tpm::new(asker, tpm::backend()))
    }
}

/// The [`Prompter`] of one operation: questions become events, answers come from the UI.
pub struct Asker<'a> {
    op: u32,
    out: &'a dyn Fn(Event),
    answers: &'a Receiver<(u32, Option<Secret>)>,
}

impl Prompter for Asker<'_> {
    fn status(&mut self, status: Status) {
        (self.out)(Event::Status {
            op: self.op,
            status,
        });
    }

    fn canceled(&self) -> bool {
        CANCELED.load(Ordering::SeqCst) == self.op
    }

    fn pin(&mut self, request: &PinRequest) -> Option<Zeroizing<String>> {
        (self.out)(Event::Pin {
            op: self.op,
            request: *request,
        });
        loop {
            match self.answers.recv_timeout(vault::POLL_INTERVAL) {
                // Answers to an earlier operation are stale.
                Ok((op, pin)) if op == self.op => return pin.map(|secret| secret.0),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) if self.canceled() => return None,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

/// Saved logins of one store, without passwords or notes (those are read from the
/// sealed file when needed, so they are not kept in memory while the keyring is open).
struct Index {
    entries: Vec<Entry>,
}

impl Index {
    fn of(logins: &Logins) -> Index {
        Index {
            entries: logins
                .logins
                .iter()
                .map(|l| Entry {
                    id: l.id,
                    origin: l.origin.clone(),
                    username: l.username.clone(),
                    created: l.created,
                    used: l.used,
                    has_note: !l.note.is_empty(),
                })
                .collect(),
        }
    }
}

/// The vault thread's state and logic.
pub struct Keys {
    vault: Vault<DirStore, OsRandom>,
    paths: Paths,
    hardware: Box<dyn Hardware>,
    unlocked: HashMap<KeyringId, UnlockedKeyring>,
    labels: AllLabels,
    throttles: HashMap<KeyringId, Throttle>,
    indexes: BTreeMap<(KeyringId, Scope), Index>,
    passwords: Option<KeyringId>,
}

/// File holding the Passwords keyring's id, in the logins directory.
const PASSWORDS_KEYRING_FILE: &str = "keyring";

fn other(e: impl fmt::Display) -> Failure {
    Failure::Other(e.to_string())
}

fn store_failure(e: StoreError) -> Failure {
    Failure::Other(e.to_string())
}

impl Keys {
    pub fn new(
        vault: Vault<DirStore, OsRandom>,
        paths: Paths,
        hardware: Box<dyn Hardware>,
    ) -> Keys {
        let mut keys = Keys {
            vault,
            paths,
            hardware,
            unlocked: HashMap::new(),
            labels: AllLabels::new(),
            throttles: HashMap::new(),
            indexes: BTreeMap::new(),
            passwords: None,
        };
        keys.passwords = keys.read_passwords_id();
        keys
    }

    fn read_passwords_id(&self) -> Option<KeyringId> {
        let file = self.paths.logins.join(PASSWORDS_KEYRING_FILE);
        let text = std::fs::read_to_string(&file).ok()?;
        let id = KeyringId::from_hex(text.trim());
        if id.is_none() {
            eprintln!(
                "warning: {} does not hold a keyring id; saved passwords cannot be opened",
                file.display()
            );
        }
        id
    }

    fn labels(&mut self, id: KeyringId) -> &mut Labels {
        let file = self.paths.vault.join(format!("{id}.labels"));
        self.labels
            .entry(id)
            .or_insert_with(|| match std::fs::read_to_string(&file) {
                Ok(text) => {
                    let (labels, warning) = Labels::parse(&text);
                    if let Some(warning) = warning {
                        eprintln!("warning: {warning}");
                    }
                    labels
                }
                Err(_) => Labels::default(),
            })
    }

    fn save_labels(&mut self, id: KeyringId) {
        let slots: Vec<SlotId> = match self.unlocked.get(&id) {
            Some(keyring) => keyring.slots().iter().map(|s| s.id).collect(),
            None => return,
        };
        let labels = self.labels(id);
        labels.retain(&slots);
        let text = match serde_json::to_string(labels) {
            Ok(text) => text,
            Err(e) => {
                eprintln!("warning: cannot encode the unlock-method labels: {e}");
                return;
            }
        };
        let file = self.paths.vault.join(format!("{id}.labels"));
        if let Err(e) = store::write_private(&file, text.as_bytes()) {
            eprintln!("warning: cannot save the unlock-method labels: {e}");
        }
    }

    /// Reports every keyring.
    pub fn describe(&mut self, out: &dyn Fn(Event)) {
        let ids = match self.vault.keyrings() {
            Ok(ids) => ids,
            Err(e) => {
                out(Event::Warning(format!("cannot list the keyrings: {e}")));
                Vec::new()
            }
        };
        let mut keyrings = Vec::new();
        for id in ids {
            let (slots, unlocked, protected) = match self.unlocked.get(&id) {
                Some(keyring) => (keyring.slots(), true, keyring.memory_protected()),
                None => match self.vault.load(id) {
                    Ok(keyring) => (keyring.slots(), false, false),
                    Err(e) => {
                        out(Event::Warning(format!("cannot read keyring {id}: {e}")));
                        continue;
                    }
                },
            };
            let kinds: Vec<_> = slots.iter().map(|s| (s.id, s.method)).collect();
            let methods = self.labels(id).methods(&kinds);
            keyrings.push(KeyringView {
                id,
                unlocked,
                methods,
                protected,
            });
        }
        out(Event::Keyrings {
            passwords: self.passwords,
            keyrings,
        });
    }

    /// Carries out one job.
    pub fn run(
        &mut self,
        job: Job,
        out: &dyn Fn(Event),
        answers: &Receiver<(u32, Option<Secret>)>,
    ) {
        let changes_keyrings = !matches!(
            job,
            Job::Logins { .. }
                | Job::Verify { .. }
                | Job::SealContainer { .. }
                | Job::OpenContainer { .. }
                | Job::SealSiteData { .. }
                | Job::OpenSiteData { .. }
                | Job::Flush { .. }
        );
        let op = match &job {
            Job::Unlock { op, .. }
            | Job::Verify { op, .. }
            | Job::Create { op, .. }
            | Job::AddMethod { op, .. }
            | Job::RemoveMethod { op, .. }
            | Job::ChangePassword { op, .. }
            | Job::Rotate { op, .. }
            | Job::Logins { op, .. }
            | Job::SealContainer { op, .. }
            | Job::OpenContainer { op, .. }
            | Job::SealSiteData { op, .. }
            | Job::OpenSiteData { op, .. } => Some(*op),
            Job::Lock { .. } | Job::Flush { .. } => None,
        };
        let result = match job {
            Job::Unlock {
                op,
                keyring,
                method,
                secret,
            } => {
                let asker = &mut Asker { op, out, answers };
                self.unlock(keyring, method, secret, asker, out, false)
            }
            Job::Verify {
                op,
                keyring,
                method,
                secret,
            } => {
                let asker = &mut Asker { op, out, answers };
                self.unlock(keyring, method, secret, asker, out, true)
            }
            Job::Create {
                op,
                purpose,
                method,
                secret,
            } => {
                let asker = &mut Asker { op, out, answers };
                self.create(op, purpose, method, secret, asker, out)
            }
            Job::AddMethod {
                op,
                keyring,
                method,
                secret,
            } => {
                let asker = &mut Asker { op, out, answers };
                self.add_method(op, keyring, method, secret, asker, out)
            }
            Job::RemoveMethod { keyring, slot, .. } => self.remove_method(keyring, slot),
            Job::ChangePassword {
                keyring,
                slot,
                secret,
                ..
            } => self.change_password(keyring, slot, secret),
            Job::Rotate {
                op,
                keyring,
                password,
            } => {
                let mut first = Asker { op, out, answers };
                let mut second = Asker { op, out, answers };
                self.rotate(op, keyring, password, &mut first, &mut second, out)
            }
            Job::Lock { keyring } => {
                self.lock(keyring);
                Ok(())
            }
            Job::Logins { op, store, job } => self.logins(op, store, job, out),
            Job::SealContainer {
                keyring,
                container,
                plain,
                ..
            } => self.seal_container(keyring, container, &plain),
            Job::OpenContainer {
                op,
                keyring,
                container,
            } => self.open_container(keyring, container).map(|state| {
                out(Event::ContainerState {
                    op,
                    container,
                    state,
                })
            }),
            Job::SealSiteData {
                keyring,
                container,
                plain,
                ..
            } => self.seal_site_data(keyring, container, &plain),
            Job::OpenSiteData {
                op,
                keyring,
                container,
            } => self.open_site_data(keyring, container).map(|data| {
                out(Event::SiteData {
                    op,
                    container,
                    data,
                })
            }),
            Job::Flush { done } => {
                let _ = done.send(());
                Ok(())
            }
        };
        // The keyrings first: what happens when the operation is done may depend on them
        // (saving into a keyring that was just created or unlocked).
        if changes_keyrings {
            self.describe(out);
        }
        if let Some(op) = op {
            out(Event::Done { op, result });
        }
    }

    fn method<'a>(
        &self,
        method: Method,
        secret: Option<Secret>,
        asker: &'a mut dyn Prompter,
    ) -> Result<Box<dyn UnlockMethod + 'a>, Failure> {
        match method {
            Method::Password => {
                let secret = secret.ok_or_else(|| other("no password was given"))?;
                if secret.as_str().is_empty() {
                    return Err(other("the password is empty"));
                }
                Ok(Box::new(Password::new(secret.0)))
            }
            Method::RecoveryCode => {
                let secret = secret.ok_or_else(|| other("no recovery code was given"))?;
                let code = RecoveryCode::parse(secret.as_str()).map_err(other)?;
                Ok(Box::new(code.to_password()))
            }
            Method::SecurityKey => Ok(self.hardware.security_key(asker)),
            Method::Tpm => Ok(self.hardware.tpm(asker)),
        }
    }

    fn unlock(
        &mut self,
        id: KeyringId,
        method: Method,
        secret: Option<Secret>,
        asker: &mut dyn Prompter,
        out: &dyn Fn(Event),
        verify_only: bool,
    ) -> Result<(), Failure> {
        if !verify_only && self.unlocked.contains_key(&id) {
            return Ok(());
        }
        let typed = matches!(method, Method::Password | Method::RecoveryCode);
        if typed && let Some(wait) = self.throttles.entry(id).or_default().wait(Instant::now()) {
            return Err(Failure::Throttled(wait));
        }
        let mut unlock_method = self.method(method, secret, asker)?;
        match self.vault.unlock(id, unlock_method.as_mut()) {
            Ok(keyring) => {
                drop(unlock_method);
                self.throttles.entry(id).or_default().succeeded();
                if verify_only {
                    return Ok(());
                }
                if !keyring.memory_protected() {
                    out(Event::Warning(
                        if cfg!(windows) {
                            "the keyring's key could not be locked in memory: it may be written \
                             to the page file (more keys are locked than the process's minimum \
                             working set allows)"
                        } else {
                            "the keyring's key could not be locked in memory: it may be written \
                             to swap or a core dump (raise the memory-lock limit, RLIMIT_MEMLOCK)"
                        }
                        .into(),
                    ));
                }
                self.unlocked.insert(id, keyring);
                Ok(())
            }
            Err(Error::UnlockFailed) if typed => {
                let throttle = self.throttles.entry(id).or_default();
                throttle.failed(Instant::now());
                Err(Failure::Wrong {
                    wait: throttle.wait(Instant::now()),
                })
            }
            Err(Error::Method(MethodError::Canceled)) => Err(Failure::Canceled),
            Err(e) => Err(other(e)),
        }
    }

    fn create(
        &mut self,
        op: u32,
        purpose: Purpose,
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
        if purpose == Purpose::Passwords && self.passwords.is_some() {
            return Err(other("the Passwords keyring exists already"));
        }
        let mut unlock_method = self.method(method, secret, asker)?;
        let mut keyring = match self.vault.create(unlock_method.as_mut()) {
            Ok(keyring) => keyring,
            Err(Error::Method(MethodError::Canceled)) => return Err(Failure::Canceled),
            Err(e) => return Err(other(e)),
        };
        drop(unlock_method);
        let id = keyring.id();
        if policy::needs_recovery_code(method, purpose == Purpose::Passwords) {
            match self.vault.add_recovery_code(&mut keyring) {
                Ok((slot, code)) => {
                    self.labels(id).mark_recovery_code(slot);
                    out(Event::RecoveryCode {
                        op,
                        code: Secret(code.to_display()),
                    });
                }
                Err(e) => {
                    // A keyring that only hardware opens is not kept.
                    let _ = self.vault.delete(id);
                    return Err(other(format!(
                        "cannot add the recovery code, so the keyring was not created: {e}"
                    )));
                }
            }
        }
        if purpose == Purpose::Passwords {
            let file = self.paths.logins.join(PASSWORDS_KEYRING_FILE);
            if let Err(e) = store::write_private(&file, id.to_string().as_bytes()) {
                let _ = self.vault.delete(id);
                return Err(other(format!("cannot record the Passwords keyring: {e}")));
            }
            self.passwords = Some(id);
        }
        self.unlocked.insert(id, keyring);
        self.save_labels(id);
        out(Event::Created {
            keyring: id,
            purpose,
        });
        Ok(())
    }

    fn add_method(
        &mut self,
        op: u32,
        id: KeyringId,
        method: Method,
        secret: Option<Secret>,
        asker: &mut dyn Prompter,
        out: &dyn Fn(Event),
    ) -> Result<(), Failure> {
        if !self.unlocked.contains_key(&id) {
            return Err(Failure::Locked);
        }
        if method == Method::RecoveryCode {
            let keyring = self.unlocked.get_mut(&id).ok_or(Failure::Locked)?;
            let (slot, code) = self.vault.add_recovery_code(keyring).map_err(other)?;
            self.labels(id).mark_recovery_code(slot);
            self.save_labels(id);
            out(Event::RecoveryCode {
                op,
                code: Secret(code.to_display()),
            });
            return Ok(());
        }
        let mut unlock_method = self.method(method, secret, asker)?;
        let keyring = self.unlocked.get_mut(&id).ok_or(Failure::Locked)?;
        match self.vault.add_slot(keyring, unlock_method.as_mut()) {
            Ok(_) => {
                drop(unlock_method);
                self.save_labels(id);
                Ok(())
            }
            Err(Error::Method(MethodError::Canceled)) => Err(Failure::Canceled),
            Err(e) => Err(other(e)),
        }
    }

    fn methods_of(&mut self, id: KeyringId) -> Result<Vec<(SlotId, Option<Method>)>, Failure> {
        let kinds: Vec<_> = self
            .unlocked
            .get(&id)
            .ok_or(Failure::Locked)?
            .slots()
            .iter()
            .map(|s| (s.id, s.method))
            .collect();
        Ok(self.labels(id).methods(&kinds))
    }

    fn remove_method(&mut self, id: KeyringId, slot: SlotId) -> Result<(), Failure> {
        let methods = self.methods_of(id)?;
        policy::may_remove(&methods, slot).map_err(Failure::Other)?;
        let keyring = self.unlocked.get_mut(&id).ok_or(Failure::Locked)?;
        self.vault.remove_slot(keyring, slot).map_err(other)?;
        self.save_labels(id);
        Ok(())
    }

    fn change_password(
        &mut self,
        id: KeyringId,
        slot: SlotId,
        secret: Secret,
    ) -> Result<(), Failure> {
        let methods = self.methods_of(id)?;
        if !methods
            .iter()
            .any(|(s, m)| *s == slot && *m == Some(Method::Password))
        {
            return Err(other("that unlock method is not a password"));
        }
        if secret.as_str().is_empty() {
            return Err(other("the password is empty"));
        }
        let keyring = self.unlocked.get_mut(&id).ok_or(Failure::Locked)?;
        self.vault
            .replace_slot(keyring, slot, &mut Password::new(secret.0))
            .map_err(other)?;
        self.save_labels(id);
        Ok(())
    }

    fn rotate(
        &mut self,
        op: u32,
        id: KeyringId,
        password: Option<Secret>,
        key_asker: &mut dyn Prompter,
        tpm_asker: &mut dyn Prompter,
        out: &dyn Fn(Event),
    ) -> Result<(), Failure> {
        let methods = self.methods_of(id)?;
        let has = |m: Method| methods.iter().any(|(_, x)| *x == Some(m));
        if has(Method::Password) && password.is_none() {
            return Err(other("rotating the keys needs a new password"));
        }
        let mut enrolled: Vec<Box<dyn UnlockMethod + '_>> = Vec::new();
        if let Some(password) = password {
            if password.as_str().is_empty() {
                return Err(other("the password is empty"));
            }
            enrolled.push(Box::new(Password::new(password.0)));
        }
        if has(Method::SecurityKey) {
            enrolled.push(self.hardware.security_key(key_asker));
        }
        if has(Method::Tpm) {
            enrolled.push(self.hardware.tpm(tpm_asker));
        }
        if enrolled.is_empty() {
            return Err(other(
                "rotating the keys needs a password, a security key or the TPM to enroll again",
            ));
        }
        // Saved logins and protected containers' states and site data: re-sealed
        // together, and every file is staged, committed and finished the same way
        // (`.next` beside it).
        let logins = store::sealed_stores(&self.paths.logins, id).map_err(other)?;
        let states = container_state::sealed_states(&self.paths.root, id).map_err(other)?;
        let site_data = container_site_data::sealed_files(&self.paths.root, id).map_err(other)?;
        let stores: Vec<(Vec<u8>, PathBuf, Vec<u8>)> = logins
            .into_iter()
            .map(|(scope, file, bytes)| (scope.context(), file, bytes))
            .chain(
                states
                    .into_iter()
                    .map(|(c, file, bytes)| (container_state::context(c), file, bytes)),
            )
            .chain(
                site_data
                    .into_iter()
                    .map(|(c, file, bytes)| (container_site_data::context(c), file, bytes)),
            )
            .collect();
        let pairs: Vec<(&[u8], &[u8])> = stores
            .iter()
            .map(|(c, _, b)| (c.as_slice(), b.as_slice()))
            .collect();
        let mut refs: Vec<&mut dyn UnlockMethod> = enrolled
            .iter_mut()
            .map(|m| m.as_mut() as &mut dyn UnlockMethod)
            .collect();
        let keyring = self.unlocked.get(&id).ok_or(Failure::Locked)?;
        let pending = match self.vault.prepare_rekey(keyring, &mut refs, &pairs) {
            Ok(pending) => pending,
            Err(Error::Method(MethodError::Canceled)) => return Err(Failure::Canceled),
            Err(e) => return Err(other(e)),
        };
        drop(refs);
        drop(enrolled);
        for ((_, file, _), resealed) in stores.iter().zip(pending.resealed()) {
            if let Err(e) = store::stage(file, resealed) {
                for (_, file, _) in &stores {
                    store::unstage(file);
                }
                return Err(other(format!("cannot write the re-encrypted logins: {e}")));
            }
        }
        let keyring = self.unlocked.get_mut(&id).ok_or(Failure::Locked)?;
        if let Err(e) = self.vault.commit_rekey(keyring, pending) {
            for (_, file, _) in &stores {
                store::unstage(file);
            }
            return Err(other(e));
        }
        for (_, file, _) in &stores {
            if let Err(e) = store::finish(file) {
                out(Event::Warning(format!(
                    "a re-encrypted logins file is finished at the next unlock: {e}"
                )));
            }
        }
        self.indexes.retain(|(k, _), _| *k != id);
        self.labels.insert(id, Labels::default());
        let keyring = self.unlocked.get_mut(&id).ok_or(Failure::Locked)?;
        match self.vault.add_recovery_code(keyring) {
            Ok((slot, code)) => {
                self.labels(id).mark_recovery_code(slot);
                out(Event::RecoveryCode {
                    op,
                    code: Secret(code.to_display()),
                });
            }
            Err(e) => out(Event::Warning(format!(
                "the keys were rotated, but the new recovery code could not be added: {e}; \
                 add one in the settings"
            ))),
        }
        self.save_labels(id);
        Ok(())
    }

    fn lock(&mut self, id: Option<KeyringId>) {
        match id {
            Some(id) => {
                self.unlocked.remove(&id);
                self.indexes.retain(|(k, _), _| *k != id);
            }
            None => {
                self.unlocked.clear();
                self.indexes.clear();
            }
        }
    }

    fn seal_container(
        &mut self,
        keyring: KeyringId,
        container: ContainerId,
        plain: &Plain,
    ) -> Result<(), Failure> {
        let unlocked = self.unlocked.get(&keyring).ok_or(Failure::Locked)?;
        let file = container_state::path(&self.paths.root, keyring, container);
        container_state::save(&file, &mut self.vault, unlocked, container, &plain.0).map_err(other)
    }

    fn open_container(
        &mut self,
        keyring: KeyringId,
        container: ContainerId,
    ) -> Result<Option<State>, Failure> {
        let unlocked = self.unlocked.get(&keyring).ok_or(Failure::Locked)?;
        let file = container_state::path(&self.paths.root, keyring, container);
        container_state::load(&file, unlocked, container).map_err(other)
    }

    fn seal_site_data(
        &mut self,
        keyring: KeyringId,
        container: ContainerId,
        plain: &Plain,
    ) -> Result<(), Failure> {
        let unlocked = self.unlocked.get(&keyring).ok_or(Failure::Locked)?;
        let file = container_site_data::path(&self.paths.root, keyring, container);
        container_site_data::save(&file, &mut self.vault, unlocked, container, &plain.0)
            .map_err(other)
    }

    fn open_site_data(
        &mut self,
        keyring: KeyringId,
        container: ContainerId,
    ) -> Result<Option<SiteData>, Failure> {
        let unlocked = self.unlocked.get(&keyring).ok_or(Failure::Locked)?;
        let file = container_site_data::path(&self.paths.root, keyring, container);
        container_site_data::load(&file, unlocked, container).map_err(other)
    }

    /// Opens a whole store, passwords included.
    fn open_store(&mut self, store: StoreRef) -> Result<Logins, Failure> {
        let keyring = self.unlocked.get(&store.keyring).ok_or(Failure::Locked)?;
        let file = store::path(&self.paths.logins, store.keyring, store.scope);
        let logins = store::load(&file, keyring, store.scope).map_err(store_failure)?;
        self.indexes
            .insert((store.keyring, store.scope), Index::of(&logins));
        Ok(logins)
    }

    fn write_store(&mut self, store: StoreRef, logins: &Logins) -> Result<(), Failure> {
        let keyring = self.unlocked.get(&store.keyring).ok_or(Failure::Locked)?;
        let file = store::path(&self.paths.logins, store.keyring, store.scope);
        store::save(&file, &mut self.vault, keyring, store.scope, logins).map_err(store_failure)?;
        self.indexes
            .insert((store.keyring, store.scope), Index::of(logins));
        Ok(())
    }

    fn index(&mut self, store: StoreRef) -> Result<&Index, Failure> {
        if !self.indexes.contains_key(&(store.keyring, store.scope)) {
            self.open_store(store)?;
        }
        self.indexes
            .get(&(store.keyring, store.scope))
            .ok_or(Failure::Locked)
    }

    fn logins(
        &mut self,
        op: u32,
        store: StoreRef,
        job: LoginJob,
        out: &dyn Fn(Event),
    ) -> Result<(), Failure> {
        match job {
            LoginJob::Usernames { origin } => {
                let index = self.index(store)?;
                let logins = index
                    .entries
                    .iter()
                    .filter(|e| e.origin == origin)
                    .map(|e| (e.id, e.username.clone()))
                    .collect();
                out(Event::Usernames { op, logins });
            }
            LoginJob::Check {
                origin,
                username,
                password,
            } => {
                let logins = self.open_store(store)?;
                let outcome = if logins.never.contains(&origin) {
                    CheckOutcome::Never
                } else {
                    match logins
                        .logins
                        .iter()
                        .find(|l| l.origin == origin && l.username == username)
                    {
                        None => CheckOutcome::Save,
                        Some(l) if l.password.as_str() == password.as_str() => CheckOutcome::Saved,
                        Some(_) => CheckOutcome::Update,
                    }
                };
                out(Event::Check { op, outcome });
            }
            LoginJob::Save {
                origin,
                username,
                password,
                now,
            } => {
                check_login(&username, password.as_str(), "").map_err(Failure::Other)?;
                let mut logins = self.open_store(store)?;
                logins.never.retain(|o| *o != origin);
                match logins
                    .logins
                    .iter_mut()
                    .find(|l| l.origin == origin && l.username == username)
                {
                    Some(login) => login.password = password.0,
                    None => {
                        let id = self.new_login_id(&logins)?;
                        logins.logins.push(Login {
                            id,
                            origin,
                            username,
                            password: password.0,
                            note: Zeroizing::new(String::new()),
                            created: now,
                            used: 0,
                        });
                    }
                }
                self.write_store(store, &logins)?;
            }
            LoginJob::Never { origin } => {
                let mut logins = self.open_store(store)?;
                if !logins.never.contains(&origin) {
                    logins.never.push(origin);
                    self.write_store(store, &logins)?;
                }
            }
            LoginJob::Password { id, filled } => {
                let mut logins = self.open_store(store)?;
                let login = logins
                    .logins
                    .iter_mut()
                    .find(|l| l.id == id)
                    .ok_or_else(|| other("that login is no longer saved"))?;
                let username = login.username.clone();
                let password = Secret(Zeroizing::new(login.password.as_str().to_string()));
                if let Some(now) = filled {
                    login.used = now;
                    self.write_store(store, &logins)?;
                }
                out(Event::Password {
                    op,
                    username,
                    password,
                });
            }
            LoginJob::List => {
                let entries = self.index(store)?.entries.clone();
                out(Event::List { store, entries });
            }
            LoginJob::Edit {
                id,
                username,
                password,
                note,
            } => {
                let mut logins = self.open_store(store)?;
                let (origin, duplicate) = {
                    let login = logins
                        .logins
                        .iter()
                        .find(|l| l.id == id)
                        .ok_or_else(|| other("that login is no longer saved"))?;
                    let origin = login.origin.clone();
                    let duplicate = logins
                        .logins
                        .iter()
                        .any(|l| l.id != id && l.origin == origin && l.username == username);
                    (origin, duplicate)
                };
                let _ = origin;
                if duplicate {
                    return Err(other("this site already has a login with that user name"));
                }
                let login = logins
                    .logins
                    .iter_mut()
                    .find(|l| l.id == id)
                    .ok_or_else(|| other("that login is no longer saved"))?;
                login.username = username;
                if let Some(password) = password {
                    login.password = password.0;
                }
                if let Some(note) = note {
                    login.note = note.0;
                }
                check_login(&login.username, &login.password, &login.note)
                    .map_err(Failure::Other)?;
                self.write_store(store, &logins)?;
            }
            LoginJob::Delete { id } => {
                let mut logins = self.open_store(store)?;
                let before = logins.logins.len();
                logins.logins.retain(|l| l.id != id);
                if logins.logins.len() == before {
                    return Err(other("that login is no longer saved"));
                }
                self.write_store(store, &logins)?;
            }
        }
        Ok(())
    }

    fn new_login_id(&self, logins: &Logins) -> Result<LoginId, Failure> {
        loop {
            let mut bytes = [0u8; 16];
            vault::Random::fill(&mut OsRandom, &mut bytes).map_err(|e| other(e.0))?;
            let id = LoginId(bytes);
            if !logins.logins.iter().any(|l| l.id == id) {
                return Ok(id);
            }
        }
    }
}

#[cfg(test)]
mod tests;
