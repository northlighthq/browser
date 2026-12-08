//! Importing from another browser, step by step from the settings' "Import" category
//! (ADR 0046): list the profiles found, review what a choice would read, import it, and
//! offer to remove the imported secrets from the source profile.
//!
//! Design constraints:
//! - Only the user starts it: every step is a command of the UI page's own settings
//!   (`Command::Import`), never a switch, a first-run step, a plugin request or a
//!   message from a page. The first-run flow shows the same "Import" controls as one
//!   of its screens; there too nothing, not even looking for browsers, runs before
//!   the user presses its button. What each step reads: looking for browsers lists directories
//!   and reads `Local State` and `profiles.ini` (profile names); a review reads the
//!   profile's lock and, for Firefox passwords, whether `key4.db` has a primary
//!   password; only the start, after that review, reads and decrypts the chosen data.
//! - Files are read on a thread of their own, never on the UI thread; results come
//!   back as a posted task. Only one step runs at a time.
//! - Passwords are sealed into the Passwords keyring on arrival (an unlocked keyring
//!   is asked for first); cookies go into the default session's cookie store, never a
//!   private one; tabs open unloaded in a new workspace and are then kept like every
//!   other tab, sealed between runs (`session_restore`, ADR 0048).
//! - What the UI page is sent names profiles, files and counts, never a value read.
//!   Nothing read is logged.

use super::*;
use crate::importing::{self, EngineChoice, TabToOpen};
use crate::passwords::keys::{Failure, ImportCounts};
use crate::ui::commands::{ImportAction, SecretText};
use crate::workspace::container_state::{self, SavedCookie};
use dispatch::{folder_checked, save_search_engine, set_search_engine};
use import::chromium::crypt::KeySource;
use import::chromium::keyring::Libsecret;
use import::read::{self, Imported, Stop};
use import::sources::{self, Home, Profile};
use import::sync::{self, SyncState};
use import::{Choices, Read, cleanup, lock};
use passwords::{import_logins, passwords_keyring, unlock_passwords_then};
use std::collections::BTreeMap;
use std::path::PathBuf;

thread_local! {
    static IMPORTER: RefCell<Importer> = RefCell::new(Importer::default());
}

fn with_importer<R>(f: impl FnOnce(&mut Importer) -> R) -> R {
    IMPORTER.with(|i| f(&mut i.borrow_mut()))
}

#[derive(Default)]
struct Importer {
    /// Where to look for profiles in place of the user's home (a test double).
    test_home: Option<PathBuf>,
    profiles: Vec<Profile>,
    scanned: bool,
    /// A step runs on the importer's thread, or answers are awaited.
    busy: bool,
    stage: Stage,
    /// Why the last step failed, for the user.
    error: Option<String>,
}

#[derive(Default)]
enum Stage {
    #[default]
    Choose,
    Review(Review),
    Done(Done),
}

struct Review {
    profile: Profile,
    choices: Choices,
    plan: Vec<String>,
    /// Why the profile cannot be read now (its browser runs).
    held: Option<String>,
    primary_password: bool,
}

struct Done {
    profile: Profile,
    lines: Vec<String>,
    /// Answers still awaited: the vault's for the passwords, CEF's for the cookies.
    waiting: usize,
    cookies: CookieProgress,
    /// Every login read is saved here, so the source's may be removed.
    offer_passwords: bool,
    offer_cookies: bool,
    /// What the source's settings say about syncing with an account, read when
    /// passwords or cookies were imported, for the offer to remove them.
    sync: SyncState,
    cleaned: Option<Vec<String>>,
}

#[derive(Default)]
struct CookieProgress {
    left: usize,
    set: usize,
    refused: usize,
    /// Left out by the reader or before CEF, with the reason.
    skipped: usize,
}

/// Remembers the test home (`Launch::import_home`).
pub(super) fn start(test_home: Option<PathBuf>) {
    if let Some(home) = &test_home {
        eprintln!(
            "warning: --import-sources-home: the importer lists the browsers under {} and never asks the system keyring",
            home.display()
        );
    }
    with_importer(|i| i.test_home = test_home);
}

