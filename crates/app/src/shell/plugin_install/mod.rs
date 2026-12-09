//! Installed plugins on the UI thread (Linux; `docs/plugins/packages.md`, sections 5
//! to 9, `permissions.md`): loading them at start-up, installing a package file the user
//! chose through the install card and the hold-to-confirm sheets, the plugin's page
//! (grants, event switches, turning it off, rolling back, uninstalling) and the
//! plugin-set seal (`sealing`), and marketplaces: the user's list, browsing one and
//! installing from it through the same card (`market`, ADR 0039).
//!
//! Every decision is the browser's: the card and the sheets are built from the
//! verified manifest (`plugins::consent`), arming and holding are timed with the times
//! at which the browser received the page's reports, and a command about a card or
//! sheet that is not the one on screen (`token`) is refused. Files are read and written
//! on one worker thread (`crate::installed`), in the order the changes were made; the
//! in-memory state is the truth for the running session and is written whole each time.

use super::*;
use crate::installed::{self, Candidate, Current, State as EntryState, Store};
use crate::shell::passwords::{
    open_plugin_file, passwords_keyring, seal_plugin_file, unlock_passwords_then,
};
use crate::ui::commands::{HoldStep, PluginAction};
use ipc::messages::UnloadReason;
use package::key::PublicKey;
use package::manifest::{Capability as Listed, Manifest, Sites};
use plugins::blocking::Blocking;
use plugins::capabilities::Grade;
use plugins::consent::audit::Audit;
use plugins::consent::card::{self, HoldItem};
use plugins::consent::hold::{self, Hold, Outcome};
use plugins::events::KindRules;
use plugins::install::records::{Record, Source};
use plugins::install::start::{self, Keyring, Start};
use plugins::install::update::{self, Kind};
use plugins::settings::Schema;
use plugins::supervisor::PluginSpec;
use plugins::widgets::WidgetFile;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

mod market;
mod sealing;
mod ui;

use sealing::{after_save, seal_grants};
pub(super) use sealing::{keyring_unlocked, keyrings_known};
pub(super) use ui::categories_not_loaded;
pub(super) use ui::push;
pub(super) use ui::waiting_names;

/// Install is armed this long after the card is shown (packages.md, section 5).
const ARMING: Duration = Duration::from_millis(500);

/// An installed plugin, as the running browser knows it.
struct Plugin {
    record: Record,
    key: PublicKey,
    /// `None` when its package did not verify.
    manifest: Option<Manifest>,
    state: EntryState,
    spec: Option<PluginSpec>,
    /// Its settings schema, when it declares settings.
    settings: Option<Schema>,
    /// Its widget files, checked.
    widgets: Vec<WidgetFile>,
    themes: Vec<theme::Theme>,
    /// Its filter lists and request rule files, checked.
    blocking: Blocking,
    /// The PNG files its address-bar rows may name as icons, and why others were left
    /// out, handed to `plugin_omnibox` each time it runs.
    row_icons: (Vec<(String, Vec<u8>)>, Vec<String>),
    /// Sensitive grants, known once the Passwords keyring was unlocked.
    sensitive: BTreeSet<Capability>,
    /// Sensitive grants revoked while the keyring was locked and not sealed since, kept
    /// in its tombstone (`installed::REVOKED`).
    revoked: BTreeSet<Capability>,
}

/// What a card or sheet on screen is about.
enum Purpose {
    Install {
        candidate: Box<Candidate>,
        /// The installed version it replaces.
        replaces: Option<String>,
        kind: Kind,
        /// The marketplace it comes from; `None` for a package file.
        origin: Option<market::Origin>,
    },
    /// Granting a capability asked on a hold-to-confirm sheet from the plugin's page.
    Grant {
        plugin: String,
        capability: Capability,
    },
}

/// The install card or the hold-to-confirm sheets on screen.
struct Pending {
    token: u32,
    purpose: Purpose,
    /// The plugin's name, automation sites and the hosts it may send to, for the sheets.
    name: String,
    sites: Option<Sites>,
    hosts: Vec<String>,
    shown: Instant,
    holds: Vec<HoldItem>,
    /// The sheet on screen: its index in `holds`, and its state once the page reported
    /// it shown.
    hold: Option<(usize, Option<Hold>)>,
}

#[derive(Default)]
struct Plugins {
    list: BTreeMap<String, Plugin>,
    pending: Option<Pending>,
    next_token: u32,
    audit: Audit,
    notices: Vec<String>,
    /// Why the browser refused the category's last command, shown where the user acted.
    /// Commands are answered before they run, so a refusal reaches the page this way.
    refusal: Option<String>,
    /// Whether the profile had a Passwords keyring when the browser started.
    keyring_at_start: Option<bool>,
    /// The records file and records as read at start-up: what the seal is compared with
    /// at the first unlock.
    loaded_file: Vec<u8>,
    loaded_records: Vec<Record>,
    /// The copy of the records as last sealed, read at start-up.
    loaded_sealed: Option<Vec<u8>>,
    /// The seal was compared this session.
    seal_checked: bool,
    /// Plugins whose sensitive grants changed while the keyring was locked: sealed
    /// again at the next unlock rather than read back.
    grants_dirty: BTreeSet<String>,
    /// Plugins that are on but held back by what they hold (`start::start`): waiting
    /// for the seal's check, or for a Passwords keyring.
    held: BTreeMap<String, Start>,
    /// The user hid the notice about plugins waiting for the seal's check.
    waiting_dismissed: bool,
    market: market::Market,
}

thread_local! {
    static PLUGINS: RefCell<Plugins> = RefCell::new(Plugins::default());
}

fn with_plugins<T>(f: impl FnOnce(&mut Plugins) -> T) -> T {
    PLUGINS.with(|p| f(&mut p.borrow_mut()))
}

