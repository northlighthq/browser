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
use crate::passwords::keys::{
    self, CheckOutcome, Entry, Event as KeyEvent, Failure, Job, KeyringView, LoginJob, Method,
    Purpose, ReviewAction, ReviewView, Secret, StoreRef,
};
use crate::passwords::logins::capture::{self, FieldKind};
use crate::passwords::logins::generate;
use crate::passwords::logins::options::Options;
use crate::passwords::logins::origin::Origin;
use crate::passwords::logins::queue::ItemId;
use crate::passwords::logins::record::LoginId;
use crate::passwords::logins::review::Kind as ReviewKind;
use crate::passwords::logins::store::Scope;
use crate::passwords::tpm_access::{self, Outcome as GrantOutcome, Report as AccessReport};
use crate::ui::commands::{CardAction, PasswordsAction, SecretText};
use vault::{KeyringId, PinKind, PinRequest, SlotId, Status, Zeroizing};

mod autofill;
mod cards;
mod clipboard;
#[cfg(target_os = "linux")]
mod imported;
mod manage;
mod plugin_files;
mod save_offer;
mod sealed;
mod sessions;
mod site_sealing;
mod tpm_grant;
mod vault_card;

pub(super) use cards::*;
#[cfg(target_os = "linux")]
use imported::logins_imported;
#[cfg(target_os = "linux")]
pub(super) use imported::{ImportDone, import_logins};
pub(super) use manage::*;
pub(super) use plugin_files::*;
use tpm_grant::*;
pub(super) use vault_card::*;
// Named apart from the glob imports: the site cards' functions of the same names come
// in through `super::*`.
pub(super) use autofill::*;
pub(super) use cards::card_action;
use cards::send_card;
use clipboard::*;
pub(in crate::shell) use clipboard::{copy_recovery_code, remove_page_text};
use save_offer::*;
pub(super) use sealed::*;
use sessions::*;
pub(super) use sessions::{Opened, open_sessions, passwords_keyring_of};
pub(super) use site_sealing::tab_browser_closed;

/// How long the dropdown must be on screen before a click on it fills, in ms. Against a
/// page that opens it (by focusing a field) just before a click it lured the user into.
pub(super) const ARMING_MS: u64 = 350;
/// How often unlocked keyrings are checked for the auto-lock time, in ms.
const AUTO_LOCK_CHECK_MS: i64 = 30_000;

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
    /// The saved logins the settings show (user names included); empty while they do
    /// not show them.
    logins: Vec<(StoreRef, Entry)>,
    /// The origins of the saved logins of the unlocked stores, for the look-alike and
    /// download checks (`manage::saved_origins`). Only origins: never a user name.
    origins: Vec<(StoreRef, Origin)>,
    /// The last thing the settings section should say (an error, a result).
    message: Option<String>,
    clipboard: Option<Clip>,
    /// The level of the protected container being created (its keyring first).
    new_protection: session::Protection,
    /// Protected containers whose cookies and tabs are sealed (see `sealed`).
    sealed: HashMap<ContainerId, sealed::Sealed>,
    /// Snapshots of sealed containers waiting for CEF's cookie visit.
    snapshots: HashMap<u32, sealed::Snapshot>,
    next_snapshot: u32,
    /// Tabs of protected containers the user is offered to bring back, oldest first.
    offers: Vec<sealed::RestoreOffer>,
    /// The window waits for these containers' snapshots before it closes; `Some(0)`:
    /// done, it may close.
    exit_snapshots: Option<usize>,
    /// Locks waiting for their containers' snapshots, by id.
    locks: HashMap<u32, sealed::PendingLock>,
    next_lock: u32,
    /// Exports and restores of protected containers' site data, by container.
    site_jobs: HashMap<ContainerId, site_sealing::SiteJob>,
    next_site_job: u32,
    /// Views of hidden browsers that are closing, by container and job: removed from the
    /// window when CEF asks to close them.
    closed_hidden: Vec<(ContainerId, u32, BrowserView)>,
    /// Logins saved while the saved passwords were locked that the user has not
    /// reviewed yet (known while their keyring is unlocked).
    review: Vec<ReviewView>,
    /// The notice of logins just merged at an unlock, until it is dismissed.
    review_notice: Option<UiLockedSaves>,
}