/// Runs one step the user took in the "Import" category.
pub(super) fn run(action: ImportAction) -> Result<(), String> {
    if with_importer(|i| i.busy) {
        return Err("an import step is still running".into());
    }
    with_importer(|i| i.error = None);
    let result = match action {
        ImportAction::Scan => scan(),
        ImportAction::Review {
            profile,
            bookmarks,
            passwords,
            tabs,
            cookies,
            settings,
        } => review(
            &profile,
            Choices {
                bookmarks,
                passwords,
                tabs,
                cookies,
                settings,
            },
        ),
        ImportAction::Start { primary_password } => begin(primary_password),
        ImportAction::Clean { passwords, cookies } => clean(passwords, cookies),
        ImportAction::Close => {
            with_importer(|i| i.stage = Stage::Choose);
            Ok(())
        }
    };
    if let Err(e) = &result {
        with_importer(|i| i.error = Some(sentence(e)));
    }
    push();
    result
}

/// `text` as a sentence for the user.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    out.push_str(chars.as_str());
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

/// Runs `job` on a thread of its own, then `done` with its result on the UI thread.
fn off_thread<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(T) + Send + 'static,
) -> Result<(), String> {
    with_importer(|i| i.busy = true);
    let spawned = std::thread::Builder::new()
        .name("import".into())
        .spawn(move || {
            let result = job();
            to_ui(Box::new(move || {
                with_importer(|i| i.busy = false);
                done(result);
                push();
            }));
        });
    spawned.map(|_| ()).map_err(|e| {
        with_importer(|i| i.busy = false);
        format!("cannot start the importer's thread: {e}")
    })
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
        eprintln!("error: cannot hand the importer's result to the UI thread");
    }
}

fn scan() -> Result<(), String> {
    let home = match with_importer(|i| i.test_home.clone()) {
        Some(root) => Home::under(&root),
        None => Home::from_env(|k| std::env::var(k).ok())
            .ok_or("cannot find your home directory: HOME is not set to an absolute path")?,
    };
    off_thread(
        move || sources::detect(&home),
        |profiles| {
            with_importer(|i| {
                i.profiles = profiles;
                i.scanned = true;
                i.stage = Stage::Choose;
            });
        },
    )
}

/// Why `profile` cannot be read now, if its browser holds it.
fn held(profile: &Profile) -> Option<String> {
    let name = profile.browser.name;
    match lock::holder(profile, &lock::process_alive, &lock::hostname()) {
        lock::Holder::Nobody => None,
        lock::Holder::Process(pid) => Some(format!(
            "{name} is running on this profile (process {pid}). Close it, then review again."
        )),
        lock::Holder::OtherHost(host) => Some(format!(
            "{name} has this profile open on another computer ({host}). Close it there first."
        )),
        lock::Holder::Unreadable => Some(format!(
            "Cannot tell whether {name} is running: its lock file is not what it should be. Close {name} and review again."
        )),
    }
}

fn review(key: &str, choices: Choices) -> Result<(), String> {
    if choices == Choices::default() {
        return Err("choose at least one kind of data to import".into());
    }
    let profile = with_importer(|i| i.profiles.iter().find(|p| p.key() == key).cloned())
        .ok_or("that profile is no longer listed; look for browsers again")?;
    let checked = profile.clone();
    off_thread(
        move || {
            (
                held(&checked),
                read::needs_primary_password(&checked, choices),
            )
        },
        move |(held, primary)| {
            let plan = read::plan(&profile, choices);
            with_importer(|i| match primary {
                Ok(primary_password) => {
                    i.stage = Stage::Review(Review {
                        profile,
                        choices,
                        plan,
                        held,
                        primary_password,
                    });
                }
                Err(e) => i.error = Some(sentence(&e.to_string())),
            });
        },
    )
}

/// No keyring: the test double's, and Firefox profiles', which never need one.
struct NoKeyring;