fn store() -> Store {
    Store::of_profile(&with_shell(|s| s.data_dir.clone()))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn notice(text: String) {
    eprintln!("warning: {text}");
    with_plugins(|p| {
        p.notices.push(text);
        // The latest few: the page shows them, and the log has them all.
        if p.notices.len() > 8 {
            p.notices.remove(0);
        }
    });
}

// ---------------------------------------------------------------------------
// Threads
// ---------------------------------------------------------------------------

type Job = Box<dyn FnOnce() + Send>;

static WORKER: Mutex<Option<mpsc::Sender<Job>>> = Mutex::new(None);

/// Runs `job` on the plugin store's thread, after every job handed over before it.
fn on_worker(job: Job) {
    let Ok(mut worker) = WORKER.lock() else {
        return eprintln!("error: the plugin store's thread is poisoned");
    };
    if let Some(sender) = worker.as_ref() {
        match sender.send(job) {
            Ok(()) => return,
            Err(mpsc::SendError(job)) => {
                *worker = None;
                return start_worker(&mut worker, job);
            }
        }
    }
    start_worker(&mut worker, job);
}

/// Holds the plugin store's thread for a backup: once every job handed to it before is
/// done it answers on `held`, then runs nothing until `release` answers or is dropped
/// (at most `keys::HOLD_LIMIT`), so a backup never takes install records from the
/// middle of an install.
pub(in crate::shell) fn hold_worker(held: mpsc::Sender<()>, release: mpsc::Receiver<()>) {
    on_worker(Box::new(move || {
        if held.send(()).is_ok() {
            let _ = release.recv_timeout(crate::passwords::keys::HOLD_LIMIT);
        }
    }));
}

fn start_worker(worker: &mut Option<mpsc::Sender<Job>>, first: Job) {
    let (sender, receiver) = mpsc::channel::<Job>();
    let started = std::thread::Builder::new()
        .name("plugin-store".to_string())
        .spawn(move || {
            for job in receiver {
                job();
            }
        });
    match started {
        Ok(_) => {
            if sender.send(first).is_ok() {
                *worker = Some(sender);
            }
        }
        Err(e) => eprintln!("error: cannot start the plugin store's thread: {e}"),
    }
}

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

/// Runs `job` on the UI thread.
fn to_ui(job: Job) {
    let mut task = OnUi::new(Arc::new(Mutex::new(Some(job))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot hand the plugin store's result to the UI thread");
    }
}

// ---------------------------------------------------------------------------
// Start-up
// ---------------------------------------------------------------------------

/// Reads and verifies the installed plugins on the store's thread and loads them.
pub(super) fn start() {
    let store = store();
    on_worker(Box::new(move || {
        let loaded = installed::load(&store);
        let marketplaces = store.read_marketplaces();
        to_ui(Box::new(move || {
            market::loaded(marketplaces);
            loaded_now(loaded);
        }));
    }));
}

fn loaded_now(loaded: installed::Loaded) {
    for problem in loaded.problems {
        notice(problem);
    }
    let mut on = Vec::new();
    with_plugins(|p| {
        p.loaded_file = loaded.file;
        p.loaded_sealed = loaded.sealed_file;
        p.loaded_records = loaded
            .entries
            .iter()
            .map(|e| e.installed.record.clone())
            .collect();
    });
    for entry in loaded.entries {
        if let EntryState::Disabled(why) = &entry.state {
            notice(why.clone());
        }
        let id = entry.installed.record.id.clone();
        if entry.state == EntryState::On {
            on.push(id.clone());
        }
        let plugin = Plugin {
            record: entry.installed.record,
            key: entry.installed.key,
            manifest: entry.manifest,
            state: entry.state,
            spec: entry.spec,
            settings: entry.settings,
            widgets: entry.widgets,
            themes: entry.themes,
            blocking: entry.blocking,
            row_icons: entry.row_icons,
            sensitive: BTreeSet::new(),
            revoked: entry.revoked,
        };
        with_plugins(|p| p.list.insert(id, plugin));
    }
    for id in on {
        activate(&id);
    }
    // The Passwords keyring may be open already (it never is this early today).
    if let Some((keyring, true)) = passwords_keyring() {
        keyring_unlocked(&[keyring]);
    }
    push();
}

/// The non-sensitive grants of `record` as the hosts take them.
fn grants_of(record: &Record) -> (BTreeSet<Capability>, BTreeSet<String>) {
    let mut capabilities = BTreeSet::new();
    let mut hosts = BTreeSet::new();
    for grant in &record.grants {
        match grant.strip_prefix("net:") {
            Some(host) => {
                hosts.insert(host.to_string());
            }
            None => {
                if let Some(c) =
                    Capability::from_name(grant).filter(|c| c.grade() != Grade::Sensitive)
                {
                    capabilities.insert(c);
                }
            }
        }
    }
    (capabilities, hosts)
}

/// Whether the profile has a Passwords keyring: the vault's list, or the first one
/// of the session while the shell does not have it yet.
fn keyring() -> Keyring {
    if passwords_keyring().is_some() {
        return Keyring::Present;
    }
    match with_plugins(|p| p.keyring_at_start) {
        Some(true) => Keyring::Present,
        Some(false) => Keyring::Missing,
        None => Keyring::Unknown,
    }
}

/// Whether `manifest` lists a sensitive capability, whose grant is sealed.
fn lists_sensitive(manifest: &Manifest) -> bool {
    manifest.required.iter().chain(&manifest.optional).any(|c| {
        matches!(c, Listed::Named(n) if Capability::from_name(n).is_some_and(|c| c.grade() == Grade::Sensitive))
    })
}

/// Whether plugin `id` may start now (`start::start`); one that may not is kept in
/// `held` until the seal's check or the keyring list changes that.
fn may_start(id: &str) -> bool {
    let keyring = keyring();
    let decision = with_plugins(|p| {
        let plugin = p.list.get(id)?;
        let granted = start::recorded(&plugin.record)
            .into_iter()
            .chain(plugin.sensitive.iter().copied());
        let lists = plugin.manifest.as_ref().is_some_and(lists_sensitive);
        let decision = start::start(granted, lists, keyring, p.seal_checked);
        match decision {
            Start::Now => p.held.remove(id),
            held => p.held.insert(id.to_string(), held),
        };
        Some(decision)
    });
    match decision {
        Some(Start::Now) | None => decision.is_some(),
        Some(_) => {
            push_state();
            false
        }
    }
}

/// Starts the plugins held back that may start now; the others stay held, with the
/// reason as it is now.
fn start_held() {
    let held: Vec<String> = with_plugins(|p| p.held.keys().cloned().collect());
    for id in held {
        activate(&id);
    }
    push_state();
}

/// Runs plugin `id`: its logic in the hosts with its grants, its themes in the gallery.
/// Not while what it holds keeps it waiting for the plugin-set seal's check or for a
/// Passwords keyring (`may_start`).
fn activate(id: &str) {
    if !may_start(id) {
        return;
    }
    let Some((spec, settings, widgets, manifest, record, sensitive, themes, blocking, row_icons)) =
        with_plugins(|p| {
            let plugin = p.list.get(id)?;
            Some((
                plugin.spec.clone(),
                plugin.settings.clone(),
                plugin.widgets.clone(),
                plugin.manifest.clone()?,
                plugin.record.clone(),
                plugin.sensitive.clone(),
                plugin.themes.clone(),
                plugin.blocking.clone(),
                plugin.row_icons.clone(),
            ))
        })
    else {
        return;
    };
    if let Some(spec) = spec {
        let (icons, left) = row_icons;
        plugin_omnibox::icons_loaded(id, icons, left, manifest.icon.as_str());
        let (mut capabilities, hosts) = grants_of(&record);
        capabilities.extend(sensitive);
        let switches = record
            .event_switches
            .iter()
            .filter_map(|(kind, on)| {
                EventKind::ALL
                    .iter()
                    .find(|k| k.name() == kind)
                    .map(|k| (*k, *on))
            })
            .collect();
        if let Err(e) = plugin_hosts::add_installed(
            spec,
            &manifest,
            settings,
            widgets,
            blocking,
            capabilities,
            hosts,
            switches,
            record.containers.clone(),
        ) {
            notice(format!("{} cannot run: {e}", manifest.name));
        }
    } else if !widgets.is_empty() {
        // Declarative widgets only: drawn from their files, no logic to start.
        plugin_widgets::plugin_loaded(id, &manifest.name, widgets, false);
        push_state();
    }
    if !themes.is_empty() {
        with_shell(|s| {
            for theme in themes {
                if !s.themes.iter().any(|t| t.id == theme.id) {
                    s.themes.push(theme);
                }
            }
        });
        refresh_look();
    }
}

/// Stops plugin `id`: its logic and its themes.
fn deactivate(id: &str, reason: UnloadReason) {
    with_plugins(|p| p.held.remove(id));
    plugin_hosts::stop(id, reason);
    plugin_widgets::plugin_unloaded(id, reason != UnloadReason::Uninstalled);
    push_state();
    let themes: Vec<String> = with_plugins(|p| {
        p.list
            .get(id)
            .map(|plugin| plugin.themes.iter().map(|t| t.id.clone()).collect())
            .unwrap_or_default()
    });
    if !themes.is_empty() {
        with_shell(|s| s.themes.retain(|t| !themes.contains(&t.id)));
        refresh_look();
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Runs a command of the Plugins category.
pub(super) fn run(w: WindowId, action: PluginAction) -> Result<(), String> {
    if matches!(action, PluginAction::Refresh) {
        // Sends the state again. Not the user's command, so the last refusal stays shown
        // (a plugin's category asks for this whenever it is drawn again).
        push();
        return Ok(());
    }
    let result = match action {
        PluginAction::Open { path } => open(w, path),
        PluginAction::Answer { token, install } => answer(token, install),
        PluginAction::Hold { token, step } => hold_step(token, step),
        PluginAction::Grant {
            plugin,
            capability,
            granted,
        } => grant(&plugin, &capability, granted),
        PluginAction::Switch { plugin, kind, on } => switch(&plugin, &kind, on),
        PluginAction::Enable { plugin, on } => enable(&plugin, on),
        PluginAction::AutoUpdate { plugin, on } => auto_update(&plugin, on),
        PluginAction::RollBack { plugin } => roll_back(&plugin),
        PluginAction::Uninstall { plugin } => uninstall(&plugin),
        PluginAction::AddMarketplace { url, fingerprint } => market::add(&url, &fingerprint),
        PluginAction::RemoveMarketplace { url } => market::remove(&url),
        PluginAction::OpenMarketplace { url, refresh } => market::open(&url, refresh),
        PluginAction::CloseMarketplace => market::close(),
        PluginAction::InstallListed { url, plugin } => market::install(&url, &plugin),
        PluginAction::UnlockWaiting => unlock_passwords_then(w, Box::new(|| {})),
        PluginAction::DismissWaiting => {
            with_plugins(|p| p.waiting_dismissed = true);
            push_state();
            Ok(())
        }
        PluginAction::Refresh => Ok(()),
    };
    with_plugins(|p| p.refusal = result.as_ref().err().cloned());
    push();
    result
}

/// Opens a package file: `path` on throwaway profiles (automated tests), otherwise the
/// system's file chooser.
fn open(w: WindowId, path: Option<String>) -> Result<(), String> {
    match path {
        Some(path) => {
            if !with_shell(|s| s.throwaway) {
                return Err(
                    "a package path is taken only on throwaway profiles; choose the file instead"
                        .to_string(),
                );
            }
            open_path(PathBuf::from(path));
            Ok(())
        }
        None => open_chooser(w),
    }
}

fn open_chooser(w: WindowId) -> Result<(), String> {
    let host = with_shell(|s| s.win(w).ui_browser.clone())
        .and_then(|b| b.host())
        .ok_or("the browser's interface has no host to show a file chooser")?;
    let mut filters = CefStringList::new();
    filters.append(&format!(".{}", package::names::PACKAGE_EXTENSION));
    let mut callback = PackageChosen::new();
    host.run_file_dialog(
        FileDialogMode::OPEN,
        Some(&CefString::from("Install a plugin")),
        None,
        Some(&mut filters),
        Some(&mut callback),
    );
    Ok(())
}

wrap_run_file_dialog_callback! {
    struct PackageChosen {}

    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            let chosen = file_paths.and_then(|list| {
                let raw: *mut sys::_cef_string_list_t = list.into();
                CefStringList::from(raw).into_iter().next()
            });
            if let Some(path) = chosen {
                open_path(PathBuf::from(path));
            }
        }
    }
}

/// What a candidate is compared with: the installed plugins' keys with their names
/// ("also signs"), and the installed plugins a candidate could replace.
type Known = (Vec<(PublicKey, String)>, BTreeMap<String, Current>);

fn known() -> Known {
    with_plugins(|p| {
        let signers: Vec<(PublicKey, String)> = p
            .list
            .values()
            .map(|i| {
                let name = i.manifest.as_ref().map_or(&i.record.id, |m| &m.name);
                (i.key, name.clone())
            })
            .collect();
        let currents: BTreeMap<String, Current> = p
            .list
            .iter()
            .filter_map(|(id, i)| Some((id.clone(), current_of(i)?)))
            .collect();
        (signers, currents)
    })
}

/// The installed plugins `key` signs, by name, in `known`.
fn also_signs(known: &Known, key: &PublicKey) -> Vec<String> {
    known
        .0
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, n)| n.clone())
        .collect()
}

