//! Saved passwords and keyrings in the window: the cards and the dropdown drawn on the
//! surface, the settings' "Passwords & keys" section, and the messages of the login
//! script in tab renderers.
//!
//! Every vault operation runs on the vault's thread (`keys`); this module sends it jobs
//! and turns its events into what the UI page draws. Secrets cross the UI page as
//! little as possible:
//! - A password, PIN or recovery code typed into a card goes from the UI page to the
//!   browser once, in one command, and is zeroed after use here (`SecretText`). The UI
//!   page is a renderer: while the user types, the text is in its memory, which this
//!   process cannot zero; the page clears the field as soon as it sends it and keeps no
//!   copy.
//! - A saved password goes from this process straight to the tab's renderer when it is
//!   filled, never through the UI page. Only "Reveal" and "Copy" in the settings put
//!   one in the UI page, after a fresh unlock-method check; a copied one is cleared
//!   from the clipboard after 30 s.
//! - Filling needs a click (or Enter) in the browser's own dropdown, which a page cannot
//!   synthesize, and only after the dropdown has been on screen for [`ARMING_MS`], so a
//!   page cannot move it under a click aimed elsewhere.

use super::*;
use crate::commands::{CardAction, PasswordsAction, SecretText};
use crate::keys::{
    self, CheckOutcome, Entry, Event as KeyEvent, Failure, Job, KeyringView, LoginJob, Method,
    Purpose, Secret, StoreRef,
};
use crate::logins::capture::{self, FieldKind};
use crate::logins::generate;
use crate::logins::origin::Origin;
use crate::logins::record::LoginId;
use crate::logins::store::Scope;
use crate::tpm_access::{self, Outcome as GrantOutcome, Report as AccessReport};
use vault::{KeyringId, PinKind, PinRequest, SlotId, Status, Zeroizing};

/// How long the dropdown must be on screen before a click on it fills, in ms. Against a
/// page that opens it (by focusing a field) just before a click it lured the user into.
pub(super) const ARMING_MS: u64 = 350;
/// How long a copied password stays on the clipboard, if nothing else was copied since.
const CLIPBOARD_MS: i64 = 30_000;
/// How often unlocked keyrings are checked for the auto-lock time, in ms.
const AUTO_LOCK_CHECK_MS: i64 = 30_000;
/// How long a revealed password stays shown in the settings, in ms.
const REVEAL_MS: i64 = 20_000;
/// How long a save card waits for an answer before it goes away, in ms.
const OFFER_MS: u64 = 120_000;

/// Saved-password state of the window.
#[derive(Default)]
pub(super) struct Passwords {
    running: bool,
    /// The keyring of saved logins, once created.
    passwords: Option<KeyringId>,
    keyrings: Vec<KeyringView>,
    next_op: u32,
    afters: HashMap<u32, After>,
    card: Option<Card>,
    offer: Option<Offer>,
    field: Option<Field>,
    auto_lock_minutes: u32,
    last_use: Option<Instant>,
    /// The settings show the saved logins.
    logins_open: bool,
    logins: Vec<(StoreRef, Entry)>,
    /// The last thing the settings section should say (an error, a result).
    message: Option<String>,
    clipboard: Option<Clip>,
}

/// The last saved password copied (only which copy it was, never the text).
struct Clip {
    token: u32,
}

/// What to do when an operation of the vault's thread ends.
enum After {
    /// A card's own operation.
    Card,
    /// The user names for the focused field.
    Dropdown,
    /// What saving the offered login would do.
    Offer,
    /// Fill the focused field with the password that arrives.
    Fill(Field),
    Reveal(LoginId),
    Copy,
    List,
    /// Only refresh the list and say if it failed.
    Quiet,
}

/// What a card on the surface shows.
struct Card {
    token: u32,
    open: bool,
    kind: CardKind,
}

enum CardKind {
    Vault(VaultCard),
    Save,
    Dropdown(Dropdown),
}

/// A focused login field of a tab.
#[derive(Clone)]
struct Field {
    tab: TabId,
    browser: i32,
    frame: String,
    origin: Origin,
    kind: FieldKind,
    /// In window coordinates (DIP).
    area: surface::Area,
    /// `None` until the Passwords keyring exists.
    store: Option<StoreRef>,
}

struct Dropdown {
    field: Field,
    rows: Vec<Row>,
    /// When it went on screen (`surface_shown`); `None` until then.
    shown: Option<Instant>,
    highlight: Option<usize>,
}

enum Row {
    Login { id: LoginId, username: String },
    Unlock,
    Generate,
}

/// A login a tab submitted, waiting for the save card's answer.
struct Offer {
    tab: TabId,
    store: Option<StoreRef>,
    origin: Origin,
    username: String,
    password: Secret,
    update: bool,
    since: Instant,
}

/// A card that asks for an unlock method or shows a vault operation.
struct VaultCard {
    goal: Goal,
    title: String,
    /// What the card is about, for the user: "Passwords", a container's name.
    subject: String,
    methods: Vec<Method>,
    method: Option<Method>,
    op: Option<u32>,
    step: Step,
    error: Option<String>,
    /// A recovery code to show once before the card finishes.
    code: Option<Secret>,
    /// The security key being enrolled has no PIN.
    no_pin: bool,
    /// What the TPM method needs before it can run (`Step::Access`).
    access: Option<AccessCard>,
}

/// A vault card's TPM access check and the grant it may run.
struct AccessCard {
    report: AccessReport,
    phase: AccessPhase,
    /// Set to stop a running grant (the card closed).
    cancel: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AccessPhase {
    /// The check's report, nothing asked yet.
    Report,
    /// pkexec runs: the system's dialog is up.
    Granting,
    /// The grant succeeded; a new login is needed.
    Granted,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Choose,
    /// A password or recovery code; `new` asks for a new password (typed twice).
    Secret {
        method: Method,
        new: bool,
    },
    Pin(PinRequest),
    Touch,
    Connect,
    Working,
    Code,
    Failed,
    /// The TPM method cannot open the TPM device; the card says why and how to fix it.
    Access,
}

/// What a vault card is for.
enum Goal {
    Unlock { keyring: KeyringId, then: Then },
    Verify { keyring: KeyringId, then: Then },
    Create { purpose: Purpose, then: Then },
    AddMethod { keyring: KeyringId, method: Method },
    ChangePassword { keyring: KeyringId, slot: SlotId },
    Rotate { keyring: KeyringId },
}

/// What happens after a card's operation succeeded.
enum Then {
    Nothing,
    SaveOffer,
    NeverOffer,
    /// Show the dropdown of the focused field again.
    Field,
    Reveal(LoginId),
    Copy(LoginId),
    Run(Box<dyn FnOnce()>),
}

// ---------------------------------------------------------------------------
// What the UI page draws
// ---------------------------------------------------------------------------

/// A step of a vault card as the UI page draws it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "step", rename_all = "snake_case")]
enum UiStep<'a> {
    Choose,
    Secret {
        method: Method,
        new: bool,
    },
    Pin {
        kind: UiPinKind,
        retries_left: Option<u32>,
        retry: bool,
    },
    Touch,
    Connect,
    Working,
    /// The recovery code, shown once.
    Code {
        code: &'a str,
    },
    Failed,
    /// The TPM device cannot be opened (see `tpm_access`).
    Access {
        state: UiAccess,
        /// The command to run in a terminal instead.
        command: &'a str,
        /// The browser can ask the system for access (through polkit).
        can_grant: bool,
        /// Why it cannot, or why joining the group would not help.
        note: Option<&'a str>,
    },
}

/// Where the TPM access fix stands.
#[derive(Serialize, Clone, Copy)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
enum UiAccess {
    /// The user is not in group `tss`.
    Missing,
    /// The system's authentication dialog is up.
    Granting,
    /// Added to the group; a new login is needed.
    Granted,
    /// In the group already, but not in this login session.
    Relogin,
    /// Joining the group would not help.
    Blocked,
}

#[derive(Serialize, Clone, Copy)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
enum UiPinKind {
    SecurityKey,
    Tpm,
    NewTpm,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
enum UiRowKind {
    Login,
    Unlock,
    Generate,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiRow<'a> {
    kind: UiRowKind,
    label: &'a str,
}

/// The card or dropdown on the surface. Sent when it opens and whenever it changes;
/// the UI page drops it when the card closes. A recovery code is in it only while it is
/// shown once.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "card", rename_all = "snake_case")]
enum UiCard<'a> {
    Vault {
        title: &'a str,
        subject: &'a str,
        methods: &'a [Method],
        method: Option<Method>,
        step: UiStep<'a>,
        error: Option<&'a str>,
        no_pin: bool,
    },
    Save {
        site: &'a str,
        username: &'a str,
        update: bool,
    },
    Dropdown {
        site: &'a str,
        rows: Vec<UiRow<'a>>,
        highlight: Option<usize>,
        /// The field's place in the window (DIP), for the opening animation.
        field: (i32, i32, i32, i32),
    },
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPasswordCard<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"password_card\""))]
    kind: &'static str,
    token: u32,
    /// `None`: the card closed.
    body: Option<UiCard<'a>>,
}

