//! The site data of protected containers at level "everything"
//! (`docs/adr/0026-sealed-site-data-of-protected-containers.md`): exported when the
//! container locks or the browser exits, sealed apart from its cookies and tabs, and put
//! back when it is unlocked, before any of its tabs gets a browser.
//!
//! Both run in a hidden browser of the container's own context, which the browser
//! creates for the purpose: a CEF Views browser view attached to the window's page area
//! and never shown. CEF creates a Views browser only when its view joins a window, hidden
//! or not (with CEF 158 the browser exists when `add_child_view` returns; tabs are
//! attached hidden the same way, see `tab_views::create_view`); windowless rendering
//! would need `windowless_rendering_enabled` for the whole browser, and a native
//! top-level browser would be a window of its own on screen. The hidden browser is no
//! tab: it is not in `Shell::entries`, so the tab list, the governor, session saving,
//! per-tab memory and plugin events never see it. Its client has no handler of the
//! tabs': it opens no popup, navigates only to the one address it was sent to, and keeps
//! console messages out of the log.
//!
//! Each origin: the hidden browser is sent to `<origin>/__nl_<kind>_<token>`, which
//! DevTools' Fetch domain answers with an empty document of the browser's
//! (`container_site_data::internal_document`); nothing reaches the network, and with
//! `Network.setBypassServiceWorker` the site's service worker cannot answer instead (the
//! spike found that it does otherwise). An isolated world of that document checks the
//! document's nonce and origin, and only then runs the codec
//! (`container_site_data::CODEC`) with the origin's data.
//!
//! DevTools answers arrive on the UI thread, sometimes inside `send_dev_tools_message`
//! before it returns, so a message's id is recorded before it is sent. Answers and
//! events are handled in a posted task, never inside the observer (`post_answer`). An
//! export's result is copied at once and parsed on a thread of its own, never on the UI
//! thread; nothing of it is logged.

use super::*;
use crate::passwords::keys::Plain;
use crate::passwords::logins::origin::Origin;
use crate::workspace::container_site_data::{self as site, Export, SiteData, Step, Why};
use std::collections::VecDeque;
use std::sync::mpsc::{self, Sender};

/// How long putting back a container's site data may take before its tabs open
/// without it, in ms. The spike put back 93.5 MB in 2.6 s.
const RESTORE_DEADLINE_MS: u64 = 30_000;

/// The world the codec runs in.
const WORLD: &str = "northlight-site-data";