/// Reads and verifies the package at `path` on the store's thread, then shows its card.
fn open_path(path: PathBuf) {
    let known = known();
    on_worker(Box::new(move || {
        let found = installed::candidate(&path, &|key| also_signs(&known, key), &|id| {
            known.1.get(id).cloned()
        });
        to_ui(Box::new(move || {
            match found {
                Ok(candidate) => show_card(candidate, Kind::Update, None),
                Err(e) => notice(format!("The package cannot be installed: {e}")),
            }
            push();
        }));
    }));
}

fn current_of(plugin: &Plugin) -> Option<Current> {
    let mut grants = plugin.record.grants.clone();
    grants.extend(plugin.sensitive.iter().map(|c| c.name().to_string()));
    Some(Current {
        manifest: plugin.manifest.clone()?,
        pinned: plugin.key,
        grants,
    })
}

/// Shows the install card of `candidate`, from the marketplace `origin` names if any.
fn show_card(candidate: Candidate, kind: Kind, origin: Option<market::Origin>) {
    let replaces = with_plugins(|p| {
        p.list
            .get(&candidate.manifest.id)
            .map(|i| i.record.version.clone())
    });
    // An update asks again only for what it adds.
    let holds = match &candidate.update {
        None => candidate.card.holds.clone(),
        Some(update) => candidate
            .card
            .holds
            .iter()
            .filter(|item| match item {
                HoldItem::Capability { capability } => {
                    update.diff.capabilities.contains(capability)
                        || update.diff.now_required.contains(capability)
                }
                HoldItem::Piece { piece } => update.diff.pieces.contains(piece),
            })
            .cloned()
            .collect(),
    };
    with_plugins(|p| {
        p.next_token = p.next_token.wrapping_add(1).max(1);
        p.pending = Some(Pending {
            token: p.next_token,
            name: candidate.manifest.name.clone(),
            sites: candidate.manifest.automation_sites.clone(),
            hosts: card::sending_hosts(&candidate.manifest),
            purpose: Purpose::Install {
                candidate: Box::new(candidate),
                replaces,
                kind,
                origin,
            },
            shown: Instant::now(),
            holds,
            hold: None,
        });
    });
}