/// An unlock method of a keyring, in the settings.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiSlot {
    slot: String,
    /// `None`: a kind this build does not know.
    method: Option<Method>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiKeyring {
    id: String,
    name: String,
    /// The Passwords keyring (else a container's).
    passwords: bool,
    unlocked: bool,
    methods: Vec<UiSlot>,
    /// Its key is locked in memory and left out of core dumps (when unlocked).
    protected: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiLogin {
    id: String,
    site: String,
    username: String,
    /// Seconds since the Unix epoch; `used` 0: never filled.
    #[cfg_attr(test, ts(type = "number"))]
    created: i64,
    #[cfg_attr(test, ts(type = "number"))]
    used: i64,
    has_note: bool,
    /// The container whose tabs it is offered in; `None`: default tabs.
    container: Option<String>,
}

/// The "Passwords & keys" settings, in the state.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPasswords {
    /// The key vault runs (else `message` says why).
    available: bool,
    /// The Passwords keyring exists.
    created: bool,
    keyrings: Vec<UiKeyring>,
    auto_lock_minutes: u32,
    /// The saved logins, while the settings show them and their keyring is open.
    logins: Option<Vec<UiLogin>>,
    message: Option<String>,
}

/// A revealed password, sent once; the UI page hides it after a while.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiRevealed<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"password_revealed\""))]
    kind: &'static str,
    id: &'a str,
    password: &'a str,
    #[cfg_attr(test, ts(type = "number"))]
    hide_after_ms: i64,
}

// ---------------------------------------------------------------------------
// Start, events from the vault's thread
// ---------------------------------------------------------------------------

impl Passwords {
    /// The auto-lock time, for the settings file.
    pub(super) fn auto_lock_minutes(&self) -> u32 {
        self.auto_lock_minutes
    }
}

/// Asks for container keyring `keyring` to be unlocked, then runs `then`.
pub(super) fn unlock_then(
    keyring: &session::KeyringRef,
    then: Box<dyn FnOnce()>,
) -> Result<(), String> {
    let id = KeyringId::from_hex(&String::from(keyring.clone()))
        .ok_or("the container's keyring id is not valid")?;
    if !with_shell(|s| view_of(s, id).is_some()) {
        return Err("the container's keyring is not in the profile; it cannot be opened".into());
    }
    open_vault(Goal::Unlock {
        keyring: id,
        then: Then::Run(then),
    })
}

/// Starts the vault's thread for the profile at `root`. `memory_guard` says whether
/// this process was made non-dumpable (`guard::deny_ptrace`): on Linux the vault runs
/// only then, or on a throwaway profile with `--allow-ptrace` for debugging; elsewhere
/// it runs with a warning, since no equivalent exists yet.
pub(super) fn start(
    root: &std::path::Path,
    auto_lock_minutes: u32,
    memory_guard: Result<(), String>,
    throwaway: bool,
) {
    let (minutes, warning) = keys::auto_lock_minutes(auto_lock_minutes);
    if let Some(warning) = warning {
        eprintln!("warning: {warning}");
    }
    if let Err(e) = &memory_guard {
        let allowed = !cfg!(target_os = "linux") || throwaway;
        if !allowed {
            with_shell(|s| {
                s.passwords.auto_lock_minutes = minutes;
                s.passwords.message = Some(format!(
                    "Saved passwords are off: other programs could read them from the browser's memory ({e})."
                ));
            });
            eprintln!("error: saved passwords are off: {e}");
            return;
        }
        eprintln!(
            "warning: the key vault runs although other programs can read the browser's memory: {e}"
        );
    }
    let notify = Box::new(|| {
        let mut task = KeyEventsTask::new();
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the key vault's events to the UI thread");
        }
    });
    let started = keys::start(keys::Paths::of_profile(root), notify);
    with_shell(|s| {
        s.passwords.auto_lock_minutes = minutes;
        match &started {
            Ok(()) => s.passwords.running = true,
            Err(e) => s.passwords.message = Some(format!("Saved passwords are unavailable: {e}")),
        }
    });
    match started {
        Ok(()) => schedule(AutoLockTask::new(), AUTO_LOCK_CHECK_MS),
        Err(e) => eprintln!("warning: saved passwords are unavailable: {e}"),
    }
}

wrap_task! {
    struct KeyEventsTask {}

    impl Task {
        fn execute(&self) {
            for event in keys::take_events() {
                on_key_event(event);
            }
        }
    }
}

wrap_task! {
    struct AutoLockTask {}

    impl Task {
        fn execute(&self) {
            auto_lock();
            schedule(AutoLockTask::new(), AUTO_LOCK_CHECK_MS);
        }
    }
}

fn auto_lock() {
    let due = with_shell(|s| {
        let p = &s.passwords;
        let any_unlocked = p.keyrings.iter().any(|k| k.unlocked);
        let limit = Duration::from_secs(u64::from(p.auto_lock_minutes) * 60);
        any_unlocked && p.last_use.is_some_and(|t| t.elapsed() >= limit) && p.card.is_none()
    });
    if due {
        submit(Job::Lock { keyring: None });
        with_shell(|s| {
            s.passwords.message = Some("Keyrings were locked after a while without use.".into());
            s.passwords.logins.clear();
        });
    }
}

fn submit(job: Job) {
    if let Err(e) = keys::submit(job) {
        eprintln!("error: {e}");
        with_shell(|s| s.passwords.message = Some(format!("The key vault is not available: {e}")));
        push_state();
    }
}

fn next_op(after: After) -> u32 {
    with_shell(|s| {
        s.passwords.next_op = s.passwords.next_op.wrapping_add(1).max(1);
        let op = s.passwords.next_op;
        s.passwords.afters.insert(op, after);
        op
    })
}

fn used() {
    with_shell(|s| s.passwords.last_use = Some(Instant::now()));
}

fn on_key_event(event: KeyEvent) {
    match event {
        KeyEvent::Keyrings {
            passwords,
            keyrings,
        } => {
            with_shell(|s| {
                s.passwords.passwords = passwords;
                s.passwords.keyrings = keyrings;
                if !s.passwords.keyrings.iter().any(|k| k.unlocked) {
                    s.passwords.logins.clear();
                }
            });
            refresh_list();
            push_state();
        }
        KeyEvent::Warning(text) => {
            eprintln!("warning: {text}");
            with_shell(|s| s.passwords.message = Some(text));
            push_state();
        }
        KeyEvent::Status { op, status } => update_card(op, |card| {
            match status {
                Status::ConnectKey => card.step = Step::Connect,
                Status::TouchKey => card.step = Step::Touch,
                Status::EnrollingWithoutPin => card.no_pin = true,
            }
            card.error = None;
        }),
        KeyEvent::Pin { op, request } => update_card(op, |card| {
            card.step = Step::Pin(request);
            card.error = request.retry.then(|| "That PIN is not right.".to_string());
        }),
        KeyEvent::RecoveryCode { op, code } => update_card(op, |card| card.code = Some(code)),
        KeyEvent::Created {
            purpose, keyring, ..
        } => {
            if purpose == Purpose::Container {
                add_protected_container(keyring);
            }
        }
        KeyEvent::Done { op, result } => {
            let after = with_shell(|s| s.passwords.afters.remove(&op));
            done(op, after, result);
        }
        KeyEvent::Usernames { op, logins } => {
            if matches!(
                with_shell(|s| s.passwords.afters.get(&op).map(|_| ())),
                Some(())
            ) {
                show_dropdown_rows(logins);
            }
        }
        KeyEvent::Check { op, outcome } => {
            if with_shell(|s| matches!(s.passwords.afters.get(&op), Some(After::Offer))) {
                offer_checked(outcome);
            }
        }
        KeyEvent::Password {
            op,
            username,
            password,
        } => {
            let after = with_shell(|s| s.passwords.afters.remove(&op));
            // Put back so `Done` finds the operation ended normally.
            with_shell(|s| s.passwords.afters.insert(op, After::Quiet));
            match after {
                Some(After::Fill(field)) => fill(&field, &username, &password, false),
                Some(After::Reveal(id)) => send_to_ui(&UiRevealed {
                    kind: "password_revealed",
                    id: &id.to_string(),
                    password: password.as_str(),
                    hide_after_ms: REVEAL_MS,
                }),
                Some(After::Copy) => copy_password(password),
                _ => {}
            }
        }
        KeyEvent::List { store, entries, .. } => {
            with_shell(|s| {
                let list = &mut s.passwords.logins;
                list.retain(|(st, _)| *st != store);
                list.extend(entries.into_iter().map(|e| (store, e)));
            });
            push_state();
        }
    }
}