/// The notice that logins saved while locked were merged at an unlock.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(in crate::shell) struct UiLockedSaves {
    /// Added to the saved logins.
    added: u32,
    /// Waiting for the user: they clash with a saved login, were rejected or cannot be
    /// opened.
    to_decide: u32,
}

/// The notice for the review list `entries` after an unlock merged `fresh`.
fn locked_saves_notice(entries: &[ReviewView], fresh: &[ItemId]) -> Option<UiLockedSaves> {
    let fresh: Vec<&ReviewView> = entries.iter().filter(|e| fresh.contains(&e.id)).collect();
    if fresh.is_empty() {
        return None;
    }
    let added = fresh.iter().filter(|e| e.kind == ReviewKind::Added).count();
    Some(UiLockedSaves {
        added: u32::try_from(added).unwrap_or(u32::MAX),
        to_decide: u32::try_from(fresh.len() - added).unwrap_or(u32::MAX),
    })
}

pub(in crate::shell) fn ui_locked_saves(s: &Shell) -> Option<UiLockedSaves> {
    s.passwords.review_notice
}

/// What to do when an operation of the vault's thread ends.
enum After {
    /// A card's own operation.
    Card,
    /// The user names for the focused field.
    Dropdown,
    /// What saving the offered login would do.
    Offer,
    /// Saving the offered login, which card `0` confirms.
    Saved(u32),
    /// Saving the offered login while locked, which card `0` confirms; turns into
    /// `Queued` when the login was sealed until the next unlock.
    SavedLocked(u32),
    Queued(u32),
    /// The user-name hints for the focused field while its keyring is locked.
    Hints(Field),
    /// Fill the focused field with the password that arrives.
    Fill(Field),
    /// Show the password that arrives in the settings of the window that asked.
    Reveal(LoginId, WindowId),
    /// Copy the password that arrives from the window that asked.
    Copy(WindowId),
    List,
    /// Only refresh the list and say if it failed.
    Quiet,
    /// A protected container's sealed state was asked for.
    OpenState(ContainerId),
    /// A protected container's state was sealed.
    SealState(ContainerId),
    /// A protected container's sealed site data was asked for.
    OpenSiteData(ContainerId),
    /// A protected container's site data was sealed.
    SealSiteData(ContainerId),
    /// Which sites saved the password typed on `url` in `tab` (see `reuse`).
    Reused {
        tab: TabId,
        url: String,
    },
    /// Which sites have the tag of the password typed into a field left on `url` in
    /// `tab`, while the keyring is locked (see `logins::tags`).
    MaybeReused {
        tab: TabId,
        url: String,
    },
    /// Which sites saved the password of a login submitted in `tab`; the save offer
    /// waits for the answer and is not made when it warns.
    ReusedSubmit(Box<SubmitCheck>),
    /// A sealed plugin file was sealed or asked for; what was opened waits in `plain`
    /// for the operation's end. Only installed plugins (Linux) ask for one.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    PluginFile {
        then: PluginFileDone,
        plain: Option<crate::passwords::keys::Plain>,
    },
    /// Logins imported from another browser; the callback runs when the vault answers
    /// (`imported::logins_imported`) or the operation fails.
    #[cfg(target_os = "linux")]
    Import(ImportDone),
    /// Runs with the operation's result (sync's recovery-code check).
    Then(Box<dyn FnOnce(Result<(), Failure>)>),
    /// The sessions of earlier runs were asked for; what was opened waits in `opened`
    /// for the operation's end.
    Sessions {
        then: SessionsDone,
        opened: Option<Opened>,
    },
}

/// A submitted login waiting for the password-reuse check before its save offer.
struct SubmitCheck {
    tab: TabId,
    url: String,
    store: Option<StoreRef>,
    session: Session,
    submitted: capture::Submitted,
}

/// Window `w` is gone: a card it showed goes with it, and what the card waited for stops
/// (see [`abandon`]). Runs while the shell state is borrowed, so it only changes state.
pub(super) fn window_gone(s: &mut Shell, w: WindowId) {
    drop_card_of(&mut s.passwords, w, keys::cancel);
}