fn answer(token: u32, install: bool) -> Result<(), String> {
    let now = Instant::now();
    let pending = with_plugins(|p| {
        let pending = p
            .pending
            .as_ref()
            .filter(|q| q.token == token && q.hold.is_none());
        let Some(pending) = pending else {
            return Err("that install card is no longer shown".to_string());
        };
        if install && now < pending.shown + ARMING {
            return Err("Install is not armed yet".to_string());
        }
        if !install || pending.holds.is_empty() {
            return Ok(p.pending.take());
        }
        if let Some(q) = p.pending.as_mut() {
            q.hold = Some((0, None));
        }
        Ok(None)
    })?;
    if let Some(pending) = pending.filter(|_| install) {
        finish(pending);
    }
    Ok(())
}

fn hold_step(token: u32, step: HoldStep) -> Result<(), String> {
    let now = Instant::now();
    let done = with_plugins(|p| {
        let Some(pending) = p.pending.as_mut().filter(|q| q.token == token) else {
            return Err("that sheet is no longer shown".to_string());
        };
        let Some((index, state)) = pending.hold.as_mut() else {
            return Err("no sheet is shown".to_string());
        };
        let outcome = match (step, state.as_mut()) {
            (HoldStep::Cancel, _) => {
                p.pending = None;
                return Ok(None);
            }
            (HoldStep::Shown { overflows }, None) => {
                *state = Some(Hold::new(now, overflows));
                Outcome::Pending
            }
            (HoldStep::Shown { .. }, Some(_)) => Outcome::Pending,
            (_, None) => return Err("the sheet was not reported shown".to_string()),
            (HoldStep::ReadToEnd, Some(hold)) => {
                hold.read_to_end();
                Outcome::Pending
            }
            (HoldStep::Press, Some(hold)) => hold.press(now),
            (HoldStep::Release, Some(hold)) => hold.release(now),
            (HoldStep::Typed { text }, Some(hold)) => hold.typed(&text, &pending.name, now),
        };
        match outcome {
            Outcome::Confirmed => {
                let next = *index + 1;
                if next < pending.holds.len() {
                    pending.hold = Some((next, None));
                    Ok(None)
                } else {
                    Ok(p.pending.take())
                }
            }
            Outcome::Refused(why) => Err(why.to_string()),
            Outcome::Pending | Outcome::TooShort => Ok(None),
        }
    })?;
    if let Some(pending) = done {
        finish(pending);
    }
    Ok(())
}