fn done(op: u32, after: Option<After>, result: Result<(), Failure>) {
    match after {
        Some(After::Card) => card_done(op, result),
        Some(After::Quiet) | Some(After::List) | None => {
            if let Err(e) = result {
                if e == Failure::Locked {
                    with_shell(|s| s.passwords.logins.clear());
                } else {
                    with_shell(|s| s.passwords.message = Some(e.to_string()));
                }
                push_state();
            } else if matches!(after, Some(After::Quiet)) {
                refresh_list();
            }
        }
        Some(After::Dropdown)
        | Some(After::Offer)
        | Some(After::Fill(_))
        | Some(After::Reveal(_))
        | Some(After::Copy) => {
            if let Err(e) = result {
                with_shell(|s| s.passwords.message = Some(e.to_string()));
                eprintln!("warning: saved passwords: {e}");
                push_state();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Stores and keyrings
// ---------------------------------------------------------------------------

fn view_of(s: &Shell, id: KeyringId) -> Option<&KeyringView> {
    s.passwords.keyrings.iter().find(|k| k.id == id)
}

fn is_unlocked(s: &Shell, id: KeyringId) -> bool {
    view_of(s, id).is_some_and(|k| k.unlocked)
}

/// The keyring ids of the containers that are unlocked, for the container gate.
pub(super) fn unlocked_keyrings(s: &Shell) -> Vec<String> {
    s.passwords
        .keyrings
        .iter()
        .filter(|k| k.unlocked)
        .map(|k| k.id.to_string())
        .collect()
}

/// The store a tab's logins go to: the Passwords keyring for default tabs and
/// unprotected containers (a scope per container), a protected container's own keyring
/// otherwise. `Err` for private tabs; `Ok(None)` when the Passwords keyring does not
/// exist yet.
fn store_of(s: &Shell, session: Session) -> Result<Option<StoreRef>, String> {
    match session {
        Session::Private { .. } => {
            Err("passwords are never saved or filled in private tabs".into())
        }
        Session::Default => Ok(s.passwords.passwords.map(|keyring| StoreRef {
            keyring,
            scope: Scope::Main,
        })),
        Session::Container { id } => {
            let container = s
                .containers
                .get(id)
                .ok_or("the container no longer exists")?;
            match &container.keyring {
                Some(keyring) => {
                    let keyring = KeyringId::from_hex(&String::from(keyring.clone()))
                        .ok_or("the container's keyring id is not valid")?;
                    Ok(Some(StoreRef {
                        keyring,
                        scope: Scope::Container(id),
                    }))
                }
                None => Ok(s.passwords.passwords.map(|keyring| StoreRef {
                    keyring,
                    scope: Scope::Container(id),
                })),
            }
        }
    }
}

fn keyring_name(s: &Shell, id: KeyringId) -> String {
    if s.passwords.passwords == Some(id) {
        return "Passwords".into();
    }
    let text = id.to_string();
    s.containers
        .list()
        .iter()
        .find(|c| {
            c.keyring
                .as_ref()
                .is_some_and(|k| String::from(k.clone()) == text)
        })
        .map_or_else(|| "Keyring".into(), |c| format!("Container “{}”", c.name))
}

/// The methods a keyring offers for unlocking, in a stable order.
fn methods_of(s: &Shell, id: KeyringId) -> Vec<Method> {
    let mut methods: Vec<Method> = view_of(s, id)
        .map(|k| k.methods.iter().filter_map(|(_, m)| *m).collect())
        .unwrap_or_default();
    // A slot whose label was lost still opens with a recovery code (both are passwords).
    if methods.contains(&Method::Password) && !methods.contains(&Method::RecoveryCode) {
        methods.push(Method::RecoveryCode);
    }
    let order = [
        Method::SecurityKey,
        Method::Tpm,
        Method::Password,
        Method::RecoveryCode,
    ];
    order.into_iter().filter(|m| methods.contains(m)).collect()
}

fn refresh_list() {
    let stores = with_shell(|s| {
        if !s.passwords.logins_open {
            return Vec::new();
        }
        let mut stores = Vec::new();
        if let Some(keyring) = s.passwords.passwords.filter(|id| is_unlocked(s, *id)) {
            stores.push(StoreRef {
                keyring,
                scope: Scope::Main,
            });
            for c in s.containers.list().iter().filter(|c| c.keyring.is_none()) {
                stores.push(StoreRef {
                    keyring,
                    scope: Scope::Container(c.id),
                });
            }
        }
        for c in s.containers.list() {
            if let Some(Ok(Some(store))) = c
                .keyring
                .as_ref()
                .map(|_| store_of(s, Session::Container { id: c.id }))
                && is_unlocked(s, store.keyring)
            {
                stores.push(store);
            }
        }
        stores
    });
    for store in stores {
        let op = next_op(After::List);
        submit(Job::Logins {
            op,
            store,
            job: LoginJob::List,
        });
    }
}

/// Adds a container protected by `keyring`, which was just created for it.
fn add_protected_container(keyring: KeyringId) {
    let added = with_shell(|s| s.containers.add_protected(&keyring.to_string()));
    match added {
        Ok(_) => {
            save_settings();
            push_state();
        }
        Err(e) => {
            eprintln!("error: {e}");
            with_shell(|s| s.passwords.message = Some(e));
        }
    }
}

// ---------------------------------------------------------------------------
// The state for the settings
// ---------------------------------------------------------------------------

pub(super) fn ui_state(s: &Shell) -> UiPasswords {
    let p = &s.passwords;
    let keyrings = p
        .keyrings
        .iter()
        .map(|k| UiKeyring {
            id: k.id.to_string(),
            name: keyring_name(s, k.id),
            passwords: p.passwords == Some(k.id),
            unlocked: k.unlocked,
            methods: k
                .methods
                .iter()
                .map(|(slot, method)| UiSlot {
                    slot: slot.to_string(),
                    method: *method,
                })
                .collect(),
            protected: k.protected,
        })
        .collect();
    let any_open = p.keyrings.iter().any(|k| k.unlocked);
    let logins = (p.logins_open && any_open).then(|| {
        let mut list: Vec<UiLogin> = p
            .logins
            .iter()
            .map(|(store, e)| UiLogin {
                id: e.id.to_string(),
                site: e.origin.host().to_string(),
                username: e.username.clone(),
                created: e.created,
                used: e.used,
                has_note: e.has_note,
                container: match store.scope {
                    Scope::Main => None,
                    Scope::Container(id) => Some(
                        s.containers
                            .get(id)
                            .map_or_else(|| format!("Container {id}"), |c| c.name.clone()),
                    ),
                },
            })
            .collect();
        list.sort_by(|a, b| a.site.cmp(&b.site).then(a.username.cmp(&b.username)));
        list
    });
    UiPasswords {
        available: p.running,
        created: p.passwords.is_some(),
        keyrings,
        auto_lock_minutes: p.auto_lock_minutes,
        logins,
        message: p.message.clone(),
    }
}

// ---------------------------------------------------------------------------
// Commands from the UI page
// ---------------------------------------------------------------------------

fn keyring_arg(text: &str) -> Result<KeyringId, String> {
    KeyringId::from_hex(text).ok_or_else(|| "not a keyring id".to_string())
}

fn login_store(id: LoginId) -> Result<StoreRef, String> {
    with_shell(|s| {
        s.passwords
            .logins
            .iter()
            .find(|(_, e)| e.id == id)
            .map(|(store, _)| *store)
    })
    .ok_or_else(|| "that login is no longer listed".to_string())
}

pub(super) fn run_settings(action: PasswordsAction) -> Result<(), String> {
    with_shell(|s| s.passwords.message = None);
    match action {
        PasswordsAction::Create => {
            if with_shell(|s| s.passwords.passwords.is_some()) {
                return Err("the Passwords keyring exists already".into());
            }
            open_vault(Goal::Create {
                purpose: Purpose::Passwords,
                then: Then::Nothing,
            })
        }
        PasswordsAction::Unlock { keyring } => open_vault(Goal::Unlock {
            keyring: keyring_arg(&keyring)?,
            then: Then::Nothing,
        }),
        PasswordsAction::Lock => {
            submit(Job::Lock { keyring: None });
            with_shell(|s| s.passwords.logins.clear());
            close_dropdown();
            Ok(())
        }
        PasswordsAction::AddMethod { keyring, method } => open_vault(Goal::AddMethod {
            keyring: keyring_arg(&keyring)?,
            method,
        }),
        PasswordsAction::RemoveMethod { keyring, slot } => {
            let keyring = keyring_arg(&keyring)?;
            let slot = SlotId::from_hex(&slot).ok_or("not a slot id")?;
            let op = next_op(After::Quiet);
            submit(Job::RemoveMethod { op, keyring, slot });
            Ok(())
        }
        PasswordsAction::ChangePassword { keyring, slot } => open_vault(Goal::ChangePassword {
            keyring: keyring_arg(&keyring)?,
            slot: SlotId::from_hex(&slot).ok_or("not a slot id")?,
        }),
        PasswordsAction::Rotate { keyring } => open_vault(Goal::Rotate {
            keyring: keyring_arg(&keyring)?,
        }),
        PasswordsAction::SetAutoLock { minutes } => {
            if !keys::AUTO_LOCK_MINUTES.contains(&minutes) {
                return Err(format!(
                    "the auto-lock time must be between {} and {} minutes",
                    keys::AUTO_LOCK_MINUTES.start(),
                    keys::AUTO_LOCK_MINUTES.end()
                ));
            }
            with_shell(|s| s.passwords.auto_lock_minutes = minutes);
            save_settings();
            push_state();
            Ok(())
        }
        PasswordsAction::ShowLogins { open } => {
            with_shell(|s| {
                s.passwords.logins_open = open;
                if !open {
                    s.passwords.logins.clear();
                }
            });
            refresh_list();
            push_state();
            Ok(())
        }
        PasswordsAction::Reveal { id } => {
            let id = LoginId::from_hex(&id).ok_or("not a login id")?;
            let store = login_store(id)?;
            open_vault(Goal::Verify {
                keyring: store.keyring,
                then: Then::Reveal(id),
            })
        }
        PasswordsAction::Copy { id } => {
            let id = LoginId::from_hex(&id).ok_or("not a login id")?;
            let store = login_store(id)?;
            open_vault(Goal::Verify {
                keyring: store.keyring,
                then: Then::Copy(id),
            })
        }
        PasswordsAction::Edit {
            id,
            username,
            password,
            note,
        } => {
            let id = LoginId::from_hex(&id).ok_or("not a login id")?;
            let store = login_store(id)?;
            let op = next_op(After::Quiet);
            used();
            submit(Job::Logins {
                op,
                store,
                job: LoginJob::Edit {
                    id,
                    username,
                    password: password.map(SecretText::into_secret),
                    note: note.map(SecretText::into_secret),
                },
            });
            Ok(())
        }
        PasswordsAction::Delete { id } => {
            let id = LoginId::from_hex(&id).ok_or("not a login id")?;
            let store = login_store(id)?;
            let op = next_op(After::Quiet);
            submit(Job::Logins {
                op,
                store,
                job: LoginJob::Delete { id },
            });
            Ok(())
        }
        PasswordsAction::NewProtectedContainer => open_vault(Goal::Create {
            purpose: Purpose::Container,
            then: Then::Nothing,
        }),
    }
}

// ---------------------------------------------------------------------------
// Vault cards
// ---------------------------------------------------------------------------

fn open_vault(goal: Goal) -> Result<(), String> {
    let (title, subject, methods, step) = with_shell(|s| -> Result<_, String> {
        let name = |id: KeyringId| keyring_name(s, id);
        Ok(match &goal {
            Goal::Unlock { keyring, .. } => {
                let methods = methods_of(s, *keyring);
                let step = only_step(&methods);
                ("Unlock".to_string(), name(*keyring), methods, step)
            }
            Goal::Verify { keyring, .. } => {
                let methods = methods_of(s, *keyring);
                let step = only_step(&methods);
                (
                    "Confirm it is you".to_string(),
                    name(*keyring),
                    methods,
                    step,
                )
            }
            Goal::Create { purpose, .. } => {
                let subject = match purpose {
                    Purpose::Passwords => "Passwords".to_string(),
                    Purpose::Container => "New protected container".to_string(),
                };
                (
                    "Choose how to unlock".to_string(),
                    subject,
                    vec![Method::Password, Method::SecurityKey, Method::Tpm],
                    Step::Choose,
                )
            }
            Goal::AddMethod { keyring, method } => {
                if !is_unlocked(s, *keyring) {
                    return Err("unlock the keyring first".into());
                }
                let step = match method {
                    Method::Password => Step::Secret {
                        method: Method::Password,
                        new: true,
                    },
                    _ => Step::Working,
                };
                (
                    "Add an unlock method".to_string(),
                    name(*keyring),
                    vec![*method],
                    step,
                )
            }
            Goal::ChangePassword { keyring, .. } => {
                if !is_unlocked(s, *keyring) {
                    return Err("unlock the keyring first".into());
                }
                (
                    "Change the password".to_string(),
                    name(*keyring),
                    vec![Method::Password],
                    Step::Secret {
                        method: Method::Password,
                        new: true,
                    },
                )
            }
            Goal::Rotate { keyring } => {
                if !is_unlocked(s, *keyring) {
                    return Err("unlock the keyring first".into());
                }
                let methods = methods_of(s, *keyring);
                let step = if methods.contains(&Method::Password) {
                    Step::Secret {
                        method: Method::Password,
                        new: true,
                    }
                } else {
                    Step::Working
                };
                ("Rotate the keys".to_string(), name(*keyring), methods, step)
            }
        })
    })?;
    // Replaces whatever the surface shows.
    close_card_now();
    dismiss_menu();
    if with_shell(|s| s.surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface();
    }
    let token = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.next_menu
    });
    let method = match step {
        Step::Secret { method, .. } => Some(method),
        _ => methods.first().copied().filter(|_| methods.len() == 1),
    };
    let start_now = step == Step::Working;
    with_shell(|s| {
        s.passwords.card = Some(Card {
            token,
            open: true,
            kind: CardKind::Vault(VaultCard {
                goal,
                title,
                subject,
                methods,
                method,
                op: None,
                step,
                error: None,
                code: None,
                no_pin: false,
                access: None,
            }),
        })
    });
    if !begin_card_surface(token, false) {
        with_shell(|s| s.passwords.card = None);
        return Err("the surface for cards is not available".into());
    }
    if start_now {
        if method == Some(Method::Tpm) {
            check_tpm_access(token);
        } else {
            start_vault_op(token, None, None);
        }
    }
    send_card();
    Ok(())
}

/// The first step when a keyring offers `methods`: straight to the only one, else a
/// choice.
fn only_step(methods: &[Method]) -> Step {
    match methods {
        [Method::Password] => Step::Secret {
            method: Method::Password,
            new: false,
        },
        [Method::Password, Method::RecoveryCode] | [Method::RecoveryCode, Method::Password] => {
            Step::Secret {
                method: Method::Password,
                new: false,
            }
        }
        _ => Step::Choose,
    }
}

/// Starts the operation of vault card `token` with `method` (and `secret` for typed
/// methods).
fn start_vault_op(token: u32, method: Option<Method>, secret: Option<Secret>) {
    // One operation at a time per card.
    let idle = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)
            .is_some_and(|c| matches!(&c.kind, CardKind::Vault(v) if v.op.is_none()))
    });
    if !idle {
        return;
    }
    let op = next_op(After::Card);
    let job = with_shell(|s| {
        let card = s.passwords.card.as_mut()?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        v.op = Some(op);
        v.step = Step::Working;
        v.error = None;
        let method = method.or(v.method);
        if let Some(m) = method {
            v.method = Some(m);
        }
        Some(match &v.goal {
            Goal::Unlock { keyring, .. } => Job::Unlock {
                op,
                keyring: *keyring,
                method: method?,
                secret,
            },
            Goal::Verify { keyring, .. } => Job::Verify {
                op,
                keyring: *keyring,
                method: method?,
                secret,
            },
            Goal::Create { purpose, .. } => Job::Create {
                op,
                purpose: *purpose,
                method: method?,
                secret,
            },
            Goal::AddMethod { keyring, method } => Job::AddMethod {
                op,
                keyring: *keyring,
                method: *method,
                secret,
            },
            Goal::ChangePassword { keyring, slot } => Job::ChangePassword {
                op,
                keyring: *keyring,
                slot: *slot,
                secret: secret?,
            },
            Goal::Rotate { keyring } => Job::Rotate {
                op,
                keyring: *keyring,
                password: secret,
            },
        })
    });
    match job {
        Some(job) => {
            used();
            submit(job);
        }
        None => {
            with_shell(|s| s.passwords.afters.remove(&op));
            update_card_token(token, |v| {
                v.op = None;
                v.step = Step::Failed;
                v.error = Some("Something is missing to start; try again.".into());
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Access to the TPM device
// ---------------------------------------------------------------------------

/// Checks, on a worker thread, whether the TPM method of vault card `token` can open
/// the TPM device; the card waits meanwhile. When it can (or there is no TPM, which the
/// method reports itself), the operation starts; otherwise the card says what is
/// missing (`Step::Access`).
fn check_tpm_access(token: u32) {
    update_card_token(token, |v| {
        v.method = Some(Method::Tpm);
        v.step = Step::Working;
        v.error = None;
    });
    spawn_access_check(token);
}

/// Runs the access check of card `token` on a worker thread; [`access_checked`] gets
/// the report on the UI thread.
fn spawn_access_check(token: u32) {
    let spawned = std::thread::Builder::new()
        .name("tpm-access".into())
        .spawn(move || {
            let mut task = AccessTask::new(token, tpm_access::check());
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the TPM access check to the UI thread");
            }
        });
    if let Err(e) = spawned {
        update_card_token(token, |v| {
            v.step = Step::Failed;
            v.error = Some(format!("Cannot check access to the TPM: {e}."));
        });
    }
}

wrap_task! {
    struct AccessTask {
        token: u32,
        report: AccessReport,
    }

    impl Task {
        fn execute(&self) {
            access_checked(self.token, self.report.clone());
        }
    }
}

/// The access check of card `token` ended with `report`.
fn access_checked(token: u32, report: AccessReport) {
    // Only for the card that asked, while it still waits (not canceled or moved on).
    let waiting = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)
            .is_some_and(|c| {
                matches!(&c.kind, CardKind::Vault(v)
                    if v.op.is_none() && matches!(v.step, Step::Working | Step::Access))
            })
    });
    if !waiting {
        return;
    }
    if report == AccessReport::Proceed {
        update_card_token(token, |v| v.access = None);
        return start_vault_op(token, Some(Method::Tpm), None);
    }
    update_card_token(token, |v| {
        // After a grant the user is in the group file: that is the success to show.
        let granted = v
            .access
            .as_ref()
            .is_some_and(|a| a.phase == AccessPhase::Granting);
        let phase = if granted && report == AccessReport::Relogin {
            AccessPhase::Granted
        } else {
            AccessPhase::Report
        };
        if granted && matches!(report, AccessReport::NotMember { .. }) {
            v.error = Some(format!(
                "The system reported success, but you are still not listed in group {}.",
                tpm_access::GROUP
            ));
        }
        v.step = Step::Access;
        v.access = Some(AccessCard {
            report,
            phase,
            cancel: Arc::new(AtomicBool::new(false)),
        });
    });
}

