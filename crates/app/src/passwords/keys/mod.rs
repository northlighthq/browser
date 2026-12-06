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

mod hints;
mod policy;
mod sync_keyring;
mod tags;
mod throttle;
mod tpm;

pub use sync_keyring::{Session as SyncSession, SyncError, SyncJob};

pub use hints::HintJob;
pub use policy::{AUTO_LOCK_MINUTES, DEFAULT_AUTO_LOCK_MINUTES, Method, auto_lock_minutes};
pub use tags::TagJob;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use vault::{
    DirStore, Error, Fido2, InboxKey, KeyringId, MethodError, OsRandom, Password, PinRequest,
    Prompter, RecoveryCode, SlotId, Status, Tpm, UnlockMethod, UnlockedKeyring, Vault, Zeroizing,
};

use crate::passwords::logins::hints as hint_format;
use crate::passwords::logins::options::{self, Options};
use crate::passwords::logins::origin::Origin;
use crate::passwords::logins::queue::{self, ItemId, Pending};
#[cfg(target_os = "linux")]
use crate::passwords::logins::record::MAX_LOGINS;
use crate::passwords::logins::record::{Login, LoginId, Logins, check_login};
use crate::passwords::logins::review::{self, Kind, Merged, Review};
use crate::passwords::logins::store::{self, Scope, StoreError};
use crate::workspace::container_site_data::{self, SiteData};
use crate::workspace::container_state::{self, State};
use crate::workspace::saved_session::{
    SavedSession, files as session_files, writer as session_writer,
};
use crate::workspace::session::ContainerId;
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
    /// The sync keyring (`sync_keyring`): a new group's, or the copy of the group the
    /// last [`SyncJob::Join`] opened.
    Sync,
}

/// Which saved logins a request is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreRef {
    pub keyring: KeyringId,
    pub scope: Scope,
}

/// A sealed file to seal again in a rekey: its context, path and sealed bytes.
type Restaged = (Vec<u8>, PathBuf, Vec<u8>);

/// Waiting sessions that opened, and those that did not with why.
type OpenedSessions = (Vec<(PathBuf, SavedSession)>, Vec<(PathBuf, String)>);

/// Pins the session's thread to `key`. When the thread does not run (it failed to
/// start, which it reported then, or in tests of this module) nothing is sealed anyway.
fn send_session_key(key: InboxKey) {
    let _ = session_writer::send(session_writer::Message::Key(key));
}

/// A file the browser seals under the Passwords keyring about installed plugins
/// (`plugins::install::seal`).
// Only installed plugins (Linux) have such files.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginFile {
    /// The plugin-set seal: the digest of the install records.
    Set,
    /// A plugin's sensitive grants, bound to the plugin and its pinned key.
    Grants {
        id: String,
        key: package::key::PublicKey,
    },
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
    /// Opens the sessions of earlier runs waiting to be restored
    /// (`saved_session::files::waiting`) with the Passwords keyring: answered with
    /// [`Event::Sessions`].
    OpenSessions { op: u32, keyring: KeyringId },
    /// Seals `plain` under the Passwords keyring and writes it as `file`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    SealPluginFile {
        op: u32,
        file: PluginFile,
        plain: Plain,
    },
    /// Opens `file` under the Passwords keyring: answered with [`Event::PluginFile`].
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    OpenPluginFile { op: u32, file: PluginFile },
    /// Answers on `done` once every job sent before it has run (at exit, so the process
    /// does not end in the middle of writing).
    Flush { done: Sender<()> },
    /// Answers on `held` once every job sent before it has run, then runs nothing until
    /// `release` answers or is dropped, at most [`HOLD_LIMIT`]: a backup reads the
    /// keyrings, stores and sealed files meanwhile, so it never takes a keyring file
    /// from after a rotation with stores from before it.
    Hold {
        held: Sender<()>,
        release: Receiver<()>,
    },
    /// Whether the password-reuse check is on, which keeps saved-password tags for it
    /// (`logins::tags`): on, they are brought in line with the stores of the Passwords
    /// keyring when it is unlocked; off, they are deleted.
    ReuseTags { on: bool },
    /// Saved logins.
    Logins {
        op: u32,
        store: StoreRef,
        job: LoginJob,
    },
    /// Saves a login from the save card: into the store if its keyring is unlocked,
    /// otherwise sealed to the keyring's inbox key until the next unlock (answered with
    /// [`Event::Queued`]).
    SaveLocked {
        op: u32,
        store: StoreRef,
        origin: Origin,
        username: String,
        password: Secret,
        now: i64,
    },
    /// Changes the saved passwords' options; the keyring must be unlocked.
    SetOptions {
        op: u32,
        keyring: KeyringId,
        options: Options,
    },
    /// Acts on a login saved while locked, from the review list.
    Review {
        op: u32,
        keyring: KeyringId,
        action: ReviewAction,
    },
    /// Sync's keys and sealed files (`sync_keyring`).
    Sync(SyncJob),
}

/// What the user decided about a login saved while locked.
#[derive(Debug)]
pub enum ReviewAction {
    /// Keeps entry `id`, with the user's corrections: an added login is edited; a
    /// conflicting or rejected one replaces the password saved for its site and user name
    /// (or is added under a corrected user name).
    Keep {
        id: ItemId,
        username: Option<String>,
        password: Option<Secret>,
    },
    /// Discards entry `id`: an added login is deleted again, an unreadable file is
    /// deleted, anything else is dropped.
    Discard { id: ItemId },
    /// Keeps every added login as it is and clears them from the list.
    KeepAdded,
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
    /// One login's password; with `filled` at that time, it counts as used. With
    /// `origin`, only if the login is saved for that origin (a fill).
    Password {
        id: LoginId,
        filled: Option<i64>,
        origin: Option<Origin>,
    },
    /// The sites whose saved password `typed` ends with (`whole`: equals); see
    /// `security::reuse`. Only the sites are answered, never a password.
    Reused {
        typed: Secret,
        whole: bool,
    },
    /// Every login, without passwords.
    List,
    /// The origin of every login, and nothing else: what the scam checks keep in
    /// memory while they need to know the sites of saved logins.
    Origins,
    Edit {
        id: LoginId,
        username: String,
        password: Option<Secret>,
        note: Option<Secret>,
    },
    Delete {
        id: LoginId,
    },
    /// Adds logins imported from another browser, all in one write. A login saved for
    /// the same site and user name is never replaced; answered with
    /// [`Event::Imported`].
    #[cfg(target_os = "linux")]
    Import {
        logins: Vec<ImportedLogin>,
        now: i64,
    },
}

/// A login read from another browser's profile (`shell::importer`).
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub struct ImportedLogin {
    pub origin: Origin,
    pub username: String,
    pub password: Secret,
}

/// What an import did with the logins it was given.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportCounts {
    /// Saved as new logins.
    pub added: u32,
    /// Already saved with the same password.
    pub same: u32,
    /// A different password is saved for the same site and user name; the saved one
    /// was kept.
    pub kept: u32,
    /// Refused by the login rules (`check_login`): too long, control characters.
    pub refused: u32,
    /// Not added because the store holds `MAX_LOGINS` logins.
    pub full: u32,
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
    /// Logins can be saved while it is locked: its inbox key is on disk, readable, and
    /// the one used before in this session (the Passwords keyring only).
    pub locked_saves: bool,
    /// User-name hints are on disk (the Passwords keyring only).
    pub hints: bool,
    /// The saved passwords' options, while the Passwords keyring is unlocked.
    pub options: Option<Options>,
}