/// Every card and sheet was confirmed.
fn finish(pending: Pending) {
    match pending.purpose {
        Purpose::Install {
            candidate, kind, ..
        } => with_unlocked(Box::new(move || install(*candidate, kind))),
        // Sensitive grants are sealed in the keyring; the others held on a sheet are
        // recorded like any grant.
        Purpose::Grant { plugin, capability } if capability.grade() == Grade::Sensitive => {
            with_unlocked(Box::new(move || set_sensitive(&plugin, capability, true)))
        }
        Purpose::Grant { plugin, capability } => with_unlocked(Box::new(move || {
            record_grant(&plugin, capability.name(), true)
        })),
    }
}

/// Runs `then` once the Passwords keyring is open, so the seal stays current: at once
/// without a keyring or with it open, after the user unlocks it otherwise, never when
/// they cancel.
fn with_unlocked(then: Box<dyn FnOnce()>) {
    match passwords_keyring() {
        None | Some((_, true)) => then(),
        Some((_, false)) => {
            if let Err(e) =
                unlock_passwords_then(with_shell(|s| s.focused_window()).unwrap_or_default(), then)
            {
                notice(format!("The Passwords keyring cannot be unlocked: {e}"));
                push();
            }
        }
    }
}

/// The capabilities of `manifest` granted at install: what it requires, sensitive ones
/// apart.
fn required_of(manifest: &Manifest) -> (BTreeSet<String>, BTreeSet<Capability>) {
    let mut plain = BTreeSet::new();
    let mut sensitive = BTreeSet::new();
    for listed in &manifest.required {
        match listed {
            Listed::Named(name) => match Capability::from_name(name) {
                Some(c) if c.grade() == Grade::Sensitive => {
                    sensitive.insert(c);
                }
                _ => {
                    plain.insert(name.clone());
                }
            },
            Listed::Net(host) => {
                plain.insert(format!("net:{host}"));
            }
        }
    }
    (plain, sensitive)
}

/// Installs, updates or rolls back to `candidate`.
fn install(candidate: Candidate, kind: Kind) {
    let (required, sensitive) = required_of(&candidate.manifest);
    if !sensitive.is_empty() && passwords_keyring().is_none() {
        notice(format!(
            "{} needs a sensitive capability, which is kept only in a keyring. Set up Passwords & keys first.",
            candidate.manifest.name
        ));
        return push();
    }
    let keyring = keyring();
    if let Some(c) = required
        .iter()
        .filter_map(|name| Capability::from_name(name))
        .find(|c| !start::may_grant(*c, keyring))
    {
        notice(format!(
            "{} needs {}, which is granted only with a keyring that checks no other program granted it. Set up Passwords & keys first.",
            candidate.manifest.name,
            c.name()
        ));
        return push();
    }
    let id = candidate.manifest.id.clone();
    let version = candidate.manifest.version.to_string();
    let now = now_ms();
    // The card listed every piece this version replaces that the installed one did not
    // (all of them for a new plugin) and held each trust piece: the user accepted
    // those. Pieces declared before keep the choice made for them.
    let declared_before: Vec<String> = with_plugins(|p| {
        p.list
            .get(&id)
            .and_then(|i| i.manifest.as_ref())
            .map(|m| m.replaces.clone())
            .unwrap_or_default()
    });
    super::plugin_hosts::accept_pieces(&candidate.manifest, &declared_before);
    let old = with_plugins(|p| {
        p.list
            .get(&id)
            .map(|i| (i.record.clone(), i.sensitive.clone()))
    });
    // Revocations not sealed yet stay, except of what the user granted again now.
    let revoked = with_plugins(|p| {
        p.list
            .get(&id)
            .map(|i| i.revoked.clone())
            .unwrap_or_default()
    });
    let (record, sensitive) = match (&old, &candidate.update) {
        (Some((old, kept)), Some(update)) => {
            let listed = update::listed(&candidate.manifest);
            let mut grants: BTreeSet<String> = old
                .grants
                .iter()
                .filter(|g| listed.contains(*g) && !update.revoke.contains(*g))
                .cloned()
                .collect();
            grants.extend(required);
            let mut all_sensitive: BTreeSet<Capability> = kept
                .iter()
                .filter(|c| listed.contains(c.name()))
                .copied()
                .collect();
            all_sensitive.extend(sensitive);
            let record = update::next_record(
                old,
                kind,
                &version,
                &candidate.sha256,
                &candidate.key,
                grants,
                now,
            );
            (record, all_sensitive)
        }
        _ => (
            Record {
                id: id.clone(),
                version: version.clone(),
                key: candidate.key.to_hex(),
                package_sha256: candidate.sha256.clone(),
                source: Source::FILE,
                installed: now,
                updated: now,
                enabled: true,
                auto_update: false,
                grants: required,
                event_switches: BTreeMap::new(),
                previous: None,
                containers: Default::default(),
            },
            sensitive,
        ),
    };
    if old.is_some() {
        deactivate(&id, UnloadReason::Disabled);
    }
    let keep: Vec<String> = std::iter::once(version.clone())
        .chain(record.previous.as_ref().map(|p| p.version.clone()))
        .collect();
    let name = candidate.manifest.name.clone();
    let Candidate {
        bytes,
        manifest,
        key,
        spec,
        settings,
        widgets,
        themes,
        blocking,
        row_icons,
        ..
    } = candidate;
    with_plugins(|p| {
        p.list.insert(
            id.clone(),
            Plugin {
                record,
                key,
                manifest: Some(manifest),
                state: EntryState::On,
                spec,
                settings,
                widgets,
                themes,
                blocking,
                row_icons,
                revoked: &revoked - &sensitive,
                sensitive: sensitive.clone(),
            },
        )
    });
    let keeper = store();
    let (write_id, write_version) = (id.clone(), version.clone());
    on_worker(Box::new(move || {
        if let Err(e) = keeper.write_package(&write_id, &write_version, &bytes) {
            to_ui(Box::new(move || {
                notice(format!("The package could not be kept: {e}"));
                push();
            }));
        }
    }));
    save();
    let pruner = store();
    let prune_id = id.clone();
    on_worker(Box::new(move || {
        let keep: Vec<&str> = keep.iter().map(String::as_str).collect();
        if let Err(e) = pruner.prune_packages(&prune_id, &keep) {
            eprintln!("warning: {e}");
        }
    }));
    if !sensitive.is_empty() || old.is_some_and(|(_, kept)| !kept.is_empty()) {
        seal_grants(&id, &key, &sensitive);
    }
    activate(&id);
    let verb = match kind {
        Kind::Rollback => "rolled back to",
        Kind::Update if with_plugins(|p| p.list[&id].record.previous.is_some()) => "updated to",
        Kind::Update => "installed,",
    };
    notice(format!("{name} {verb} version {version}"));
    push();
}