/// Asks the system, through polkit, to add the user to group `tss`: pkexec runs on a
/// worker thread and the desktop's authentication agent asks for an administrator's
/// password in its own dialog. The browser never sees that password.
fn grant_tpm_access(token: u32) -> Result<(), String> {
    let (argv, cancel) = with_shell(|s| {
        let card = s.passwords.card.as_mut().filter(|c| c.token == token)?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        let access = v.access.as_mut()?;
        let AccessReport::NotMember {
            grant: Ok(argv), ..
        } = &access.report
        else {
            return None;
        };
        if access.phase != AccessPhase::Report {
            return None;
        }
        access.phase = AccessPhase::Granting;
        v.error = None;
        Some((argv.clone(), access.cancel.clone()))
    })
    .ok_or("this card cannot ask for access now")?;
    send_card();
    let spawned = std::thread::Builder::new()
        .name("tpm-grant".into())
        .spawn(move || {
            let outcome = tpm_access::grant(&argv, &cancel);
            let mut task = GrantTask::new(token, outcome);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the TPM access grant to the UI thread");
            }
        });
    if let Err(e) = spawned {
        granted(token, GrantOutcome::Failed(format!("cannot start: {e}")));
    }
    Ok(())
}

wrap_task! {
    struct GrantTask {
        token: u32,
        outcome: GrantOutcome,
    }

    impl Task {
        fn execute(&self) {
            granted(self.token, self.outcome.clone());
        }
    }
}