/// A login saved while locked, as the review list shows it (without its password).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewView {
    pub id: ItemId,
    pub kind: Kind,
    pub scope: Scope,
    pub origin: Option<Origin>,
    pub username: String,
    pub saved_at: i64,
    pub reason: String,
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
    /// The sites (registrable domains) that saved the password a `Reused` job named.
    Reused {
        op: u32,
        sites: Vec<String>,
    },
    /// Whether the password a tag check named ([`check_tags`]) may be one saved for
    /// another site than the page's: its tag matched, and no login of the page's site
    /// has that tag.
    MaybeReused {
        op: u32,
        foreign: bool,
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
    /// The origin of each login of `store`, as an `Origins` job asked; no user name.
    Origins {
        store: StoreRef,
        origins: Vec<Origin>,
    },
    /// A login from the save card was sealed until the next unlock.
    Queued {
        op: u32,
    },
    /// What an `Import` job did.
    #[cfg(target_os = "linux")]
    Imported {
        op: u32,
        counts: ImportCounts,
    },
    /// The logins saved while locked that the user has not reviewed yet; `fresh` lists
    /// those merged by the unlock that just happened.
    Review {
        keyring: KeyringId,
        entries: Vec<ReviewView>,
        fresh: Vec<ItemId>,
    },
    /// The user-name hints of a site, for the dropdown while locked: login id and text.
    Hints {
        op: u32,
        hints: Vec<(LoginId, String)>,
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
    /// The waiting sessions an `OpenSessions` job opened, and those that did not open
    /// (with why): a file is named by its path, so the browser removes exactly those it
    /// restored.
    Sessions {
        op: u32,
        opened: Vec<(PathBuf, SavedSession)>,
        failed: Vec<(PathBuf, String)>,
    },
    /// An opened plugin file; `None` when there is none. A file that does not open
    /// (sealed for another plugin, key or keyring, or changed) ends the operation with
    /// an error instead.
    PluginFile {
        op: u32,
        plain: Option<Plain>,
    },
    /// The sync keyring was created; `upload` is the storage copy of a new group's
    /// keyring, to write before sync starts (`None` when joining).
    SyncCreated {
        keyring: KeyringId,
        upload: Option<Vec<u8>>,
    },
    /// Which keyring sync uses, if sync is set up; sent with every [`Event::Keyrings`].
    SyncKeyring(Option<KeyringId>),
    /// Something the user should know that is not an operation's result.
    Warning(String),
    /// Like `Warning`, but the window shows it at once, not only the settings: what
    /// happened to logins saved while locked, or to files that should not be there.
    Alert(String),
}

/// What the UI thread is told when events are waiting.
pub type Notify = Box<dyn Fn() + Send + Sync>;

/// The vault thread's channels.
struct Channels {
    jobs: Sender<Job>,
    answers: Sender<(u32, Option<Secret>)>,
    hints: Sender<HintJob>,
    tags: Sender<TagJob>,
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
    let (hint_jobs, hint_rx) = mpsc::channel();
    let notify: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::from(notify);
    let out = move |event: Event| {
        if let Ok(mut events) = EVENTS.lock() {
            events.push_back(event);
        }
        notify();
    };
    let hint_out = out.clone();
    let hint_dir = paths.logins.clone();
    std::thread::Builder::new()
        .name("hints".into())
        .spawn(move || {
            let mut hints = hints::Hints::new(hint_dir);
            while let Ok(job) = hint_rx.recv() {
                hints.run(job, &hint_out);
            }
        })
        .map_err(|e| format!("cannot start the user-name hints' thread: {e}"))?;
    let (tag_jobs, tag_rx) = mpsc::channel();
    let tag_out = out.clone();
    let tag_dir = paths.logins.clone();
    std::thread::Builder::new()
        .name("tags".into())
        .spawn(move || {
            let mut files = tags::TagFiles::new(tag_dir);
            while let Ok(job) = tag_rx.recv() {
                files.run(job, &tag_out);
            }
        })
        .map_err(|e| format!("cannot start the saved-password tags' thread: {e}"))?;
    let vault_hints = hint_jobs.clone();
    let vault_tags = tag_jobs.clone();
    std::thread::Builder::new()
        .name("vault".into())
        .spawn(move || {
            let mut keys = Keys::new(Vault::new(store, OsRandom), paths, Box::new(Devices));
            keys.hints = Some(vault_hints);
            keys.tags = Some(vault_tags);
            keys.describe(&out);
            while let Ok(job) = job_rx.recv() {
                keys.run(job, &out, &answer_rx);
            }
        })
        .map_err(|e| format!("cannot start the vault's thread: {e}"))?;
    let mut channels = CHANNELS
        .lock()
        .map_err(|_| "the vault's channels are poisoned".to_string())?;
    *channels = Some(Channels {
        jobs,
        answers,
        hints: hint_jobs,
        tags: tag_jobs,
    });
    Ok(())
}

/// Asks the tags' thread whether `typed`, on a page of `site`, may be a password saved
/// in `scope` of `keyring` for another site, answered with [`Event::MaybeReused`] for
/// `op`. It does not wait behind the vault's thread, and works while the keyring is
/// locked.
///
/// # Errors
/// The thread is not running.
pub fn check_tags(
    op: u32,
    keyring: KeyringId,
    scope: Scope,
    site: String,
    typed: Secret,
) -> Result<(), String> {
    let channels = CHANNELS
        .lock()
        .map_err(|_| "the vault's channels are poisoned".to_string())?;
    let channels = channels.as_ref().ok_or("the key vault is not running")?;
    channels
        .tags
        .send(TagJob::Check {
            op,
            keyring,
            scope,
            site,
            typed,
        })
        .map_err(|_| "the saved-password tags' thread has stopped".to_string())
}

/// Asks the hints' thread for the user-name hints of `origin` in `scope` of `keyring`,
/// answered with [`Event::Hints`] for `op`. It does not wait behind the vault's thread.
///
/// # Errors
/// The thread is not running.
pub fn lookup_hints(
    op: u32,
    keyring: KeyringId,
    scope: Scope,
    origin: &Origin,
) -> Result<(), String> {
    let channels = CHANNELS
        .lock()
        .map_err(|_| "the vault's channels are poisoned".to_string())?;
    let channels = channels.as_ref().ok_or("the key vault is not running")?;
    channels
        .hints
        .send(HintJob::Lookup {
            op,
            keyring,
            input: hint_format::input(scope, origin),
        })
        .map_err(|_| "the user-name hints' thread has stopped".to_string())
}

/// Longest a [`Job::Hold`] keeps the vault's thread waiting: reading a profile's
/// keyrings and sealed files takes far less, and the keyrings must not stay unusable
/// if the holder stops answering.
pub const HOLD_LIMIT: Duration = Duration::from_secs(30);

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

    /// The logins of each site: id and user name, in the store's order.
    fn by_site(&self) -> BTreeMap<Origin, Vec<(LoginId, String)>> {
        let mut sites: BTreeMap<Origin, Vec<(LoginId, String)>> = BTreeMap::new();
        for e in &self.entries {
            sites
                .entry(e.origin.clone())
                .or_default()
                .push((e.id, e.username.clone()));
        }
        sites
    }
}