/// Takes away the card window `w` shows, if any, stopping what it waited for with
/// `cancel` (see [`abandon`]).
fn drop_card_of(p: &mut Passwords, w: WindowId, cancel: impl FnOnce(u32)) {
    if let Some(card) = p.card.take_if(|c| c.window == w) {
        abandon(&card, cancel);
    }
}

/// Stops what `card` waits for, as it goes without an answer: its vault operation, through
/// `cancel` (`keys::cancel`), and a TPM grant waiting for the system's dialog. A PIN
/// request has no time limit and the vault's thread runs one job at a time, so an
/// operation left waiting would hold back every lock, fill and seal after it.
fn abandon(card: &Card, cancel: impl FnOnce(u32)) {
    if let CardKind::Vault(v) = &card.kind {
        if let Some(op) = v.op {
            cancel(op);
        }
        if let Some(access) = &v.access {
            access.cancel.store(true, Ordering::SeqCst);
        }
    }
}

/// The window a password card shows in: the open card's, or else the window the user
/// last activated.
pub(super) fn card_window(s: &mut Shell) -> WindowId {
    match &s.passwords.card {
        Some(card) => card.window,
        None => s.focused_window().unwrap_or_default(),
    }
}

/// What a card on the surface shows.
struct Card {
    token: u32,
    // The window whose surface shows the card.
    window: WindowId,
    open: bool,
    kind: CardKind,
    anchor: CardAnchor,
}

enum CardKind {
    Vault(VaultCard),
    Save,
    Dropdown(Dropdown),
    /// The save the user asked for, on the site (host) it is for.
    Saved(String, Saved),
}

// ---------------------------------------------------------------------------
// What the UI page draws
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Start, events from the vault's thread
// ---------------------------------------------------------------------------

impl Passwords {
    /// The auto-lock time, for the settings file.
    pub(super) fn auto_lock_minutes(&self) -> u32 {
        self.auto_lock_minutes
    }
}

/// Starts the vault's thread for the profile at `root`. `memory_guard` says whether
/// other programs of the user were shut out of this process's memory
/// (`guard::deny_ptrace`: non-dumpable on Linux, a restricted process access list on
/// Windows): the vault runs only then, or on a throwaway profile with `--allow-ptrace`
/// for debugging.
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
        if !throwaway {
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
        Ok(()) => {
            schedule(AutoLockTask::new(), AUTO_LOCK_CHECK_MS);
            start_snapshots();
        }
        Err(e) => eprintln!("warning: saved passwords are unavailable: {e}"),
    }
}