/// Writes the records as they are in memory, then seals them.
fn save() {
    let records: Vec<Record> =
        with_plugins(|p| p.list.values().map(|i| i.record.clone()).collect());
    let store = store();
    on_worker(Box::new(move || {
        let list: Vec<&Record> = records.iter().collect();
        let written = store.write_records(&list);
        to_ui(Box::new(move || match written {
            Ok(file) => after_save(file, records),
            Err(e) => {
                notice(format!("The plugin list could not be saved: {e}"));
                push();
            }
        }));
    }));
}

/// Changes plugin `id`'s record with `f` and saves.
fn change(id: &str, f: impl FnOnce(&mut Record)) -> Result<(), String> {
    with_plugins(|p| {
        let plugin = p
            .list
            .get_mut(id)
            .ok_or_else(|| format!("{id} is not installed"))?;
        f(&mut plugin.record);
        Ok::<(), String>(())
    })?;
    save();
    Ok(())
}

fn listed_by(id: &str) -> Result<(Manifest, PublicKey), String> {
    with_plugins(|p| {
        let plugin = p
            .list
            .get(id)
            .ok_or_else(|| format!("{id} is not installed"))?;
        let manifest = plugin
            .manifest
            .clone()
            .ok_or_else(|| format!("{id} is disabled: its package did not verify"))?;
        Ok((manifest, plugin.key))
    })
}

fn grant(id: &str, name: &str, granted: bool) -> Result<(), String> {
    let (manifest, _) = listed_by(id)?;
    if !update::listed(&manifest).contains(name) {
        return Err(format!("{} does not list {name}", manifest.name));
    }
    let disabled = with_plugins(|p| {
        p.list
            .get(id)
            .is_some_and(|i| matches!(i.state, EntryState::Disabled(_)))
    });
    if granted && disabled {
        return Err(format!(
            "{} is disabled; while it is, its grants can only be revoked",
            manifest.name
        ));
    }
    let capability = Capability::from_name(name);
    if let Some(c) = capability.filter(|c| c.grade() == Grade::Sensitive) {
        if !granted {
            set_sensitive(id, c, false);
            return Ok(());
        }
        if passwords_keyring().is_none() {
            return Err(format!(
                "{} is kept only in a keyring; set up Passwords & keys first",
                c.name()
            ));
        }
        with_plugins(|p| {
            p.next_token = p.next_token.wrapping_add(1).max(1);
            p.pending = Some(Pending {
                token: p.next_token,
                purpose: Purpose::Grant {
                    plugin: id.to_string(),
                    capability: c,
                },
                name: manifest.name.clone(),
                sites: manifest.automation_sites.clone(),
                hosts: card::sending_hosts(&manifest),
                shown: Instant::now(),
                holds: vec![HoldItem::Capability {
                    capability: c.name().to_string(),
                }],
                hold: Some((0, None)),
            });
        });
        return Ok(());
    }
    if let Some(c) = capability.filter(|c| granted && !start::may_grant(*c, keyring())) {
        return Err(format!(
            "{} is granted only with a keyring that checks no other program granted it; set up Passwords & keys first",
            c.name()
        ));
    }
    // Other capabilities the card asks with a sheet (`page.scripts.main`, scripts on
    // every site) get the same sheet before they are recorded like any grant.
    if let Some(c) = capability.filter(|c| granted && card::asks_with_hold(*c, &manifest)) {
        with_plugins(|p| {
            p.next_token = p.next_token.wrapping_add(1).max(1);
            p.pending = Some(Pending {
                token: p.next_token,
                purpose: Purpose::Grant {
                    plugin: id.to_string(),
                    capability: c,
                },
                name: manifest.name.clone(),
                sites: None,
                hosts: card::sending_hosts(&manifest),
                shown: Instant::now(),
                holds: vec![HoldItem::Capability {
                    capability: c.name().to_string(),
                }],
                hold: Some((0, None)),
            });
        });
        return Ok(());
    }
    let apply = {
        let id = id.to_string();
        let name = name.to_string();
        move || record_grant(&id, &name, granted)
    };
    if granted {
        // Granting asks to unlock, so the seal stays current; revoking never waits.
        with_unlocked(Box::new(apply));
    } else {
        apply();
    }
    Ok(())
}