/// The grant of card `token` ended. Only the outcome is logged, never the command's
/// environment or output beyond the summary.
fn granted(token: u32, outcome: GrantOutcome) {
    eprintln!("warning: TPM access through polkit: {outcome}");
    let message = match &outcome {
        // The group file changed: check again, which tells whether a new login is
        // needed (the card shows the running grant until then).
        GrantOutcome::Granted => return spawn_access_check(token),
        GrantOutcome::Dismissed | GrantOutcome::Canceled => "Canceled.".to_string(),
        GrantOutcome::NotAuthorized => {
            "The system did not allow it. An administrator can run the command instead.".into()
        }
        GrantOutcome::NoAgent => {
            "No authentication dialog could be shown. Run the command in a terminal instead.".into()
        }
        GrantOutcome::Failed(why) => capitalized(why),
    };
    update_card_token(token, |v| {
        let Some(access) = v.access.as_mut() else {
            return;
        };
        access.phase = AccessPhase::Report;
        // Nothing can ask for the password: only the terminal command is left.
        if outcome == GrantOutcome::NoAgent
            && let AccessReport::NotMember { grant, .. } = &mut access.report
        {
            *grant = Err(outcome.to_string());
        }
        v.error = Some(message);
    });
}

/// What the UI page draws for the access step.
fn access_step(access: Option<&AccessCard>) -> UiStep<'_> {
    let Some(access) = access else {
        return UiStep::Failed;
    };
    let (state, command, can_grant, note) = match &access.report {
        AccessReport::NotMember { grant, command } => (
            match access.phase {
                AccessPhase::Report => UiAccess::Missing,
                AccessPhase::Granting => UiAccess::Granting,
                AccessPhase::Granted => UiAccess::Granted,
            },
            command.as_str(),
            grant.is_ok(),
            grant.as_ref().err().map(String::as_str),
        ),
        AccessReport::Relogin => (
            if access.phase == AccessPhase::Granted {
                UiAccess::Granted
            } else {
                UiAccess::Relogin
            },
            "",
            false,
            None,
        ),
        AccessReport::Blocked(why) => (UiAccess::Blocked, "", false, Some(why.as_str())),
        AccessReport::Proceed => return UiStep::Failed,
    };
    UiStep::Access {
        state,
        command,
        can_grant,
        note,
    }
}

fn update_card(op: u32, f: impl FnOnce(&mut VaultCard)) {
    let changed = with_shell(|s| {
        let card = s.passwords.card.as_mut().filter(|c| c.open)?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        if v.op != Some(op) {
            return None;
        }
        f(v);
        Some(())
    });
    if changed.is_some() {
        send_card();
    }
}

fn update_card_token(token: u32, f: impl FnOnce(&mut VaultCard)) {
    let changed = with_shell(|s| {
        let card = s
            .passwords
            .card
            .as_mut()
            .filter(|c| c.open && c.token == token)?;
        let CardKind::Vault(v) = &mut card.kind else {
            return None;
        };
        f(v);
        Some(())
    });
    if changed.is_some() {
        send_card();
    }
}

fn card_done(op: u32, result: Result<(), Failure>) {
    match result {
        Ok(()) => {
            let show_code = with_shell(|s| {
                let card = s.passwords.card.as_mut().filter(|c| c.open)?;
                let CardKind::Vault(v) = &mut card.kind else {
                    return None;
                };
                if v.op != Some(op) {
                    return None;
                }
                if v.code.is_some() {
                    v.step = Step::Code;
                    return Some(true);
                }
                Some(false)
            });
            match show_code {
                Some(true) => send_card(),
                Some(false) => finish_vault_card(),
                None => {}
            }
        }
        Err(Failure::Canceled) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Failed;
            v.error = Some("Canceled.".into());
        }),
        Err(Failure::Wrong { wait }) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Secret {
                method: v.method.unwrap_or(Method::Password),
                new: false,
            };
            v.error = Some(match wait {
                Some(wait) => format!(
                    "That is not right. Wait {} s before the next try.",
                    wait.as_secs().max(1)
                ),
                None => "That is not right.".into(),
            });
        }),
        Err(Failure::Throttled(wait)) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Secret {
                method: v.method.unwrap_or(Method::Password),
                new: false,
            };
            v.error = Some(format!(
                "Too many wrong attempts. Try again in {} s.",
                wait.as_secs().max(1)
            ));
        }),
        Err(e) => update_card(op, |v| {
            v.op = None;
            v.step = Step::Failed;
            v.error = Some(capitalized(&e.to_string()));
        }),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>() + ".",
        None => String::new(),
    }
}

/// The vault card's operation succeeded (and its recovery code, if any, was seen): it
/// closes and what it was opened for happens.
fn finish_vault_card() {
    let goal = with_shell(|s| {
        let card = s.passwords.card.take()?;
        let token = card.token;
        match card.kind {
            CardKind::Vault(v) => Some((token, v.goal)),
            other => {
                s.passwords.card = Some(Card {
                    token,
                    open: card.open,
                    kind: other,
                });
                None
            }
        }
    });
    let Some((token, goal)) = goal else { return };
    close_surface_card(token);
    let then = match goal {
        Goal::Unlock { then, .. } | Goal::Verify { then, .. } | Goal::Create { then, .. } => then,
        _ => Then::Nothing,
    };
    match then {
        Then::Nothing => {}
        Then::SaveOffer => save_offer(),
        Then::NeverOffer => never_offer(),
        Then::Field => {
            if let Some(field) = with_shell(|s| s.passwords.field.clone()) {
                lookup_field(field);
            }
        }
        Then::Reveal(id) | Then::Copy(id) => {
            let copy = matches!(then, Then::Copy(_));
            if let Ok(store) = login_store(id) {
                let op = next_op(if copy { After::Copy } else { After::Reveal(id) });
                submit(Job::Logins {
                    op,
                    store,
                    job: LoginJob::Password { id, filled: None },
                });
            }
        }
        Then::Run(f) => f(),
    }
    refresh_list();
    push_state();
}

pub(super) fn card_action(token: u32, action: CardAction) -> Result<(), String> {
    let kind = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)
            .map(|c| match &c.kind {
                CardKind::Vault(v) => (0, v.step, v.op),
                CardKind::Save => (1, Step::Working, None),
                CardKind::Dropdown(_) => (2, Step::Working, None),
            })
    })
    .ok_or("that card is no longer open")?;
    match (kind, action) {
        (
            (0, Step::Choose | Step::Secret { new: false, .. }, None),
            CardAction::Method { method },
        ) => {
            let allowed = with_shell(|s| match &s.passwords.card {
                Some(Card {
                    kind: CardKind::Vault(v),
                    ..
                }) => v.methods.contains(&method),
                _ => false,
            });
            if !allowed {
                return Err("that unlock method is not offered here".into());
            }
            let creating = with_shell(|s| {
                matches!(
                    &s.passwords.card,
                    Some(Card {
                        kind: CardKind::Vault(VaultCard {
                            goal: Goal::Create { .. },
                            ..
                        }),
                        ..
                    })
                )
            });
            match method {
                Method::Password | Method::RecoveryCode => update_card_token(token, |v| {
                    v.method = Some(method);
                    v.step = Step::Secret {
                        method,
                        new: creating,
                    };
                    v.error = None;
                }),
                Method::Tpm => check_tpm_access(token),
                Method::SecurityKey => start_vault_op(token, Some(method), None),
            }
            Ok(())
        }
        ((0, Step::Secret { method, .. }, None), CardAction::Secret { text }) => {
            start_vault_op(token, Some(method), Some(text.into_secret()));
            Ok(())
        }
        ((0, Step::Pin(_), Some(op)), CardAction::Secret { text }) => {
            update_card(op, |v| {
                v.step = Step::Working;
                v.error = None;
            });
            keys::answer(op, Some(text.into_secret()));
            Ok(())
        }
        ((0, Step::Code, _), CardAction::Continue) => {
            finish_vault_card();
            Ok(())
        }
        ((0, Step::Failed | Step::Access, None), CardAction::Back) => {
            let granting = with_shell(|s| match &s.passwords.card {
                Some(Card {
                    kind: CardKind::Vault(v),
                    ..
                }) => v
                    .access
                    .as_ref()
                    .is_some_and(|a| a.phase == AccessPhase::Granting),
                _ => false,
            });
            if granting {
                return Err("the system's authentication dialog is still open".into());
            }
            update_card_token(token, |v| {
                v.step = Step::Choose;
                v.error = None;
                v.access = None;
            });
            Ok(())
        }
        ((0, Step::Access, None), CardAction::GrantAccess) => grant_tpm_access(token),
        ((0, Step::Access, None), CardAction::CopyCommand) => {
            let command = with_shell(|s| match &s.passwords.card {
                Some(Card {
                    kind: CardKind::Vault(v),
                    ..
                }) => match v.access.as_ref().map(|a| &a.report) {
                    Some(AccessReport::NotMember { command, .. }) => Some(command.clone()),
                    _ => None,
                },
                _ => None,
            })
            .ok_or("this card shows no command")?;
            copy_text(&command);
            Ok(())
        }
        ((0, _, op), CardAction::Cancel) => {
            if let Some(op) = op {
                keys::cancel(op);
            }
            close_card(token);
            Ok(())
        }
        ((1, _, _), CardAction::Save) => {
            close_card(token);
            save_offer();
            Ok(())
        }
        ((1, _, _), CardAction::Never) => {
            close_card(token);
            never_offer();
            Ok(())
        }
        ((1, _, _), CardAction::NotNow | CardAction::Cancel) => {
            close_card(token);
            with_shell(|s| s.passwords.offer = None);
            Ok(())
        }
        ((2, _, _), CardAction::Fill { row }) => choose_row(token, row as usize),
        ((2, _, _), CardAction::Cancel) => {
            close_card(token);
            Ok(())
        }
        _ => Err("that does not apply to this card now".into()),
    }
}