wrap_task! {
    struct KeyEventsTask {}

    impl Task {
        fn execute(&self) {
            for event in keys::take_events() {
                // The vault's answers are about the card, in the window that shows it.
                let w = with_shell(card_window);
                on_key_event(w, event);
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
        let closes_tabs = with_shell(|s| {
            s.entries.values().any(|e| match e.session {
                Session::Container { id } => {
                    s.containers.get(id).is_some_and(|c| c.keyring.is_some())
                }
                _ => false,
            })
        });
        with_shell(|s| {
            let text = if closes_tabs {
                "Keyrings were locked after a while without use; the tabs of protected containers were saved encrypted and closed. Unlock a container to open them again."
            } else {
                "Keyrings were locked after a while without use."
            };
            s.passwords.message = Some(text.into());
            // Tabs that vanish from the window need a reason the user sees there.
            if closes_tabs {
                s.notices.push(Level::Info, Topic::Passwords, text);
            }
        });
        lock_keyrings(None);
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

pub(in crate::shell) fn used() {
    with_shell(|s| s.passwords.last_use = Some(Instant::now()));
}

fn on_key_event(w: WindowId, event: KeyEvent) {
    match event {
        KeyEvent::Keyrings {
            passwords,
            keyrings,
        } => {
            let opened: Vec<KeyringId> = with_shell(|s| {
                keyrings
                    .iter()
                    .filter(|k| k.unlocked && !is_unlocked(s, k.id))
                    .map(|k| k.id)
                    .collect()
            });
            #[cfg(target_os = "linux")]
            super::plugin_install::keyrings_known(passwords.is_some());
            with_shell(|s| {
                s.passwords.passwords = passwords;
                s.passwords.keyrings = keyrings;
                if !s.passwords.keyrings.iter().any(|k| k.unlocked) {
                    s.passwords.logins.clear();
                    s.passwords.origins.clear();
                }
                // The review list is sealed: it is known only while its keyring is open.
                if !s.passwords.passwords.is_some_and(|id| is_unlocked(s, id)) {
                    s.passwords.review.clear();
                    s.passwords.review_notice = None;
                }
            });
            refresh_list();
            push_state();
            if !opened.is_empty() {
                super::syncing::keyrings_unlocked(&opened);
                keyrings_unlocked(&opened);
                #[cfg(target_os = "linux")]
                super::plugin_install::keyring_unlocked(&opened);
            }
        }
        KeyEvent::ContainerState {
            op,
            container,
            state,
        } => {
            if with_shell(
                |s| matches!(s.passwords.afters.get(&op), Some(After::OpenState(c)) if *c == container),
            ) {
                state_arrived(container, state);
            }
        }
        KeyEvent::SiteData {
            op,
            container,
            data,
        } => {
            if with_shell(
                |s| matches!(s.passwords.afters.get(&op), Some(After::OpenSiteData(c)) if *c == container),
            ) {
                site_data_arrived(container, data);
            }
        }
        KeyEvent::PluginFile { op, plain, .. } => plugin_file_arrived(op, plain),
        KeyEvent::Sessions { op, opened, failed } => sessions_arrived(op, (opened, failed)),
        KeyEvent::Warning(text) => {
            eprintln!("warning: {text}");
            with_shell(|s| s.passwords.message = Some(text));
            push_state();
        }
        // Shown in the window as well: the user may not open the settings.
        KeyEvent::Alert(text) => {
            eprintln!("warning: {text}");
            with_shell(|s| {
                s.passwords.message = Some(text.clone());
                s.notices.push(
                    Level::Error,
                    Topic::Passwords,
                    capitalized(text.trim_end_matches('.')),
                );
            });
            push_state();
        }
        // A device or PIN step that no card shows any more (closed without canceling it)
        // is canceled: nobody can answer it, and it would hold back the vault's thread.
        KeyEvent::Status { op, .. } | KeyEvent::Pin { op, .. }
            if !with_shell(|s| card_follows(&s.passwords, op)) =>
        {
            eprintln!("warning: a key vault operation asked for a card that is gone; canceled");
            keys::cancel(op);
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
            card.error = request.retry.then(|| "Wrong PIN. Try again.".to_string());
        }),
        KeyEvent::RecoveryCode { op, code } => update_card(op, |card| card.code = Some(code)),
        KeyEvent::SyncCreated { keyring, upload } => super::syncing::created(keyring, upload),
        KeyEvent::SyncKeyring(keyring) => super::syncing::keyring_known(keyring),
        KeyEvent::Created {
            purpose, keyring, ..
        } => {
            if purpose == Purpose::Container {
                add_protected_container(keyring);
            }
        }
        KeyEvent::Done { op, result } => {
            let after = with_shell(|s| s.passwords.afters.remove(&op));
            done(w, op, after, result);
        }
        KeyEvent::Usernames { op, logins } => {
            // The dropdown hangs from its field, in the window of the field's tab.
            let field_window = with_shell(|s| {
                let field = s.passwords.field.as_ref()?;
                s.window_of_tab(field.tab)
            });
            if let Some(w) = field_window
                && with_shell(|s| s.passwords.afters.contains_key(&op))
            {
                show_dropdown_rows(w, logins);
            }
        }
        KeyEvent::Reused { op, sites } => reuse_answered(op, Matched::Sites(&sites)),
        // The tags' thread sends no `Done`: the operation ends here.
        KeyEvent::MaybeReused { op, foreign } => reuse_answered(
            op,
            if foreign {
                Matched::Maybe
            } else {
                Matched::Sites(&[])
            },
        ),
        KeyEvent::Check { op, outcome } => {
            if with_shell(|s| matches!(s.passwords.afters.get(&op), Some(After::Offer))) {
                offer_checked(op, outcome);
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
                // The window that asked closed meanwhile: the password is dropped
                // (zeroed), never sent to another window.
                Some(After::Reveal(_, asked) | After::Copy(asked))
                    if !with_shell(|s| s.windows.contains_key(&asked)) =>
                {
                    drop(password);
                    with_shell(|s| {
                        s.passwords.message =
                            Some("The password was not shown or copied: its window closed.".into());
                    });
                    push_state();
                }
                Some(After::Reveal(id, asked)) => send_to_ui(
                    asked,
                    &UiRevealed {
                        kind: "password_revealed",
                        id: &id.to_string(),
                        password: password.as_str(),
                        hide_after_ms: REVEAL_MS,
                    },
                ),
                Some(After::Copy(asked)) => copy_password(asked, password),
                _ => {}
            }
        }
        #[cfg(target_os = "linux")]
        KeyEvent::Imported { op, counts } => logins_imported(op, counts),
        KeyEvent::Queued { op } => with_shell(|s| {
            if let Some(After::SavedLocked(token)) = s.passwords.afters.get(&op) {
                let token = *token;
                s.passwords.afters.insert(op, After::Queued(token));
            }
        }),
        KeyEvent::Review {
            keyring,
            entries,
            fresh,
        } => {
            with_shell(|s| {
                if s.passwords.passwords != Some(keyring) {
                    return;
                }
                if let Some(notice) = locked_saves_notice(&entries, &fresh) {
                    s.passwords.review_notice = Some(notice);
                }
                s.passwords.review = entries;
            });
            refresh_list();
            push_state();
        }
        KeyEvent::Hints { op, hints } => {
            let after = with_shell(|s| s.passwords.afters.remove(&op));
            if let Some(After::Hints(field)) = after
                && let Some(w) = with_shell(|s| s.window_of_tab(field.tab))
            {
                show_hint_rows(w, field, hints);
            }
        }
        KeyEvent::List { store, entries, .. } => {
            with_shell(|s| {
                // An answer that arrives after the settings stopped showing logins is
                // not kept.
                if !s.passwords.logins_open {
                    return;
                }
                let list = &mut s.passwords.logins;
                list.retain(|(st, _)| *st != store);
                list.extend(entries.into_iter().map(|e| (store, e)));
            });
            push_state();
        }
        KeyEvent::Origins { store, origins } => {
            with_shell(|s| {
                let list = &mut s.passwords.origins;
                list.retain(|(st, _)| *st != store);
                list.extend(origins.into_iter().map(|o| (store, o)));
            });
        }
    }
}

/// The answer of check `op` arrived (the sites holding its password, or a tag's match
/// while locked): warns, and offers a submitted login for saving unless that warned.
fn reuse_answered(op: u32, matched: Matched) {
    // Taken: `Done` then finds no operation, which ends quietly when it succeeded.
    let after = with_shell(|s| s.passwords.afters.remove(&op));
    match after {
        Some(After::Reused { tab, url } | After::MaybeReused { tab, url }) => {
            reuse_found(tab, &url, false, matched);
        }
        Some(After::ReusedSubmit(check)) => {
            let SubmitCheck {
                tab,
                url,
                store,
                session,
                submitted,
            } = *check;
            if !reuse_found(tab, &url, true, matched) {
                offer(tab, store, session, submitted);
            }
        }
        _ => {}
    }
}

fn done(w: WindowId, op: u32, after: Option<After>, result: Result<(), Failure>) {
    match after {
        Some(After::Card) => card_done(op, result),
        Some(After::OpenState(container)) => {
            if let Err(e) = result {
                state_failed(container, &e.to_string());
            }
        }
        Some(After::SealState(container)) => {
            if let Err(e) = result {
                seal_failed(container, &e.to_string());
            }
        }
        Some(After::OpenSiteData(container)) => {
            if let Err(e) = result {
                site_data_failed(container, &e.to_string());
            }
        }
        Some(After::SealSiteData(container)) => {
            if let Err(e) = result {
                site_seal_failed(container, &e.to_string());
            }
        }
        // The check could not run (the keyring was locked meanwhile): no warning, and
        // the login is offered as without the check.
        Some(After::Reused { .. } | After::MaybeReused { .. }) => {
            if let Some(e) = result.as_ref().err().filter(|e| **e != Failure::Locked) {
                eprintln!("warning: the password-reuse check failed: {e}");
            }
        }
        Some(After::ReusedSubmit(check)) => {
            if let Some(e) = result.as_ref().err().filter(|e| **e != Failure::Locked) {
                eprintln!("warning: the password-reuse check failed: {e}");
            }
            let SubmitCheck {
                tab,
                store,
                session,
                submitted,
                ..
            } = *check;
            offer(tab, store, session, submitted);
        }
        Some(After::PluginFile { then, plain }) => then(result.map(|()| plain)),
        // Without an answer first (`logins_imported`), the import failed.
        #[cfg(target_os = "linux")]
        Some(After::Import(then)) => then(Err(result.err().unwrap_or_else(|| {
            Failure::Other("the key vault ended the import without saying what it did".into())
        }))),
        Some(After::Sessions { then, opened }) => sessions_done(then, opened, result),
        Some(After::Then(then)) => then(result),
        Some(After::Quiet) | Some(After::List) | None => {
            if let Err(e) = result {
                if e == Failure::Locked {
                    with_shell(|s| {
                        s.passwords.logins.clear();
                        s.passwords.origins.clear();
                    });
                } else {
                    with_shell(|s| s.passwords.message = Some(e.to_string()));
                }
                push_state();
            } else if matches!(after, Some(After::Quiet)) {
                refresh_list();
            }
        }
        Some(After::Saved(token) | After::SavedLocked(token) | After::Queued(token))
            if result.is_err() =>
        {
            if let Err(e) = result {
                eprintln!("warning: saved passwords: {e}");
                show_saved(
                    w,
                    token,
                    Saved::Failed(capitalized(&format!("the password was not saved: {e}"))),
                );
            }
        }
        Some(After::Queued(token)) => show_saved(w, token, Saved::Queued),
        Some(After::Hints(_)) => {}
        Some(After::Saved(token) | After::SavedLocked(token)) => match result {
            Ok(()) => show_saved(w, token, Saved::Done),
            Err(e) => {
                eprintln!("warning: saved passwords: {e}");
                show_saved(
                    w,
                    token,
                    Saved::Failed(capitalized(&format!("the password was not saved: {e}"))),
                );
            }
        },
        // The user chose a row of the dropdown, which is gone: the window says it failed.
        Some(After::Fill(_)) => {
            if let Err(e) = result {
                eprintln!("warning: saved passwords: {e}");
                dropdown_failed(format!("the login could not be filled: {e}"));
            }
        }
        Some(After::Dropdown)
        | Some(After::Offer)
        | Some(After::Reveal(..))
        | Some(After::Copy(_)) => {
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

/// Whether keyring `id` is unlocked, as the vault's thread last said.
pub(in crate::shell) fn keyring_unlocked(s: &Shell, id: KeyringId) -> bool {
    is_unlocked(s, id)
}

/// Hands a sync job to the vault's thread.
pub(in crate::shell) fn submit_sync(job: keys::SyncJob) -> Result<(), String> {
    keys::submit(Job::Sync(job))
}

/// Opens the storage copy of a sync group's keyring with its recovery code on the
/// vault's thread; `then` gets the result.
pub(in crate::shell) fn join_sync(
    copy: Vec<u8>,
    code: SecretText,
    then: Box<dyn FnOnce(Result<(), Failure>)>,
) -> Result<(), String> {
    let op = next_op(After::Then(then));
    keys::submit(Job::Sync(keys::SyncJob::Join {
        op,
        copy,
        code: code.into_secret(),
    }))
}

/// Opens the vault card that creates the sync keyring (after `SyncJob::Begin`); `then`
/// runs once the card is done, after its recovery code was written down.
pub(in crate::shell) fn create_sync_keyring(
    w: WindowId,
    then: Box<dyn FnOnce()>,
) -> Result<(), String> {
    open_vault(
        w,
        Goal::Create {
            purpose: Purpose::Sync,
            then: Then::Run(then),
        },
    )
}

/// Asks for the sync keyring `id` to be unlocked, then runs `then`.
pub(in crate::shell) fn unlock_sync(
    w: WindowId,
    id: KeyringId,
    then: Box<dyn FnOnce()>,
) -> Result<(), String> {
    if !with_shell(|s| view_of(s, id).is_some()) {
        return Err("the sync keyring is not in the profile".into());
    }
    open_vault(
        w,
        Goal::Unlock {
            keyring: id,
            then: Then::Run(then),
        },
    )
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
    if s.sync.keyring == Some(id) {
        return "Sync".into();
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

// ---------------------------------------------------------------------------
// The state for the settings
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Vault cards
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Access to the TPM device
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// The surface
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Messages of the login script
// ---------------------------------------------------------------------------

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

// ---------------------------------------------------------------------------
// Saving
// ---------------------------------------------------------------------------

/// The store whose passwords a tab's typed text is compared with: the tab's own store,
/// and for a private tab (which saves nothing) the main one. `None` when that keyring
/// does not exist or is locked: nothing is compared then.
fn reuse_store(s: &Shell, session: Session) -> Option<StoreRef> {
    let store = match store_of(s, session) {
        Ok(store) => store,
        Err(_) => s.passwords.passwords.map(|keyring| StoreRef {
            keyring,
            scope: Scope::Main,
        }),
    }?;
    is_unlocked(s, store.keyring).then_some(store)
}

/// The store whose saved-password tags a tab's password is compared with while it is
/// locked (`logins::tags`): as `reuse_store`, but only a store of the Passwords keyring
/// (protected containers' keyrings have no tags), and only while it is locked.
fn tag_store(s: &Shell, session: Session) -> Option<StoreRef> {
    let store = match store_of(s, session) {
        Ok(store) => store,
        Err(_) => s.passwords.passwords.map(|keyring| StoreRef {
            keyring,
            scope: Scope::Main,
        }),
    }?;
    (s.passwords.passwords == Some(store.keyring) && !is_unlocked(s, store.keyring))
        .then_some(store)
}

/// A password field of `tab` (on `url`) was left with `typed` in it while the saved
/// passwords are locked: its tag is compared with the saved passwords' tags. A tab has
/// one comparison waiting at most; more are dropped, so a page cannot make the browser
/// derive tags in a loop.
pub(in crate::shell) fn check_reuse_locked(tab: TabId, session: Session, url: &str, typed: Secret) {
    let store = with_shell(|s| {
        let waiting = s
            .passwords
            .afters
            .values()
            .any(|a| matches!(a, After::MaybeReused { tab: t, .. } if *t == tab));
        if waiting || !s.scam.password_reuse {
            return None;
        }
        tag_store(s, session)
    });
    let (Some(store), Some(site)) = (store, crate::security::sites::site_of(url)) else {
        return;
    };
    let op = next_op(After::MaybeReused {
        tab,
        url: url.to_string(),
    });
    if let Err(e) = keys::check_tags(op, store.keyring, store.scope, site, typed) {
        eprintln!("warning: {e}");
        with_shell(|s| s.passwords.afters.remove(&op));
    }
}

/// Tells the vault's thread whether saved-password tags are kept (the password-reuse
/// check is on).
pub(in crate::shell) fn reuse_tags_changed() {
    if with_shell(|s| s.passwords.running) {
        let on = with_shell(|s| s.scam.password_reuse);
        submit(Job::ReuseTags { on });
    }
}

/// Asks the keys worker which sites saved the password `typed` ends with, typed on `url`
/// in `tab` (see `warnings::typed_key`). Nothing happens while the keyring is locked.
pub(in crate::shell) fn check_reuse(
    tab: TabId,
    session: Session,
    url: &str,
    typed: Secret,
    whole: bool,
) {
    let Some(store) = with_shell(|s| reuse_store(s, session)) else {
        return;
    };
    let op = next_op(After::Reused {
        tab,
        url: url.to_string(),
    });
    submit(Job::Logins {
        op,
        store,
        job: LoginJob::Reused { typed, whole },
    });
}

/// A login was submitted: compared with the saved passwords first when the check is on
/// (while the keyring is locked, with their tags), then offered for saving unless that
/// warned.
pub(super) fn submitted_login(
    tab: TabId,
    url: String,
    store: Option<StoreRef>,
    session: Session,
    submitted: capture::Submitted,
) {
    let (check, locked) = with_shell(|s| {
        if !s.scam.password_reuse {
            return (None, None);
        }
        (reuse_store(s, session), tag_store(s, session))
    });
    let Some(check_store) = check else {
        let site = crate::security::sites::site_of(&url);
        if let (Some(tags), Some(site)) = (
            locked.filter(|_| crate::passwords::logins::tags::taggable(&submitted.password)),
            site,
        ) {
            let typed = Secret::new(submitted.password.as_str().to_string());
            let op = next_op(After::ReusedSubmit(Box::new(SubmitCheck {
                tab,
                url,
                store,
                session,
                submitted,
            })));
            if let Err(e) = keys::check_tags(op, tags.keyring, tags.scope, site, typed) {
                eprintln!("warning: {e}");
                if let Some(After::ReusedSubmit(check)) =
                    with_shell(|s| s.passwords.afters.remove(&op))
                {
                    let SubmitCheck {
                        tab,
                        store,
                        session,
                        submitted,
                        ..
                    } = *check;
                    offer(tab, store, session, submitted);
                }
            }
            return;
        }
        return offer(tab, store, session, submitted);
    };
    let typed = Secret::new(submitted.password.as_str().to_string());
    let op = next_op(After::ReusedSubmit(Box::new(SubmitCheck {
        tab,
        url,
        store,
        session,
        submitted,
    })));
    submit(Job::Logins {
        op,
        store: check_store,
        job: LoginJob::Reused { typed, whole: true },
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A vault card in window `w` whose PIN step waits for operation `op`, with a TPM
    /// grant whose stop flag is `stop`.
    fn pin_card(w: WindowId, op: u32, stop: &Arc<AtomicBool>) -> Card {
        Card {
            token: 7,
            window: w,
            open: true,
            kind: CardKind::Vault(VaultCard {
                goal: Goal::Unlock {
                    keyring: KeyringId::from_hex(&"ab".repeat(16)).unwrap(),
                    then: Then::Nothing,
                },
                passwords: true,
                site: None,
                keyring_name: "Passwords".into(),
                methods: vec![Method::Tpm],
                method: Some(Method::Tpm),
                op: Some(op),
                step: Step::Pin(PinRequest {
                    kind: PinKind::Tpm,
                    retries_left: None,
                    retry: false,
                }),
                error: None,
                code: None,
                no_pin: false,
                access: Some(AccessCard {
                    report: AccessReport::Proceed,
                    phase: AccessPhase::Report,
                    cancel: Arc::clone(stop),
                }),
                wait_until: None,
            }),
            anchor: CardAnchor::Sheet,
        }
    }

    #[test]
    fn a_closed_window_stops_what_its_vault_card_waited_for() {
        let mut s = Shell::default();
        let first = s.add_window_state(WindowState::default());
        let second = s.add_window_state(WindowState::default());
        let stop = Arc::new(AtomicBool::new(false));
        s.passwords.card = Some(pin_card(first, 41, &stop));
        let mut canceled = Vec::new();
        drop_card_of(&mut s.passwords, second, |op| canceled.push(op));
        assert!(s.passwords.card.is_some(), "another window's card stays");
        assert!(!stop.load(Ordering::SeqCst));
        assert!(canceled.is_empty());
        assert!(card_follows(&s.passwords, 41));
        drop_card_of(&mut s.passwords, first, |op| canceled.push(op));
        assert!(s.passwords.card.is_none());
        // The grant stops, and so does the PIN request: the vault's thread runs one job
        // at a time, so a request left waiting would hold back every lock after it.
        assert!(stop.load(Ordering::SeqCst), "the grant was not stopped");
        assert_eq!(canceled, vec![41], "the PIN request was not canceled");
        // A PIN request of that operation that arrives later finds no card to show it.
        assert!(!card_follows(&s.passwords, 41));
    }

    #[test]
    fn a_card_takes_actions_only_from_its_own_window() {
        let (token, first, second) = with_shell(|s| {
            *s = Shell::default();
            let first = s.add_window_state(WindowState::default());
            let second = s.add_window_state(WindowState::default());
            let token = 9;
            s.passwords.card = Some(Card {
                token,
                window: first,
                open: true,
                kind: CardKind::Save,
                anchor: CardAnchor::Sheet,
            });
            (token, first, second)
        });
        // Tokens are shared by every window: another window's page that sends this
        // one acts on nothing.
        assert!(card_action(second, token, CardAction::NotNow).is_err());
        assert!(
            with_shell(|s| s.passwords.card.is_some()),
            "the card was closed from another window"
        );
        assert!(card_action(first, token, CardAction::NotNow).is_ok());
        assert!(with_shell(|s| s.passwords.card.is_none()));
    }
}
