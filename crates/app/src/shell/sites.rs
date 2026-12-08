//! Settings, Sites: the sites a context keeps data for, one site in detail, and deleting
//! and choosing what they keep (`security::site_data` holds the rules).
//!
//! A listing reads three things of one context, then measures storage:
//! - its cookie jar, through CEF's cookie manager (names and attributes, never values;
//!   see `cookies`);
//! - for a context on disk, Chromium's quota database and IndexedDB folder, on a thread
//!   of its own, for the origins that keep storage (Chromium has no API that lists
//!   them);
//! - then `Storage.getUsageAndQuota` for every origin it can name, through DevTools of a
//!   browser in the context: the UI page's for the profile's own session (it is in the
//!   global context), a tab of the container otherwise. A container with no open tab
//!   is listed with its cookies and permissions; its storage is said to be unmeasured.
//!
//! The UI page names sites by the registrable domain the listing gave it, cookies by
//! their position in the detail, and origins by those the detail lists; the browser
//! checks each against its own listing, so a command can never reach data the user was
//! not shown. Private sessions are never listed, and a protected container only while
//! it is open: its listing is dropped when it locks (`sites_session_ended`).
//!
//! DevTools answers arrive on the UI thread, sometimes inside the call that sent the
//! request; each is handled in a posted task, by which time its id is recorded. Nothing
//! of an answer is logged: it describes the user's sites.

use super::*;
use crate::security::site_data::{
    self, Bucket, Change, ContextState, CookieRecord, Gathered, ListedContext, PermissionState,
    SiteContext, SiteDetail, SiteSummary,
};
use crate::ui::commands::SitesAction;

/// How long a listing or a clearing may wait for DevTools before it ends with what it
/// has, in ms.
const JOB_DEADLINE_MS: i64 = 20_000;

/// Most buckets read from the quota database.
const MAX_BUCKETS: usize = 5_000;

/// What the Sites settings show and the work in progress.
#[derive(Default)]
pub(super) struct Sites {
    /// The permissions the user blocks for every site (saved in `settings.json`).
    pub(super) blocked: Vec<Permission>,
    /// The context listed, while the settings show it.
    context: Option<SiteContext>,
    /// Counts listings and clearings: answers of an older one are ignored.
    generation: u32,
    job: Option<Job>,
    listing: Option<Listing>,
    /// The site shown in detail, and the cookies its detail lists (entry `i` is the
    /// cookie the page names by `i`).
    detail: Option<String>,
    detail_cookies: Vec<CookieFields>,
    /// What the last clearing did, or why it failed.
    notice: Option<String>,
    error: Option<String>,
    /// Waiting for the context of a plain container to open.
    opening: bool,
}

/// A context's listing: what was read, and the list made of it.
struct Listing {
    context: SiteContext,
    gathered: Gathered,
    sites: Vec<SiteSummary>,
    /// Why storage was not measured, when it was not.
    unmeasured: Option<String>,
    /// Origins not measured: over the limit, or DevTools did not answer in time.
    left_out: usize,
    /// Cookies in the jar that were not read (over the limit).
    cookies_left_out: usize,
    /// What could not be read from the disk, if anything.
    disk_error: Option<String>,
}

/// A listing or a clearing in progress.
struct Job {
    generation: u32,
    context: SiteContext,
    kind: JobKind,
    /// The browser DevTools are asked through, and the observer of its answers.
    endpoint: Option<Browser>,
    _registration: Option<Registration>,
    /// DevTools requests not answered yet: the origin each measures, or none.
    pending: HashMap<i32, Option<String>>,
    /// The cookie jar is still being visited.
    cookies_pending: bool,
}

enum JobKind {
    Read {
        cookies: Vec<CookieRecord>,
        cookies_total: usize,
        disk_pending: bool,
        buckets: Vec<Bucket>,
        disk_origins: Vec<String>,
        disk_error: Option<String>,
        storage: std::collections::BTreeMap<String, StorageUse>,
        left_out: usize,
        unmeasured: Option<String>,
        measuring: bool,
    },
    Clear {
        /// What the notice says once done: "Deleted the data of example.com".
        done: String,
        failures: Vec<String>,
    },
}

/// What the Sites settings draw. It never holds a cookie value.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSites {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"sites\""))]
    kind: &'static str,
    contexts: Vec<ListedContext>,
    context: Option<SiteContext>,
    /// A listing or clearing runs; the list shown is the last one.
    busy: bool,
    /// Waiting for a container's context to open.
    opening: bool,
    /// The listing shown, absent until the first one is done.
    listed: Option<UiListing>,
    detail: Option<UiDetail>,
    notice: Option<String>,
    error: Option<String>,
    /// Counts listings: a page waiting for a fresh one compares it.
    generation: u32,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiListing {
    context: SiteContext,
    sites: Vec<UiSite>,
    unmeasured: Option<String>,
    left_out: u32,
    cookies_left_out: u32,
    disk_error: Option<String>,
}

/// A site of the list, with the favicon of a tab showing it, when one does.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSite {
    #[serde(flatten)]
    summary: SiteSummary,
    favicon: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiDetail {
    #[serde(flatten)]
    detail: SiteDetail,
    favicon: Option<String>,
    /// Storage was measured; otherwise `unmeasured` of the listing says why.
    measured: bool,
}

/// Asks the UI page to show a settings category.
#[derive(Serialize)]
struct UiCategory {
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'static str,
}