impl KeySource for NoKeyring {
    fn keyring_secret(&self) -> Result<vault::Zeroizing<Vec<u8>>, import::Error> {
        Err(import::Error(
            "the system keyring is not asked for this profile".into(),
        ))
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// What a read gives the UI thread: what was read, and whether the download folder it
/// names exists and can hold downloads (`None`: it names none).
struct Arrived {
    imported: Imported,
    download_dir: Option<Result<(), String>>,
    sync: SyncState,
}

fn begin(primary_password: Option<SecretText>) -> Result<(), String> {
    let (profile, choices, needs_primary) = with_importer(|i| match &i.stage {
        Stage::Review(r) => Some((r.profile.clone(), r.choices, r.primary_password)),
        _ => None,
    })
    .ok_or("review what to import first")?;
    if choices.passwords {
        match passwords_keyring() {
            None => {
                return Err(
                    "set up Passwords & keys first: imported passwords are saved encrypted there"
                        .into(),
                );
            }
            Some((_, false)) => {
                // The keyring is unlocked first; the import starts once it is.
                return unlock_passwords_then(
                    with_shell(|s| s.focused_window()).unwrap_or_default(),
                    Box::new(move || {
                        if let Err(e) = run(ImportAction::Start { primary_password }) {
                            eprintln!("error: {e}");
                        }
                    }),
                );
            }
            Some((_, true)) => {}
        }
    }
    let password = primary_password.map(SecretText::into_secret);
    if needs_primary && password.as_ref().is_none_or(|p| p.0.is_empty()) {
        return Err("enter the primary password of this Firefox profile".into());
    }
    let test = with_importer(|i| i.test_home.is_some());
    let reading = profile.clone();
    let profile_root = with_shell(|s| s.data_dir.clone());
    off_thread(
        move || -> Result<Arrived, String> {
            if let Some(why) = held(&reading) {
                return Err(why);
            }
            let keys: Box<dyn KeySource> = match (test, reading.browser.keyring_application) {
                (false, Some(application)) => Box::new(Libsecret {
                    application,
                    label: reading.browser.keyring_label.unwrap_or_default(),
                }),
                _ => Box::new(NoKeyring),
            };
            let primary = password.as_ref().map_or("", |p| p.0.as_str());
            let imported = read::read(&reading, choices, keys.as_ref(), primary, now_secs())
                .map_err(|Stop::PrimaryPassword| {
                    "that is not the primary password of this Firefox profile".to_string()
                })?;
            let download_dir = imported
                .settings
                .as_ref()
                .and_then(|s| s.as_ref().ok())
                .and_then(|s| {
                    s.iter().find_map(|s| match s {
                        import::Setting::DownloadDir(d) => importing::download_dir(d),
                        _ => None,
                    })
                })
                .map(|d| match d.is_dir() {
                    true => check_folder(&d, &profile_root),
                    false => Err("the folder does not exist here".to_string()),
                });
            // Only to warn before removing secrets from the source; the review lists it.
            let sync = if choices.passwords || choices.cookies {
                sync::of_profile(&reading).unwrap_or_else(|e| {
                    eprintln!("warning: cannot tell whether the profile syncs: {e}");
                    SyncState::NotSeen
                })
            } else {
                SyncState::NotSeen
            };
            Ok(Arrived {
                imported,
                download_dir,
                sync,
            })
        },
        move |arrived| match arrived {
            Ok(arrived) => apply(profile, arrived),
            Err(e) => with_importer(|i| i.error = Some(sentence(&e))),
        },
    )
}

/// What was left out of `read`, by the reader's reasons.
fn skipped_line<T>(read: &Read<T>) -> Option<String> {
    let reasons: Vec<(usize, &str)> = read.skipped.iter().map(|(why, n)| (*n, *why)).collect();
    crate::ui::summary::left_out(&reasons)
}

/// Puts what was read where it belongs, and says what happened.
fn apply(profile: Profile, arrived: Arrived) {
    let Arrived {
        imported,
        download_dir,
        sync,
    } = arrived;
    let mut lines = Vec::new();
    let mut waiting = 0;
    let mut cookies = CookieProgress::default();

    if let Some(read) = imported.bookmarks {
        lines.push(match read {
            Ok(read) => bookmarks_line(&read),
            Err(e) => format!("Bookmarks: not imported. {}", sentence(&e.to_string())),
        });
    }
    if let Some(read) = imported.settings {
        match read {
            Ok(settings) => lines.extend(apply_settings(&settings, download_dir)),
            Err(e) => lines.push(format!(
                "Settings: not imported. {}",
                sentence(&e.to_string())
            )),
        }
    }
    if let Some(read) = imported.windows {
        lines.push(match read {
            Ok(read) => open_tabs(&profile, &read),
            Err(e) => format!("Open tabs: not imported. {}", sentence(&e.to_string())),
        });
    }
    if let Some(read) = imported.cookies {
        match read {
            Ok(read) => match set_cookies(&read) {
                Ok(progress) => {
                    cookies = progress;
                    if cookies.left > 0 {
                        waiting += 1;
                    } else {
                        lines.push(cookies_line(&cookies));
                    }
                }
                Err(e) => lines.push(format!("Cookies: not imported. {}", sentence(&e))),
            },
            Err(e) => lines.push(format!(
                "Cookies: not imported. {}",
                sentence(&e.to_string())
            )),
        }
    }
    if let Some(read) = imported.logins {
        match read {
            Ok(read) => {
                let skipped: usize = read.skipped.values().sum();
                let note = skipped_line(&read);
                let total = read.items.len();
                let (logins, refused) = importing::logins(read.items);
                let then = Box::new(move |result: Result<ImportCounts, Failure>| {
                    logins_saved(result, total, refused, skipped, note);
                });
                match import_logins(logins, then) {
                    Ok(()) => waiting += 1,
                    Err(e) => lines.push(format!("Passwords: not imported. {}", sentence(&e))),
                }
            }
            Err(e) => lines.push(format!(
                "Passwords: not imported. {}",
                sentence(&e.to_string())
            )),
        }
    }
    with_importer(|i| {
        i.busy = waiting > 0;
        i.stage = Stage::Done(Done {
            profile,
            lines,
            waiting,
            cookies,
            // Set once the vault and CEF answered.
            offer_passwords: false,
            offer_cookies: false,
            sync,
            cleaned: None,
        });
    });
}

fn bookmarks_line(read: &Read<import::Bookmark>) -> String {
    let counts = with_shell(|s| {
        importing::merge_bookmarks(&mut s.bookmarks, &mut s.bookmark_folders, &read.items)
    });
    if counts.added > 0 {
        save_settings();
    }
    let mut line = format!(
        "Bookmarks: {} added after yours (folders are not kept).",
        counts.added
    );
    let reasons = [
        (counts.present, "already bookmarked"),
        (counts.refused, "not web addresses"),
        (counts.full, "over the limit of 500 bookmarks"),
    ];
    for extra in [crate::ui::summary::left_out(&reasons), skipped_line(read)]
        .into_iter()
        .flatten()
    {
        line.push(' ');
        line.push_str(&extra);
    }
    line
}

fn apply_settings(
    settings: &[import::Setting],
    download_dir: Option<Result<(), String>>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut unmapped = Vec::new();
    for setting in settings {
        match setting {
            import::Setting::SearchEngine { name, template } => {
                lines.push(search_engine(name, template));
            }
            import::Setting::DownloadDir(dir) => {
                lines.push(match (importing::download_dir(dir), &download_dir) {
                    // Checked on the reading thread (`check_folder`).
                    (Some(path), Some(Ok(()))) => {
                        folder_checked(None, path.clone(), Ok(()));
                        format!("Download folder: set to {}.", path.display())
                    }
                    (_, Some(Err(e))) => format!("Download folder: not changed; {e}."),
                    _ => {
                        "Download folder: not changed; the folder does not exist here.".to_string()
                    }
                });
            }
            import::Setting::Unmapped(name) => unmapped.push(name.clone()),
        }
    }
    if !unmapped.is_empty() {
        lines.push(format!(
            "Settings without an equivalent here (not imported): {}.",
            unmapped.join(", ")
        ));
    }
    lines
}

fn search_engine(name: &str, template: &str) -> String {
    match importing::engine_for(name, template) {
        EngineChoice::Builtin(engine) => match set_search_engine(EngineId::Builtin(engine)) {
            Ok(()) => format!("Search engine: {}.", engine.name()),
            Err(e) => format!("Search engine: not changed. {}", sentence(&e)),
        },
        EngineChoice::Custom { name, template } => {
            let existing = with_shell(|s| {
                s.custom_engines
                    .iter()
                    .find(|e| e.search_url == template)
                    .map(|e| e.id)
            });
            let id = match existing {
                Some(id) => Ok(id),
                None => save_search_engine(None, name.clone(), template.clone(), None, None)
                    .and_then(|()| {
                        with_shell(|s| {
                            s.custom_engines
                                .iter()
                                .find(|e| e.search_url == template)
                                .map(|e| e.id)
                        })
                        .ok_or_else(|| "the engine was not kept".to_string())
                    }),
            };
            match id.and_then(|id| set_search_engine(EngineId::Custom(CustomRef { custom: id }))) {
                Ok(()) => format!("Search engine: {name}, added as a custom engine."),
                Err(e) => format!("Search engine: not changed. {}", sentence(&e)),
            }
        }
        EngineChoice::Unmapped { name } => {
            format!("Search engine: not changed; \"{name}\" has no search address usable here.")
        }
    }
}

/// Opens `read`'s tabs unloaded in a new workspace named after the browser, one group
/// per window when there were several.
fn open_tabs(profile: &Profile, read: &Read<import::Window>) -> String {
    let (tabs, cut) = importing::tabs_to_open(&read.items);
    if tabs.is_empty() {
        return format!(
            "Open tabs: none found.{}",
            skipped_line(read)
                .map(|l| format!(" {l}"))
                .unwrap_or_default()
        );
    }
    let name = format!("From {}", profile.browser.name);
    // The tabs go to the window the user last activated.
    let opened = with_shell(|s| {
        let w = s.focused_window().unwrap_or_default();
        add_unloaded_tabs(s, w, &name, &tabs)
    });
    let (workspace, ids) = match opened {
        Ok(opened) => opened,
        Err(e) => return format!("Open tabs: not imported. {}", sentence(&e)),
    };
    save_settings();
    emit(EventKind::WorkspaceCreated, || Event::WorkspaceCreated {
        workspace,
    });
    for (id, tab) in ids.iter().zip(&tabs) {
        emit(EventKind::TabCreated, || Event::TabCreated {
            tab: *id,
            workspace,
            location: Location::of_tab(&tab.url, &tab.title, false),
            opener: None,
        });
    }
    push_state();
    let mut line = format!(
        "Open tabs: {} in the new workspace \"{name}\", loaded when you open them.",
        crate::ui::summary::count(ids.len(), "tab", "tabs")
    );
    let left = [(cut, "over the limit of 500 tabs")];
    for extra in [crate::ui::summary::left_out(&left), skipped_line(read)]
        .into_iter()
        .flatten()
    {
        line.push(' ');
        line.push_str(&extra);
    }
    line
}

/// Adds workspace `name` holding `tabs` as tabs without a page (as discarded ones), so
/// none loads until the user opens it.
fn add_unloaded_tabs(
    s: &mut Shell,
    w: WindowId,
    name: &str,
    tabs: &[TabToOpen],
) -> Result<(WorkspaceId, Vec<TabId>), String> {
    let workspace = s.spaces.add_workspace()?;
    // A name `rename_workspace` refuses keeps "Space n".
    let _ = s.spaces.rename_workspace(workspace, name);
    let mut groups: BTreeMap<usize, Option<GroupId>> = BTreeMap::new();
    let mut ids = Vec::with_capacity(tabs.len());
    for tab in tabs {
        let group = match tab.window {
            None => None,
            Some(window) => *groups.entry(window).or_insert_with(|| {
                // Past the limit of groups, the window's tabs stay ungrouped.
                let id = s.add_group(workspace, None).ok()?;
                let _ = s.spaces.rename_group(id, &format!("Window {}", window + 1));
                Some(id)
            }),
        };
        s.next_id += 1;
        let id = s.next_id;
        let mut entry = TabEntry::new(&tab.url, Session::Default);
        entry.title = tab.title.clone();
        entry.loading = false;
        entry.workspace = workspace;
        entry.group = group;
        s.insert_tab(id, entry);
        s.win_mut(w).tabs.add(id);
        s.win_mut(w).tabs.move_before(id, None);
        ids.push(id);
    }
    Ok((workspace, ids))
}

/// Hands `read`'s cookies to the default session's cookie store; CEF answers each.
fn set_cookies(read: &Read<import::Cookie>) -> Result<CookieProgress, String> {
    let mut progress = CookieProgress {
        skipped: read.skipped.values().sum(),
        ..CookieProgress::default()
    };
    let saved: Vec<SavedCookie> = read
        .items
        .iter()
        .filter_map(|c| {
            let saved = importing::saved_cookie(c);
            if saved.is_none() {
                progress.skipped += 1;
            }
            saved
        })
        .collect();
    if saved.is_empty() {
        return Ok(progress);
    }
    let manager =
        cookie_manager_get_global_manager(None).ok_or("the default session has no cookie store")?;
    progress.left = saved.len();
    let mut refused_now = 0;
    for cookie in &saved {
        let restore = container_state::restore(cookie);
        let cef_cookie = passwords::cef_cookie(cookie, &restore.domain);
        let mut callback = ImportCookieSet::new();
        let accepted = manager.set_cookie(
            Some(&CefString::from(restore.url.as_str())),
            Some(&cef_cookie),
            Some(&mut callback),
        );
        if accepted != 1 {
            // Refused at once: no answer will come.
            refused_now += 1;
        }
    }
    progress.left -= refused_now;
    progress.refused += refused_now;
    Ok(progress)
}

wrap_set_cookie_callback! {
    struct ImportCookieSet {}

    impl SetCookieCallback {
        fn on_complete(&self, success: i32) {
            let mut task = ImportCookieAnswered::new(success == 1);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post an imported cookie's answer to the UI thread");
            }
        }
    }
}

wrap_task! {
    struct ImportCookieAnswered {
        success: bool,
    }

    impl Task {
        fn execute(&self) {
            cookie_answered(self.success);
        }
    }
}

fn cookie_answered(success: bool) {
    let finished = with_importer(|i| {
        let Stage::Done(done) = &mut i.stage else {
            return false;
        };
        let c = &mut done.cookies;
        if c.left == 0 {
            return false;
        }
        c.left -= 1;
        if success {
            c.set += 1;
        } else {
            c.refused += 1;
        }
        if c.left > 0 {
            return false;
        }
        done.offer_cookies = c.set > 0;
        let line = cookies_line(c);
        done.lines.push(line);
        part_done(i);
        true
    });
    if finished {
        push();
    }
}

fn cookies_line(c: &CookieProgress) -> String {
    let mut line = format!(
        "Cookies: {} set in your default session. Sites may still ask you to sign in again, especially those that bind sessions to the device.",
        crate::ui::summary::count(c.set, "cookie", "cookies")
    );
    if let Some(extra) = crate::ui::summary::left_out(&[
        (c.refused, "refused by the cookie store"),
        (c.skipped, "partitioned, expired, unreadable or malformed"),
    ]) {
        line.push(' ');
        line.push_str(&extra);
    }
    line
}

/// One awaited answer arrived.
fn part_done(i: &mut Importer) {
    if let Stage::Done(done) = &mut i.stage {
        done.waiting = done.waiting.saturating_sub(1);
        i.busy = done.waiting > 0;
    }
}

/// The vault answered the imported logins.
fn logins_saved(
    result: Result<ImportCounts, Failure>,
    total: usize,
    refused: usize,
    skipped: usize,
    note: Option<String>,
) {
    let line = match result {
        Ok(counts) => {
            let mut line = format!(
                "Passwords: {} saved, encrypted in Passwords & keys.",
                counts.added
            );
            let as_count = |n: u32| n as usize;
            if let Some(extra) = crate::ui::summary::left_out(&[
                (as_count(counts.same), "already saved"),
                (
                    as_count(counts.kept),
                    "saved here with a different password, which was kept",
                ),
                (refused, "not for an https site"),
                (as_count(counts.refused), "too long or malformed"),
                (as_count(counts.full), "over the limit of saved passwords"),
            ]) {
                line.push(' ');
                line.push_str(&extra);
            }
            if let Some(note) = note {
                line.push(' ');
                line.push_str(&note);
            }
            // Removing the source's passwords is offered only when every one read is
            // saved here, so nothing is lost by it.
            let everything = skipped == 0
                && refused == 0
                && counts.kept == 0
                && counts.refused == 0
                && counts.full == 0
                && as_count(counts.added + counts.same) == total;
            with_importer(|i| {
                if let Stage::Done(done) = &mut i.stage {
                    done.offer_passwords = everything && total > 0;
                }
            });
            line
        }
        Err(e) => format!("Passwords: not imported. {}", sentence(&e.to_string())),
    };
    with_importer(|i| {
        if let Stage::Done(done) = &mut i.stage {
            done.lines.push(line);
        }
        part_done(i);
    });
    push();
}

fn clean(passwords: bool, cookies: bool) -> Result<(), String> {
    let profile = with_importer(|i| match &i.stage {
        Stage::Done(d)
            if d.waiting == 0
                && (passwords || cookies)
                && (!passwords || d.offer_passwords)
                && (!cookies || d.offer_cookies) =>
        {
            Some(d.profile.clone())
        }
        _ => None,
    })
    .ok_or("only what was just imported can be removed from the other browser")?;
    off_thread(
        move || {
            cleanup::remove(
                &profile,
                cleanup::Remove { passwords, cookies },
                &lock::process_alive,
                &lock::hostname(),
            )
        },
        move |removed| {
            with_importer(|i| match removed {
                Ok(files) => {
                    if let Stage::Done(done) = &mut i.stage {
                        if passwords {
                            done.offer_passwords = false;
                        }
                        if cookies {
                            done.offer_cookies = false;
                        }
                        done.cleaned.get_or_insert_with(Vec::new).extend(files);
                    }
                }
                Err(e) => i.error = Some(sentence(&e.to_string())),
            });
        },
    )
}

// ---------------------------------------------------------------------------
// What the UI page draws
// ---------------------------------------------------------------------------

/// Everything the "Import" category draws.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiImport {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"import\""))]
    kind: &'static str,
    scanned: bool,
    busy: bool,
    profiles: Vec<UiImportProfile>,
    review: Option<UiImportReview>,
    done: Option<UiImportDone>,
    /// Why the last step failed.
    error: Option<String>,
    /// The profile has a Passwords keyring for imported passwords.
    has_passwords_keyring: bool,
}