/// The sites whose logins (ids and user names) differ between two states of a store,
/// with what `after` holds for each; an empty list means the site has none left. What
/// the user-name hints must be rewritten for.
fn changed_sites(before: Option<&Index>, after: &Index) -> Vec<(Origin, Vec<(LoginId, String)>)> {
    let before = before.map(Index::by_site).unwrap_or_default();
    let mut after = after.by_site();
    let mut changed: Vec<(Origin, Vec<(LoginId, String)>)> = before
        .iter()
        .filter(|(origin, _)| !after.contains_key(*origin))
        .map(|(origin, _)| (origin.clone(), Vec::new()))
        .collect();
    let kept: Vec<Origin> = after
        .iter()
        .filter(|(origin, logins)| before.get(*origin) == Some(*logins))
        .map(|(origin, _)| origin.clone())
        .collect();
    for origin in kept {
        after.remove(&origin);
    }
    changed.extend(after);
    changed
}

/// A login as the tags' thread needs it; `None` for a login whose origin names no site.
fn plain(scope: Scope, login: &Login) -> Option<tags::Plain> {
    Some(tags::Plain {
        scope,
        login: login.id,
        site: crate::security::sites::site_of(&login.origin.to_string())?,
        password: Zeroizing::new(login.password.as_str().to_string()),
    })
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
    /// The saved passwords' options, read when their keyring was unlocked.
    options: HashMap<KeyringId, Options>,
    /// The inbox key used for a keyring in this session: derived at an unlock, or read
    /// from disk at the first save while locked. A key file that changes afterwards is
    /// refused instead of used.
    pinned: HashMap<KeyringId, InboxKey>,
    /// The hints' thread, which writes hints after a store changed (`None` in tests that
    /// do not look at hints).
    hints: Option<Sender<HintJob>>,
    /// The tags' thread (`None` in tests that do not look at tags).
    tags: Option<Sender<TagJob>>,
    /// The password-reuse check is on: the Passwords keyring's logins get tags.
    reuse_tags: bool,
    /// The sync keyring, when sync is set up.
    sync: Option<KeyringId>,
    /// What the next sync keyring is created with.
    sync_pending: Option<sync_keyring::PendingSync>,
    /// The device's sync secrets, opened while the sync keyring is unlocked.
    sync_secrets: Option<::sync::Secrets>,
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
            options: HashMap::new(),
            pinned: HashMap::new(),
            hints: None,
            tags: None,
            reuse_tags: false,
            sync: None,
            sync_pending: None,
            sync_secrets: None,
        };
        keys.passwords = keys.read_passwords_id();
        keys.sync = keys.read_sync_id();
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
            let passwords = self.passwords == Some(id);
            keyrings.push(KeyringView {
                id,
                unlocked,
                methods,
                protected,
                locked_saves: passwords && self.locked_key(id).is_ok(),
                hints: passwords && hints::present(&self.paths.logins, id),
                options: if passwords && unlocked {
                    self.options.get(&id).copied()
                } else {
                    None
                },
            });
        }
        out(Event::Keyrings {
            passwords: self.passwords,
            keyrings,
        });
        out(Event::SyncKeyring(self.sync));
    }

    /// Carries out one job.
    pub fn run(
        &mut self,
        job: Job,
        out: &dyn Fn(Event),
        answers: &Receiver<(u32, Option<Secret>)>,
    ) {
        let changes_keyrings = match &job {
            Job::Sync(sync) => sync.changes_keyrings(),
            _ => true,
        } && !matches!(
            job,
            Job::Logins { .. }
                | Job::Verify { .. }
                | Job::SealContainer { .. }
                | Job::OpenContainer { .. }
                | Job::SealSiteData { .. }
                | Job::OpenSiteData { .. }
                | Job::SealPluginFile { .. }
                | Job::OpenPluginFile { .. }
                | Job::OpenSessions { .. }
                | Job::Flush { .. }
                | Job::Hold { .. }
                | Job::ReuseTags { .. }
                | Job::Review { .. }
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
            | Job::OpenSiteData { op, .. }
            | Job::SealPluginFile { op, .. }
            | Job::OpenPluginFile { op, .. }
            | Job::OpenSessions { op, .. }
            | Job::SaveLocked { op, .. }
            | Job::SetOptions { op, .. }
            | Job::Review { op, .. } => Some(*op),
            Job::Sync(sync) => sync.op(),
            Job::Lock { .. } | Job::Flush { .. } | Job::Hold { .. } | Job::ReuseTags { .. } => None,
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
            Job::SealPluginFile { file, plain, .. } => self.seal_plugin_file(&file, &plain),
            Job::OpenSessions { op, keyring } => self
                .open_sessions(keyring)
                .map(|(opened, failed)| out(Event::Sessions { op, opened, failed })),
            Job::OpenPluginFile { op, file } => self
                .open_plugin_file(&file)
                .map(|plain| out(Event::PluginFile { op, plain })),
            Job::Flush { done } => {
                let _ = done.send(());
                Ok(())
            }
            Job::Hold { held, release } => {
                if held.send(()).is_ok() {
                    // Released early, or by a dropped sender, the wait simply ends.
                    let _ = release.recv_timeout(HOLD_LIMIT);
                }
                Ok(())
            }
            Job::ReuseTags { on } => {
                self.set_reuse_tags(on);
                Ok(())
            }
            Job::SaveLocked {
                op,
                store,
                origin,
                username,
                password,
                now,
            } => {
                let pending = Pending {
                    scope: store.scope,
                    saved_at: now,
                    origin,
                    username,
                    password: password.0,
                };
                self.save_locked(op, store, pending, out)
            }
            Job::SetOptions {
                keyring, options, ..
            } => self.set_options(keyring, options, out),
            Job::Review {
                keyring, action, ..
            } => self.review(keyring, action, out),
            Job::Sync(job) => self.run_sync(job),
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
                if self.passwords == Some(id) {
                    self.after_unlock(id, out);
                }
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
        if purpose == Purpose::Sync {
            return self.create_sync(op, method, secret, asker, out);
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
        if purpose == Purpose::Passwords {
            self.options.insert(id, Options::default());
            self.sync_inbox_key(id, out);
            self.sync_session_key(id, out);
        }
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
        if self.sync == Some(id) {
            // Every device holds the sync key; a new one needs every device enrolled
            // again, which sync does not do yet.
            return Err(other(
                "the sync keyring's keys cannot be rotated; to start with new keys, stop sync, delete the synced data and turn sync on again",
            ));
        }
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
        // Logins saved while locked are merged first: they are sealed to the inbox key,
        // which the rotation replaces.
        if self.passwords == Some(id) {
            let swapped = self.check_inbox_key(id);
            if let Some(why) = &swapped {
                out(Event::Alert(format!(
                    "Logins saved while locked were not added: {why}."
                )));
            }
            let fresh = self.drain_queue(id, swapped.as_deref(), out);
            if !fresh.is_empty()
                && let Ok(list) = self.load_review(id)
            {
                self.send_review(id, &list, fresh, out);
            }
            let left = queue::list(&queue::queue_dir(&self.paths.logins, id)).map_err(other)?;
            if !left.items.is_empty() {
                return Err(other(
                    "logins saved while locked are still waiting to be added; the keys were not rotated",
                ));
            }
            // Sessions of earlier runs are sealed to the inbox key too, and only the
            // user decides about them (restore or discard).
            if !session_files::waiting(&self.paths.root)
                .map_err(other)?
                .is_empty()
            {
                return Err(other(
                    "the tabs of an earlier session wait to be restored or discarded; the keys were not rotated",
                ));
            }
        }
        // Saved logins, the review list, the options and protected containers' states and
        // site data: re-sealed together, and every file is staged, committed and finished
        // the same way (`.next` beside it).
        let logins = store::sealed_stores(&self.paths.logins, id).map_err(other)?;
        let states = container_state::sealed_states(&self.paths.root, id).map_err(other)?;
        let site_data = container_site_data::sealed_files(&self.paths.root, id).map_err(other)?;
        let mut extra = Vec::new();
        for (name, context) in [("review", review::CONTEXT), ("options", options::CONTEXT)] {
            let file = self.paths.logins.join(format!("{id}.{name}"));
            match store::read_private(&file) {
                Ok(bytes) => extra.push((context.to_vec(), file, bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(other(e)),
            }
        }
        // The plugin-set seal and plugins' sensitive grants are sealed under the
        // Passwords keyring.
        if self.passwords == Some(id) {
            let (files, left) = self.sealed_plugin_files();
            extra.extend(files);
            for why in left {
                out(Event::Warning(format!(
                    "a sealed plugin file was not rotated and will no longer open: {why}"
                )));
            }
        }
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
            .chain(extra)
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
        // The inbox key changes with the master secret: the next one is staged like the
        // files, and the next unlock finishes an interrupted rename (`check_inbox_key`).
        let inbox_file = queue::key_path(&self.paths.logins, id);
        let inbox_next = queue::next_key_path(&self.paths.logins, id);
        let next_key = pending.inbox_key();
        let stage_inbox = inbox_file.exists();
        // The open tabs' session key too (the Passwords keyring only).
        let session_next = session_files::next_key_path(&self.paths.root);
        let stage_session = self.passwords == Some(id);
        let unstage_all = |stores: &[(Vec<u8>, PathBuf, Vec<u8>)]| {
            for (_, file, _) in stores {
                store::unstage(file);
            }
            let _ = std::fs::remove_file(&inbox_next);
            let _ = std::fs::remove_file(&session_next);
        };
        for ((_, file, _), resealed) in stores.iter().zip(pending.resealed()) {
            if let Err(e) = store::stage(file, resealed) {
                unstage_all(&stores);
                return Err(other(format!("cannot write the re-encrypted logins: {e}")));
            }
        }
        if stage_inbox
            && let Err(e) = store::write_private(&inbox_next, &queue::encode_key(&next_key))
        {
            unstage_all(&stores);
            return Err(other(format!(
                "cannot write the next key for saving while locked: {e}"
            )));
        }
        if stage_session
            && let Err(e) =
                session_files::write(&session_next, &session_files::encode_key(&next_key))
        {
            unstage_all(&stores);
            return Err(other(format!(
                "cannot write the next key for the open tabs' session: {e}"
            )));
        }
        let keyring = self.unlocked.get_mut(&id).ok_or(Failure::Locked)?;
        if let Err(e) = self.vault.commit_rekey(keyring, pending) {
            unstage_all(&stores);
            return Err(other(e));
        }
        self.pinned.insert(id, next_key);
        for (_, file, _) in &stores {
            if let Err(e) = store::finish(file) {
                out(Event::Warning(format!(
                    "a re-encrypted logins file is finished at the next unlock: {e}"
                )));
            }
        }
        if stage_inbox && let Err(e) = std::fs::rename(&inbox_next, &inbox_file) {
            out(Event::Warning(format!(
                "the new key for saving while locked is put in place at the next unlock: {e}"
            )));
        }
        if stage_session {
            if let Err(e) =
                std::fs::rename(&session_next, session_files::key_path(&self.paths.root))
            {
                out(Event::Warning(format!(
                    "the new key for the open tabs' session is put in place at the next unlock: {e}"
                )));
            }
            // The session's thread seals the open tabs again to the new key at once.
            send_session_key(next_key);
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
        self.sync_locked();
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

    /// Every sealed plugin file as (context, file, sealed bytes), for a rekey: the
    /// plugin-set seal and the sensitive grants of each installed plugin, and what could
    /// not be included. The context of grants names the plugin's pinned key, read from
    /// the install records. Any program of the user can write those files, so one that
    /// cannot be read never stops the user's rekey: it is left as it is, and no longer
    /// opens afterwards (the plugin loses its sensitive grants, the seal reads as
    /// changed), which fails closed.
    fn sealed_plugin_files(&self) -> (Vec<Restaged>, Vec<String>) {
        let store = crate::installed::Store::of_profile(&self.paths.root);
        let mut wanted = vec![Ok((
            plugins::install::seal::SET_CONTEXT.to_vec(),
            store.seal_file(),
        ))];
        match store.read_records() {
            Ok((_, records)) => {
                for installed in &records.installed {
                    let id = &installed.record.id;
                    wanted.push(store.grants_file(id).map(|path| {
                        (
                            plugins::install::seal::grants_context(id, &installed.key),
                            path,
                        )
                    }));
                }
            }
            Err(e) => wanted.push(Err(e)),
        }
        let mut files = Vec::new();
        let mut left = Vec::new();
        for item in wanted {
            let (context, path) = match item {
                Ok(item) => item,
                Err(e) => {
                    left.push(e);
                    continue;
                }
            };
            match crate::installed::read_no_follow(&path, plugins::install::seal::MAX_PLAIN + 1024)
            {
                Ok(bytes) => files.push((context, path, bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => left.push(format!("cannot read {}: {e}", path.display())),
            }
        }
        (files, left)
    }

    /// Where `file` is kept and the context it is sealed with.
    fn plugin_file(&self, file: &PluginFile) -> Result<(PathBuf, Vec<u8>), Failure> {
        let store = crate::installed::Store::of_profile(&self.paths.root);
        Ok(match file {
            PluginFile::Set => (
                store.seal_file(),
                plugins::install::seal::SET_CONTEXT.to_vec(),
            ),
            PluginFile::Grants { id, key } => (
                store.grants_file(id).map_err(other)?,
                plugins::install::seal::grants_context(id, key),
            ),
        })
    }

    /// The unlocked Passwords keyring, which plugin files are sealed under.
    fn passwords_unlocked(&self) -> Result<&UnlockedKeyring, Failure> {
        let id = self
            .passwords
            .ok_or_else(|| other("no keyring holds saved passwords yet"))?;
        self.unlocked.get(&id).ok_or(Failure::Locked)
    }

    fn seal_plugin_file(&mut self, file: &PluginFile, plain: &Plain) -> Result<(), Failure> {
        let (path, context) = self.plugin_file(file)?;
        let id = self
            .passwords
            .ok_or_else(|| other("no keyring holds saved passwords yet"))?;
        let unlocked = self.unlocked.get(&id).ok_or(Failure::Locked)?;
        let sealed = self
            .vault
            .seal(unlocked, &context, &plain.0)
            .map_err(other)?;
        let store = crate::installed::Store::of_profile(&self.paths.root);
        match file {
            PluginFile::Set => store.prepare(None),
            PluginFile::Grants { id, .. } => store.prepare(Some(id)),
        }
        .map_err(other)?;
        store::write_private(&path, &sealed).map_err(other)
    }

    fn open_plugin_file(&mut self, file: &PluginFile) -> Result<Option<Plain>, Failure> {
        let (path, context) = self.plugin_file(file)?;
        let unlocked = self.passwords_unlocked()?;
        let bytes =
            match crate::installed::read_no_follow(&path, plugins::install::seal::MAX_PLAIN + 1024)
            {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(other(format!("cannot read {}: {e}", path.display()))),
            };
        let plain = unlocked
            .open(&context, &bytes)
            .map_err(|e| other(format!("{} does not open: {e}", path.display())))?;
        Ok(Some(Plain(plain)))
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
        // What the store held, to tag only the logins whose password changed.
        let before = self.tags_kept(store.keyring).then(|| {
            store::load(&file, keyring, store.scope).unwrap_or_else(|e| {
                eprintln!("warning: every saved password of a store is tagged again: {e}");
                Logins::default()
            })
        });
        store::save(&file, &mut self.vault, keyring, store.scope, logins).map_err(store_failure)?;
        if let Some(before) = before {
            self.send_tag_changes(store, &before, logins);
        }
        let after = Index::of(logins);
        if self.options.get(&store.keyring).is_some_and(|o| o.hints) {
            let before = self.indexes.get(&(store.keyring, store.scope));
            for (origin, logins) in changed_sites(before, &after) {
                self.send_hints(HintJob::Write {
                    keyring: store.keyring,
                    input: hint_format::input(store.scope, &origin),
                    logins,
                });
            }
        }
        self.indexes.insert((store.keyring, store.scope), after);
        Ok(())
    }

    /// Whether the logins of `keyring` get tags: it is the Passwords keyring and the
    /// password-reuse check is on.
    fn tags_kept(&self, keyring: KeyringId) -> bool {
        self.reuse_tags && self.passwords == Some(keyring) && self.tags.is_some()
    }

    fn send_tags(&self, job: TagJob) {
        if let Some(tags) = &self.tags
            && tags.send(job).is_err()
        {
            eprintln!("warning: the saved-password tags' thread has stopped");
        }
    }

    /// Sends the tags' thread the logins of `store` added or changed between `before`
    /// and `after`, and those removed.
    fn send_tag_changes(&self, store: StoreRef, before: &Logins, after: &Logins) {
        let changed: Vec<tags::Plain> = after
            .logins
            .iter()
            .filter(|l| {
                !before.logins.iter().any(|b| {
                    b.id == l.id
                        && b.origin == l.origin
                        && b.password.as_str() == l.password.as_str()
                })
            })
            .filter_map(|l| plain(store.scope, l))
            .collect();
        let removed: Vec<(Scope, LoginId)> = before
            .logins
            .iter()
            .filter(|b| !after.logins.iter().any(|l| l.id == b.id))
            .map(|b| (store.scope, b.id))
            .collect();
        if !changed.is_empty() {
            self.send_tags(TagJob::Put {
                keyring: store.keyring,
                logins: changed,
            });
        }
        if !removed.is_empty() {
            self.send_tags(TagJob::Remove {
                keyring: store.keyring,
                logins: removed,
            });
        }
    }

    /// Sends the tags' thread every login of the Passwords keyring `id`, which must be
    /// unlocked, to bring the tags file in line with the stores.
    fn reconcile_tags(&mut self, id: KeyringId) {
        if !self.tags_kept(id) {
            return;
        }
        let Some(keyring) = self.unlocked.get(&id) else {
            return;
        };
        let stores = match store::stores_of(&self.paths.logins, id) {
            Ok(stores) => stores,
            Err(e) => {
                eprintln!("warning: the saved-password tags were not checked: {e}");
                return;
            }
        };
        let mut logins = Vec::new();
        for (scope, file) in stores {
            match store::load(&file, keyring, scope) {
                Ok(store) => logins.extend(store.logins.iter().filter_map(|l| plain(scope, l))),
                Err(e) => {
                    // A store that does not open is not known: its tags stay as they are.
                    eprintln!("warning: the saved-password tags were not checked: {e}");
                    return;
                }
            }
        }
        self.send_tags(TagJob::Reconcile {
            keyring: id,
            logins,
        });
    }

    /// Turns tags on or off (the password-reuse check's setting).
    fn set_reuse_tags(&mut self, on: bool) {
        self.reuse_tags = on;
        let Some(id) = self.passwords else {
            return;
        };
        if on {
            self.reconcile_tags(id);
        } else if self.tags.is_some() {
            self.send_tags(TagJob::Forget { keyring: id });
        }
    }

    fn send_hints(&self, job: HintJob) {
        if let Some(hints) = &self.hints
            && hints.send(job).is_err()
        {
            eprintln!("warning: the user-name hints' thread has stopped");
        }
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
            LoginJob::Reused { typed, whole } => {
                let logins = self.open_store(store)?;
                let saved: Vec<(String, &str)> = logins
                    .logins
                    .iter()
                    .filter_map(|l| {
                        let site = crate::security::sites::site_of(&l.origin.to_string())?;
                        Some((site, l.password.as_str()))
                    })
                    .collect();
                let sites = crate::security::reuse::matching_sites(
                    typed.as_str(),
                    whole,
                    saved
                        .iter()
                        .map(|(site, password)| (site.as_str(), *password)),
                );
                out(Event::Reused { op, sites });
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
            #[cfg(target_os = "linux")]
            LoginJob::Import {
                logins: incoming,
                now,
            } => {
                let mut logins = self.open_store(store)?;
                let mut counts = ImportCounts::default();
                for login in incoming {
                    if check_login(&login.username, login.password.as_str(), "").is_err() {
                        counts.refused += 1;
                        continue;
                    }
                    match logins
                        .logins
                        .iter()
                        .find(|l| l.origin == login.origin && l.username == login.username)
                    {
                        Some(saved) if saved.password.as_str() == login.password.as_str() => {
                            counts.same += 1;
                        }
                        Some(_) => counts.kept += 1,
                        None if logins.logins.len() >= MAX_LOGINS => counts.full += 1,
                        None => {
                            let id = self.new_login_id(&logins)?;
                            logins.logins.push(Login {
                                id,
                                origin: login.origin,
                                username: login.username,
                                password: login.password.0,
                                note: Zeroizing::new(String::new()),
                                created: now,
                                used: 0,
                            });
                            counts.added += 1;
                        }
                    }
                }
                if counts.added > 0 {
                    self.write_store(store, &logins)?;
                }
                out(Event::Imported { op, counts });
            }
            LoginJob::Never { origin } => {
                let mut logins = self.open_store(store)?;
                if !logins.never.contains(&origin) {
                    logins.never.push(origin);
                    self.write_store(store, &logins)?;
                }
            }
            LoginJob::Password { id, filled, origin } => {
                let mut logins = self.open_store(store)?;
                let login = logins
                    .logins
                    .iter_mut()
                    .find(|l| l.id == id)
                    .ok_or_else(|| other("that login is no longer saved"))?;
                // A hint names its login by id, and anyone can write a hint file: the
                // login must belong to the site it is filled into.
                if origin.as_ref().is_some_and(|o| *o != login.origin) {
                    return Err(other("that login is not saved for this site"));
                }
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
            LoginJob::Origins => {
                let origins = self
                    .index(store)?
                    .entries
                    .iter()
                    .map(|e| e.origin.clone())
                    .collect();
                out(Event::Origins { store, origins });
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

    // -----------------------------------------------------------------------------
    // Saving while locked, the review list and the saved passwords' options
    // -----------------------------------------------------------------------------

    /// The inbox key to seal to while `id` is locked: the key file must be readable, no
    /// rotation may be half done, and the key must be the one used before in this
    /// session.
    fn locked_key(&self, id: KeyringId) -> Result<InboxKey, String> {
        let dir = &self.paths.logins;
        if queue::next_key_path(dir, id).exists() {
            return Err(
                "a rotation of the keys was interrupted; unlock saved passwords to finish it"
                    .into(),
            );
        }
        let bytes = queue::read_small(&queue::key_path(dir, id), queue::KEY_FILE_LEN)
            .map_err(|e| format!("cannot read the key for saving while locked: {e}"))?
            .ok_or("saving while locked is off; unlock saved passwords to save")?;
        let key = queue::decode_key(&bytes, id)?;
        match self.pinned.get(&id) {
            Some(pinned) if *pinned != key => Err(
                "the key for saving while locked changed on disk during this session; unlock saved passwords to save"
                    .into(),
            ),
            _ => Ok(key),
        }
    }

    fn save_locked(
        &mut self,
        op: u32,
        store: StoreRef,
        pending: Pending,
        out: &dyn Fn(Event),
    ) -> Result<(), Failure> {
        if self.unlocked.contains_key(&store.keyring) {
            return self.logins(
                op,
                store,
                LoginJob::Save {
                    origin: pending.origin,
                    username: pending.username,
                    password: Secret(pending.password),
                    now: pending.saved_at,
                },
                out,
            );
        }
        if self.passwords != Some(store.keyring) {
            return Err(Failure::Locked);
        }
        check_login(&pending.username, &pending.password, "").map_err(Failure::Other)?;
        let key = match self.locked_key(store.keyring) {
            Ok(key) => key,
            Err(e) => {
                if self.pinned.contains_key(&store.keyring) {
                    out(Event::Alert(e.clone()));
                }
                return Err(Failure::Other(e));
            }
        };
        self.pinned.insert(store.keyring, key);
        let dir = queue::queue_dir(&self.paths.logins, store.keyring);
        queue::push(&dir, &key, &mut OsRandom, &pending).map_err(Failure::Other)?;
        out(Event::Queued { op });
        Ok(())
    }

    /// Writes the inbox key file of `id` when saving while locked is on, removes it when
    /// it is off, and pins the key for the session. The keyring must be unlocked.
    fn sync_inbox_key(&mut self, id: KeyringId, out: &dyn Fn(Event)) {
        let Some(keyring) = self.unlocked.get(&id) else {
            return;
        };
        let key = keyring.inbox_key();
        self.pinned.insert(id, key);
        let file = queue::key_path(&self.paths.logins, id);
        let on = self
            .options
            .get(&id)
            .copied()
            .unwrap_or_default()
            .save_while_locked;
        let result = if on {
            let wanted = queue::encode_key(&key);
            match queue::read_small(&file, queue::KEY_FILE_LEN) {
                Ok(Some(bytes)) if bytes == wanted => Ok(()),
                _ => store::write_private(&file, &wanted),
            }
        } else {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        };
        if let Err(e) = result {
            out(Event::Warning(format!(
                "cannot update the key for saving while locked: {e}"
            )));
        }
    }

    /// Compares the inbox key on disk with the one derived from the unlocked keyring
    /// (and with the one used in this session) and finishes an interrupted rotation.
    /// Returns why the queue must not be trusted, if it must not.
    fn check_inbox_key(&mut self, id: KeyringId) -> Option<String> {
        let keyring = self.unlocked.get(&id)?;
        let authentic = keyring.inbox_key();
        let dir = &self.paths.logins;
        let file = queue::key_path(dir, id);
        let next = queue::next_key_path(dir, id);
        let read = |path: &Path| match queue::read_small(path, queue::KEY_FILE_LEN) {
            Ok(Some(bytes)) => Some(queue::decode_key(&bytes, id)),
            Ok(None) => None,
            Err(e) => Some(Err(e.to_string())),
        };
        if let Some(staged) = read(&next) {
            // A rotation staged the next key: after its commit that is the real one.
            if staged.as_ref().ok() == Some(&authentic) {
                if let Err(e) = std::fs::rename(&next, &file) {
                    return Some(format!("cannot finish an interrupted rotation: {e}"));
                }
            } else if let Err(e) = std::fs::remove_file(&next) {
                return Some(format!("cannot remove a stale key: {e}"));
            }
        }
        if let Some(pinned) = self.pinned.get(&id)
            && *pinned != authentic
        {
            return Some(
                "logins were saved while locked to a key that is not this keyring's: the key on \
                 disk had been replaced"
                    .into(),
            );
        }
        match read(&file) {
            None => None,
            Some(Ok(key)) if key == authentic => None,
            Some(Ok(_)) => Some(
                "the key for saving while locked had been replaced on disk; whoever replaced \
                 it may have read the logins saved since"
                    .into(),
            ),
            Some(Err(e)) => Some(format!(
                "the key for saving while locked is damaged ({e}); it was written again"
            )),
        }
    }

    /// Brings the open tabs' session key in line with the unlocked Passwords keyring
    /// `id`: finishes an interrupted rotation, says so when the key on disk, or the one
    /// the session's thread sealed to in this run, is not the one derived from the
    /// keyring (it was replaced: whoever replaced it may have read the tabs saved
    /// since), writes the real one, and pins the session's thread to it.
    fn sync_session_key(&mut self, id: KeyringId, out: &dyn Fn(Event)) {
        let Some(keyring) = self.unlocked.get(&id) else {
            return;
        };
        let authentic = keyring.inbox_key();
        let root = &self.paths.root;
        let file = session_files::key_path(root);
        let next = session_files::next_key_path(root);
        match session_files::read_key(&next, id) {
            Ok(None) => {}
            Ok(Some(staged)) if staged == authentic => {
                if let Err(e) = std::fs::rename(&next, &file) {
                    out(Event::Warning(format!(
                        "cannot finish an interrupted rotation of the open tabs' key: {e}"
                    )));
                }
            }
            _ => {
                let _ = session_files::remove(&next);
            }
        }
        if let Some(used) = session_writer::pinned()
            && used.keyring() == id
            && used != authentic
        {
            out(Event::Alert(
                "The open tabs saved since the browser started were sealed to a key that is not your keyring's: the key file had been replaced, and whoever replaced it may have read them"
                    .into(),
            ));
        }
        let write = match session_files::read_key(&file, id) {
            Ok(Some(key)) if key == authentic => false,
            Ok(Some(_)) => {
                out(Event::Alert(
                    "The key the open tabs are sealed to had been replaced on disk; whoever replaced it may have read the tabs saved while it was in place. It was written again"
                        .into(),
                ));
                true
            }
            Ok(None) => true,
            Err(e) => {
                out(Event::Warning(format!(
                    "the key the open tabs are sealed to could not be used ({e}); it was written again"
                )));
                true
            }
        };
        if write && let Err(e) = session_files::write(&file, &session_files::encode_key(&authentic))
        {
            out(Event::Warning(format!(
                "cannot write the key the open tabs are sealed to: {e}; they are sealed to it in this run only"
            )));
        }
        send_session_key(authentic);
    }

    /// The sessions of earlier runs, opened with the unlocked Passwords keyring `id`.
    fn open_sessions(&self, id: KeyringId) -> Result<OpenedSessions, Failure> {
        if self.passwords != Some(id) {
            return Err(other("sessions are sealed to the Passwords keyring only"));
        }
        let keyring = self.unlocked.get(&id).ok_or(Failure::Locked)?;
        let paths = session_files::waiting(&self.paths.root).map_err(other)?;
        let mut opened = Vec::new();
        let mut failed = Vec::new();
        for path in paths {
            match session_files::read_sealed(&path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| session_files::open(&bytes, keyring))
            {
                Ok(session) => opened.push((path, session)),
                Err(e) => failed.push((path, e)),
            }
        }
        Ok((opened, failed))
    }

    fn load_options(&self, id: KeyringId) -> Result<Options, String> {
        let keyring = self.unlocked.get(&id).ok_or("the keyring is locked")?;
        let file = self.paths.logins.join(format!("{id}.options"));
        match store::open_sealed(&file, keyring, options::CONTEXT) {
            Ok(Some(plain)) => Options::decode(&plain),
            Ok(None) => Ok(Options::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn review_path(&self, id: KeyringId) -> PathBuf {
        self.paths.logins.join(format!("{id}.review"))
    }

    fn load_review(&self, id: KeyringId) -> Result<Review, String> {
        let keyring = self.unlocked.get(&id).ok_or("the keyring is locked")?;
        match store::open_sealed(&self.review_path(id), keyring, review::CONTEXT) {
            Ok(Some(plain)) => Review::decode(&plain),
            Ok(None) => Ok(Review::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn save_review(&mut self, id: KeyringId, list: &Review) -> Result<(), String> {
        let file = self.review_path(id);
        if list.entries.is_empty() {
            return match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(format!("cannot remove the review list: {e}"))
                }
                _ => Ok(()),
            };
        }
        let keyring = self.unlocked.get(&id).ok_or("the keyring is locked")?;
        let plain = list.encode()?;
        store::save_sealed(&file, &mut self.vault, keyring, review::CONTEXT, &plain)
            .map_err(|e| e.to_string())
    }

    fn send_review(&self, id: KeyringId, list: &Review, fresh: Vec<ItemId>, out: &dyn Fn(Event)) {
        out(Event::Review {
            keyring: id,
            entries: list
                .entries
                .iter()
                .map(|e| ReviewView {
                    id: e.id,
                    kind: e.kind,
                    scope: e.scope,
                    origin: e.origin.clone(),
                    username: e.username.clone(),
                    saved_at: e.saved_at,
                    reason: e.reason.clone(),
                })
                .collect(),
            fresh,
        });
    }

    /// What happens when the Passwords keyring was unlocked: its options are read, the
    /// queue is merged (or rejected when the inbox key was replaced), the inbox key file
    /// is brought in line with the options, and the review list is reported.
    fn after_unlock(&mut self, id: KeyringId, out: &dyn Fn(Event)) {
        let options = match self.load_options(id) {
            Ok(options) => options,
            Err(e) => {
                out(Event::Alert(format!(
                    "the saved passwords' options cannot be read ({e}); the defaults apply until they are changed"
                )));
                Options::default()
            }
        };
        self.options.insert(id, options);
        // While locked, hints are shown whenever their files exist; with the option off
        // there must be none (planted, or a deletion that did not finish).
        if !options.hints && hints::present(&self.paths.logins, id) {
            out(Event::Alert(
                "User-name hints were on disk although they are turned off; they were deleted."
                    .into(),
            ));
            self.send_hints(HintJob::Clear { keyring: id });
        }
        let swapped = self.check_inbox_key(id);
        if let Some(why) = &swapped {
            out(Event::Alert(format!(
                "Logins saved while locked were not added: {why}."
            )));
        }
        let fresh = self.drain_queue(id, swapped.as_deref(), out);
        self.sync_inbox_key(id, out);
        self.sync_session_key(id, out);
        self.reconcile_tags(id);
        match self.load_review(id) {
            Ok(list) if !list.entries.is_empty() => self.send_review(id, &list, fresh, out),
            Ok(_) => {}
            Err(e) => out(Event::Alert(format!(
                "the logins saved while locked cannot be listed: {e}"
            ))),
        }
    }

    /// Merges the queue of `id` into its stores, or rejects every item when `swapped`
    /// says why the queue cannot be trusted. Never drops an item silently: what is not
    /// merged goes to the review list, and an item that does not open is kept on disk
    /// as `.unreadable`. Returns the entries added to the review list.
    fn drain_queue(
        &mut self,
        id: KeyringId,
        swapped: Option<&str>,
        out: &dyn Fn(Event),
    ) -> Vec<ItemId> {
        let dir = queue::queue_dir(&self.paths.logins, id);
        let listing = match queue::list(&dir) {
            Ok(listing) => listing,
            Err(e) => {
                out(Event::Alert(format!(
                    "the logins saved while locked cannot be read: {e}"
                )));
                return Vec::new();
            }
        };
        if !listing.other.is_empty() {
            out(Event::Alert(format!(
                "{} unexpected files are in {}; they were left alone",
                listing.other.len(),
                dir.display()
            )));
        }
        if listing.items.is_empty() && listing.unreadable.is_empty() {
            return Vec::new();
        }
        let mut list = match self.load_review(id) {
            Ok(list) => list,
            Err(e) => {
                out(Event::Alert(format!(
                    "the logins saved while locked were left waiting: the review list cannot be read ({e})"
                )));
                return Vec::new();
            }
        };
        let mut fresh = Vec::new();
        // Unreadable files kept by an earlier unlock whose listing was lost.
        for unreadable in &listing.unreadable {
            if !list.entries.iter().any(|e| e.id == *unreadable) {
                list.entries.push(review::Entry::unreadable(
                    *unreadable,
                    "it could not be opened at an earlier unlock",
                ));
                fresh.push(*unreadable);
            }
        }
        let mut stores: BTreeMap<Scope, Logins> = BTreeMap::new();
        let mut done = Vec::new();
        let room = review::MAX_REVIEW.saturating_sub(list.entries.len());
        if listing.items.len() > room.min(queue::MAX_QUEUE) {
            out(Event::Alert(format!(
                "{} logins saved while locked wait for the next unlock: the review list is full",
                listing.items.len() - room.min(queue::MAX_QUEUE)
            )));
        }
        for item in listing.items.iter().take(room.min(queue::MAX_QUEUE)) {
            let item = *item;
            let path = queue::item_path(&dir, item);
            if list.entries.iter().any(|e| e.id == item) {
                // Listed by an unlock that stopped before removing the file.
                done.push(path);
                continue;
            }
            let opened = queue::read_small(&path, queue::ITEM_FILE_LEN)
                .map_err(|e| e.to_string())
                .and_then(|bytes| bytes.ok_or_else(|| "it disappeared".to_string()))
                .and_then(|bytes| {
                    let keyring = self.unlocked.get(&id).ok_or("the keyring is locked")?;
                    queue::open_item(keyring, item, &bytes)
                });
            let pending = match opened {
                Ok(pending) => pending,
                Err(reason) => {
                    if let Err(e) = std::fs::rename(&path, queue::unreadable_path(&dir, item)) {
                        out(Event::Alert(format!(
                            "a login saved while locked cannot be opened ({reason}) or set aside ({e})"
                        )));
                        continue;
                    }
                    list.entries.push(review::Entry::unreadable(item, &reason));
                    fresh.push(item);
                    continue;
                }
            };
            if let Some(why) = swapped {
                list.entries
                    .push(review::Entry::of(item, Kind::Rejected, pending, None, why));
                fresh.push(item);
                done.push(path);
                continue;
            }
            let scope = pending.scope;
            if let std::collections::btree_map::Entry::Vacant(slot) = stores.entry(scope) {
                match self.open_store(StoreRef { keyring: id, scope }) {
                    Ok(logins) => {
                        slot.insert(logins);
                    }
                    Err(e) => {
                        out(Event::Alert(format!(
                            "a login saved while locked waits: its store cannot be opened ({e})"
                        )));
                        continue;
                    }
                }
            }
            let Some(logins) = stores.get_mut(&scope) else {
                continue;
            };
            let new_id = match self.new_login_id(logins) {
                Ok(new_id) => new_id,
                Err(e) => {
                    out(Event::Alert(e.to_string()));
                    continue;
                }
            };
            let entry = match review::merge(logins, &pending, new_id) {
                Merged::Added(login) => Some(review::Entry::of(
                    item,
                    Kind::Added,
                    pending,
                    Some(login),
                    "",
                )),
                Merged::Duplicate => None,
                Merged::Conflict => {
                    Some(review::Entry::of(item, Kind::Conflict, pending, None, ""))
                }
                Merged::Full => Some(review::Entry::of(
                    item,
                    Kind::Rejected,
                    pending,
                    None,
                    "the saved logins are full",
                )),
            };
            if let Some(entry) = entry {
                fresh.push(entry.id);
                list.entries.push(entry);
            }
            done.push(path);
        }
        // Durable in this order: the stores, then the list, then the queue files go. A
        // crash in between leaves items that merge as duplicates or are found listed.
        for (scope, logins) in &stores {
            if let Err(e) = self.write_store(
                StoreRef {
                    keyring: id,
                    scope: *scope,
                },
                logins,
            ) {
                out(Event::Alert(format!(
                    "the logins saved while locked were left waiting: {e}"
                )));
                return Vec::new();
            }
        }
        if let Err(e) = self.save_review(id, &list) {
            out(Event::Alert(format!(
                "the logins saved while locked were left waiting: {e}"
            )));
            return Vec::new();
        }
        for path in done {
            if let Err(e) = std::fs::remove_file(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                out(Event::Alert(format!(
                    "a merged login saved while locked could not be removed from the queue: {e}"
                )));
            }
        }
        fresh
    }

    fn set_options(
        &mut self,
        id: KeyringId,
        options: Options,
        out: &dyn Fn(Event),
    ) -> Result<(), Failure> {
        if self.passwords != Some(id) {
            return Err(other("only the saved passwords have these options"));
        }
        let keyring = self.unlocked.get(&id).ok_or(Failure::Locked)?;
        let before = self.options.get(&id).copied().unwrap_or_default();
        let file = self.paths.logins.join(format!("{id}.options"));
        store::save_sealed(
            &file,
            &mut self.vault,
            keyring,
            options::CONTEXT,
            &options.encode(),
        )
        .map_err(store_failure)?;
        self.options.insert(id, options);
        if before.save_while_locked != options.save_while_locked {
            self.sync_inbox_key(id, out);
        }
        if before.hints && !options.hints {
            self.send_hints(HintJob::Clear { keyring: id });
        }
        if !before.hints && options.hints {
            // Hints for the logins saved so far, on the hints' thread.
            let stores = store::stores_of(&self.paths.logins, id).map_err(other)?;
            for (scope, _) in stores {
                let index = Index::of(&self.open_store(StoreRef { keyring: id, scope })?);
                for (origin, logins) in changed_sites(None, &index) {
                    self.send_hints(HintJob::Write {
                        keyring: id,
                        input: hint_format::input(scope, &origin),
                        logins,
                    });
                }
            }
        }
        Ok(())
    }

    fn review(
        &mut self,
        id: KeyringId,
        action: ReviewAction,
        out: &dyn Fn(Event),
    ) -> Result<(), Failure> {
        if !self.unlocked.contains_key(&id) {
            return Err(Failure::Locked);
        }
        let mut list = self.load_review(id).map_err(Failure::Other)?;
        match action {
            ReviewAction::KeepAdded => list.entries.retain(|e| e.kind != Kind::Added),
            ReviewAction::Discard { id: item } => {
                let index = list
                    .entries
                    .iter()
                    .position(|e| e.id == item)
                    .ok_or_else(|| other("that login is no longer listed"))?;
                let entry = &list.entries[index];
                match entry.kind {
                    Kind::Added => {
                        let store = StoreRef {
                            keyring: id,
                            scope: entry.scope,
                        };
                        let login = entry.login;
                        let mut logins = self.open_store(store)?;
                        logins.logins.retain(|l| Some(l.id) != login);
                        self.write_store(store, &logins)?;
                    }
                    Kind::Unreadable => {
                        let dir = queue::queue_dir(&self.paths.logins, id);
                        match std::fs::remove_file(queue::unreadable_path(&dir, item)) {
                            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                                return Err(other(format!("cannot delete the file: {e}")));
                            }
                            _ => {}
                        }
                    }
                    Kind::Conflict | Kind::Rejected => {}
                }
                list.entries.remove(index);
            }
            ReviewAction::Keep {
                id: item,
                username,
                password,
            } => {
                let index = list
                    .entries
                    .iter()
                    .position(|e| e.id == item)
                    .ok_or_else(|| other("that login is no longer listed"))?;
                let entry = &list.entries[index];
                let store = StoreRef {
                    keyring: id,
                    scope: entry.scope,
                };
                match entry.kind {
                    Kind::Unreadable => {
                        return Err(other("a login that cannot be opened cannot be kept"));
                    }
                    Kind::Added => {
                        if username.is_some() || password.is_some() {
                            let login =
                                entry.login.ok_or_else(|| other("the login is not named"))?;
                            let username = match username {
                                Some(name) => name,
                                None => entry.username.clone(),
                            };
                            self.logins(
                                0,
                                store,
                                LoginJob::Edit {
                                    id: login,
                                    username,
                                    password,
                                    note: None,
                                },
                                out,
                            )?;
                        }
                    }
                    Kind::Conflict | Kind::Rejected => {
                        let origin = entry
                            .origin
                            .clone()
                            .ok_or_else(|| other("the login has no site"))?;
                        let username = username.unwrap_or_else(|| entry.username.clone());
                        let password = match &password {
                            Some(p) => p.as_str().to_string(),
                            None => entry.password.as_str().to_string(),
                        };
                        let password = Zeroizing::new(password);
                        check_login(&username, &password, "").map_err(Failure::Other)?;
                        let saved_at = entry.saved_at;
                        let mut logins = self.open_store(store)?;
                        let new_id = self.new_login_id(&logins)?;
                        review::keep(&mut logins, &origin, &username, &password, saved_at, new_id)
                            .map_err(Failure::Other)?;
                        self.write_store(store, &logins)?;
                    }
                }
                list.entries.remove(index);
            }
        }
        self.save_review(id, &list).map_err(Failure::Other)?;
        self.send_review(id, &list, Vec::new(), out);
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