/// Carries out a Sites command.
pub(super) fn run_sites(w: WindowId, action: SitesAction) -> Result<(), String> {
    match action {
        SitesAction::List { context: None } => {
            // The page opened: what the lock card chose is kept and already listed.
            let chosen = with_shell(|s| s.sites.context.is_some());
            if chosen {
                push_sites();
            } else {
                with_shell(|s| s.sites.context = Some(SiteContext::Default));
                start_listing();
            }
            Ok(())
        }
        SitesAction::List {
            context: Some(context),
        } => {
            with_shell(|s| {
                if s.sites.context != Some(context) {
                    s.sites.detail = None;
                    s.sites.detail_cookies.clear();
                    s.sites.listing = None;
                }
                s.sites.context = Some(context);
                s.sites.notice = None;
                s.sites.error = None;
            });
            start_listing();
            Ok(())
        }
        SitesAction::Show { site } => show_site(site),
        SitesAction::Close => {
            close_sites();
            Ok(())
        }
        SitesAction::DeleteCookie { index } => delete_cookie(index),
        SitesAction::ClearSite { site, permissions } => clear_site(&site, permissions),
        SitesAction::ClearAll => clear_all(),
        SitesAction::SetPermission {
            origin,
            permission,
            state,
        } => set_permission(&origin, permission, state),
        SitesAction::Reload { site } => reload_site(&site),
        SitesAction::SetDefault { permission, block } => set_default(permission, block),
        SitesAction::FromCard { card } => from_card(w, card),
    }
}

/// The settings closed: the listing and what the page was shown are dropped.
fn close_sites() {
    with_shell(|s| {
        let blocked = std::mem::take(&mut s.sites.blocked);
        s.sites = Sites {
            blocked,
            generation: s.sites.generation.wrapping_add(1),
            ..Sites::default()
        };
    });
}

/// The contexts the settings list.
fn contexts(s: &Shell) -> Vec<ListedContext> {
    site_data::listed_contexts(s.containers.list(), |session| {
        session == Session::Default || s.ready.contains(&session)
    })
}

/// Sends what the Sites settings draw to every window's UI page.
fn push_sites() {
    let message = with_shell(|s| {
        let favicon = |site: &str| {
            s.entries.values().find_map(|e| {
                let origin = sitecard::site_address(&e.url)?.origin?;
                (site_data::site_of_origin(&origin).as_deref() == Some(site))
                    .then(|| e.favicon.clone())
                    .flatten()
            })
        };
        let sites = &s.sites;
        let listed = sites.listing.as_ref().map(|l| UiListing {
            context: l.context,
            sites: l
                .sites
                .iter()
                .map(|summary| UiSite {
                    favicon: favicon(&summary.site),
                    summary: summary.clone(),
                })
                .collect(),
            unmeasured: l.unmeasured.clone(),
            left_out: u32::try_from(l.left_out).unwrap_or(u32::MAX),
            cookies_left_out: u32::try_from(l.cookies_left_out).unwrap_or(u32::MAX),
            disk_error: l.disk_error.clone(),
        });
        let detail = sites.detail.as_ref().and_then(|site| {
            let listing = sites.listing.as_ref()?;
            let (detail, _) = site_data::detail(&listing.gathered, site, &sites.blocked)?;
            Some(UiDetail {
                favicon: favicon(site),
                detail,
                measured: listing.unmeasured.is_none(),
            })
        });
        UiSites {
            kind: "sites",
            contexts: contexts(s),
            context: sites.context,
            busy: sites.job.is_some(),
            opening: sites.opening,
            listed,
            detail,
            notice: sites.notice.clone(),
            error: sites.error.clone(),
            generation: sites.generation,
        }
    });
    broadcast(&message);
}

/// Shows `site` of the listing in detail (or the list again).
fn show_site(site: Option<String>) -> Result<(), String> {
    let found = with_shell(|s| {
        let Some(site) = site else {
            s.sites.detail = None;
            s.sites.detail_cookies.clear();
            return Ok(());
        };
        let listing = s.sites.listing.as_ref().ok_or("no sites are listed")?;
        let (_, cookies) = site_data::detail(&listing.gathered, &site, &s.sites.blocked)
            .ok_or_else(|| format!("{site} is not among the sites listed"))?;
        s.sites.detail = Some(site);
        s.sites.detail_cookies = cookies;
        s.sites.notice = None;
        Ok::<_, String>(())
    });
    found?;
    push_sites();
    Ok(())
}

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

/// The request context of `context` if it is open and ready.
fn ready_context(context: SiteContext) -> Option<RequestContext> {
    match context {
        SiteContext::Default => request_context_get_global_context(),
        SiteContext::Container { .. } => with_shell(|s| {
            let session = context.session();
            s.ready
                .contains(&session)
                .then(|| s.contexts.get(&session).cloned())
                .flatten()
        }),
    }
}