/// A profile found.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiImportProfile {
    key: String,
    browser: &'static str,
    /// `chromium` or `firefox`.
    family: &'static str,
    name: String,
    /// Flatpak or Snap, when not a system installation.
    install: Option<&'static str>,
}

/// What importing the chosen kinds from a profile would read.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiImportReview {
    profile: UiImportProfile,
    plan: Vec<String>,
    /// Why it cannot be read now.
    held: Option<String>,
    primary_password: bool,
    passwords: bool,
    cookies: bool,
}

/// What an import did.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiImportDone {
    profile: UiImportProfile,
    lines: Vec<String>,
    /// Answers are still awaited.
    finishing: bool,
    offer_passwords: bool,
    offer_cookies: bool,
    /// Cookies of the source that were not imported, which removing its cookies loses.
    cookies_left_out: u32,
    /// What the source's settings say about sync: `on`, `signed_in`, or nothing seen
    /// (the general caveat).
    sync: Option<&'static str>,
    /// Files changed or removed in the source profile, once the user removed secrets.
    cleaned: Option<Vec<String>>,
}

fn ui_profile(p: &Profile) -> UiImportProfile {
    UiImportProfile {
        key: p.key(),
        browser: p.browser.name,
        family: match p.browser.family {
            import::Family::Chromium => "chromium",
            import::Family::Firefox => "firefox",
        },
        name: p.name.clone(),
        install: match p.install {
            sources::Install::System => None,
            other => Some(other.label()),
        },
    }
}