/// The DevTools commands that prepare the hidden browser, before its first navigation.
const SETUP: &[(&str, &str)] = &[
    ("Page.enable", "{}"),
    ("Page.setLifecycleEventsEnabled", r#"{"enabled":true}"#),
    ("Network.enable", "{}"),
    // Without it the site's service worker answers the navigation to the internal
    // document, and the Fetch domain never sees it.
    ("Network.setBypassServiceWorker", r#"{"bypass":true}"#),
    // Every request of the hidden browser stops here: the internal document is
    // answered, anything else fails.
    (
        "Fetch.enable",
        r#"{"patterns":[{"urlPattern":"*","requestStage":"Request"}]}"#,
    ),
];

/// One export or restore of a container's site data, with its hidden browser.
pub(in crate::shell) struct SiteJob {
    generation: u32,
    kind: Kind,
    started: Instant,
    deadline_ms: u64,
    view: Option<BrowserView>,
    browser: Option<Browser>,
    _registration: Option<Registration>,
    /// Setup commands not answered yet; origins start when none is left.
    setup: Vec<i32>,
    queue: VecDeque<(Origin, Option<Zeroizing<Vec<u8>>>)>,
    current: Option<Current>,
    next_message: i32,
}

enum Kind {
    Export {
        /// Runs once the export was handed to the vault's thread, or given up.
        then: Option<Box<dyn FnOnce()>>,
        /// The parsing thread; `None` once it was told that every origin was sent.
        parser: Option<Sender<Parse>>,
        /// Bytes kept so far, as the parsing thread counts them.
        kept: Arc<AtomicUsize>,
        too_large: Arc<AtomicBool>,
        /// Origins the container used that were not recorded (see `OriginLog`).
        dropped: usize,
    },
    Restore,
}

/// The origin the hidden browser is at.
struct Current {
    origin: Origin,
    data: Option<Zeroizing<Vec<u8>>>,
    url: String,
    nonce: String,
    stage: Stage,
    /// The internal document was served to the navigation.
    served: bool,
    loader: Option<String>,
    /// Loaders whose document finished loading.
    loaded: Vec<String>,
    world: Option<i64>,
    /// The DevTools message the stage waits for.
    awaiting: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Navigate,
    Frame,
    World,
    Check,
    Run,
}

/// What the parsing thread is sent.
enum Parse {
    Origin(Origin, Zeroizing<Vec<u8>>),
    Finish,
}

/// Why the parsing thread seals nothing.
enum Unsaved {
    /// More than the limit.
    TooLarge,
    /// An origin's export does not follow the grammar (named by field, never by value).
    Unreadable(String),
}

/// What the parsing thread hands back: the plaintext to seal and how many items were
/// lost, or why nothing is sealed.
type Parsed = Result<(Zeroizing<Vec<u8>>, usize), Unsaved>;

fn random_hex() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn container_name(s: &Shell, id: ContainerId) -> String {
    s.containers
        .get(id)
        .map_or_else(|| format!("container {id}"), |c| format!("\"{}\"", c.name))
}

// ---------------------------------------------------------------------------
// Starting and ending a job
// ---------------------------------------------------------------------------

/// A fresh generation for a job: answers meant for an earlier job are told apart.
fn next_generation() -> u32 {
    with_shell(|s| {
        s.passwords.next_site_job = s.passwords.next_site_job.wrapping_add(1);
        s.passwords.next_site_job
    })
}

type Queue = VecDeque<(Origin, Option<Zeroizing<Vec<u8>>>)>;

/// Records a job of container `id` without a hidden browser.
fn insert_job(id: ContainerId, generation: u32, kind: Kind, queue: Queue, deadline_ms: u64) {
    with_shell(|s| {
        s.passwords.site_jobs.insert(
            id,
            SiteJob {
                generation,
                kind,
                started: Instant::now(),
                deadline_ms,
                view: None,
                browser: None,
                _registration: None,
                setup: Vec::new(),
                queue,
                current: None,
                next_message: 1,
            },
        );
    });
}

/// Creates the hidden browser of container `id`'s context for a job.
fn start_job(
    id: ContainerId,
    generation: u32,
    kind: Kind,
    queue: Queue,
    deadline_ms: u64,
) -> Result<(), (Kind, String)> {
    let found = with_shell(|s| {
        let context = s.contexts.get(&Session::Container { id }).cloned();
        // Hidden, so any window's page area holds it: the one last activated.
        let w = s.focused_window().unwrap_or_default();
        (context, s.win(w).content.clone())
    });
    let (Some(context), Some(content)) = found else {
        return Err((kind, "the container's context or the window is gone".into()));
    };
    insert_job(id, generation, kind, queue, deadline_ms);
    let mut context = Some(context);
    let mut client = SiteDataClient::new(id, generation);
    let mut delegate = SiteDataViewDelegate::new(id, generation);
    let view = browser_view_create(
        Some(&mut client),
        Some(&CefString::from("about:blank")),
        Some(&BrowserSettings::default()),
        None,
        context.as_mut(),
        Some(&mut delegate),
    );
    let Some(view) = view else {
        let kind = with_shell(|s| s.passwords.site_jobs.remove(&id)).map(|j| j.kind);
        return match kind {
            Some(kind) => Err((kind, "CEF did not create the hidden browser".into())),
            None => Ok(()),
        };
    };
    with_shell(|s| {
        if let Some(job) = s
            .passwords
            .site_jobs
            .get_mut(&id)
            .filter(|j| j.generation == generation)
        {
            job.view = Some(view.clone());
        }
    });
    // Never shown: hidden views take no room in the page area's box layout.
    let mut as_view = View::from(&view);
    as_view.set_visible(0);
    content.add_child_view(Some(&mut as_view));
    schedule(
        SiteJobDeadlineTask::new(id, generation),
        i64::try_from(deadline_ms).unwrap_or(i64::MAX),
    );
    Ok(())
}

/// The hidden browser of a job that ended, to be closed.
struct Hidden {
    container: ContainerId,
    generation: u32,
    view: Option<BrowserView>,
    browser: Option<Browser>,
}

/// Takes the hidden browser out of `job`; DevTools are no longer followed.
fn close_hidden(id: ContainerId, job: &mut SiteJob) -> Hidden {
    job._registration = None;
    Hidden {
        container: id,
        generation: job.generation,
        view: job.view.take(),
        browser: job.browser.take(),
    }
}

/// Closes a hidden browser: CEF asks `do_close`, whose task removes the view from the
/// window (`detach_hidden`). A view whose browser was never created is removed now.
fn close_browser(hidden: Hidden) {
    let Hidden {
        container,
        generation,
        view,
        browser,
    } = hidden;
    let Some(view) = view else { return };
    match browser.and_then(|b| b.host()) {
        Some(host) => {
            with_shell(|s| {
                s.passwords
                    .closed_hidden
                    .push((container, generation, view))
            });
            host.close_browser(1);
        }
        None => remove_hidden_view(&view),
    }
}

/// Ends the job of container `id` without sealing or restoring anything more (the
/// container's context is going away): its hidden browser closes, its parsing thread
/// stops, and an export's `then` runs.
pub(in crate::shell) fn cancel_site_job(id: ContainerId) {
    let Some(mut job) = with_shell(|s| s.passwords.site_jobs.remove(&id)) else {
        return;
    };
    let hidden = close_hidden(id, &mut job);
    close_browser(hidden);
    if let Kind::Export { then, .. } = job.kind
        && let Some(then) = then
    {
        then();
    }
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

/// Exports and seals the site data of container `id` if it keeps it (level
/// "everything", restored this time, keyring unlocked), then runs `then`; `then` runs at
/// once otherwise. `deadline_ms` counts from `since`: an export that cannot be handed to
/// the vault's thread before it gives up, and the site data saved before stays.
pub(in crate::shell) fn seal_site_data(
    id: ContainerId,
    since: Instant,
    deadline_ms: u64,
    then: Box<dyn FnOnce()>,
) {
    let prepared = with_shell(|s| {
        let sealed = s.passwords.sealed.get(&id)?;
        let keeps = s
            .containers
            .get(id)
            .and_then(Container::protection)
            .is_some_and(session::Protection::keeps_site_data);
        if !keeps
            || !sealed.ready()
            || !matches!(sealed.site, Site::Kept)
            || !is_unlocked(s, sealed.keyring)
        {
            return None;
        }
        Some((sealed.origins.origins().to_vec(), sealed.origins.dropped()))
    });
    let Some((origins, dropped)) = prepared else {
        then();
        return;
    };
    let elapsed = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
    let left = deadline_ms.saturating_sub(elapsed);
    let kept = Arc::new(AtomicUsize::new(0));
    let too_large = Arc::new(AtomicBool::new(false));
    let (parser, parsed) = mpsc::channel::<Parse>();
    let generation = next_generation();
    if let Err(e) = spawn_parser(id, generation, parsed, kept.clone(), too_large.clone()) {
        site_not_saved(id, &e);
        then();
        return;
    }
    let kind = Kind::Export {
        then: Some(then),
        parser: Some(parser),
        kept,
        too_large,
        dropped,
    };
    // Nothing was visited and nothing put back: an empty export replaces the file, and
    // no hidden browser is needed for it.
    if origins.is_empty() {
        insert_job(id, generation, kind, Queue::new(), left);
        finish(id);
        return;
    }
    let queue = origins.into_iter().map(|o| (o, None)).collect();
    if let Err((kind, e)) = start_job(id, generation, kind, queue, left) {
        site_not_saved(id, &e);
        if let Kind::Export {
            then: Some(then), ..
        } = kind
        {
            then();
        }
    }
}

/// Parses each origin's export off the UI thread and, once told every origin was
/// sent, encodes the whole and hands it back to the UI thread.
fn spawn_parser(
    id: ContainerId,
    generation: u32,
    parsed: mpsc::Receiver<Parse>,
    kept: Arc<AtomicUsize>,
    too_large: Arc<AtomicBool>,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name("site-data".into())
        .spawn(move || {
            let mut data = SiteData::default();
            let mut lost = 0usize;
            let mut failed: Option<Unsaved> = None;
            // Ends when the job is dropped (cancelled) without a `Finish`.
            while let Ok(message) = parsed.recv() {
                match message {
                    Parse::Origin(origin, bytes) => {
                        if failed.is_some() {
                            continue;
                        }
                        match site::parse_export(&bytes) {
                            Ok(Export::Data { json, lost: l }) => {
                                lost += l;
                                if let Err(e) = data.insert(origin, json) {
                                    failed = Some(Unsaved::Unreadable(e));
                                }
                                let size = data.unpadded_len();
                                kept.store(size, Ordering::Release);
                                if size > site::MAX_PLAINTEXT_LEN {
                                    failed = Some(Unsaved::TooLarge);
                                }
                            }
                            Ok(Export::TooLarge) => failed = Some(Unsaved::TooLarge),
                            Err(e) => failed = Some(Unsaved::Unreadable(e)),
                        }
                        if matches!(failed, Some(Unsaved::TooLarge)) {
                            too_large.store(true, Ordering::Release);
                            data = SiteData::default();
                        }
                    }
                    Parse::Finish => {
                        let outcome: Parsed = match failed.take() {
                            Some(why) => Err(why),
                            // Encoding fails only above the limits checked above.
                            None => data
                                .encode()
                                .map(|plain| (plain, lost))
                                .map_err(|_| Unsaved::TooLarge),
                        };
                        let mut task = ExportParsedTask::new(
                            id,
                            generation,
                            Arc::new(Mutex::new(Some(outcome))),
                        );
                        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                            eprintln!(
                                "error: cannot post the site data of container {id} to be sealed"
                            );
                        }
                        return;
                    }
                }
            }
        })
        .map(|_| ())
        .map_err(|e| format!("cannot start parsing the site data: {e}"))
}

wrap_task! {
    struct ExportParsedTask {
        container: ContainerId,
        generation: u32,
        outcome: Arc<Mutex<Option<Parsed>>>,
    }

    impl Task {
        fn execute(&self) {
            let Some(outcome) = self.outcome.lock().ok().and_then(|mut o| o.take()) else { return };
            export_parsed(self.container, self.generation, outcome);
        }
    }
}

/// The parsing thread finished the export of container `id`: it is sealed, or the user
/// is told why not.
fn export_parsed(id: ContainerId, generation: u32, outcome: Parsed) {
    let job = with_shell(|s| {
        let job = s.passwords.site_jobs.get(&id)?;
        (job.generation == generation && matches!(job.kind, Kind::Export { .. }))
            .then(|| s.passwords.site_jobs.remove(&id))
            .flatten()
    });
    // Given up or cancelled meanwhile: nothing is sealed.
    let Some(mut job) = job else { return };
    let hidden = close_hidden(id, &mut job);
    close_browser(hidden);
    let Kind::Export { then, dropped, .. } = job.kind else {
        return;
    };
    let keyring = with_shell(|s| s.passwords.sealed.get(&id).map(|sealed| sealed.keyring));
    let elapsed = u64::try_from(job.started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match (outcome, keyring) {
        (Ok((plain, lost)), Some(keyring)) if elapsed < job.deadline_ms => {
            if lost > 0 {
                eprintln!(
                    "warning: {lost} stored items of container {id} cannot be kept (see the level's limits)"
                );
            }
            let op = next_op(After::SealSiteData(id));
            if let Err(e) = keys::submit(Job::SealSiteData {
                op,
                keyring,
                container: id,
                plain: Plain(plain),
            }) {
                with_shell(|s| s.passwords.afters.remove(&op));
                site_not_saved(id, &e);
            } else if dropped > 0 {
                with_shell(|s| {
                    let name = container_name(s, id);
                    s.notices.push(Level::Error, Topic::Containers, format!(
                        "The site data of {dropped} sites of {name} was not saved: a container keeps the site data of at most {} sites.",
                        site::MAX_ORIGINS
                    ));
                });
                push_state();
            }
        }
        (Ok(_), _) => site_not_saved(id, "saving it took too long"),
        (Err(Unsaved::TooLarge), _) => site_not_saved(
            id,
            &format!(
                "its sites store more than {} MiB",
                site::MAX_PLAINTEXT_LEN / (1024 * 1024)
            ),
        ),
        (Err(Unsaved::Unreadable(e)), _) => {
            eprintln!("error: the site data of container {id} cannot be read: {e}");
            site_not_saved(id, "a site's data could not be read");
        }
    }
    if let Some(then) = then {
        then();
    }
}

/// Tells the user that the site data of container `id` was not saved this time.
pub(in crate::shell) fn site_not_saved(id: ContainerId, why: &str) {
    eprintln!("error: the site data of container {id} was not saved: {why}");
    with_shell(|s| {
        let name = container_name(s, id);
        s.notices.push(Level::Error, Topic::Containers, format!(
            "The cookies and tabs of {name} were saved, but not its site data: {why}. The site data saved before, if any, comes back when it is unlocked."
        ));
    });
    push_state();
}

/// Stops the export of container `id` for `why`: nothing of it is sealed.
fn give_up(id: ContainerId, why: Why) {
    let Some(mut job) = with_shell(|s| s.passwords.site_jobs.remove(&id)) else {
        return;
    };
    let hidden = close_hidden(id, &mut job);
    close_browser(hidden);
    match job.kind {
        Kind::Export { then, .. } => {
            site_not_saved(
                id,
                match why {
                    Why::Deadline => "saving it took too long",
                    Why::TooLarge => "its sites store more than 64 MiB",
                },
            );
            if let Some(then) = then {
                then();
            }
        }
        Kind::Restore => restore_failed(id, "putting it back took too long"),
    }
}

// ---------------------------------------------------------------------------
// Restore
// ---------------------------------------------------------------------------

/// Cookies of container `id` are set: its site data is put back before its tabs open,
/// or they open now when there is nothing to put back. Called again when the sealed
/// file arrives.
pub(super) fn restore_site_data(id: ContainerId) {
    enum Next {
        Wait,
        Open,
        Restore(SiteData),
    }
    let next = with_shell(|s| {
        let Some(sealed) = s.passwords.sealed.get_mut(&id) else {
            return Next::Wait;
        };
        if !sealed.waiting_for_site_data() {
            return Next::Wait;
        }
        match &sealed.site {
            Site::Loading | Site::Restoring => Next::Wait,
            Site::Off | Site::Kept | Site::Untouched => Next::Open,
            Site::Loaded(_) => match std::mem::replace(&mut sealed.site, Site::Restoring) {
                Site::Loaded(Some(data)) => Next::Restore(data),
                _ => {
                    sealed.site = Site::Kept;
                    Next::Open
                }
            },
        }
    });
    let data = match next {
        Next::Wait => return,
        Next::Open => {
            open_container(id);
            return;
        }
        Next::Restore(data) if data.origins().is_empty() => {
            restore_done(id);
            return;
        }
        Next::Restore(data) => data,
    };
    let origins: Vec<Origin> = data.origins().iter().map(|(o, _)| o.clone()).collect();
    with_shell(|s| {
        if let Some(sealed) = s.passwords.sealed.get_mut(&id) {
            for origin in &origins {
                sealed.origins.add(origin.clone());
            }
        }
    });
    let queue = data
        .into_origins()
        .into_iter()
        .map(|(o, d)| (o, Some(d)))
        .collect();
    if let Err((_, e)) = start_job(
        id,
        next_generation(),
        Kind::Restore,
        queue,
        RESTORE_DEADLINE_MS,
    ) {
        restore_failed(id, &e);
    }
}

/// Every origin of container `id` was put back: its tabs open.
fn restore_done(id: ContainerId) {
    let job = with_shell(|s| s.passwords.site_jobs.remove(&id));
    if let Some(mut job) = job {
        let hidden = close_hidden(id, &mut job);
        close_browser(hidden);
    }
    with_shell(|s| {
        if let Some(sealed) = s.passwords.sealed.get_mut(&id) {
            sealed.site = Site::Kept;
        }
    });
    open_container(id);
}

/// The site data of container `id` could not be put back: its tabs open without it, the
/// user is told, and the sealed file is left as it is (nothing is exported over it
/// until it was put back at a later unlock).
pub(super) fn restore_failed(id: ContainerId, why: &str) {
    eprintln!("error: the site data of container {id} could not be restored: {why}");
    let job = with_shell(|s| s.passwords.site_jobs.remove(&id));
    if let Some(mut job) = job {
        let hidden = close_hidden(id, &mut job);
        close_browser(hidden);
    }
    let waiting = with_shell(|s| {
        let name = container_name(s, id);
        s.notices.push(Level::Error, Topic::Containers, format!(
            "The site data of {name} could not be restored ({why}). Its tabs open without it; the saved site data is kept as it is and tried again at the next unlock."
        ));
        let sealed = s.passwords.sealed.get_mut(&id)?;
        sealed.site = Site::Untouched;
        Some(sealed.waiting_for_site_data())
    });
    if waiting == Some(true) {
        open_container(id);
    } else {
        push_state();
    }
}

// ---------------------------------------------------------------------------
// The hidden browser's DevTools conversation
// ---------------------------------------------------------------------------

/// Sends `method` with `params` (JSON) to the hidden browser of `id`, after `expect`
/// recorded the message id the answer will carry.
fn send(
    id: ContainerId,
    method: &str,
    params: &str,
    expect: impl FnOnce(&mut SiteJob, i32),
) -> Result<(), String> {
    let message =
        |n: i32| format!(r#"{{"id":{n},"method":"{method}","params":{params}}}"#).into_bytes();
    send_bytes(id, message, expect)
}

/// Sends the message `build` makes for the next message id. `expect` records the id
/// first: CEF can answer inside the call, before it returns. The shell is not borrowed
/// while CEF has it.
fn send_bytes(
    id: ContainerId,
    build: impl FnOnce(i32) -> Vec<u8>,
    expect: impl FnOnce(&mut SiteJob, i32),
) -> Result<(), String> {
    let (browser, n) = with_shell(|s| {
        let job = s.passwords.site_jobs.get_mut(&id)?;
        let n = job.next_message;
        job.next_message += 1;
        let browser = job.browser.clone()?;
        expect(job, n);
        Some((browser, n))
    })
    .ok_or("the hidden browser is gone")?;
    let host = browser.host().ok_or("the hidden browser has no host")?;
    let bytes = Zeroizing::new(build(n));
    if host.send_dev_tools_message(Some(&bytes)) != 1 {
        return Err("DevTools refused a message".into());
    }
    Ok(())
}

/// Records that the current origin's stage `stage` waits for message `n`.
fn awaiting(stage: Stage) -> impl FnOnce(&mut SiteJob, i32) {
    move |job, n| {
        if let Some(current) = job.current.as_mut() {
            current.stage = stage;
            current.awaiting = n;
        }
    }
}

/// Expects no answer worth acting on.
fn ignored(_: &mut SiteJob, _: i32) {}

fn fail(id: ContainerId, why: &str) {
    let kind = with_shell(|s| {
        s.passwords
            .site_jobs
            .get(&id)
            .map(|j| matches!(j.kind, Kind::Restore))
    });
    match kind {
        Some(true) => restore_failed(id, why),
        Some(false) => {
            eprintln!("error: the site data of container {id} cannot be exported: {why}");
            let Some(mut job) = with_shell(|s| s.passwords.site_jobs.remove(&id)) else {
                return;
            };
            let hidden = close_hidden(id, &mut job);
            close_browser(hidden);
            if let Kind::Export { then, .. } = job.kind {
                site_not_saved(id, "a site's data could not be read");
                if let Some(then) = then {
                    then();
                }
            }
        }
        None => {}
    }
}

/// CEF created the hidden browser of container `id`: its DevTools are prepared.
fn browser_created(id: ContainerId, generation: u32, browser: Browser) {
    let current = with_shell(|s| {
        s.passwords
            .site_jobs
            .get(&id)
            .is_some_and(|j| j.generation == generation)
    });
    if !current {
        // A job that ended before its browser came: its view was removed already, and
        // the browser goes too.
        if let Some(host) = browser.host() {
            host.close_browser(1);
        }
        return;
    }
    let registration = browser.host().and_then(|h| {
        h.add_dev_tools_message_observer(Some(&mut SiteDataObserver::new(id, generation)))
    });
    let Some(registration) = registration else {
        with_shell(|s| {
            if let Some(job) = s.passwords.site_jobs.get_mut(&id) {
                job.browser = Some(browser.clone());
            }
        });
        fail(id, "cannot follow the hidden browser's DevTools");
        return;
    };
    with_shell(|s| {
        if let Some(job) = s.passwords.site_jobs.get_mut(&id) {
            job.browser = Some(browser);
            job._registration = Some(registration);
        }
    });
    for (method, params) in SETUP {
        if let Err(e) = send(id, method, params, |job, n| job.setup.push(n)) {
            fail(id, &e);
            return;
        }
    }
}

/// Starts the next origin, or ends the job.
fn next_origin(id: ContainerId) {
    enum Next {
        Wait,
        Origin(Origin, Option<Zeroizing<Vec<u8>>>),
        Finish,
        GiveUp(Why),
    }
    let next = with_shell(|s| {
        let closing = s
            .passwords
            .sealed
            .get(&id)
            .is_some_and(|x| !x.closing.is_empty());
        let job = s.passwords.site_jobs.get_mut(&id)?;
        if !job.setup.is_empty() || job.current.is_some() || job.browser.is_none() {
            return Some(Next::Wait);
        }
        let elapsed = u64::try_from(job.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Some(match &job.kind {
            Kind::Export {
                kept, too_large, ..
            } => {
                // The container's tabs close first, so no page writes while it is read.
                if closing {
                    return Some(Next::Wait);
                }
                let kept = if too_large.load(Ordering::Acquire) {
                    usize::MAX
                } else {
                    kept.load(Ordering::Acquire)
                };
                match site::next_step(elapsed, job.deadline_ms, job.queue.len(), kept) {
                    Step::Next => match job.queue.pop_front() {
                        Some((origin, data)) => Next::Origin(origin, data),
                        None => Next::Finish,
                    },
                    Step::Finish => Next::Finish,
                    Step::GiveUp(why) => Next::GiveUp(why),
                }
            }
            Kind::Restore => {
                if elapsed >= job.deadline_ms {
                    Next::GiveUp(Why::Deadline)
                } else {
                    match job.queue.pop_front() {
                        Some((origin, data)) => Next::Origin(origin, data),
                        None => Next::Finish,
                    }
                }
            }
        })
    });
    match next {
        None | Some(Next::Wait) => {}
        Some(Next::GiveUp(why)) => give_up(id, why),
        Some(Next::Finish) => finish(id),
        Some(Next::Origin(origin, data)) => {
            if let Err(e) = start_origin(id, origin, data) {
                fail(id, &e);
            }
        }
    }
}

/// Every origin was exported or restored.
fn finish(id: ContainerId) {
    let export = with_shell(|s| {
        let job = s.passwords.site_jobs.get_mut(&id)?;
        let hidden = close_hidden(id, job);
        match &mut job.kind {
            Kind::Export { parser, .. } => Some((true, parser.take(), hidden)),
            Kind::Restore => Some((false, None, hidden)),
        }
    });
    let Some((is_export, parser, hidden)) = export else {
        return;
    };
    close_browser(hidden);
    if !is_export {
        restore_done(id);
        return;
    }
    // The parsing thread answers through `export_parsed`.
    if parser.is_none_or(|p| p.send(Parse::Finish).is_err()) {
        fail(id, "the site data's parsing thread stopped");
    }
}

/// Sends the hidden browser of `id` to the internal document of `origin`.
fn start_origin(
    id: ContainerId,
    origin: Origin,
    data: Option<Zeroizing<Vec<u8>>>,
) -> Result<(), String> {
    let nonce = random_hex()?;
    let kind = if data.is_some() { "restore" } else { "export" };
    let url = format!("{origin}{}", site::internal_path(kind, &random_hex()?));
    with_shell(|s| {
        if let Some(job) = s.passwords.site_jobs.get_mut(&id) {
            job.current = Some(Current {
                origin,
                data,
                url: url.clone(),
                nonce,
                stage: Stage::Navigate,
                served: false,
                loader: None,
                loaded: Vec::new(),
                world: None,
                awaiting: 0,
            });
        }
    });
    let params = serde_json::json!({ "url": url }).to_string();
    send(id, "Page.navigate", &params, awaiting(Stage::Navigate))?;
    Ok(())
}

/// Moves the current origin of `id` to `stage`, sending `method` with `params`.
fn step(id: ContainerId, stage: Stage, method: &str, params: &str) {
    if let Err(e) = send(id, method, params, awaiting(stage)) {
        fail(id, &e);
    }
}

/// The navigation committed and the internal document loaded: the frame is checked.
fn check_loaded(id: ContainerId) {
    let ready = with_shell(|s| {
        let current = s.passwords.site_jobs.get(&id)?.current.as_ref()?;
        let loaded = current
            .loader
            .as_ref()
            .is_some_and(|l| current.loaded.contains(l));
        Some(current.stage == Stage::Navigate && current.awaiting == 0 && current.served && loaded)
    });
    if ready == Some(true) {
        step(id, Stage::Frame, "Page.getFrameTree", "{}");
    }
}

/// A DevTools command of the hidden browser of `id` was answered.
fn method_result(
    id: ContainerId,
    generation: u32,
    message: i32,
    success: bool,
    result: Zeroizing<Vec<u8>>,
) {
    let found = with_shell(|s| {
        let job = s
            .passwords
            .site_jobs
            .get_mut(&id)
            .filter(|j| j.generation == generation)?;
        if let Some(at) = job.setup.iter().position(|&n| n == message) {
            job.setup.remove(at);
            return Some(None);
        }
        let current = job.current.as_mut().filter(|c| c.awaiting == message)?;
        current.awaiting = 0;
        Some(Some(current.stage))
    });
    let stage = match found {
        None => return,
        Some(None) => {
            if success {
                next_origin(id);
            } else {
                fail(id, "DevTools could not prepare the hidden browser");
            }
            return;
        }
        Some(Some(stage)) => stage,
    };
    if !success {
        fail(id, &format!("DevTools failed at {stage:?}"));
        return;
    }
    // Every answer but the export's own is small; the export's is not parsed here.
    if stage == Stage::Run {
        run_answered(id, result);
        return;
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&result) else {
        fail(id, "DevTools answered something that is not JSON");
        return;
    };
    match stage {
        Stage::Navigate => {
            if value.get("errorText").is_some() {
                fail(id, "the internal document did not load");
                return;
            }
            let loader = value["loaderId"].as_str().map(str::to_string);
            with_shell(|s| {
                if let Some(current) = s
                    .passwords
                    .site_jobs
                    .get_mut(&id)
                    .and_then(|j| j.current.as_mut())
                {
                    current.loader = loader;
                }
            });
            check_loaded(id);
        }
        Stage::Frame => {
            let frame = &value["frameTree"]["frame"];
            let checked = with_shell(|s| {
                let current = s.passwords.site_jobs.get(&id)?.current.as_ref()?;
                let ours = frame["url"].as_str() == Some(current.url.as_str())
                    && frame["securityOrigin"].as_str()
                        == Some(current.origin.to_string().as_str());
                Some(ours)
            });
            let Some(frame_id) = frame["id"].as_str().filter(|_| checked == Some(true)) else {
                fail(id, "the hidden browser is not at the internal document");
                return;
            };
            let params = serde_json::json!({
                "frameId": frame_id,
                "worldName": WORLD,
                "grantUniveralAccess": false,
            })
            .to_string();
            step(id, Stage::World, "Page.createIsolatedWorld", &params);
        }
        Stage::World => {
            let Some(context) = value["executionContextId"].as_i64() else {
                fail(id, "no isolated world was created");
                return;
            };
            with_shell(|s| {
                if let Some(current) = s
                    .passwords
                    .site_jobs
                    .get_mut(&id)
                    .and_then(|j| j.current.as_mut())
                {
                    current.world = Some(context);
                }
            });
            let params = serde_json::json!({
                "expression": "JSON.stringify([document.querySelector('meta[name=nl-nonce]')?.content ?? null, location.origin, document.scripts.length])",
                "contextId": context,
                "returnByValue": true,
            })
            .to_string();
            step(id, Stage::Check, "Runtime.evaluate", &params);
        }
        Stage::Check => {
            let seen = value["result"]["value"]
                .as_str()
                .and_then(|v| serde_json::from_str::<serde_json::Value>(v).ok());
            let ok = with_shell(|s| {
                let current = s.passwords.site_jobs.get(&id)?.current.as_ref()?;
                let seen = seen.as_ref()?;
                Some(
                    seen[0].as_str() == Some(current.nonce.as_str())
                        && seen[1].as_str() == Some(current.origin.to_string().as_str())
                        && seen[2].as_u64() == Some(0),
                )
            });
            if ok != Some(true) {
                // Another document answered (a site's service worker, say): nothing of
                // the container's data is passed to it.
                fail(id, "the internal document is not the browser's own");
                return;
            }
            run_codec(id);
        }
        Stage::Run => {}
    }
}

/// Runs the codec in the checked isolated world of the current origin.
fn run_codec(id: ContainerId) {
    let found = with_shell(|s| {
        let job = s.passwords.site_jobs.get_mut(&id)?;
        let budget = match &job.kind {
            Kind::Export { kept, .. } => Some(site::budget_for_next(kept.load(Ordering::Acquire))),
            Kind::Restore => None,
        };
        let current = job.current.as_mut()?;
        current.stage = Stage::Run;
        Some((
            current.world?,
            current.origin.to_string(),
            current.data.take(),
            budget,
        ))
    });
    let Some((world, origin, data, budget)) = found else {
        fail(id, "the isolated world is gone");
        return;
    };
    // The codec, the origin and the data are arguments, never source text built from
    // data. The data (checked JSON) is passed as is, as the argument's value.
    let head = serde_json::json!({
        "executionContextId": world,
        "functionDeclaration": site::CODEC,
        "awaitPromise": true,
        "returnByValue": true,
    })
    .to_string();
    let head = head.strip_suffix('}').unwrap_or(&head).to_string();
    let mode = if data.is_some() { "restore" } else { "export" };
    let origin = serde_json::Value::from(origin).to_string();
    let sent = send_bytes(
        id,
        move |n| {
            let mut out =
                Vec::with_capacity(256 + head.len() + data.as_ref().map_or(0, |d| d.len()));
            out.extend_from_slice(
                format!(r#"{{"id":{n},"method":"Runtime.callFunctionOn","params":"#).as_bytes(),
            );
            out.extend_from_slice(head.as_bytes());
            out.extend_from_slice(
                format!(r#","arguments":[{{"value":"{mode}"}},{{"value":{origin}}},{{"value":"#)
                    .as_bytes(),
            );
            match &data {
                Some(data) => out.extend_from_slice(data),
                None => out.extend_from_slice(budget.unwrap_or(0).to_string().as_bytes()),
            }
            out.extend_from_slice(b"}]}}");
            out
        },
        awaiting(Stage::Run),
    );
    if let Err(e) = sent {
        fail(id, &e);
    }
}

/// The codec answered for the current origin of `id`.
fn run_answered(id: ContainerId, result: Zeroizing<Vec<u8>>) {
    let found = with_shell(|s| {
        let job = s.passwords.site_jobs.get_mut(&id)?;
        let current = job.current.take()?;
        let parser = match &job.kind {
            Kind::Export { parser, .. } => Some(parser.clone()?),
            Kind::Restore => None,
        };
        Some((current.origin, parser))
    });
    let Some((origin, parser)) = found else {
        return;
    };
    match parser {
        // Parsed on the parsing thread, labelled with the origin of the document the
        // browser created, never with anything the page returned.
        Some(parser) => {
            if parser.send(Parse::Origin(origin, result)).is_err() {
                fail(id, "the site data's parsing thread stopped");
                return;
            }
        }
        None => {
            let threw = serde_json::from_slice::<serde_json::Value>(&result)
                .map_or(true, |v| v.get("exceptionDetails").is_some());
            if threw {
                fail(id, "a site's storage refused its data");
                return;
            }
        }
    }
    next_origin(id);
}

/// A DevTools event of the hidden browser of `id`.
fn devtools_event(id: ContainerId, generation: u32, method: &str, params: &[u8]) {
    let current = with_shell(|s| {
        s.passwords
            .site_jobs
            .get(&id)
            .is_some_and(|j| j.generation == generation)
    });
    if !current {
        return;
    }
    match method {
        "Fetch.requestPaused" => {
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(params) else {
                return;
            };
            let Some(request) = value["requestId"].as_str().map(str::to_string) else {
                return;
            };
            let url = value["request"]["url"].as_str().unwrap_or_default();
            let document = value["resourceType"].as_str() == Some("Document");
            let nonce = with_shell(|s| {
                let current = s.passwords.site_jobs.get_mut(&id)?.current.as_mut()?;
                if current.served || !document || url != current.url {
                    return None;
                }
                current.served = true;
                Some(current.nonce.clone())
            });
            let result = match nonce {
                Some(nonce) => {
                    let headers: Vec<serde_json::Value> = site::INTERNAL_HEADERS
                        .iter()
                        .map(|(name, value)| serde_json::json!({ "name": name, "value": value }))
                        .collect();
                    let params = serde_json::json!({
                        "requestId": request,
                        "responseCode": 200,
                        "responseHeaders": headers,
                        "body": site::base64(site::internal_document(&nonce).as_bytes()),
                    })
                    .to_string();
                    send(id, "Fetch.fulfillRequest", &params, ignored)
                }
                // Anything else the hidden browser asks for never reaches the network.
                None => {
                    let params = serde_json::json!({ "requestId": request, "errorReason": "BlockedByClient" }).to_string();
                    send(id, "Fetch.failRequest", &params, ignored)
                }
            };
            if let Err(e) = result {
                fail(id, &e);
            }
        }
        "Page.lifecycleEvent" => {
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(params) else {
                return;
            };
            if value["name"].as_str() != Some("load") {
                return;
            }
            let Some(loader) = value["loaderId"].as_str().map(str::to_string) else {
                return;
            };
            with_shell(|s| {
                if let Some(current) = s
                    .passwords
                    .site_jobs
                    .get_mut(&id)
                    .and_then(|j| j.current.as_mut())
                    && current.stage == Stage::Navigate
                {
                    current.loaded.push(loader);
                }
            });
            check_loaded(id);
        }
        _ => {}
    }
}

/// A tab browser closed: an export that waited for its container's tabs to close may
/// go on.
pub(in crate::shell) fn tab_browser_closed(browser: i32) {
    let ids: Vec<ContainerId> = with_shell(|s| {
        s.passwords
            .sealed
            .iter_mut()
            .filter_map(|(id, sealed)| {
                (sealed.closing.remove(&browser) && sealed.closing.is_empty()).then_some(*id)
            })
            .collect()
    });
    for id in ids {
        next_origin(id);
    }
}

wrap_task! {
    struct SiteJobDeadlineTask {
        container: ContainerId,
        generation: u32,
    }

    impl Task {
        fn execute(&self) {
            let late = with_shell(|s| {
                s.passwords
                    .site_jobs
                    .get(&self.container)
                    .is_some_and(|j| j.generation == self.generation)
            });
            if late {
                give_up(self.container, Why::Deadline);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The hidden browser's view and handlers
// ---------------------------------------------------------------------------

wrap_dev_tools_message_observer! {
    struct SiteDataObserver {
        container: ContainerId,
        generation: u32,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            // Copied at once: the answer may hold site data.
            let result = Zeroizing::new(result.unwrap_or_default().to_vec());
            post_answer(self.container, self.generation, Answer::Result { message: message_id, success: success == 1, result });
        }

        fn on_dev_tools_event(&self, _browser: Option<&mut Browser>, method: Option<&CefString>, params: Option<&[u8]>) {
            let method = method.map(|m| m.to_string()).unwrap_or_default();
            let params = params.unwrap_or_default().to_vec();
            post_answer(self.container, self.generation, Answer::Event { method, params });
        }
    }
}

/// What the hidden browser's DevTools said, handled in a task of its own.
enum Answer {
    Result {
        message: i32,
        success: bool,
        result: Zeroizing<Vec<u8>>,
    },
    Event {
        method: String,
        params: Vec<u8>,
    },
}

/// Hands `answer` to a posted task. CEF calls the observer while it walks its list of
/// DevTools observers, and a command sent from there (the next step of a job) can make
/// Chromium notify that list again before the walk ends: re-entering it fails
/// Chromium's `ObserverList` re-entrancy check, which aborts the browser in a libcef
/// that is not an official build. Tasks keep the order in which they were posted.
fn post_answer(container: ContainerId, generation: u32, answer: Answer) {
    let mut task = SiteAnswerTask::new(container, generation, Arc::new(Mutex::new(Some(answer))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post an answer about a container's site data");
        fail(
            container,
            "cannot hand on the hidden browser's DevTools answer",
        );
    }
}

wrap_task! {
    struct SiteAnswerTask {
        container: ContainerId,
        generation: u32,
        // Taken once by `execute`.
        answer: Arc<Mutex<Option<Answer>>>,
    }

    impl Task {
        fn execute(&self) {
            let answer = self.answer.lock().ok().and_then(|mut a| a.take());
            match answer {
                Some(Answer::Result { message, success, result }) => {
                    method_result(self.container, self.generation, message, success, result);
                }
                Some(Answer::Event { method, params }) => {
                    devtools_event(self.container, self.generation, &method, &params);
                }
                None => {}
            }
        }
    }
}

wrap_browser_view_delegate! {
    struct SiteDataViewDelegate {
        container: ContainerId,
        generation: u32,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1, height: 1 }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                browser_created(self.container, self.generation, browser.clone());
            }
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_client! {
    struct SiteDataClient {
        container: ContainerId,
        generation: u32,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SiteDataLifeSpanHandler::new(self.container, self.generation))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(SiteDataRequestHandler::new(self.container, self.generation))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(SiteDataDisplayHandler::new())
        }
    }
}

wrap_life_span_handler! {
    struct SiteDataLifeSpanHandler {
        container: ContainerId,
        generation: u32,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            _target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // The internal document opens nothing.
            1
        }

        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            OPEN_BROWSERS.fetch_add(1, Ordering::SeqCst);
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // Handled: its view leaves the window in a posted task; returning 0 would
            // close the whole window (CEF Views).
            let mut task = DetachHiddenTask::new(self.container, self.generation);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot schedule removing a hidden browser's view");
            }
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            browser_closed();
        }
    }
}

wrap_task! {
    struct DetachHiddenTask {
        container: ContainerId,
        generation: u32,
    }

    impl Task {
        fn execute(&self) {
            detach_hidden(self.container, self.generation);
        }
    }
}

/// Removes the view of a closing hidden browser from the window. A browser that closes
/// while its job runs (the window is closing) takes its view from the job.
fn detach_hidden(id: ContainerId, generation: u32) {
    let view = with_shell(|s| {
        s.passwords
            .closed_hidden
            .iter()
            .position(|(c, g, _)| *c == id && *g == generation)
            .map(|at| s.passwords.closed_hidden.remove(at).2)
            .or_else(|| {
                let job = s.passwords.site_jobs.get_mut(&id)?;
                (job.generation == generation)
                    .then(|| job.view.take())
                    .flatten()
            })
    });
    if let Some(view) = view {
        remove_hidden_view(&view);
    }
}

/// Takes a hidden browser's view out of the page area it was added to, in whichever
/// window that is.
fn remove_hidden_view(view: &BrowserView) {
    let mut view = View::from(view);
    if let Some(panel) = view.parent_view().and_then(|p| p.as_panel()) {
        panel.remove_child_view(Some(&mut view));
    }
}

wrap_request_handler! {
    struct SiteDataRequestHandler {
        container: ContainerId,
        generation: u32,
    }

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            // Only the address it was sent to (and the blank page it starts on).
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            let expected = with_shell(|s| {
                let job = s.passwords.site_jobs.get(&self.container).filter(|j| j.generation == self.generation)?;
                Some(job.current.as_ref().is_some_and(|c| c.url == url))
            });
            if url == "about:blank" || expected == Some(true) {
                return 0;
            }
            eprintln!("warning: blocked a navigation of a hidden browser");
            1
        }
    }
}

wrap_display_handler! {
    struct SiteDataDisplayHandler {}

    impl DisplayHandler {
        // Nothing of the internal document reaches the log.
        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            _message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: i32,
        ) -> i32 {
            1
        }
    }
}