/// Starts listing the chosen context; a clearing in progress lists it when done.
fn start_listing() {
    let Some(context) = with_shell(|s| s.sites.context) else {
        return;
    };
    let clearing = with_shell(|s| {
        s.sites
            .job
            .as_ref()
            .is_some_and(|j| matches!(j.kind, JobKind::Clear { .. }))
    });
    if clearing {
        return push_sites();
    }
    let state = with_shell(|s| {
        contexts(s)
            .into_iter()
            .find(|c| c.context == context)
            .map(|c| c.state)
    });
    match state {
        None => {
            with_shell(|s| {
                s.sites.context = None;
                s.sites.listing = None;
                s.sites.error = Some("That container no longer exists".to_string());
            });
            return push_sites();
        }
        Some(ContextState::Sealed) => {
            with_shell(|s| {
                s.sites.job = None;
                s.sites.listing = None;
                s.sites.opening = false;
            });
            return push_sites();
        }
        Some(ContextState::Closed) => {
            // A plain container keeps its data on disk in plain form: opening its context
            // to read it reveals nothing that is not there already.
            with_shell(|s| s.sites.opening = true);
            match session_context(context.session()) {
                Ok(SessionContext::Ready(_) | SessionContext::Global) => {}
                Ok(SessionContext::Preparing) => return push_sites(),
                Err(e) => {
                    with_shell(|s| {
                        s.sites.opening = false;
                        s.sites.error = Some(format!("The container cannot be opened: {e}"));
                    });
                    return push_sites();
                }
            }
        }
        Some(ContextState::Open) => {}
    }
    with_shell(|s| s.sites.opening = false);
    let Some(request_context) = ready_context(context) else {
        with_shell(|s| s.sites.error = Some("The container is not open".to_string()));
        return push_sites();
    };
    let generation = with_shell(|s| {
        s.sites.generation = s.sites.generation.wrapping_add(1);
        let generation = s.sites.generation;
        s.sites.job = Some(Job {
            generation,
            context,
            kind: JobKind::Read {
                cookies: Vec::new(),
                cookies_total: 0,
                disk_pending: false,
                buckets: Vec::new(),
                disk_origins: Vec::new(),
                disk_error: None,
                storage: Default::default(),
                left_out: 0,
                unmeasured: None,
                measuring: false,
            },
            endpoint: None,
            _registration: None,
            pending: HashMap::new(),
            cookies_pending: true,
        });
        generation
    });
    schedule(SitesDeadlineTask::new(generation), JOB_DEADLINE_MS);
    push_sites();
    // On disk: the profile's own directory, or a plain (or "passwords") container's.
    let dir = CefString::from(&request_context.cache_path()).to_string();
    if !dir.is_empty() {
        with_shell(|s| {
            if let Some(JobKind::Read { disk_pending, .. }) =
                s.sites.job.as_mut().map(|j| &mut j.kind)
            {
                *disk_pending = true;
            }
        });
        read_disk(generation, std::path::PathBuf::from(dir));
    }
    if let Err(e) = visit_jar(&request_context, generation, Filter::Read) {
        with_shell(|s| {
            s.sites.error = Some(format!("The cookies cannot be read: {e}"));
            if let Some(job) = s.sites.job.as_mut().filter(|j| j.generation == generation) {
                job.cookies_pending = false;
            }
        });
        read_progress(generation);
    }
}