// ---------------------------------------------------------------------------
// The surface
// ---------------------------------------------------------------------------

/// Shadow margins of password cards: the menus'.
const PASSWORD_SHADOW: surface::Margins = surface::SHADOW;

fn begin_card_surface(token: u32, dropdown: bool) -> bool {
    let window = with_shell(|s| window_size(s));
    let Some(window) = window else { return false };
    let reach = surface::Area {
        x: 0,
        y: 0,
        width: window.0,
        height: window.1,
    };
    // A dropdown leaves the keyboard focus in the page's field.
    begin_surface(token, false, dropdown, reach)
}

/// The surface's use `token` went on the window: a dropdown arms from now on.
pub(super) fn surface_shown(s: &mut Shell, token: u32) {
    if let Some(Card {
        kind: CardKind::Dropdown(d),
        ..
    }) = s.passwords.card.as_mut().filter(|c| c.token == token)
    {
        d.shown = Some(Instant::now());
    }
}

/// Whether the surface's use `token` is a password card that is open.
pub(super) fn owns_surface(s: &Shell, token: u32) -> bool {
    s.passwords
        .card
        .as_ref()
        .is_some_and(|c| c.token == token && c.open)
}

fn send_card() {
    let message = with_shell(|s| {
        let card = s.passwords.card.as_ref().filter(|c| c.open)?;
        let body = match &card.kind {
            CardKind::Vault(v) => UiCard::Vault {
                title: &v.title,
                subject: &v.subject,
                methods: &v.methods,
                method: v.method,
                step: match v.step {
                    Step::Choose => UiStep::Choose,
                    Step::Secret { method, new } => UiStep::Secret { method, new },
                    Step::Pin(request) => UiStep::Pin {
                        kind: match request.kind {
                            PinKind::SecurityKey => UiPinKind::SecurityKey,
                            PinKind::Tpm => UiPinKind::Tpm,
                            PinKind::NewTpm => UiPinKind::NewTpm,
                        },
                        retries_left: request.retries_left,
                        retry: request.retry,
                    },
                    Step::Touch => UiStep::Touch,
                    Step::Connect => UiStep::Connect,
                    Step::Working => UiStep::Working,
                    Step::Code => UiStep::Code {
                        code: v.code.as_ref().map_or("", |c| c.as_str()),
                    },
                    Step::Failed => UiStep::Failed,
                    Step::Access => access_step(v.access.as_ref()),
                },
                error: v.error.as_deref(),
                no_pin: v.no_pin,
            },
            CardKind::Save => {
                let offer = s.passwords.offer.as_ref()?;
                UiCard::Save {
                    site: offer.origin.host(),
                    username: &offer.username,
                    update: offer.update,
                }
            }
            CardKind::Dropdown(d) => UiCard::Dropdown {
                site: d.field.origin.host(),
                rows: d
                    .rows
                    .iter()
                    .map(|r| match r {
                        Row::Login { username, .. } => UiRow {
                            kind: UiRowKind::Login,
                            label: if username.is_empty() {
                                "(no user name)"
                            } else {
                                username
                            },
                        },
                        Row::Unlock => UiRow {
                            kind: UiRowKind::Unlock,
                            label: "Unlock saved passwords",
                        },
                        Row::Generate => UiRow {
                            kind: UiRowKind::Generate,
                            label: "Use a strong password",
                        },
                    })
                    .collect(),
                highlight: d.highlight,
                field: (
                    d.field.area.x,
                    d.field.area.y,
                    d.field.area.width,
                    d.field.area.height,
                ),
            },
        };
        Some(serde_json::to_string(&UiPasswordCard {
            kind: "password_card",
            token: card.token,
            body: Some(body),
        }))
    });
    match message {
        Some(Ok(json)) => match with_shell(|s| s.subscriber.clone()) {
            Some(subscriber) => send(&subscriber, &json),
            None => eprintln!("error: the UI page is not listening"),
        },
        Some(Err(e)) => eprintln!("error: cannot serialize a password card: {e}"),
        None => {}
    }
}

/// Places card `token` from the size the UI page measured: a vault or save card at the
/// top of the page area, centred; the dropdown below its field (above it when there is
/// no room below).
pub(super) fn layout_card(token: u32, (width, height): (i32, i32)) -> Result<(), String> {
    const MAX: i32 = 100_000;
    if !(1..MAX).contains(&width) || !(1..MAX).contains(&height) {
        return Err("card size out of range".to_string());
    }
    let placed = with_shell(|s| {
        let card = s
            .passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)?;
        let window = window_size(s)?;
        let pages = s
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .and_then(|e| e.view.as_ref().map(|v| area_in_window(s, &View::from(v))))
            .filter(|a| a.width > 0 && a.height > 0 && !s.settings_open)
            .unwrap_or(surface::Area {
                x: 0,
                y: 0,
                width: window.0,
                height: window.1,
            });
        let area = match &card.kind {
            CardKind::Dropdown(d) => {
                let f = d.field.area;
                let below = f.bottom() + 4;
                let y = if below + height <= window.1 - surface::EDGE {
                    below
                } else {
                    (f.y - 4 - height).max(surface::EDGE)
                };
                let x = f.x.clamp(
                    surface::EDGE,
                    (window.0 - surface::EDGE - width).max(surface::EDGE),
                );
                surface::Area {
                    x,
                    y,
                    width,
                    height,
                }
            }
            _ => surface::Area {
                x: (pages.x + (pages.width - width) / 2).max(surface::EDGE),
                y: pages.y + 16,
                width,
                height,
            },
        };
        Some((area, window))
    });
    let Some((area, window)) = placed else {
        return Err(format!("password card {token} is not open"));
    };
    let cover = surface::cover(&[area], PASSWORD_SHADOW, window).ok_or("the card is empty")?;
    let panel = UiPanel {
        path: Vec::new(),
        x: area.x - cover.x,
        y: area.y - cover.y,
        from_right: false,
        from_bottom: false,
    };
    place_surface(token, cover, vec![panel]);
    Ok(())
}

/// Closes card `token` with its closing animation.
fn close_card(token: u32) {
    let closed = with_shell(|s| {
        let card = s.passwords.card.as_ref().filter(|c| c.token == token)?;
        // A grant still waiting for the system's dialog stops with its card.
        if let CardKind::Vault(VaultCard {
            access: Some(access),
            ..
        }) = &card.kind
        {
            access.cancel.store(true, Ordering::SeqCst);
        }
        s.passwords.card = None;
        Some(())
    });
    if closed.is_some() {
        close_surface_card(token);
    }
}

fn close_surface_card(token: u32) {
    let json = serde_json::to_string(&UiPasswordCard {
        kind: "password_card",
        token,
        body: None,
    });
    if let (Ok(json), Some(subscriber)) = (json, with_shell(|s| s.subscriber.clone())) {
        send(&subscriber, &json);
    }
    schedule(ReleaseSurfaceTask::new(token), SURFACE_RELEASE_MS);
}

/// Closes whatever password card is open, without asking: something else takes the
/// surface.
fn close_card_now() {
    let token = with_shell(|s| s.passwords.card.as_ref().map(|c| c.token));
    if let Some(token) = token {
        let op = with_shell(|s| match &s.passwords.card {
            Some(Card {
                kind: CardKind::Vault(v),
                ..
            }) => v.op,
            _ => None,
        });
        if let Some(op) = op {
            keys::cancel(op);
        }
        close_card(token);
    }
}

/// What the cards cover changed (another tab, a navigation, a scroll, a new layout):
/// the dropdown closes; a vault or save card stays and takes new snapshots.
pub(super) fn page_changed() {
    close_dropdown();
    let token = with_shell(|s| {
        s.passwords
            .card
            .as_ref()
            .filter(|c| c.open)
            .map(|c| c.token)
    });
    if let Some(token) = token {
        schedule(RefreshCardTask::new(token), 400);
    }
}