/// Grants or revokes capability or host `name` of plugin `id` in its record. Revoking
/// `containers.protected` forgets the containers allowed under it, so granting it again
/// opens none.
fn record_grant(id: &str, name: &str, granted: bool) {
    let changed = change(id, |r| {
        if granted {
            r.grants.insert(name.to_string());
        } else {
            r.grants.remove(name);
            if name == Capability::ContainersProtected.name() {
                r.containers.clear();
            }
        }
    });
    if let Err(e) = changed {
        notice(e);
    }
    refresh_grants(id);
    push();
}

/// Grants or revokes sensitive capability `c` of plugin `id`. A revocation while the
/// keyring is locked is also written to the plugin's tombstone at once: the sealed
/// grants cannot follow it before the next unlock, and the browser may quit first.
fn set_sensitive(id: &str, c: Capability, granted: bool) {
    let locked = !matches!(passwords_keyring(), Some((_, true)));
    let found = with_plugins(|p| {
        let plugin = p.list.get_mut(id)?;
        if granted {
            plugin.sensitive.insert(c);
            // The user's latest choice; the tombstone follows once the grants are sealed.
            plugin.revoked.remove(&c);
        } else {
            plugin.sensitive.remove(&c);
            if locked {
                plugin.revoked.insert(c);
            }
        }
        Some((plugin.key, plugin.sensitive.clone(), plugin.revoked.clone()))
    });
    if let Some((key, sensitive, revoked)) = found {
        if !granted && locked {
            write_revoked(id, &revoked);
        }
        seal_grants(id, &key, &sensitive);
        refresh_grants(id);
    }
    push();
}

/// Writes plugin `id`'s tombstone of `revoked` sensitive grants, or removes it when
/// there are none, on the worker.
fn write_revoked(id: &str, revoked: &BTreeSet<Capability>) {
    let bytes = if revoked.is_empty() {
        None
    } else {
        match plugins::install::seal::encode_revoked(id, revoked) {
            Ok(bytes) => Some(bytes),
            Err(e) => return notice(format!("The revoked grants of {id} cannot be kept: {e}")),
        }
    };
    let store = store();
    let id = id.to_string();
    on_worker(Box::new(move || {
        if let Err(e) = store.write_revoked(&id, bytes.as_deref()) {
            to_ui(Box::new(move || {
                notice(format!("The revoked grants of {id} could not be kept: {e}"));
                push();
            }));
        }
    }));
}

/// Hands plugin `id`'s grants to the hosts. A plugin held back is started if what it
/// holds now lets it; a running one that now holds what must wait for the seal's check
/// is stopped and held instead of getting it.
fn refresh_grants(id: &str) {
    let Some((record, sensitive, on, held)) = with_plugins(|p| {
        p.list.get(id).map(|i| {
            (
                i.record.clone(),
                i.sensitive.clone(),
                i.state == EntryState::On,
                p.held.contains_key(id),
            )
        })
    }) else {
        return;
    };
    if on && held {
        return activate(id);
    }
    if on && !may_start(id) {
        // `deactivate` forgets it was held; `activate` holds it again.
        deactivate(id, UnloadReason::Disabled);
        return activate(id);
    }
    if on {
        let (mut capabilities, hosts) = grants_of(&record);
        capabilities.extend(sensitive);
        plugin_hosts::set_installed_grants(id, capabilities, hosts, record.containers);
    }
}

/// Allows or stops protected container `container` for installed plugin `id`, kept in
/// its install record, which the plugin-set seal covers. Allowing needs
/// `containers.protected` granted and asks to unlock, so the seal stays current;
/// stopping never waits, also while the plugin is off or disabled.
pub(super) fn allow_container(
    id: &str,
    container: ContainerId,
    allowed: bool,
) -> Result<(), String> {
    if allowed {
        let (manifest, _) = listed_by(id)?;
        let (held, disabled) = with_plugins(|p| {
            p.list.get(id).map_or((false, false), |i| {
                (
                    i.record
                        .grants
                        .contains(Capability::ContainersProtected.name()),
                    matches!(i.state, EntryState::Disabled(_)),
                )
            })
        });
        if disabled {
            return Err(format!(
                "{} is disabled; while it is, its protected containers can only be turned off",
                manifest.name
            ));
        }
        if !held {
            return Err(format!(
                "{} may not see protected containers: grant it containers.protected first",
                manifest.name
            ));
        }
    }
    let apply = {
        let id = id.to_string();
        move || {
            let changed = change(&id, |r| {
                // Checked again: the grant may have been revoked while the keyring was
                // being unlocked.
                if allowed && r.grants.contains(Capability::ContainersProtected.name()) {
                    r.containers.insert(container);
                } else if !allowed {
                    r.containers.remove(&container);
                }
            });
            if let Err(e) = changed {
                notice(e);
            }
            refresh_grants(&id);
            push();
        }
    };
    if allowed {
        with_unlocked(Box::new(apply));
    } else {
        apply();
    }
    Ok(())
}