/// Reads, on a thread of its own, the origins Chromium's files in `dir` name: the quota
/// database's buckets and the IndexedDB folders. Both are read only; nothing of a value
/// is in them.
fn read_disk(generation: u32, dir: std::path::PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("site-list".into())
        .spawn(move || {
            let found = disk_origins(&dir);
            let mut task = DiskReadTask::new(generation, Arc::new(Mutex::new(Some(found))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post the origins read from a profile directory");
            }
        });
    if let Err(e) = spawned {
        disk_read(
            generation,
            DiskFound {
                buckets: Vec::new(),
                origins: Vec::new(),
                error: Some(format!("cannot start reading the profile directory: {e}")),
            },
        );
    }
}

/// What the profile directory names.
struct DiskFound {
    buckets: Vec<Bucket>,
    origins: Vec<String>,
    error: Option<String>,
}

/// Reads the quota database and the IndexedDB folder of the context directory `dir`.
/// Runs off the UI thread.
fn disk_origins(dir: &std::path::Path) -> DiskFound {
    let mut errors = Vec::new();
    let quota = dir.join("WebStorage").join("QuotaManager");
    let buckets = match read_buckets(&quota) {
        Ok(buckets) => buckets,
        Err(e) => {
            errors.push(e);
            Vec::new()
        }
    };
    let mut origins = Vec::new();
    match std::fs::read_dir(dir.join("IndexedDB")) {
        Ok(entries) => {
            for entry in entries.flatten().take(MAX_BUCKETS) {
                if let Some(origin) = entry
                    .file_name()
                    .to_str()
                    .and_then(site_data::indexeddb_origin)
                {
                    origins.push(origin);
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => errors.push(format!(
            "cannot list {}: {e}",
            dir.join("IndexedDB").display()
        )),
    }
    DiskFound {
        buckets,
        origins,
        error: (!errors.is_empty()).then(|| errors.join("; ")),
    }
}

/// The buckets of the quota database at `file`, read whole into memory and opened
/// there read only (`import::db`): Chromium keeps it open, and nothing is written. A
/// missing database has none.
#[cfg(target_os = "linux")]
fn read_buckets(file: &std::path::Path) -> Result<Vec<Bucket>, String> {
    if !file.exists() {
        return Ok(Vec::new());
    }
    let name = "Chromium's quota database";
    let bytes = import::db::read_file(file, name).map_err(|e| e.to_string())?;
    let db = import::db::from_bytes(bytes, name).map_err(|e| e.to_string())?;
    let failed = |e: &dyn std::fmt::Display| format!("cannot read {name}: {e}");
    let mut statement = db
        .conn()
        .prepare("SELECT storage_key, last_accessed FROM buckets LIMIT ?1")
        .map_err(|e| failed(&e))?;
    let rows = statement
        .query_map([MAX_BUCKETS as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|e| failed(&e))?;
    let mut buckets = Vec::new();
    for row in rows {
        let (key, last_accessed) = row.map_err(|e| failed(&e))?;
        if let Some((origin, top_level_site)) = site_data::parse_storage_key(&key) {
            buckets.push(Bucket {
                key,
                origin,
                top_level_site,
                last_used: site_data::bucket_time(last_accessed),
            });
        }
    }
    Ok(buckets)
}

/// The buckets of the quota database: `import::db`, which opens it, exists only on
/// Linux, so elsewhere this fails and Settings › Sites says so.
#[cfg(not(target_os = "linux"))]
fn read_buckets(file: &std::path::Path) -> Result<Vec<Bucket>, String> {
    let _ = file;
    Err(format!(
        "reading Chromium's quota database is not supported on {}",
        std::env::consts::OS
    ))
}

wrap_task! {
    struct DiskReadTask {
        generation: u32,
        found: Arc<Mutex<Option<DiskFound>>>,
    }

    impl Task {
        fn execute(&self) {
            if let Some(found) = self.found.lock().ok().and_then(|mut f| f.take()) {
                disk_read(self.generation, found);
            }
        }
    }
}

fn disk_read(generation: u32, found: DiskFound) {
    with_shell(|s| {
        let Some(job) = s.sites.job.as_mut().filter(|j| j.generation == generation) else {
            return;
        };
        if let JobKind::Read {
            disk_pending,
            buckets,
            disk_origins,
            disk_error,
            ..
        } = &mut job.kind
        {
            *disk_pending = false;
            *buckets = found.buckets;
            *disk_origins = found.origins;
            if let Some(e) = &found.error {
                eprintln!(
                    "warning: {e}; sites that only keep storage may be missing from the list"
                );
            }
            *disk_error = found.error;
        }
    });
    read_progress(generation);
}

/// What a visit of a cookie jar does.
#[derive(Clone)]
enum Filter {
    /// Reads every cookie (names and attributes).
    Read,
    /// Deletes this one cookie.
    Exact(CookieFields),
    /// Deletes the cookies of a site.
    Site(String),
    /// Deletes every cookie.
    All,
}

/// Visits the jar of `context` for listing or clearing job `generation`; the job hears
/// of the end of the visit in `jar_visited`.
fn visit_jar(context: &RequestContext, generation: u32, filter: Filter) -> Result<(), String> {
    let manager = context
        .cookie_manager(None)
        .ok_or("the context has no cookie manager")?;
    let visit = Arc::new(JarVisit {
        generation,
        filter,
        found: Mutex::new(Vec::new()),
        total: AtomicUsize::new(0),
        started: AtomicBool::new(false),
    });
    let mut visitor = SitesCookieVisitor::new(visit.clone());
    if manager.visit_all_cookies(Some(&mut visitor)) != 1 {
        return Err("CEF refused to visit the cookies".to_string());
    }
    visit.started.store(true, Ordering::Release);
    Ok(())
}

/// One visit of a cookie jar. CEF calls the visitor once per cookie (or not at all for
/// an empty jar) and releases it when the visit is over; the last reference going away
/// reports the result.
struct JarVisit {
    generation: u32,
    filter: Filter,
    found: Mutex<Vec<CookieRecord>>,
    /// Cookies the visit matched: read or deleted.
    total: AtomicUsize,
    started: AtomicBool,
}

impl Drop for JarVisit {
    fn drop(&mut self) {
        if !*self.started.get_mut() {
            return;
        }
        let found = std::mem::take(self.found.get_mut().unwrap_or_else(|e| e.into_inner()));
        let total = *self.total.get_mut();
        let mut task =
            JarVisitedTask::new(self.generation, Arc::new(Mutex::new(Some((found, total)))));
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the end of a visit of a cookie jar");
        }
    }
}

wrap_cookie_visitor! {
    struct SitesCookieVisitor {
        visit: Arc<JarVisit>,
    }

    impl CookieVisitor {
        // Never reads `cookie.value`: names and attributes only.
        fn visit(&self, cookie: Option<&Cookie>, _count: i32, _total: i32, delete_cookie: Option<&mut i32>) -> i32 {
            let Some(cookie) = cookie else { return 1 };
            let domain = cookie.domain.to_string();
            let fields = || CookieFields {
                name: cookie.name.to_string(),
                domain: domain.clone(),
                path: cookie.path.to_string(),
                secure: cookie.secure == 1,
                http_only: cookie.httponly == 1,
                expires: (cookie.has_expires == 1)
                    .then(|| certificate::basetime_to_unix(cookie.expires.val))
                    .flatten(),
                same_site: *cookie.same_site.as_ref() as i32,
            };
            let delete = match &self.visit.filter {
                Filter::Read => {
                    self.visit.total.fetch_add(1, Ordering::Relaxed);
                    if let Ok(mut found) = self.visit.found.lock()
                        && found.len() < site_data::MAX_COOKIES_READ
                    {
                        found.push(CookieRecord {
                            fields: fields(),
                            last_access: certificate::basetime_to_unix(cookie.last_access.val),
                        });
                    }
                    false
                }
                Filter::Exact(only) => {
                    only.domain == domain && only.name == cookie.name.to_string() && only.path == cookie.path.to_string()
                }
                Filter::Site(site) => site_data::cookie_of_site(&domain, site),
                Filter::All => true,
            };
            if delete && let Some(flag) = delete_cookie {
                self.visit.total.fetch_add(1, Ordering::Relaxed);
                *flag = 1;
            }
            1
        }
    }
}

/// The cookies a jar visit kept and how many it saw.
type Visited = (Vec<CookieRecord>, usize);

wrap_task! {
    struct JarVisitedTask {
        generation: u32,
        result: Arc<Mutex<Option<Visited>>>,
    }

    impl Task {
        fn execute(&self) {
            if let Some((found, total)) = self.result.lock().ok().and_then(|mut r| r.take()) {
                jar_visited(self.generation, found, total);
            }
        }
    }
}

fn jar_visited(generation: u32, found: Vec<CookieRecord>, total: usize) {
    with_shell(|s| {
        let Some(job) = s.sites.job.as_mut().filter(|j| j.generation == generation) else {
            return;
        };
        job.cookies_pending = false;
        if let JobKind::Read {
            cookies,
            cookies_total,
            ..
        } = &mut job.kind
        {
            *cookies = found;
            *cookies_total = total;
        }
    });
    match with_shell(|s| {
        s.sites
            .job
            .as_ref()
            .filter(|j| j.generation == generation)
            .map(|j| matches!(j.kind, JobKind::Read { .. }))
    }) {
        Some(true) => read_progress(generation),
        Some(false) => clear_progress(generation),
        None => {}
    }
}

/// Moves listing `generation` on: once the jar and the disk are read, storage is
/// measured; once every origin answered, the listing is done.
fn read_progress(generation: u32) {
    enum Next {
        Measure(SiteContext, Vec<String>, usize),
        Finish,
        Wait,
    }
    let next = with_shell(|s| {
        let Some(job) = s.sites.job.as_ref().filter(|j| j.generation == generation) else {
            return Next::Wait;
        };
        let JobKind::Read {
            disk_pending,
            measuring,
            disk_origins,
            buckets,
            cookies,
            ..
        } = &job.kind
        else {
            return Next::Wait;
        };
        if job.cookies_pending || *disk_pending {
            return Next::Wait;
        }
        if *measuring {
            return if job.pending.is_empty() {
                Next::Finish
            } else {
                Next::Wait
            };
        }
        let session = job.context.session();
        let mut named: Vec<String> = s
            .site_permissions
            .of_session(session)
            .map(|d| d.origin.clone())
            .collect();
        named.extend(
            s.entries
                .values()
                .filter(|e| e.session == session)
                .map(|e| e.url.clone()),
        );
        named.extend(disk_origins.iter().cloned());
        named.extend(
            buckets
                .iter()
                .filter(|b| b.top_level_site.is_none())
                .map(|b| b.origin.clone()),
        );
        if let Session::Container { id } = session {
            named.extend(passwords::visited_origins(s, id));
        }
        if records_history(s, session) {
            named.extend(s.history.iter().map(|v| v.url.clone()));
        }
        // Tabs and history name pages: only their origins are measured.
        let named: Vec<String> = named
            .iter()
            .filter_map(|u| sitecard::site_address(u)?.origin)
            .collect();
        let (origins, left_out) =
            site_data::origins_to_measure(named.iter().map(String::as_str), cookies);
        Next::Measure(job.context, origins, left_out)
    });
    match next {
        Next::Wait => {}
        Next::Finish => finish_listing(generation),
        Next::Measure(context, origins, left_out) => {
            with_shell(|s| {
                if let Some(job) = s.sites.job.as_mut().filter(|j| j.generation == generation)
                    && let JobKind::Read { left_out: kept, .. } = &mut job.kind
                {
                    *kept = left_out;
                }
            });
            measure(generation, context, origins);
        }
    }
}

/// The browser DevTools are asked through for `context`: the UI page's for the
/// profile's own session, a tab's for a container. `None` when the container has no
/// tab with a page.
fn endpoint(context: SiteContext) -> Option<Browser> {
    with_shell(|s| match context {
        SiteContext::Default => {
            let w = s.focused_window().unwrap_or_default();
            s.win(w)
                .ui_browser
                .clone()
                .or_else(|| s.windows.values().find_map(|win| win.ui_browser.clone()))
        }
        SiteContext::Container { .. } => {
            let session = context.session();
            s.entries
                .values()
                .filter(|e| e.session == session && !e.discarding)
                .find_map(|e| e.browser.clone())
        }
    })
}

/// Follows the DevTools answers of `browser` for job `generation`.
fn follow(generation: u32, browser: &Browser) -> Result<(), String> {
    let registration = browser
        .host()
        .and_then(|h| h.add_dev_tools_message_observer(Some(&mut SitesObserver::new(generation))))
        .ok_or("DevTools of the browser cannot be followed")?;
    with_shell(|s| {
        if let Some(job) = s.sites.job.as_mut().filter(|j| j.generation == generation) {
            job.endpoint = Some(browser.clone());
            job._registration = Some(registration);
        }
    });
    Ok(())
}

/// Sends DevTools `method` with string parameters `params` through the job's browser;
/// the answer is expected under the returned id.
fn devtools(browser: &Browser, method: &str, params: &[(&str, &str)]) -> Option<i32> {
    let host = browser.host()?;
    let mut dict = dictionary_value_create();
    if let Some(d) = dict.as_mut() {
        for (key, value) in params {
            d.set_string(Some(&CefString::from(*key)), Some(&CefString::from(*value)));
        }
    }
    let id = host.execute_dev_tools_method(0, Some(&CefString::from(method)), dict.as_mut());
    (id != 0).then_some(id)
}

/// Asks for the storage use of `origins`.
fn measure(generation: u32, context: SiteContext, origins: Vec<String>) {
    let browser = endpoint(context);
    let followed = match &browser {
        Some(b) => follow(generation, b),
        None => Err(
            "No tab of this container is open, so its storage cannot be measured or deleted"
                .to_string(),
        ),
    };
    let mut asked = Vec::new();
    match (browser, followed) {
        (Some(browser), Ok(())) => {
            for origin in origins {
                if let Some(id) =
                    devtools(&browser, "Storage.getUsageAndQuota", &[("origin", &origin)])
                {
                    asked.push((id, origin));
                }
            }
            with_shell(|s| {
                if let Some(job) = s.sites.job.as_mut().filter(|j| j.generation == generation) {
                    job.pending
                        .extend(asked.into_iter().map(|(id, o)| (id, Some(o))));
                    if let JobKind::Read { measuring, .. } = &mut job.kind {
                        *measuring = true;
                    }
                }
            });
        }
        (_, Err(why)) => with_shell(|s| {
            if let Some(job) = s.sites.job.as_mut().filter(|j| j.generation == generation)
                && let JobKind::Read {
                    measuring,
                    unmeasured,
                    ..
                } = &mut job.kind
            {
                *measuring = true;
                *unmeasured = Some(why);
            }
        }),
        (None, Ok(())) => {}
    }
    read_progress(generation);
}

/// Ends listing `generation` with what it read and measured.
fn finish_listing(generation: u32) {
    let done = with_shell(|s| {
        let job = s.sites.job.take_if(|j| j.generation == generation)?;
        let JobKind::Read {
            cookies,
            cookies_total,
            buckets,
            disk_error,
            storage,
            mut left_out,
            unmeasured,
            ..
        } = job.kind
        else {
            return None;
        };
        // Origins whose answer did not come in time.
        left_out += job.pending.len();
        let session = job.context.session();
        let gathered = gathered_for(s, session, cookies, storage, buckets);
        let sites = site_data::summarize(&gathered);
        s.sites.listing = Some(Listing {
            context: job.context,
            sites,
            unmeasured,
            left_out,
            cookies_left_out: cookies_total.saturating_sub(gathered.cookies.len()),
            disk_error,
            gathered,
        });
        // The detail follows the new listing, or goes when its site has no data left.
        if let Some(site) = s.sites.detail.clone() {
            let listing = s.sites.listing.as_ref()?;
            match site_data::detail(&listing.gathered, &site, &s.sites.blocked) {
                Some((_, cookies)) => s.sites.detail_cookies = cookies,
                None => {
                    s.sites.detail = None;
                    s.sites.detail_cookies.clear();
                }
            }
        }
        Some(())
    });
    if done.is_some() {
        push_sites();
    }
}

/// What a listing of `session` gathered, with the session's remembered answers and
/// open tabs as they are now.
fn gathered_for(
    s: &Shell,
    session: Session,
    cookies: Vec<CookieRecord>,
    storage: std::collections::BTreeMap<String, StorageUse>,
    buckets: Vec<Bucket>,
) -> Gathered {
    let mut gathered = Gathered {
        cookies,
        storage,
        buckets,
        ..Gathered::default()
    };
    refresh_session_facts(s, session, &mut gathered);
    gathered
}

/// Puts the remembered answers and the open tabs of `session` into `g`.
fn refresh_session_facts(s: &Shell, session: Session, g: &mut Gathered) {
    g.remembered = s
        .site_permissions
        .of_session(session)
        .map(|d| (d.origin.clone(), d.permission, d.allowed))
        .collect();
    g.open = s
        .entries
        .values()
        .filter(|e| e.session == session)
        .filter_map(|e| sitecard::site_address(&e.url)?.origin)
        .collect();
}

/// The remembered answers changed: the listing shows them without reading the jar and
/// the storage again.
fn permissions_changed() {
    with_shell(|s| {
        let Some(session) = s.sites.listing.as_ref().map(|l| l.context.session()) else {
            return;
        };
        let mut gathered = s
            .sites
            .listing
            .as_mut()
            .map(|l| std::mem::take(&mut l.gathered))
            .unwrap_or_default();
        refresh_session_facts(s, session, &mut gathered);
        if let Some(listing) = s.sites.listing.as_mut() {
            listing.sites = site_data::summarize(&gathered);
            listing.gathered = gathered;
        }
    });
    push_sites();
}

wrap_dev_tools_message_observer! {
    struct SitesObserver {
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
            // Handled in a task: the id of a request is recorded only once the call
            // that sent it returns, and CEF can answer inside it. Other modules' answers
            // on this browser are dropped there unread.
            let result = result.unwrap_or_default().to_vec();
            let mut task = SitesAnswerTask::new(
                self.generation,
                message_id,
                success == 1,
                Arc::new(Mutex::new(Some(result))),
            );
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a DevTools answer about site data");
            }
        }
    }
}

wrap_task! {
    struct SitesAnswerTask {
        generation: u32,
        message: i32,
        success: bool,
        result: Arc<Mutex<Option<Vec<u8>>>>,
    }

    impl Task {
        fn execute(&self) {
            if let Some(result) = self.result.lock().ok().and_then(|mut r| r.take()) {
                answer(self.generation, self.message, self.success, &result);
            }
        }
    }
}

/// Takes in a DevTools answer of job `generation`; answers it did not ask for are
/// ignored. Never logs the answer.
fn answer(generation: u32, message: i32, success: bool, result: &[u8]) {
    let found = with_shell(|s| {
        let job = s
            .sites
            .job
            .as_mut()
            .filter(|j| j.generation == generation)?;
        let measured = job.pending.remove(&message)?;
        Some((measured, matches!(job.kind, JobKind::Read { .. })))
    });
    let Some((measured, reading)) = found else {
        return;
    };
    let parsed = serde_json::from_slice::<serde_json::Value>(result).ok();
    if reading {
        if let (Some(origin), Some(value), true) = (measured, parsed, success)
            && let Ok(used) = sitecard::storage_use(&value)
            && (used.bytes > 0.0 || !used.parts.is_empty())
        {
            with_shell(|s| {
                if let Some(job) = s.sites.job.as_mut()
                    && let JobKind::Read { storage, .. } = &mut job.kind
                {
                    storage.insert(origin, used);
                }
            });
        }
        read_progress(generation);
        return;
    }
    if !success {
        let reason = parsed
            .as_ref()
            .and_then(|v| v["message"].as_str())
            .unwrap_or("no reason given")
            .to_string();
        with_shell(|s| {
            if let Some(job) = s.sites.job.as_mut()
                && let JobKind::Clear { failures, .. } = &mut job.kind
            {
                failures.push(reason);
            }
        });
    }
    clear_progress(generation);
}

wrap_task! {
    struct SitesDeadlineTask {
        generation: u32,
    }

    impl Task {
        fn execute(&self) {
            job_deadline(self.generation);
        }
    }
}

/// Job `generation` ran out of time: it ends with what it has.
fn job_deadline(generation: u32) {
    let kind = with_shell(|s| {
        let job = s
            .sites
            .job
            .as_mut()
            .filter(|j| j.generation == generation)?;
        let reading = matches!(job.kind, JobKind::Read { .. });
        let disk_pending = matches!(
            job.kind,
            JobKind::Read {
                disk_pending: true,
                ..
            }
        );
        if job.cookies_pending || disk_pending {
            // The jar or the disk never answered: nothing reliable to show.
            s.sites.job = None;
            s.sites.error = Some("Reading the site data took too long; try again".to_string());
            return Some(None);
        }
        if !job.pending.is_empty()
            && let JobKind::Clear { failures, .. } = &mut job.kind
        {
            failures.push("DevTools did not answer in time".to_string());
        }
        // Read: the origins still waiting count as left out (`finish_listing`).
        if !reading {
            job.pending.clear();
        }
        Some(Some(reading))
    });
    match kind {
        Some(Some(true)) => finish_listing(generation),
        Some(Some(false)) => clear_progress(generation),
        Some(None) => push_sites(),
        None => {}
    }
}

// ---------------------------------------------------------------------------
// Deleting
// ---------------------------------------------------------------------------

/// What a clearing removes.
enum Clearing {
    /// One cookie, by name, domain and path.
    Cookie(CookieFields),
    /// A site's cookies and storage, and with `permissions` its remembered answers.
    Site { site: String, permissions: bool },
    /// Every site's cookies and storage; remembered answers stay.
    All,
}

/// Starts clearing in the listed context: the jar through CEF, storage through
/// DevTools. The context is listed again once it is done.
fn start_clearing(clearing: Clearing) -> Result<(), String> {
    let (context, gathered) = with_shell(|s| {
        if s.sites.job.is_some() {
            return Err("the sites are still being read or deleted".to_string());
        }
        let listing = s.sites.listing.as_ref().ok_or("no sites are listed")?;
        if s.sites.context != Some(listing.context) {
            return Err("the sites listed are not those of the chosen context".to_string());
        }
        Ok((listing.context, listing.gathered.clone()))
    })?;
    let request_context = ready_context(context).ok_or("the container is not open")?;
    let session = context.session();
    let (filter, origins, keys, done) = match &clearing {
        Clearing::Cookie(cookie) => (
            Filter::Exact(cookie.clone()),
            Vec::new(),
            Vec::new(),
            format!("Deleted the cookie {}", cookies::project(cookie).name),
        ),
        Clearing::Site { site, permissions } => (
            Filter::Site(site.clone()),
            site_data::origins_to_clear(&gathered, site),
            site_data::keys_to_clear(&gathered, site),
            if *permissions {
                format!("Deleted everything of {site}, its permissions too")
            } else {
                format!("Deleted the data of {site}")
            },
        ),
        Clearing::All => {
            let mut origins: std::collections::BTreeSet<String> =
                gathered.storage.keys().cloned().collect();
            for site in site_data::summarize(&gathered) {
                origins.extend(site_data::origins_to_clear(&gathered, &site.site));
            }
            let keys = gathered
                .buckets
                .iter()
                .filter(|b| b.top_level_site.is_some())
                .map(|b| b.key.clone())
                .collect();
            (
                Filter::All,
                origins.into_iter().collect(),
                keys,
                "Deleted the data of every site".to_string(),
            )
        }
    };
    // Permissions first: they need no answer.
    if let Clearing::Site {
        site,
        permissions: true,
    } = &clearing
    {
        let remembered: Vec<(String, Permission)> = gathered
            .remembered
            .iter()
            .filter(|(o, _, _)| site_data::site_of_origin(o).as_deref() == Some(site))
            .map(|(o, p, _)| (o.clone(), *p))
            .collect();
        for (origin, permission) in remembered {
            if let Err(e) = forget_permission(session, &origin, permission) {
                eprintln!("warning: {e}");
            }
        }
    }
    let generation = with_shell(|s| {
        s.sites.generation = s.sites.generation.wrapping_add(1);
        let generation = s.sites.generation;
        s.sites.job = Some(Job {
            generation,
            context,
            kind: JobKind::Clear {
                done,
                failures: Vec::new(),
            },
            endpoint: None,
            _registration: None,
            pending: HashMap::new(),
            cookies_pending: true,
        });
        s.sites.notice = None;
        s.sites.error = None;
        generation
    });
    schedule(SitesDeadlineTask::new(generation), JOB_DEADLINE_MS);
    if let Err(e) = visit_jar(&request_context, generation, filter) {
        with_shell(|s| s.sites.job = None);
        push_sites();
        return Err(format!("cannot delete the cookies: {e}"));
    }
    if !origins.is_empty() || !keys.is_empty() {
        let browser = endpoint(context);
        let followed = browser.as_ref().map(|b| follow(generation, b));
        match (browser, followed) {
            (Some(browser), Some(Ok(()))) => {
                let mut asked = Vec::new();
                for origin in &origins {
                    asked.extend(devtools(
                        &browser,
                        "Storage.clearDataForOrigin",
                        &[("origin", origin), ("storageTypes", "all")],
                    ));
                }
                for key in &keys {
                    asked.extend(devtools(
                        &browser,
                        "Storage.clearDataForStorageKey",
                        &[("storageKey", key), ("storageTypes", "all")],
                    ));
                }
                let refused = origins.len() + keys.len() - asked.len();
                with_shell(|s| {
                    if let Some(job) = s.sites.job.as_mut().filter(|j| j.generation == generation) {
                        job.pending.extend(asked.into_iter().map(|id| (id, None)));
                        if refused > 0
                            && let JobKind::Clear { failures, .. } = &mut job.kind
                        {
                            failures.push(format!("DevTools refused {refused} requests"));
                        }
                    }
                });
            }
            (_, followed) => {
                let why = match followed {
                    Some(Err(e)) => format!("its storage was not deleted: {e}"),
                    _ => {
                        "its storage was not deleted: no tab of this container is open".to_string()
                    }
                };
                with_shell(|s| {
                    if let Some(job) = s.sites.job.as_mut()
                        && let JobKind::Clear { failures, .. } = &mut job.kind
                    {
                        failures.push(why);
                    }
                });
            }
        }
    }
    push_sites();
    clear_progress(generation);
    Ok(())
}

/// Ends clearing `generation` once the jar and every DevTools request are done, and
/// lists the context again.
fn clear_progress(generation: u32) {
    let done = with_shell(|s| {
        let job = s
            .sites
            .job
            .as_ref()
            .filter(|j| j.generation == generation)?;
        if job.cookies_pending || !job.pending.is_empty() {
            return None;
        }
        let job = s.sites.job.take()?;
        let JobKind::Clear { done, failures } = job.kind else {
            return None;
        };
        if failures.is_empty() {
            s.sites.notice = Some(done);
        } else {
            for f in &failures {
                eprintln!("error: cannot delete site data: {f}");
            }
            s.sites.error = Some(format!(
                "Not everything was deleted: {}",
                failures.join("; ")
            ));
        }
        Some(())
    });
    if done.is_some() {
        start_listing();
    }
}

/// Deletes cookie `index` of the detail shown.
fn delete_cookie(index: u32) -> Result<(), String> {
    let cookie = with_shell(|s| s.sites.detail_cookies.get(index as usize).cloned())
        .ok_or_else(|| format!("the detail shown lists no cookie {index}"))?;
    start_clearing(Clearing::Cookie(cookie))
}

/// Deletes the cookies and storage of `site` (a site of the listing), and with
/// `permissions` its remembered answers.
fn clear_site(site: &str, permissions: bool) -> Result<(), String> {
    let listed = with_shell(|s| {
        s.sites
            .listing
            .as_ref()
            .is_some_and(|l| l.sites.iter().any(|x| x.site == site))
    });
    if !listed {
        return Err(format!("{site} is not among the sites listed"));
    }
    start_clearing(Clearing::Site {
        site: site.to_string(),
        permissions,
    })
}

fn clear_all() -> Result<(), String> {
    start_clearing(Clearing::All)
}

// ---------------------------------------------------------------------------
// Permissions
// ---------------------------------------------------------------------------

/// Chooses `state` for `permission` of `origin`, an origin the detail shown lists.
fn set_permission(
    origin: &str,
    permission: Permission,
    state: PermissionState,
) -> Result<(), String> {
    let (session, current) = with_shell(|s| {
        let site = s.sites.detail.as_ref().ok_or("no site is shown")?;
        let listing = s.sites.listing.as_ref().ok_or("no sites are listed")?;
        if !site_data::site_origins(&listing.gathered, site)
            .iter()
            .any(|o| o == origin)
        {
            return Err(format!("{origin} is not among the origins shown"));
        }
        let session = listing.context.session();
        let current = s
            .site_permissions
            .for_site(session, origin)
            .into_iter()
            .find(|d| d.permission == permission)
            .map(|d| d.allowed);
        Ok::<_, String>((session, current))
    })?;
    match site_data::change(permission, current, state)? {
        Change::Nothing => {}
        Change::Forget => forget_permission(session, origin, permission)?,
        Change::Remember(allowed) => {
            remember_site_permission(session, origin, permission, allowed)?;
        }
    }
    permissions_changed();
    Ok(())
}

/// Blocks `permission` for every site, or asks again.
fn set_default(permission: Permission, block: bool) -> Result<(), String> {
    if !site_data::DEFAULTABLE.contains(&permission) {
        return Err(format!(
            "{} cannot be blocked for every site",
            site_data::permission_name(permission)
        ));
    }
    with_shell(|s| {
        let mut blocked = s.sites.blocked.clone();
        blocked.retain(|p| *p != permission);
        if block {
            blocked.push(permission);
        }
        s.sites.blocked = site_data::sanitized_blocked(&blocked);
    });
    push_sites();
    settings_changed(Setting::Privacy)
}

/// Whether the user blocks one of `requested` for every site: such a request is denied
/// without asking. Never allows anything.
pub(super) fn blocked_by_default(requested: &[Permission]) -> bool {
    with_shell(|s| site_data::blocked_by_default(&s.sites.blocked, requested))
}

// ---------------------------------------------------------------------------
// Tabs, the lock card, sessions
// ---------------------------------------------------------------------------

/// Reloads the tabs of the listed context that show `site`, so they stop using what
/// was deleted.
fn reload_site(site: &str) -> Result<(), String> {
    let browsers: Vec<Browser> = with_shell(|s| {
        let Some(context) = s.sites.listing.as_ref().map(|l| l.context) else {
            return Vec::new();
        };
        let session = context.session();
        s.entries
            .values()
            .filter(|e| e.session == session)
            .filter(|e| {
                sitecard::site_address(&e.url)
                    .and_then(|a| a.origin)
                    .and_then(|o| site_data::site_of_origin(&o))
                    .as_deref()
                    == Some(site)
            })
            .filter_map(|e| e.browser.clone())
            .collect()
    });
    if browsers.is_empty() {
        return Err(format!("no tab shows {site}"));
    }
    for browser in &browsers {
        reload_page(browser);
    }
    Ok(())
}

/// "Site settings" in lock card `card`: the settings open at the card's site in the
/// tab's context. Private tabs' sites are not listed there.
fn from_card(w: WindowId, card: u32) -> Result<(), String> {
    let (session, host) = card_site(w, card)?;
    let context = SiteContext::of(session).ok_or(
        "the sites of private tabs are not listed in the settings; the lock card shows their data",
    )?;
    let site =
        site_data::site_of_host(&host).ok_or("this page has no site with data of its own")?;
    close_site_card(w, card, false);
    with_shell(|s| {
        s.sites.context = Some(context);
        s.sites.detail = Some(site);
        s.sites.detail_cookies.clear();
        s.sites.listing = None;
        s.sites.notice = None;
        s.sites.error = None;
    });
    send_to_ui(
        w,
        &UiCategory {
            kind: "settingsCategory",
            id: "sites",
        },
    );
    start_listing();
    Ok(())
}

/// The context of `session` opened: a listing waiting for it starts.
pub(super) fn sites_context_ready(session: Session) {
    let waiting = with_shell(|s| {
        s.sites.opening && s.sites.context.map(SiteContext::session) == Some(session)
    });
    if waiting {
        start_listing();
    }
}

/// `session` ended (a protected container locked, a container was deleted): its
/// listing is dropped, so no site of it stays in the UI page.
pub(super) fn sites_session_ended(session: Session) {
    let listed = with_shell(|s| {
        let listed = s.sites.context.map(SiteContext::session) == Some(session);
        if listed {
            s.sites.job = None;
            s.sites.listing = None;
            s.sites.detail = None;
            s.sites.detail_cookies.clear();
            s.sites.opening = false;
        }
        listed
    });
    if listed {
        push_sites();
    }
}