wrap_task! {
    struct RefreshCardTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let current = with_shell(|s| {
                let usage = s.surface_use.as_ref().filter(|u| u.token == self.token)?;
                Some((usage.cover?, usage.panels.clone()))
            });
            if let Some((cover, panels)) = current
                && begin_card_surface(self.token, false)
            {
                place_surface(self.token, cover, panels);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Messages of the login script
// ---------------------------------------------------------------------------

/// Browser: a message of a tab renderer's login script. Returns whether it was one.
pub(super) fn on_tab_message(browser: &Browser, frame: &Frame, message: &ProcessMessage) -> bool {
    let name = CefString::from(&message.name()).to_string();
    if name != capture::MSG_SUBMIT && name != capture::MSG_FOCUS && name != capture::MSG_BLUR {
        return false;
    }
    let Some(args) = message.argument_list() else {
        return true;
    };
    let Some(tab) = tab_of(browser) else {
        return true;
    };
    let (session, top_url) = match with_shell(|s| {
        let entry = s.entries.get(&tab)?;
        Some((
            entry.session,
            entry
                .browser
                .as_ref()?
                .main_frame()
                .map(|f| CefString::from(&f.url()).to_string()),
        ))
    }) {
        Some((session, Some(top))) => (session, top),
        _ => return true,
    };
    let frame_url = CefString::from(&frame.url()).to_string();
    let facts = capture::Frame {
        in_tab: true,
        private: session.private_id().is_some(),
        url: &frame_url,
        top_url: &top_url,
    };
    let claimed = CefString::from(&args.string(0)).to_string();
    if name == capture::MSG_BLUR {
        let frame_id = CefString::from(&frame.identifier()).to_string();
        let ours = with_shell(|s| match &s.passwords.card {
            Some(Card {
                kind: CardKind::Dropdown(d),
                ..
            }) => d.field.frame == frame_id,
            _ => false,
        });
        if ours {
            close_dropdown();
        }
        return true;
    }
    let origin = match capture::frame_origin(&facts, &claimed) {
        Ok(origin) => origin,
        // Refusals are expected (private tabs, http pages, iframes); nothing is logged
        // about the page.
        Err(_) => return true,
    };
    let store = match with_shell(|s| store_of(s, session)) {
        Ok(store) => store,
        Err(_) => return true,
    };
    if name == capture::MSG_SUBMIT {
        let username = CefString::from(&args.string(1)).to_string();
        let password = Zeroizing::new(CefString::from(&args.string(2)).to_string());
        let action = CefString::from(&args.string(3)).to_string();
        // Refusals (sizes, a navigation in between) are expected and not logged.
        if let Ok(submitted) = capture::submitted(&facts, &claimed, &action, username, password) {
            offer(tab, store, session, submitted);
        }
        return true;
    }
    // Focus: nothing is offered for a form that would send a password in plain form.
    let Some(kind) = FieldKind::from_code(args.int(1)) else {
        return true;
    };
    if capture::secure_action(&CefString::from(&args.string(7)).to_string()).is_err() {
        return true;
    }
    let rect = [
        args.double(2),
        args.double(3),
        args.double(4),
        args.double(5),
    ];
    let ratio = args.double(6);
    let placed = with_shell(|s| {
        let scale = s
            .window
            .as_ref()
            .and_then(|w| w.display())
            .map_or(1.0, |d| f64::from(d.device_scale_factor()));
        let (x, y, w, h) = capture::field_area(rect, ratio, scale)?;
        let view = s.entries.get(&tab)?.view.as_ref()?;
        let page = area_in_window(s, &View::from(view));
        Some(surface::Area {
            x: page.x + x,
            y: page.y + y,
            width: w,
            height: h,
        })
    });
    let Some(area) = placed else {
        return true;
    };
    let field = Field {
        tab,
        browser: browser.identifier(),
        frame: CefString::from(&frame.identifier()).to_string(),
        origin,
        kind,
        area,
        store,
    };
    with_shell(|s| s.passwords.field = Some(field.clone()));
    lookup_field(field);
    true
}

/// Asks for the user names of a focused field's origin, or offers to unlock.
fn lookup_field(field: Field) {
    let Some(store) = field.store else {
        // No Passwords keyring yet: only a new-password field gets the generator.
        if field.kind == FieldKind::NewPassword {
            open_dropdown(field, vec![Row::Generate]);
        }
        return;
    };
    let unlocked = with_shell(|s| is_unlocked(s, store.keyring));
    let exists = with_shell(|s| view_of(s, store.keyring).is_some());
    if unlocked {
        used();
        let op = next_op(After::Dropdown);
        submit(Job::Logins {
            op,
            store,
            job: LoginJob::Usernames {
                origin: field.origin.clone(),
            },
        });
        return;
    }
    let mut rows = Vec::new();
    if exists {
        rows.push(Row::Unlock);
    }
    if field.kind == FieldKind::NewPassword {
        rows.push(Row::Generate);
    }
    if !rows.is_empty() {
        open_dropdown(field, rows);
    }
}

fn show_dropdown_rows(logins: Vec<(LoginId, String)>) {
    let Some(field) = with_shell(|s| s.passwords.field.clone()) else {
        return;
    };
    let mut rows: Vec<Row> = if field.kind == FieldKind::NewPassword {
        Vec::new()
    } else {
        logins
            .into_iter()
            .map(|(id, username)| Row::Login { id, username })
            .collect()
    };
    if field.kind == FieldKind::NewPassword {
        rows.push(Row::Generate);
    }
    if rows.is_empty() {
        close_dropdown();
        return;
    }
    open_dropdown(field, rows);
}

fn open_dropdown(field: Field, rows: Vec<Row>) {
    // Never over another card, menu or the address bar's suggestions.
    let busy = with_shell(|s| {
        s.menu.as_ref().is_some_and(|m| m.open)
            || s.card.as_ref().is_some_and(|c| c.open)
            || s.surface_use.as_ref().is_some_and(|u| u.dropdown)
            || matches!(
                &s.passwords.card,
                Some(Card {
                    kind: CardKind::Vault(_) | CardKind::Save,
                    ..
                })
            )
    });
    if busy {
        return;
    }
    let existing = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token,
            kind: CardKind::Dropdown(_),
            ..
        }) => Some(*token),
        _ => None,
    });
    let token = match existing {
        Some(token) => token,
        None => with_shell(|s| {
            s.next_menu = s.next_menu.wrapping_add(1);
            s.next_menu
        }),
    };
    with_shell(|s| {
        s.passwords.card = Some(Card {
            token,
            open: true,
            kind: CardKind::Dropdown(Dropdown {
                field,
                rows,
                // Already on screen when it changes in place; else from `surface_shown`.
                shown: existing.map(|_| Instant::now()),
                highlight: None,
            }),
        })
    });
    if existing.is_none() && !begin_card_surface(token, true) {
        with_shell(|s| s.passwords.card = None);
        return;
    }
    send_card();
}

fn close_dropdown() {
    let token = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token,
            kind: CardKind::Dropdown(_),
            ..
        }) => Some(*token),
        _ => None,
    });
    if let Some(token) = token {
        close_card(token);
    }
}

/// The dropdown's keys, from the tab's key events (which a page cannot synthesize):
/// Down and Up move the highlight, Enter fills the highlighted row, Escape closes.
/// Returns whether the key was used.
pub(super) fn dropdown_key(key: &str) -> bool {
    let state = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token,
            kind: CardKind::Dropdown(d),
            open: true,
        }) => Some((*token, d.rows.len(), d.highlight)),
        _ => None,
    });
    let Some((token, rows, highlight)) = state else {
        return false;
    };
    let set = |h: Option<usize>| {
        with_shell(|s| {
            if let Some(Card {
                kind: CardKind::Dropdown(d),
                ..
            }) = &mut s.passwords.card
            {
                d.highlight = h;
            }
        });
        send_card();
    };
    match key {
        "Down" => {
            set(Some(highlight.map_or(0, |h| (h + 1) % rows)));
            true
        }
        "Up" => {
            set(Some(highlight.map_or(rows - 1, |h| (h + rows - 1) % rows)));
            true
        }
        "Enter" => match highlight {
            Some(row) => {
                if let Err(e) = choose_row(token, row) {
                    eprintln!("warning: {e}");
                }
                true
            }
            None => false,
        },
        "Escape" => {
            close_card(token);
            true
        }
        _ => false,
    }
}

fn choose_row(token: u32, row: usize) -> Result<(), String> {
    let chosen = with_shell(|s| {
        let card = s
            .passwords
            .card
            .as_ref()
            .filter(|c| c.token == token && c.open)?;
        let CardKind::Dropdown(d) = &card.kind else {
            return None;
        };
        let armed = d
            .shown
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(ARMING_MS));
        let row = d.rows.get(row)?;
        Some((
            armed,
            d.field.clone(),
            match row {
                Row::Login { id, .. } => Some(*id),
                _ => None,
            },
            matches!(row, Row::Unlock),
        ))
    });
    let (armed, field, login, unlock) = chosen.ok_or("that row is not in the dropdown")?;
    if !armed {
        return Err("the dropdown was chosen too soon after it appeared".into());
    }
    close_card(token);
    if unlock {
        let keyring = field
            .store
            .ok_or("there are no saved passwords yet")?
            .keyring;
        return open_vault(Goal::Unlock {
            keyring,
            then: Then::Field,
        });
    }
    match login {
        Some(id) => {
            used();
            let now = unix_now();
            let store = field.store.ok_or("there are no saved passwords yet")?;
            let op = next_op(After::Fill(field.clone()));
            submit(Job::Logins {
                op,
                store,
                job: LoginJob::Password {
                    id,
                    filled: Some(now),
                },
            });
        }
        None => {
            let password = generate::password(&mut vault::OsRandom)?;
            fill(&field, "", &Secret(password), true);
        }
    }
    Ok(())
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Sends a login to the frame of `field`, if the tab still shows that frame on the same
/// origin, at its top level too.
fn fill(field: &Field, username: &str, password: &Secret, password_only: bool) {
    let browser = with_shell(|s| {
        s.entries
            .get(&field.tab)
            .and_then(|e| e.browser.clone())
            .filter(|b| b.identifier() == field.browser)
    });
    let Some(browser) = browser else { return };
    let Some(frame) = browser.frame_by_identifier(Some(&CefString::from(field.frame.as_str())))
    else {
        return;
    };
    let top = browser
        .main_frame()
        .map(|f| CefString::from(&f.url()).to_string());
    let here = Origin::from_url(&CefString::from(&frame.url()).to_string()).ok();
    let top = top.and_then(|t| Origin::from_url(&t).ok());
    if here.as_ref() != Some(&field.origin) || top.as_ref() != Some(&field.origin) {
        return;
    }
    let Some(mut message) = process_message_create(Some(&CefString::from(capture::MSG_FILL)))
    else {
        return;
    };
    if let Some(args) = message.argument_list() {
        args.set_string(0, Some(&CefString::from(field.origin.to_string().as_str())));
        args.set_string(1, Some(&CefString::from(username)));
        args.set_string(2, Some(&CefString::from(password.as_str())));
        args.set_bool(3, i32::from(password_only));
    }
    frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
}