/// Container `container` was deleted: no installed plugin keeps it allowed.
pub(super) fn container_deleted(container: ContainerId) {
    let holding: Vec<String> = with_plugins(|p| {
        p.list
            .values()
            .filter(|i| i.record.containers.contains(&container))
            .map(|i| i.record.id.clone())
            .collect()
    });
    for id in holding {
        if let Err(e) = change(&id, |r| {
            r.containers.remove(&container);
        }) {
            notice(e);
        }
        refresh_grants(&id);
    }
    push();
}

/// Whether plugin `id` is installed (on, off or disabled).
pub(super) fn is_installed(id: &str) -> bool {
    with_plugins(|p| p.list.contains_key(id))
}

/// Switches event kind `kind` of installed plugin `id`, kept in its record.
pub(super) fn switch(id: &str, kind: &str, on: bool) -> Result<(), String> {
    let (manifest, _) = listed_by(id)?;
    let event = EventKind::ALL
        .iter()
        .copied()
        .find(|k| k.name() == kind && manifest.events.iter().any(|e| e.kind == kind))
        .ok_or_else(|| format!("{} does not subscribe to {kind}", manifest.name))?;
    let id = id.to_string();
    let kind = kind.to_string();
    let apply = move || -> Result<(), String> {
        change(&id, |r| {
            r.event_switches.insert(kind, on);
        })?;
        plugin_hosts::set_switch(&id, event, on)?;
        // Also reached through `plugin_event`, which does not send the installed plugins.
        push();
        Ok(())
    };
    if !on {
        return apply();
    }
    // Switching a kind on asks to unlock, so the seal stays current.
    with_unlocked(Box::new(move || {
        if let Err(e) = apply() {
            notice(e);
            push();
        }
    }));
    Ok(())
}

/// Turns automatic updates of plugin `id` on or off, kept in its record. Turning them
/// on asks to unlock, so the seal stays current; turning them off never waits.
fn auto_update(id: &str, on: bool) -> Result<(), String> {
    if !on {
        return change(id, |r| r.auto_update = false);
    }
    let id = id.to_string();
    with_unlocked(Box::new(move || {
        if let Err(e) = change(&id, |r| r.auto_update = true) {
            notice(e);
        }
        push();
    }));
    Ok(())
}

fn enable(id: &str, on: bool) -> Result<(), String> {
    listed_by(id)?;
    if !on {
        deactivate(id, UnloadReason::Disabled);
    }
    let id = id.to_string();
    let apply = move || {
        if let Err(e) = change(&id, |r| r.enabled = on) {
            notice(e);
            return push();
        }
        with_plugins(|p| {
            if let Some(plugin) = p.list.get_mut(&id) {
                plugin.state = if on { EntryState::On } else { EntryState::Off };
            }
        });
        if on {
            activate(&id);
        }
        push();
    };
    if on {
        // Turning a plugin on asks to unlock, so the seal stays current.
        with_unlocked(Box::new(apply));
    } else {
        apply();
    }
    Ok(())
}

fn roll_back(id: &str) -> Result<(), String> {
    let (record, current) = with_plugins(|p| {
        let plugin = p
            .list
            .get(id)
            .ok_or_else(|| format!("{id} is not installed"))?;
        let current = current_of(plugin)
            .ok_or_else(|| format!("{id} is disabled: its package did not verify"))?;
        Ok::<_, String>((plugin.record.clone(), current))
    })?;
    if record.previous.is_none() {
        return Err("no earlier version is kept".to_string());
    }
    let store = store();
    on_worker(Box::new(move || {
        let found = installed::rollback(&store, &record, current);
        to_ui(Box::new(move || {
            match found {
                Ok(candidate) => show_card(candidate, Kind::Rollback, None),
                Err(e) => notice(format!("Cannot roll back: {e}")),
            }
            push();
        }));
    }));
    Ok(())
}

fn uninstall(id: &str) -> Result<(), String> {
    if !with_plugins(|p| p.list.contains_key(id)) {
        return Err(format!("{id} is not installed"));
    }
    // Before it stops: a store write already on its way must not bring its data back.
    plugin_hosts::forget_files(id);
    deactivate(id, UnloadReason::Uninstalled);
    let removed = with_plugins(|p| {
        p.grants_dirty.remove(id);
        p.list.remove(id)
    });
    save();
    let store = store();
    let owned = id.to_string();
    on_worker(Box::new(move || {
        if let Err(e) = plugin_hosts::while_no_writes(|| store.remove_plugin(&owned)) {
            to_ui(Box::new(move || {
                notice(format!("Its files could not all be deleted: {e}"));
                push();
            }));
        }
    }));
    if let Some(plugin) = removed {
        let name = plugin.manifest.map_or(plugin.record.id, |m| m.name);
        notice(format!("{name} was uninstalled and its data deleted"));
    }
    Ok(())
}

/// Counts what an installed plugin was handed, for the audit, and warns about bursts.
/// An event about a protected container's tab, group or download counts under
/// `containers.protected` too, the grant it came through.
pub(super) fn audit_delivery(plugin: &str, events: &[Event]) {
    let now = Instant::now();
    let mut alerts = Vec::new();
    let protected: Vec<bool> = events.iter().map(names_protected).collect();
    with_plugins(|p| {
        for (event, protected) in events.iter().zip(protected) {
            let through = protected.then_some(Capability::ContainersProtected);
            for capability in plugins::events::carried(event).into_iter().chain(through) {
                if capability.grade() >= Grade::High
                    && let Some(alert) = p.audit.record(plugin, capability, 1, now)
                {
                    alerts.push(alert);
                }
            }
        }
    });
    if alerts.is_empty() {
        return;
    }
    for alert in alerts {
        notice(format!(
            "{} read {} items of {} within ten minutes",
            alert.plugin,
            alert.reads,
            alert.capability.name()
        ));
    }
    push();
}