/// Sends the category's state to the UI page.
pub(super) fn push() {
    let has_passwords_keyring = passwords_keyring().is_some();
    let message = with_importer(|i| UiImport {
        kind: "import",
        scanned: i.scanned,
        busy: i.busy,
        profiles: i.profiles.iter().map(ui_profile).collect(),
        review: match &i.stage {
            Stage::Review(r) => Some(UiImportReview {
                profile: ui_profile(&r.profile),
                plan: r.plan.clone(),
                held: r.held.clone(),
                primary_password: r.primary_password,
                passwords: r.choices.passwords,
                cookies: r.choices.cookies,
            }),
            _ => None,
        },
        done: match &i.stage {
            Stage::Done(d) => Some(UiImportDone {
                profile: ui_profile(&d.profile),
                lines: d.lines.clone(),
                finishing: d.waiting > 0,
                offer_passwords: d.offer_passwords,
                offer_cookies: d.offer_cookies,
                cookies_left_out: u32::try_from(d.cookies.refused + d.cookies.skipped)
                    .unwrap_or(u32::MAX),
                sync: match d.sync {
                    SyncState::On => Some("on"),
                    SyncState::SignedIn => Some("signed_in"),
                    SyncState::NotSeen => None,
                },
                cleaned: d.cleaned.clone(),
            }),
            _ => None,
        },
        error: i.error.clone(),
        has_passwords_keyring,
    });
    broadcast(&message);
}