// ---------------------------------------------------------------------------
// Saving
// ---------------------------------------------------------------------------

fn offer(tab: TabId, store: Option<StoreRef>, session: Session, submitted: capture::Submitted) {
    // A protected container's keyring must be open: its logins never go elsewhere.
    if let Session::Container { id } = session {
        let refused = with_shell(|s| {
            let container = s.containers.get(id)?;
            container.keyring.as_ref()?;
            let store = store?;
            (!is_unlocked(s, store.keyring)).then(|| container.name.clone())
        });
        if let Some(name) = refused {
            with_shell(|s| {
                s.notice = Some(format!(
                    "The password was not saved: logins of the container “{name}” are kept in its own keyring, which is locked."
                ))
            });
            push_state();
            return;
        }
    }
    let same = with_shell(|s| {
        s.passwords.offer.as_ref().is_some_and(|o| {
            o.tab == tab
                && o.origin == submitted.origin
                && o.username == submitted.username
                && o.password.as_str() == submitted.password.as_str()
        })
    });
    if same {
        return;
    }
    let unlocked = with_shell(|s| store.is_some_and(|st| is_unlocked(s, st.keyring)));
    with_shell(|s| {
        s.passwords.offer = Some(Offer {
            tab,
            store,
            origin: submitted.origin.clone(),
            username: submitted.username.clone(),
            password: Secret(submitted.password),
            update: false,
            since: Instant::now(),
        })
    });
    match store.filter(|_| unlocked) {
        Some(store) => {
            let job = with_shell(|s| {
                let o = s.passwords.offer.as_ref()?;
                Some(LoginJob::Check {
                    origin: o.origin.clone(),
                    username: o.username.clone(),
                    password: Secret::new(o.password.as_str().to_string()),
                })
            });
            if let Some(job) = job {
                let op = next_op(After::Offer);
                submit(Job::Logins { op, store, job });
            }
        }
        None => show_save_card(),
    }
}

fn offer_checked(outcome: CheckOutcome) {
    match outcome {
        CheckOutcome::Save | CheckOutcome::Update => {
            with_shell(|s| {
                if let Some(o) = s.passwords.offer.as_mut() {
                    o.update = outcome == CheckOutcome::Update;
                }
            });
            show_save_card();
        }
        CheckOutcome::Saved | CheckOutcome::Never => with_shell(|s| s.passwords.offer = None),
    }
}

fn show_save_card() {
    // A vault card in progress is not interrupted; the offer waits.
    let busy = with_shell(|s| {
        matches!(
            &s.passwords.card,
            Some(Card {
                kind: CardKind::Vault(_),
                ..
            })
        ) || s.menu.as_ref().is_some_and(|m| m.open)
            || s.card.as_ref().is_some_and(|c| c.open)
    });
    if busy {
        return;
    }
    close_dropdown();
    let existing = with_shell(|s| match &s.passwords.card {
        Some(Card {
            token,
            kind: CardKind::Save,
            ..
        }) => Some(*token),
        _ => None,
    });
    let token = existing.unwrap_or_else(|| {
        with_shell(|s| {
            s.next_menu = s.next_menu.wrapping_add(1);
            s.next_menu
        })
    });
    with_shell(|s| {
        s.passwords.card = Some(Card {
            token,
            open: true,
            kind: CardKind::Save,
        })
    });
    if existing.is_none() && !begin_card_surface(token, false) {
        with_shell(|s| s.passwords.card = None);
        return;
    }
    send_card();
    schedule(OfferTimeoutTask::new(token), OFFER_MS as i64);
}

wrap_task! {
    struct OfferTimeoutTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            let stale = with_shell(|s| {
                s.passwords.offer.as_ref().is_some_and(|o| o.since.elapsed() >= Duration::from_millis(OFFER_MS))
            });
            if stale {
                with_shell(|s| s.passwords.offer = None);
                close_card(self.token);
            }
        }
    }
}

fn save_offer() {
    let state = with_shell(|s| {
        let o = s.passwords.offer.as_ref()?;
        let session = s.entries.get(&o.tab).map(|e| e.session);
        Some((o.store, session))
    });
    let Some((store, session)) = state else {
        return;
    };
    // The store may exist now (the keyring was created meanwhile).
    let store =
        store.or_else(|| session.and_then(|s| with_shell(|sh| store_of(sh, s).ok().flatten())));
    let Some(store) = store else {
        let _ = open_vault(Goal::Create {
            purpose: Purpose::Passwords,
            then: Then::SaveOffer,
        });
        return;
    };
    if !with_shell(|s| is_unlocked(s, store.keyring)) {
        let _ = open_vault(Goal::Unlock {
            keyring: store.keyring,
            then: Then::SaveOffer,
        });
        return;
    }
    let Some(offer) = with_shell(|s| s.passwords.offer.take()) else {
        return;
    };
    used();
    let op = next_op(After::Quiet);
    submit(Job::Logins {
        op,
        store,
        job: LoginJob::Save {
            origin: offer.origin,
            username: offer.username,
            password: offer.password,
            now: unix_now(),
        },
    });
}

fn never_offer() {
    let state = with_shell(|s| {
        let o = s.passwords.offer.as_ref()?;
        Some(o.store)
    });
    let Some(store) = state else { return };
    let Some(store) = store else {
        // Nothing is saved yet, so there is nowhere to keep "never" either.
        with_shell(|s| s.passwords.offer = None);
        return;
    };
    if !with_shell(|s| is_unlocked(s, store.keyring)) {
        let _ = open_vault(Goal::Unlock {
            keyring: store.keyring,
            then: Then::NeverOffer,
        });
        return;
    }
    let Some(offer) = with_shell(|s| s.passwords.offer.take()) else {
        return;
    };
    let op = next_op(After::Quiet);
    submit(Job::Logins {
        op,
        store,
        job: LoginJob::Never {
            origin: offer.origin,
        },
    });
}

/// A tab closed: its save offer and dropdown go.
pub(super) fn tab_closed(tab: TabId) {
    let token = with_shell(|s| {
        if s.passwords.offer.as_ref().is_some_and(|o| o.tab == tab) {
            s.passwords.offer = None;
            if let Some(Card {
                token,
                kind: CardKind::Save,
                ..
            }) = &s.passwords.card
            {
                return Some(*token);
            }
        }
        None
    });
    if let Some(token) = token {
        close_card(token);
    }
}

// ---------------------------------------------------------------------------
// The clipboard
// ---------------------------------------------------------------------------

fn copy_password(password: Secret) {
    let token = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        s.next_menu
    });
    with_shell(|s| {
        s.passwords.clipboard = Some(Clip { token });
        s.passwords.message =
            Some("Password copied. It is cleared from the clipboard in 30 seconds.".into());
    });
    // After the card that asked for it has closed and the UI page has the focus again:
    // Chromium copies only from a focused document.
    schedule(CopyTask::new(password.0), COPY_DELAY_MS);
    push_state();
    schedule(ClipboardTask::new(token), CLIPBOARD_MS + COPY_DELAY_MS);
}

/// Puts `text` on the clipboard from the UI page, as a user gesture: Chromium lets a
/// page write the clipboard only during one, and the click that asked for the copy was
/// on the surface, a document of its own. The text crosses in the evaluated expression,
/// in this process's DevTools channel to the UI page, which nothing logs.
fn copy_secret(text: &str) {
    let Some(ui) = with_shell(|s| s.ui_browser.clone()) else {
        return eprintln!("error: the UI page is not there to copy a password");
    };
    let expression = Zeroizing::new(format!(
        "copySecret({})",
        serde_json::Value::String(text.to_string())
    ));
    if let Err(e) = evaluate_as_gesture(&ui, &expression) {
        eprintln!("warning: cannot copy the password: {e}");
    }
}

/// How long after the confirming card closes the password is copied, in ms.
const COPY_DELAY_MS: i64 = 300;

wrap_task! {
    struct CopyTask {
        text: Zeroizing<String>,
    }

    impl Task {
        fn execute(&self) {
            // The settings asked for it: the UI page takes the focus back from the card.
            focus_opener(Opener::Ui);
            copy_secret(&self.text);
        }
    }
}

wrap_task! {
    struct ClipboardTask {
        token: u32,
    }

    impl Task {
        fn execute(&self) {
            // Cleared only if no later copy of a saved password replaced it. Whatever
            // the user copied since in another program is cleared too: the browser
            // cannot read the clipboard without the user's input to compare.
            let last = with_shell(|s| {
                s.passwords
                    .clipboard
                    .take_if(|c| c.token == self.token)
                    .is_some()
            });
            if last {
                copy_secret("");
                with_shell(|s| s.passwords.message = None);
                push_state();
            }
        }
    }
}
