//! Ad and tracker blocking with Brave's adblock engine: network requests are checked on
//! CEF's IO thread, and page elements matched by cosmetic rules are hidden (`cosmetic`).
//!
//! The enabled filter lists (`lists`) are kept in the profile and compiled into one
//! engine on the filter-lists worker, at every start (nothing is blocked until it is
//! ready; ADR 0083). The worker downloads lists that are missing or a day old, checks
//! them, and swaps in the new engine; a failed download keeps the previous lists and is reported in the log and
//! in the settings. Without any stored list (first start offline) nothing is blocked and
//! the settings say why.
//!
//! Scriptlets (`##+js(...)` rules, `scriptlets`) run only once the user turned them on
//! and the code they need was downloaded from uBlock Origin and matched the reviewed
//! hashes; the worker keeps that code up to date with the lists. The worker also builds
//! the scriptlet index (`scriptlets::index`) that new tabs hand to their renderers, so
//! a site's first page in a renderer gets its scriptlets before its first script; the
//! browser decides whether a renderer may use it ([`scriptlet_index`],
//! [`scriptlet_gate`]).
//!
//! Plugins may add filter lists and request rules of their own (`plugin_lists`), which
//! apply beside the shield's lists, each plugin's in an engine of its own.
//!
//! Per-site exceptions ("allow ads on this site") are kept in memory for the session
//! only: a list of sites is browsing data, which is not written to the profile (see
//! `docs/adr/0003-*`).

pub mod cosmetic;
pub mod inject;
pub mod lists;
pub mod plugin_lists;
pub mod scriptlets;

use adblock::Engine;
use adblock::request::Request;
use lists::FilterList;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);
/// How often the worker looks for lists that have become a day old.
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

static ENGINE: RwLock<Option<Arc<Engine>>> = RwLock::new(None);
/// The enabled threat lists, each compiled on its own so that a match names its list,
/// with when its stored copy was downloaded.
static THREATS: RwLock<Vec<Threat>> = RwLock::new(Vec::new());

/// A threat list ready to match addresses.
struct Threat {
    list: FilterList,
    updated: SystemTime,
    engine: Arc<Engine>,
}
/// Whether blocking is on (a setting); the engine stays loaded while it is off.
static ENABLED: AtomicBool = AtomicBool::new(true);
/// The scriptlet index of the loaded lists and code, for browsers created from now on;
/// `None` while scriptlets are off, no code or list is loaded, or the index could not be
/// built (scriptlets then run late on a site's first page, as before the index).
static INDEX: RwLock<Option<scriptlets::index::Index>> = RwLock::new(None);
/// The scriptlet gate: a counter raised whenever something that decides whether a
/// frame's scriptlets run changes without the index changing (blocking turned on or off,
/// a site allowed or its hiding turned off, scriptlets turned off). A renderer uses an
/// index only if it was handed out under the newest gate the renderer knows (see
/// `inject`), so a tab created before such a change never runs scriptlets from its
/// older index.
static GATE: AtomicU32 = AtomicU32::new(1);
/// Sites (host names) where nothing is blocked or hidden, for this session.
static ALLOWED_SITES: RwLock<Option<HashSet<String>>> = RwLock::new(None);
/// Sites where requests are still blocked but no page element is hidden, for this
/// session (a page that breaks when its elements are hidden).
static UNHIDDEN_SITES: RwLock<Option<HashSet<String>>> = RwLock::new(None);
/// What was blocked per browser since its last top-level navigation. Kept in memory
/// only, bounded (see [`PageRecord`]), and never logged: the hosts a page talks to are
/// browsing data.
static BLOCKED: Mutex<Option<HashMap<i32, PageRecord>>> = Mutex::new(None);
/// Set when a count changed and the UI has not been refreshed since.
static BLOCKED_DIRTY: AtomicBool = AtomicBool::new(false);
/// Commands for the filter-lists worker.
static CONTROL: Mutex<Option<Sender<Control>>> = Mutex::new(None);

enum Control {
    /// The enabled lists changed.
    Configure(Vec<FilterList>),
    /// Scriptlets were turned on or off.
    Scriptlets(bool),
    /// Download every enabled list now, fresh or not.
    UpdateNow,
}

/// State of the filter lists, as the settings show it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct FilterStatus {
    pub lists: Vec<ListStatus>,
    /// Downloads are in progress.
    pub updating: bool,
    /// Why nothing is blocked although blocking is on, if that is the case.
    pub error: Option<String>,
    /// Scriptlets: whether they are on and the code they run.
    pub scriptlets: scriptlets::ScriptletStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub struct ListStatus {
    pub list: FilterList,
    pub name: String,
    pub enabled: bool,
    /// When the stored copy was downloaded, in seconds since 1970; `None`: never.
    #[cfg_attr(test, ts(type = "number | null"))]
    pub updated: Option<u64>,
    /// Why the last download or read failed; the previous copy, if any, stays in use.
    pub error: Option<String>,
    /// A threat list (see `lists::FilterList::is_threat`).
    pub threat: bool,
    /// A threat list's source and terms.
    pub terms: Option<String>,
}

impl FilterStatus {
    /// Before the worker reported anything.
    pub fn starting(enabled: &[FilterList], scriptlets: bool) -> Self {
        let mut lists = Lists::new(PathBuf::new(), enabled.to_vec());
        lists.scriptlets.enabled = scriptlets;
        lists.status(true, false)
    }
}

/// Turns blocking on or off; it applies to the next request and the next page.
pub fn set_enabled(enabled: bool) {
    if ENABLED.swap(enabled, Ordering::AcqRel) != enabled {
        raise_gate();
    }
}

/// The current scriptlet gate (see [`GATE`]).
pub fn scriptlet_gate() -> u32 {
    GATE.load(Ordering::Acquire)
}

/// Raises the scriptlet gate, after the change it stands for was made.
fn raise_gate() {
    GATE.fetch_add(1, Ordering::AcqRel);
}

/// The scriptlet index to hand to a browser created now, with the gate it is handed out
/// under: `None` when blocking is off, any session exception exists (see
/// [`index_for_browser`]), or no index is loaded.
pub fn scriptlet_index() -> Option<(Arc<[u8]>, u32)> {
    // The gate first: a change made after this read raises it past what is returned.
    let gate = scriptlet_gate();
    let index = INDEX.read().ok()?.as_ref().map(|i| i.bytes.clone());
    index_for_browser(
        ENABLED.load(Ordering::Acquire),
        has_session_exceptions(),
        index,
        gate,
    )
}

/// Whether a new browser gets `index`. Not while blocking is off, and not while any site
/// is allowed or has hiding turned off: a renderer cannot be told which sites those are
/// without telling a renderer of another site, so while they exist no renderer runs
/// scriptlets before the browser has seen its document. That a renderer got no index
/// tells it no more than that some exception exists in this session.
fn index_for_browser(
    enabled: bool,
    exceptions: bool,
    index: Option<Arc<[u8]>>,
    gate: u32,
) -> Option<(Arc<[u8]>, u32)> {
    if !enabled || exceptions {
        return None;
    }
    index.map(|bytes| (bytes, gate))
}

/// Whether any site is allowed or has hiding turned off in this session.
fn has_session_exceptions() -> bool {
    let any = |sites: &RwLock<Option<HashSet<String>>>| {
        // A poisoned lock counts as an exception: the index then stays unused.
        sites
            .read()
            .map_or(true, |s| s.as_ref().is_some_and(|s| !s.is_empty()))
    };
    any(&ALLOWED_SITES) || any(&UNHIDDEN_SITES)
}

/// Uses `index` for browsers created from now on. Dropping it raises the gate, so that
/// renderers stop using the copies they hold.
fn set_index(index: Option<scriptlets::index::Index>) {
    let dropped = match INDEX.write() {
        Ok(mut guard) => {
            let had = guard.is_some();
            *guard = index;
            had && guard.is_none()
        }
        Err(_) => {
            eprintln!("error: the scriptlet index lock is poisoned");
            true
        }
    };
    if dropped {
        raise_gate();
    }
}

/// Starts the filter-lists worker: it loads the stored lists of `enabled` from `dir`
/// (and the stored scriptlet code if `scriptlets` is on), then keeps them up to date.
/// `report` is called on the worker thread with every new state of the lists.
pub fn start(
    dir: PathBuf,
    enabled: Vec<FilterList>,
    scriptlets: bool,
    report: impl Fn(FilterStatus) + Send + 'static,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("filter-lists".to_string())
        .spawn(move || {
            if let Err(e) = lists::remove_engine_cache(&dir) {
                eprintln!("warning: {e}");
            }
            let mut lists = Lists::new(dir, enabled);
            lists.scriptlets.enabled = scriptlets;
            lists.scriptlets.load_stored(SystemTime::now());
            run(lists, &rx, &report)
        });
    match spawned {
        Ok(_) => match CONTROL.lock() {
            Ok(mut control) => *control = Some(tx),
            Err(_) => eprintln!("error: the filter-lists control lock is poisoned"),
        },
        Err(e) => eprintln!("warning: ad blocking is disabled: cannot start its thread: {e}"),
    }
}

/// Uses `enabled` as the set of filter lists from now on.
pub fn configure(enabled: Vec<FilterList>) {
    send(Control::Configure(enabled));
}

/// Downloads every enabled list now (and checks the scriptlet code, if it is on).
pub fn update_now() {
    send(Control::UpdateNow);
}

/// Turns scriptlets on (the code is downloaded if it is not stored) or off (the stored
/// code is removed). Off takes the index away at once, before the worker gets to it.
pub fn set_scriptlets(enabled: bool) {
    if !enabled {
        set_index(None);
    }
    send(Control::Scriptlets(enabled));
}

fn send(command: Control) {
    let sent = CONTROL
        .lock()
        .ok()
        .and_then(|c| c.as_ref().map(|tx| tx.send(command).is_ok()));
    if sent != Some(true) {
        eprintln!("warning: the filter lists cannot be changed: their thread is not running");
    }
}

/// Installs the engines of the stored copies of the enabled lists, with the scriptlet
/// code if it is on and loaded, and the scriptlet index built from the same list texts
/// and code.
fn install_all(lists: &mut Lists) {
    let (mut engine, texts, granted) = match lists.load_with_texts() {
        Some((engine, texts, granted)) => (Some(engine), texts, granted),
        None => (None, Vec::new(), Vec::new()),
    };
    let mut index = None;
    if let (Some(engine), Some(loaded)) = (engine.as_mut(), lists.scriptlets.loaded()) {
        match loaded.storage() {
            Ok(storage) => {
                engine.use_resource_storage(storage);
                index = build_index(&texts, &granted, loaded);
            }
            Err(e) => lists.scriptlets.engine_refused(e),
        }
    }
    drop(texts);
    install(engine);
    set_index(index);
    let threats = lists.load_threats();
    match THREATS.write() {
        Ok(mut guard) => *guard = threats,
        Err(_) => eprintln!("error: the threat lists' lock is poisoned"),
    }
    // Compiling the lists leaves megabytes of freed memory in the heap, at every start
    // now that no compiled engine is kept.
    crate::system::heap::trim();
}

/// The scriptlet index of `texts` (the lists the engine was compiled from, `granted`
/// those of them trusted) and `loaded`; `None`, with a warning, if it cannot be built.
fn build_index(
    texts: &[(FilterList, String)],
    granted: &[FilterList],
    loaded: &scriptlets::Loaded,
) -> Option<scriptlets::index::Index> {
    let lists: Vec<(FilterList, &str)> = texts.iter().map(|(l, t)| (*l, t.as_str())).collect();
    match scriptlets::index::build(&lists, granted, &loaded.resources) {
        Ok(index) => Some(index),
        Err(e) => {
            eprintln!("warning: scriptlets will run late on a site's first page: {e}");
            None
        }
    }
}

/// The enabled threat list that names `url` and when its copy was downloaded: the
/// address of a tab's top-level navigation. Threat lists apply whether ad blocking is
/// on or off and whatever sites are allowed ads.
pub fn threat_of(url: &str) -> Option<(FilterList, SystemTime)> {
    matching_threat(&THREATS.read().ok()?, url)
}

/// `url` with its scheme and authority in lower case; the rest as written.
fn with_lower_host(url: &str) -> String {
    let Some(start) = url.find("://").map(|i| i + 3) else {
        return url.to_string();
    };
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| start + i);
    format!("{}{}", url[..end].to_ascii_lowercase(), &url[end..])
}

/// The first of `threats` that names `url` as a document.
fn matching_threat(threats: &[Threat], url: &str) -> Option<(FilterList, SystemTime)> {
    // Addresses without a host (data:, blob:) are on no list. The engine compares host
    // names as written; Chromium hands over canonical (lower-case) ones, and anything
    // else is lower-cased here.
    let url = with_lower_host(url);
    let request = Request::new(&url, &url, "document", "GET").ok()?;
    threats
        .iter()
        .find(|t| t.engine.check_network_request(&request).should_block())
        .map(|t| (t.list, t.updated))
}

fn run(mut lists: Lists, rx: &Receiver<Control>, report: &dyn Fn(FilterStatus)) {
    install_all(&mut lists);
    let mut force = false;
    loop {
        let now = SystemTime::now();
        let scriptlets_due = lists.scriptlets.due(now, force);
        if lists.due(now, force) || scriptlets_due {
            report(lists.status(true, is_installed()));
            let lists_changed = lists.refresh(&download, now, force);
            let code_changed = lists.scriptlets.refresh(&download_resource, now, force);
            if lists_changed || code_changed {
                install_all(&mut lists);
            }
        }
        report(lists.status(false, is_installed()));
        force = match rx.recv_timeout(CHECK_INTERVAL) {
            Ok(Control::Configure(enabled)) => {
                lists.set_enabled(enabled);
                install_all(&mut lists);
                false
            }
            Ok(Control::Scriptlets(enabled)) => {
                if lists.scriptlets.set_enabled(enabled, SystemTime::now()) {
                    install_all(&mut lists);
                }
                false
            }
            Ok(Control::UpdateNow) => true,
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => return,
        };
    }
}

/// The enabled lists and what is known about their stored copies.
struct Lists {
    dir: PathBuf,
    enabled: Vec<FilterList>,
    /// When each stored copy was written.
    updated: HashMap<FilterList, SystemTime>,
    errors: HashMap<FilterList, String>,
    /// The SHA-256 of each list text downloaded over HTTPS and stored in this run. Only
    /// a stored copy with that hash may use trusted scriptlets: the copy on disk is
    /// writable by other programs, and a hash kept in memory is not.
    downloaded: HashMap<FilterList, [u8; 32]>,
    /// The scriptlet code, kept in the same directory.
    scriptlets: scriptlets::Scriptlets,
}

impl Lists {
    fn new(dir: PathBuf, enabled: Vec<FilterList>) -> Self {
        Self {
            scriptlets: scriptlets::Scriptlets::new(dir.clone(), false),
            dir,
            enabled,
            updated: HashMap::new(),
            errors: HashMap::new(),
            downloaded: HashMap::new(),
        }
    }

    fn set_enabled(&mut self, enabled: Vec<FilterList>) {
        self.errors.retain(|list, _| enabled.contains(list));
        self.enabled = enabled;
    }

    /// The engine for the stored copies of the enabled lists (see
    /// [`Lists::load_with_texts`]).
    #[cfg(test)]
    fn load(&mut self) -> Option<Engine> {
        self.load_with_texts().map(|(engine, _, _)| engine)
    }

    /// The engine compiled from the stored copies of the enabled lists, with the texts it
    /// stands for and the lists among them granted trusted scriptlets (those that may be
    /// trusted and whose stored text is the one downloaded in this run). `None` when no
    /// enabled list has a stored copy.
    #[allow(clippy::type_complexity)]
    fn load_with_texts(&mut self) -> Option<(Engine, Vec<(FilterList, String)>, Vec<FilterList>)> {
        let mut texts = Vec::new();
        let mut present = Vec::new();
        for list in self.enabled.clone().into_iter().filter(|l| !l.is_threat()) {
            match lists::read_list(&self.dir, list) {
                Ok(Some((text, written))) => {
                    self.updated.insert(list, written);
                    texts.push((list, text));
                    present.push(list);
                }
                Ok(None) => {
                    self.updated.remove(&list);
                }
                Err(e) => {
                    eprintln!("warning: {e}");
                    self.updated.remove(&list);
                    self.errors.insert(list, e);
                }
            }
        }
        if present.is_empty() {
            return None;
        }
        let granted: Vec<FilterList> = texts
            .iter()
            .filter(|(list, text)| {
                list.is_trusted()
                    && self.downloaded.get(list) == Some(&scriptlets::sha256(text.as_bytes()))
            })
            .map(|(list, _)| *list)
            .collect();
        let engine = lists::compile_catalog(texts.iter().cloned(), &granted);
        Some((engine, texts, granted))
    }

    /// The threat lists among the enabled ones that have a stored copy, each compiled
    /// into an engine of its own (not cached: they are off by default and few).
    fn load_threats(&mut self) -> Vec<Threat> {
        let mut threats = Vec::new();
        for list in self.enabled.clone().into_iter().filter(|l| l.is_threat()) {
            match lists::read_list(&self.dir, list) {
                Ok(Some((text, written))) => {
                    self.updated.insert(list, written);
                    threats.push(Threat {
                        list,
                        updated: written,
                        engine: Arc::new(lists::compile([text])),
                    });
                }
                Ok(None) => {
                    self.updated.remove(&list);
                }
                Err(e) => {
                    eprintln!("warning: {e}");
                    self.updated.remove(&list);
                    self.errors.insert(list, e);
                }
            }
        }
        threats
    }

    /// Whether [`Lists::refresh`] would download anything.
    fn due(&self, now: SystemTime, force: bool) -> bool {
        self.enabled
            .iter()
            .any(|&list| force || self.stale(list, now))
    }

    /// Whether the stored copy of `list` is missing or a day old. A modification time in
    /// the future (a clock change) counts as stale. So does, while scriptlets are on, a
    /// list that may use trusted scriptlets but was not downloaded in this run: its copy
    /// on disk compiles without that permission until it is downloaded again.
    fn stale(&self, list: FilterList, now: SystemTime) -> bool {
        if list.is_trusted() && self.scriptlets.enabled && !self.downloaded.contains_key(&list) {
            return true;
        }
        let age = self
            .updated
            .get(&list)
            .map(|t| now.duration_since(*t).unwrap_or(lists::MAX_AGE));
        lists::needs_download(age)
    }

    /// Downloads the enabled lists that are missing or a day old (all of them with
    /// `force`) through `fetch`, and stores those that pass [`lists::validate`]. A
    /// failure keeps the previous copy and is recorded for the settings. Returns whether
    /// a stored copy changed.
    fn refresh(
        &mut self,
        fetch: &dyn Fn(&str) -> Result<String, String>,
        now: SystemTime,
        force: bool,
    ) -> bool {
        let mut changed = false;
        for list in self.enabled.clone() {
            if !force && !self.stale(list, now) {
                continue;
            }
            let url = lists::source_of(list);
            let stored = fetch(&url).and_then(|text| {
                lists::validate(&text).map_err(|e| format!("refusing {url}: {e}"))?;
                lists::write_list(&self.dir, list, &text)?;
                Ok(scriptlets::sha256(text.as_bytes()))
            });
            match stored {
                Ok(hash) => {
                    self.downloaded.insert(list, hash);
                    self.errors.remove(&list);
                    self.updated.insert(list, now);
                    changed = true;
                }
                Err(e) => {
                    if self.updated.contains_key(&list) {
                        eprintln!("warning: {e}; keeping the stored copy");
                    } else {
                        eprintln!("warning: {e}");
                    }
                    self.errors.insert(list, e);
                }
            }
        }
        changed
    }

    fn status(&self, updating: bool, engine_ready: bool) -> FilterStatus {
        let ads = self.enabled.iter().any(|l| !l.is_threat());
        let error = (ads && !engine_ready && !updating)
            .then(|| "no filter list could be loaded; nothing is blocked".to_string());
        FilterStatus {
            lists: FilterList::ALL
                .iter()
                .map(|&list| ListStatus {
                    list,
                    name: list.name().to_string(),
                    enabled: self.enabled.contains(&list),
                    updated: self
                        .updated
                        .get(&list)
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs()),
                    error: self.errors.get(&list).cloned(),
                    threat: list.is_threat(),
                    terms: list.terms().map(str::to_string),
                })
                .collect(),
            updating,
            error,
            scriptlets: self.scriptlets.status(updating),
        }
    }
}

/// Downloads a list over HTTPS (or from the end-to-end test's source, see
/// [`lists::use_test_source`]), refusing bodies larger than any filter list.
fn download(url: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(DOWNLOAD_TIMEOUT))
        .https_only(lists::https_only())
        .build()
        .into();
    agent
        .get(url)
        .call()
        .map_err(|e| format!("cannot download {url}: {e}"))?
        .body_mut()
        .with_config()
        .limit(lists::MAX_LIST_BYTES)
        .read_to_string()
        .map_err(|e| format!("cannot read {url}: {e}"))
}

/// Downloads a scriptlet resource file or the signed manifest, over HTTPS except from
/// the end-to-end test's source (`scriptlets::Source::test`), refusing large bodies.
fn download_resource(url: &str) -> Result<Vec<u8>, String> {
    let https_only = scriptlets::Source::current().is_ok_and(|s| s.https_only);
    if https_only && !url.starts_with("https://") {
        return Err(format!("refusing {url}: not HTTPS"));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(DOWNLOAD_TIMEOUT))
        .https_only(https_only)
        .build()
        .into();
    agent
        .get(url)
        .call()
        .map_err(|e| format!("cannot download {url}: {e}"))?
        .body_mut()
        .with_config()
        .limit(scriptlets::MAX_FILE_BYTES)
        .read_to_vec()
        .map_err(|e| format!("cannot read {url}: {e}"))
}

fn install(engine: Option<Engine>) {
    match ENGINE.write() {
        Ok(mut guard) => *guard = engine.map(Arc::new),
        Err(_) => eprintln!("error: the filter engine lock is poisoned"),
    }
}

fn is_installed() -> bool {
    ENGINE.read().is_ok_and(|guard| guard.is_some())
}

/// The engine to use for a page whose top-level document is at `top_url`: none when
/// blocking is off, the site is allowed, or no engine is loaded yet.
fn engine_for(top_url: &str) -> Option<Arc<Engine>> {
    if !ENABLED.load(Ordering::Relaxed) || site(top_url).is_some_and(|s| is_site_allowed(&s)) {
        return None;
    }
    ENGINE.read().ok()?.clone()
}

/// A request that was blocked: only its host, never the rest of its URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub host: String,
    /// The host is not the site of the document that made the request.
    pub third_party: bool,
    /// The adblock request type (see [`request_type`]).
    pub kind: &'static str,
    /// The plugin whose filter list blocked it; `None` for the shield's own lists,
    /// which are asked first.
    pub plugin: Option<String>,
}

/// The request types a blocked request is counted under, in the order cards list them;
/// anything else counts as `other`.
pub const REQUEST_KINDS: [&str; 10] = [
    "script",
    "image",
    "stylesheet",
    "subdocument",
    "xmlhttprequest",
    "ping",
    "media",
    "font",
    "object",
    "other",
];

/// The position of `kind` in [`REQUEST_KINDS`] (`other` for unknown kinds).
fn kind_index(kind: &str) -> usize {
    REQUEST_KINDS
        .iter()
        .position(|k| *k == kind)
        .unwrap_or(REQUEST_KINDS.len() - 1)
}

/// Whether a subresource request should be blocked, by the shield's lists or a
/// plugin's (`plugin_lists`), and what to record if so. `request_type` is one of the
/// adblock request types (see [`request_type`]); `source_url` is the document that
/// makes the request and `top_url` the tab's top-level document; `plugins` says
/// which plugins' lists apply there.
pub fn should_block(
    url: &str,
    source_url: &str,
    top_url: &str,
    request_type: &str,
    method: &str,
    plugins: plugin_lists::Reach,
) -> Option<Blocked> {
    let engine = engine_for(top_url);
    let plugins = plugin_lists::engines_for(top_url, plugins);
    if engine.is_none() && plugins.is_none() {
        return None;
    }
    // URLs without a host (data:, blob:) are never blocked.
    let request = Request::new(url, source_url, request_type, method).ok()?;
    let by_shield = engine.is_some_and(|e| e.check_network_request(&request).should_block());
    let by_plugin = if by_shield {
        None
    } else {
        plugins.and_then(|engines| {
            engines
                .with_ids()
                .find(|(_, e)| e.check_network_request(&request).should_block())
                .map(|(plugin, _)| plugin.to_string())
        })
    };
    (by_shield || by_plugin.is_some()).then(|| Blocked {
        host: request.hostname.to_ascii_lowercase(),
        third_party: request.is_third_party,
        kind: REQUEST_KINDS[kind_index(request_type)],
        plugin: by_plugin,
    })
}

/// CSS rule texts that hide the elements cosmetic rules select in a frame at `url` (see
/// [`cosmetic::url_rules`]), with the rules of the plugins `plugins` lets in; empty
/// where nothing applies.
pub fn cosmetic_rules(url: &str, top_url: &str, plugins: plugin_lists::Reach) -> Vec<String> {
    if !cosmetic::applies_to(url) {
        return Vec::new();
    }
    let mut rules = match cosmetic_engine_for(top_url) {
        Some(engine) => cosmetic::url_rules(&engine, url),
        None => Vec::new(),
    };
    let engines = plugin_lists::cosmetic_engines_for(top_url, plugins);
    for plugin in engines.iter().flat_map(|e| e.iter()) {
        rules.extend(cosmetic::url_rules(plugin, url));
    }
    rules
}

/// The scriptlets to run in a frame at `url` of a page at `top_url`, as one script to
/// evaluate in the frame's main world (see [`scriptlets::wrap`]); empty where none
/// applies: blocking off, the site allowed or its hiding off, no scriptlet code loaded,
/// not a web page, or no rule for the site.
pub fn scriptlet_script(url: &str, top_url: &str) -> String {
    match cosmetic_engine_for(top_url) {
        Some(engine) if cosmetic::applies_to(url) => {
            scriptlets::wrap(&engine.url_cosmetic_resources(url).injected_script)
        }
        _ => String::new(),
    }
}

/// CSS rule texts for generic class and id rules (see [`cosmetic::class_id_rules`]),
/// with the rules of the plugins `plugins` lets in.
pub fn class_id_rules(
    url: &str,
    top_url: &str,
    classes: &[String],
    ids: &[String],
    plugins: plugin_lists::Reach,
) -> Vec<String> {
    if !cosmetic::applies_to(url) {
        return Vec::new();
    }
    let mut rules = match cosmetic_engine_for(top_url) {
        Some(engine) => cosmetic::class_id_rules(&engine, url, classes, ids),
        None => Vec::new(),
    };
    let engines = plugin_lists::cosmetic_engines_for(top_url, plugins);
    for plugin in engines.iter().flat_map(|e| e.iter()) {
        rules.extend(cosmetic::class_id_rules(plugin, url, classes, ids));
    }
    rules
}

/// Whether cosmetic filtering applies to a frame at `url` in a page at `top_url`: the
/// frame is a web page, the site is not allowed, and blocking is on with an engine
/// loaded or the list of a plugin `plugins` lets in is on.
pub fn filtering_active(url: &str, top_url: &str, plugins: plugin_lists::Reach) -> bool {
    cosmetic::applies_to(url)
        && (cosmetic_engine_for(top_url).is_some()
            || plugin_lists::cosmetic_engines_for(top_url, plugins).is_some())
}

/// The engine for hiding elements in a page at `top_url`: as [`engine_for`], and none
/// where hiding is turned off for the site.
fn cosmetic_engine_for(top_url: &str) -> Option<Arc<Engine>> {
    if site(top_url).is_some_and(|s| is_hiding_off(&s)) {
        return None;
    }
    engine_for(top_url)
}

/// Turns hiding page elements off on `site` for this session (requests stay blocked),
/// or on again.
pub fn set_hiding_off(site: &str, off: bool) {
    let changed = match UNHIDDEN_SITES.write() {
        Ok(mut sites) => {
            let sites = sites.get_or_insert_with(HashSet::new);
            if off {
                sites.insert(site.to_string())
            } else {
                sites.remove(site)
            }
        }
        Err(_) => {
            eprintln!("error: the unhidden sites lock is poisoned");
            true
        }
    };
    if changed {
        raise_gate();
    }
}

pub fn is_hiding_off(site: &str) -> bool {
    UNHIDDEN_SITES
        .read()
        .is_ok_and(|s| s.as_ref().is_some_and(|s| s.contains(site)))
}

/// The site a per-site exception applies to: the host name of an http(s) URL.
pub fn site(url: &str) -> Option<String> {
    let request = Request::new(url, url, "document", "GET").ok()?;
    (request.is_http || request.is_https)
        .then(|| request.hostname.to_ascii_lowercase())
        .filter(|h| !h.is_empty())
}

/// Whether `url` and `other` (a URL or an origin) belong to the same site: the same
/// registrable domain under the public suffix rules of the adblock crate.
pub fn same_site(url: &str, other: &str) -> bool {
    Request::new(url, other, "document", "GET").is_ok_and(|r| !r.is_third_party)
}

/// Allows ads on `site` for this session, or blocks them there again.
pub fn set_site_allowed(site: &str, allowed: bool) {
    let changed = match ALLOWED_SITES.write() {
        Ok(mut sites) => {
            let sites = sites.get_or_insert_with(HashSet::new);
            if allowed {
                sites.insert(site.to_string())
            } else {
                sites.remove(site)
            }
        }
        Err(_) => {
            eprintln!("error: the allowed sites lock is poisoned");
            true
        }
    };
    if changed {
        raise_gate();
    }
}

pub fn is_site_allowed(site: &str) -> bool {
    ALLOWED_SITES
        .read()
        .is_ok_and(|s| s.as_ref().is_some_and(|s| s.contains(site)))
}

/// Most hosts recorded per page; requests to further hosts are only counted.
pub const MAX_HOSTS: usize = 64;
/// Longest host name recorded; DNS names are at most 253 characters.
const MAX_HOST_LEN: usize = 253;

/// A blocked host of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRecord {
    pub host: String,
    pub requests: u32,
    pub third_party: bool,
    /// The request types blocked for it: bit `i` is [`REQUEST_KINDS`]`[i]`.
    pub kinds: u16,
}

/// What was blocked in one page: requests per host (at most [`MAX_HOSTS`]) and per type,
/// and the cosmetic rules sent to its frames. Counts saturate instead of wrapping.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageRecord {
    pub requests: u32,
    /// In order of first block.
    pub hosts: Vec<HostRecord>,
    /// Requests to hosts beyond [`MAX_HOSTS`].
    pub other_requests: u32,
    /// Requests per type, in the order of [`REQUEST_KINDS`].
    pub kinds: [u32; REQUEST_KINDS.len()],
    /// Cosmetic rules sent to the page's frames (a rule sent to two frames counts twice).
    pub cosmetic_rules: u32,
    /// Per plugin id, the requests its filter lists blocked and those its request rules
    /// matched in the page (at most [`MAX_PLUGINS`] plugins).
    pub plugins: BTreeMap<String, u32>,
}

/// Most plugins counted per page; more plugins acting on one page are not counted.
pub const MAX_PLUGINS: usize = 64;

impl PageRecord {
    /// Counts a request `plugin`'s lists blocked or its rules matched.
    pub fn add_plugin(&mut self, plugin: &str) {
        if let Some(count) = self.plugins.get_mut(plugin) {
            *count = count.saturating_add(1);
        } else if self.plugins.len() < MAX_PLUGINS {
            self.plugins.insert(plugin.to_string(), 1);
        }
    }

    pub fn add(&mut self, blocked: &Blocked) {
        if let Some(plugin) = &blocked.plugin {
            self.add_plugin(plugin);
        }
        self.requests = self.requests.saturating_add(1);
        let kind = kind_index(blocked.kind);
        self.kinds[kind] = self.kinds[kind].saturating_add(1);
        let host: String = blocked.host.chars().take(MAX_HOST_LEN).collect();
        if let Some(entry) = self.hosts.iter_mut().find(|h| h.host == host) {
            entry.requests = entry.requests.saturating_add(1);
            entry.third_party |= blocked.third_party;
            entry.kinds |= 1 << kind;
        } else if self.hosts.len() < MAX_HOSTS {
            self.hosts.push(HostRecord {
                host,
                requests: 1,
                third_party: blocked.third_party,
                kinds: 1 << kind,
            });
        } else {
            self.other_requests = self.other_requests.saturating_add(1);
        }
    }

    /// The hosts by requests blocked, most first, then by name.
    pub fn by_count(&self) -> Vec<HostRecord> {
        let mut hosts = self.hosts.clone();
        hosts.sort_by(|a, b| {
            b.requests
                .cmp(&a.requests)
                .then_with(|| a.host.cmp(&b.host))
        });
        hosts
    }
}

/// The names in [`REQUEST_KINDS`] of the bits set in `kinds`.
pub fn kind_names(kinds: u16) -> Vec<&'static str> {
    REQUEST_KINDS
        .iter()
        .enumerate()
        .filter(|(i, _)| kinds & (1 << i) != 0)
        .map(|(_, k)| *k)
        .collect()
}

/// Records a blocked request of a browser. Returns true when the UI should be refreshed
/// soon: the first change since the last [`take_blocked_changes`].
pub fn record_blocked(browser: i32, blocked: &Blocked) -> bool {
    if let Ok(mut pages) = BLOCKED.lock() {
        pages
            .get_or_insert_with(HashMap::new)
            .entry(browser)
            .or_default()
            .add(blocked);
    }
    !BLOCKED_DIRTY.swap(true, Ordering::AcqRel)
}

/// Records that the request rules of `plugins` matched a request of a browser's page.
/// Returns true when the UI should be refreshed soon, as [`record_blocked`].
pub fn record_rule_matches<'a>(browser: i32, plugins: impl IntoIterator<Item = &'a str>) -> bool {
    let mut any = false;
    if let Ok(mut pages) = BLOCKED.lock() {
        let page = pages
            .get_or_insert_with(HashMap::new)
            .entry(browser)
            .or_default();
        for plugin in plugins {
            page.add_plugin(plugin);
            any = true;
        }
    }
    any && !BLOCKED_DIRTY.swap(true, Ordering::AcqRel)
}

/// Records that `rules` cosmetic rules were sent to a frame of a browser's page.
pub fn record_cosmetic(browser: i32, rules: usize) {
    if rules == 0 {
        return;
    }
    if let Ok(mut pages) = BLOCKED.lock() {
        let page = pages
            .get_or_insert_with(HashMap::new)
            .entry(browser)
            .or_default();
        let rules = u32::try_from(rules).unwrap_or(u32::MAX);
        page.cosmetic_rules = page.cosmetic_rules.saturating_add(rules);
    }
}

/// The requests of a browser's page each plugin's lists blocked or rules matched
/// ([`PageRecord::plugins`]), without copying the rest of the record.
pub fn plugin_counts(browser: i32) -> BTreeMap<String, u32> {
    BLOCKED
        .lock()
        .ok()
        .and_then(|pages| {
            pages
                .as_ref()
                .and_then(|p| p.get(&browser).map(|r| r.plugins.clone()))
        })
        .unwrap_or_default()
}

/// What was blocked in a browser's page since its last top-level navigation.
pub fn page_record(browser: i32) -> PageRecord {
    BLOCKED
        .lock()
        .ok()
        .and_then(|pages| pages.as_ref().and_then(|p| p.get(&browser).cloned()))
        .unwrap_or_default()
}

/// The names of the enabled filter lists that are loaded into the engine.
pub fn active_lists(status: &FilterStatus) -> Vec<String> {
    status
        .lists
        .iter()
        .filter(|l| l.enabled && l.updated.is_some() && !l.threat)
        .map(|l| l.name.clone())
        .collect()
}

/// Starts a browser's count again (a new top-level document), or forgets it (`closed`).
pub fn reset_blocked(browser: i32) {
    if let Ok(mut counts) = BLOCKED.lock()
        && let Some(counts) = counts.as_mut()
    {
        counts.remove(&browser);
    }
}

/// Requests blocked in a browser since its last top-level navigation.
pub fn blocked(browser: i32) -> u32 {
    BLOCKED
        .lock()
        .ok()
        .and_then(|c| c.as_ref().and_then(|c| c.get(&browser).map(|p| p.requests)))
        .unwrap_or(0)
}

/// Marks the counts as shown; the next blocked request asks for a refresh again.
pub fn take_blocked_changes() {
    BLOCKED_DIRTY.store(false, Ordering::Release);
}

/// Maps a CEF resource type to an adblock request type. `None` for navigations of the
/// top-level document, which are never blocked.
pub fn request_type(kind: cef::ResourceType) -> Option<&'static str> {
    use cef::ResourceType as R;
    Some(match kind {
        k if k == R::MAIN_FRAME || k == R::NAVIGATION_PRELOAD_MAIN_FRAME => return None,
        k if k == R::SUB_FRAME || k == R::NAVIGATION_PRELOAD_SUB_FRAME => "subdocument",
        k if k == R::STYLESHEET => "stylesheet",
        k if k == R::SCRIPT => "script",
        k if k == R::IMAGE || k == R::FAVICON => "image",
        k if k == R::FONT_RESOURCE => "font",
        k if k == R::OBJECT || k == R::PLUGIN_RESOURCE => "object",
        k if k == R::MEDIA => "media",
        k if k == R::XHR => "xmlhttprequest",
        k if k == R::PING || k == R::CSP_REPORT => "ping",
        _ => "other",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn engine() -> Engine {
        lists::compile([
            "||ads.example.com^\n||tracker.example.net^$third-party\n@@||ads.example.com/allowed.js\n".to_string(),
        ])
    }

    fn blocks(e: &Engine, url: &str, source: &str, kind: &str) -> bool {
        e.check_network_request(&Request::new(url, source, kind, "GET").unwrap())
            .should_block()
    }

    /// A valid list whose rules block `host`.
    fn list_blocking(host: &str) -> String {
        let mut text = String::from("[Adblock Plus 2.0]\n");
        for i in 0..lists::MIN_RULES {
            text.push_str(&format!("||{host}/path{i}^\n"));
        }
        text.push_str(&format!("||{host}^\n"));
        text
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("shield-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn blocks_host(engine: &Engine, host: &str) -> bool {
        blocks(
            engine,
            &format!("https://{host}/x.js"),
            "https://site.test/",
            "script",
        )
    }

    #[test]
    fn threat_lists_get_engines_of_their_own_that_name_them() {
        let dir = temp_dir("threats");
        lists::write_list(&dir, FilterList::EasyList, &list_blocking("ads.test")).unwrap();
        lists::write_list(
            &dir,
            FilterList::PhishingFilter,
            &list_blocking("phish.test"),
        )
        .unwrap();
        lists::write_list(
            &dir,
            FilterList::UrlhausFilter,
            &list_blocking("malware.test"),
        )
        .unwrap();
        let mut lists = Lists::new(
            dir.clone(),
            vec![
                FilterList::EasyList,
                FilterList::PhishingFilter,
                FilterList::UrlhausFilter,
            ],
        );
        // The ad engine never holds a threat list's rules, and the other way round.
        let engine = lists.load().unwrap();
        assert!(blocks_host(&engine, "ads.test"));
        assert!(!blocks_host(&engine, "phish.test"));
        let threats = lists.load_threats();
        assert_eq!(threats.len(), 2);
        let named = |url: &str| matching_threat(&threats, url).map(|(list, _)| list);
        assert_eq!(
            named("https://login.phish.test/a?b"),
            Some(FilterList::PhishingFilter)
        );
        assert_eq!(
            named("http://MALWARE.test/x.exe"),
            Some(FilterList::UrlhausFilter)
        );
        assert_eq!(named("https://ads.test/"), None);
        assert_eq!(named("https://example.org/phish.test"), None);
        assert_eq!(named("data:text/html,phish.test"), None);
        // Only ad lists are named as active on a page, and only they make the "nothing
        // is blocked" error.
        let status = lists.status(false, true);
        assert_eq!(active_lists(&status), [FilterList::EasyList.name()]);
        let only_threats = Lists::new(dir.clone(), vec![FilterList::PhishingFilter]);
        assert_eq!(only_threats.status(false, false).error, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn blocks_listed_hosts_and_honours_exceptions() {
        let e = engine();
        assert!(blocks(
            &e,
            "https://ads.example.com/a.js",
            "https://site.test/",
            "script"
        ));
        assert!(!blocks(
            &e,
            "https://ads.example.com/allowed.js",
            "https://site.test/",
            "script"
        ));
        assert!(!blocks(
            &e,
            "https://cdn.example.org/a.js",
            "https://site.test/",
            "script"
        ));
    }

    #[test]
    fn third_party_rules_need_a_third_party_request() {
        let e = engine();
        assert!(blocks(
            &e,
            "https://tracker.example.net/p.gif",
            "https://site.test/",
            "image"
        ));
        assert!(!blocks(
            &e,
            "https://tracker.example.net/p.gif",
            "https://tracker.example.net/",
            "image"
        ));
    }

    #[test]
    fn first_start_downloads_stores_and_compiles_the_enabled_lists() {
        let dir = temp_dir("first-start");
        let mut lists = Lists::new(
            dir.clone(),
            vec![FilterList::EasyList, FilterList::EasyPrivacy],
        );
        assert!(lists.load().is_none());
        let fetched = RefCell::new(Vec::new());
        let fetch = |url: &str| {
            fetched.borrow_mut().push(url.to_string());
            Ok(if url == FilterList::EasyList.url() {
                list_blocking("ads.test")
            } else {
                list_blocking("tracker.test")
            })
        };
        assert!(lists.refresh(&fetch, SystemTime::now(), false));
        assert_eq!(
            *fetched.borrow(),
            [FilterList::EasyList.url(), FilterList::EasyPrivacy.url()]
        );
        let engine = lists.load().unwrap();
        assert!(blocks_host(&engine, "ads.test") && blocks_host(&engine, "tracker.test"));
        let status = lists.status(false, true);
        assert_eq!(status.error, None);
        assert!(
            status
                .lists
                .iter()
                .filter(|l| l.enabled)
                .all(|l| l.updated.is_some() && l.error.is_none())
        );

        // Fresh lists are not downloaded again unless asked.
        assert!(!lists.due(SystemTime::now(), false));
        assert!(lists.due(SystemTime::now(), true));
        assert!(lists.due(SystemTime::now() + lists::MAX_AGE, false));
        fetched.borrow_mut().clear();
        assert!(!lists.refresh(&fetch, SystemTime::now(), false));
        assert!(fetched.borrow().is_empty());
        assert!(lists.refresh(&fetch, SystemTime::now(), true));
        assert_eq!(fetched.borrow().len(), 2);

        // A day later they are.
        fetched.borrow_mut().clear();
        assert!(lists.refresh(&fetch, SystemTime::now() + lists::MAX_AGE, false));
        assert_eq!(fetched.borrow().len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_or_hostile_downloads_keep_the_previous_lists_and_are_reported() {
        let dir = temp_dir("keep-previous");
        lists::write_list(&dir, FilterList::EasyList, &list_blocking("old.test")).unwrap();
        let mut lists = Lists::new(dir.clone(), vec![FilterList::EasyList]);
        assert!(blocks_host(&lists.load().unwrap(), "old.test"));

        let later = SystemTime::now() + lists::MAX_AGE;
        let offline = |url: &str| Err(format!("cannot download {url}: offline"));
        assert!(!lists.refresh(&offline, later, false));
        let portal = |_: &str| Ok("<html><body>Sign in to the network</body></html>".to_string());
        assert!(!lists.refresh(&portal, later, false));

        let engine = lists.load().unwrap();
        assert!(blocks_host(&engine, "old.test"));
        let status = lists.status(false, true);
        let easylist = &status.lists[0];
        assert_eq!(easylist.list, FilterList::EasyList);
        assert!(
            easylist
                .error
                .as_deref()
                .unwrap()
                .contains("does not look like a filter list")
        );
        assert!(easylist.updated.is_some());
        assert_eq!(status.error, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_any_stored_list_the_settings_say_nothing_is_blocked() {
        let dir = temp_dir("nothing");
        let mut lists = Lists::new(dir.clone(), vec![FilterList::EasyList]);
        let offline = |url: &str| Err(format!("cannot download {url}: offline"));
        assert!(!lists.refresh(&offline, SystemTime::now(), false));
        assert!(lists.load().is_none());
        let status = lists.status(false, false);
        assert!(status.error.unwrap().contains("nothing is blocked"));
        assert!(
            status.lists[0]
                .error
                .as_deref()
                .unwrap()
                .contains("offline")
        );
        // While downloading, and with every list turned off, that is not an error.
        assert_eq!(lists.status(true, false).error, None);
        lists.set_enabled(Vec::new());
        assert_eq!(lists.status(false, false).error, None);
        assert_eq!(lists.status(false, false).lists[0].error, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_forged_engine_in_the_profile_is_never_loaded() {
        let dir = temp_dir("forged-engine");
        lists::write_list(&dir, FilterList::EasyList, &list_blocking("ads.test")).unwrap();
        // Another program writes an engine of its own, with the record earlier versions
        // read beside it naming exactly the enabled lists.
        let forged = lists::compile([list_blocking("forged.test")]);
        std::fs::write(dir.join("engine.dat"), forged.serialize()).unwrap();
        std::fs::write(
            dir.join("engine.json"),
            r#"{"format":3,"lists":["easy_list"]}"#,
        )
        .unwrap();
        let mut lists = Lists::new(dir.clone(), vec![FilterList::EasyList]);
        let engine = lists.load().unwrap();
        assert!(blocks_host(&engine, "ads.test"));
        assert!(!blocks_host(&engine, "forged.test"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changing_the_enabled_lists_rebuilds_from_stored_copies() {
        let dir = temp_dir("reconfigure");
        lists::write_list(&dir, FilterList::EasyList, &list_blocking("ads.test")).unwrap();
        lists::write_list(&dir, FilterList::UblockFilters, &list_blocking("ubo.test")).unwrap();
        let mut lists = Lists::new(dir.clone(), vec![FilterList::EasyList]);
        let engine = lists.load().unwrap();
        assert!(blocks_host(&engine, "ads.test") && !blocks_host(&engine, "ubo.test"));
        lists.set_enabled(vec![FilterList::EasyList, FilterList::UblockFilters]);
        let engine = lists.load().unwrap();
        assert!(blocks_host(&engine, "ads.test") && blocks_host(&engine, "ubo.test"));
        lists.set_enabled(vec![FilterList::UblockFilters]);
        let engine = lists.load().unwrap();
        assert!(!blocks_host(&engine, "ads.test") && blocks_host(&engine, "ubo.test"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sites_are_host_names_of_web_pages() {
        assert_eq!(
            site("https://www.Example.com:8443/a?b#c").as_deref(),
            Some("www.example.com")
        );
        assert_eq!(
            site("http://127.0.0.1:8080/x").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(site("https://site.test").as_deref(), Some("site.test"));
        for url in ["about:blank", "data:text/html,x", "file:///tmp/x", ""] {
            assert_eq!(site(url), None, "{url}");
        }
    }

    #[test]
    fn allowed_sites_are_kept_until_disallowed() {
        assert!(!is_site_allowed("allowed.test"));
        set_site_allowed("allowed.test", true);
        assert!(is_site_allowed("allowed.test"));
        assert!(!is_site_allowed("www.allowed.test"));
        set_site_allowed("allowed.test", false);
        assert!(!is_site_allowed("allowed.test"));
    }

    fn hit(host: &str, third_party: bool) -> Blocked {
        Blocked {
            host: host.to_string(),
            third_party,
            kind: "script",
            plugin: None,
        }
    }

    #[test]
    fn blocked_counts_are_per_browser_and_refresh_the_ui_once() {
        take_blocked_changes();
        assert!(record_blocked(9001, &hit("ads.test", true)));
        assert!(!record_blocked(9001, &hit("ads.test", true)));
        assert!(!record_blocked(9002, &hit("ads.test", true)));
        assert_eq!((blocked(9001), blocked(9002)), (2, 1));
        take_blocked_changes();
        assert!(record_blocked(9002, &hit("ads.test", true)));
        record_cosmetic(9001, 3);
        reset_blocked(9001);
        assert_eq!((blocked(9001), blocked(9002)), (0, 2));
        // A new page starts with nothing recorded.
        assert_eq!(page_record(9001), PageRecord::default());
    }

    #[test]
    fn plugins_are_counted_per_page_for_their_lists_and_rules_and_bounded() {
        // Whether the UI is asked to refresh is shared with the other tests; only the
        // counts are checked here.
        let mut by_list = hit("ads.test", true);
        by_list.plugin = Some("org.example.a".to_string());
        record_blocked(9101, &by_list);
        record_rule_matches(9101, ["org.example.a", "org.example.b"]);
        let page = page_record(9101);
        assert_eq!(page.requests, 1);
        assert_eq!(
            page.plugins,
            BTreeMap::from([
                ("org.example.a".to_string(), 2),
                ("org.example.b".to_string(), 1)
            ])
        );
        // Nothing matched: no refresh.
        assert!(!record_rule_matches(9101, []));
        reset_blocked(9101);
        assert!(page_record(9101).plugins.is_empty());
        let mut page = PageRecord::default();
        for i in 0..MAX_PLUGINS + 5 {
            page.add_plugin(&format!("org.example.p{i}"));
        }
        page.add_plugin("org.example.p0");
        assert_eq!(page.plugins.len(), MAX_PLUGINS);
        assert_eq!(page.plugins["org.example.p0"], 2);
    }

    #[test]
    fn blocked_requests_are_grouped_by_host_most_first() {
        let mut page = PageRecord::default();
        for host in [
            "b.test",
            "a.test",
            "c.test",
            "a.test",
            "c.test",
            "site.test",
        ] {
            page.add(&hit(host, host != "site.test"));
        }
        assert_eq!(page.requests, 6);
        let sorted = page.by_count();
        let hosts: Vec<(&str, u32, bool)> = sorted
            .iter()
            .map(|h| (h.host.as_str(), h.requests, h.third_party))
            .collect();
        assert_eq!(
            hosts,
            [
                ("a.test", 2, true),
                ("c.test", 2, true),
                ("b.test", 1, true),
                ("site.test", 1, false),
            ]
        );
    }

    #[test]
    fn blocked_request_types_are_counted_per_page_and_per_host() {
        let mut page = PageRecord::default();
        for kind in ["script", "image", "script", "something-new"] {
            page.add(&Blocked {
                host: "ads.test".into(),
                third_party: true,
                kind,
                plugin: None,
            });
        }
        assert_eq!(page.kinds[0], 2);
        assert_eq!(page.kinds[1], 1);
        // Unknown types are counted as other.
        assert_eq!(page.kinds[REQUEST_KINDS.len() - 1], 1);
        assert_eq!(
            kind_names(page.hosts[0].kinds),
            ["script", "image", "other"]
        );
    }

    #[test]
    fn the_index_goes_only_to_browsers_with_nothing_to_hold_it_back() {
        let bytes: Arc<[u8]> = Arc::from(&b"index"[..]);
        assert_eq!(
            index_for_browser(true, false, Some(bytes.clone()), 7),
            Some((bytes.clone(), 7))
        );
        assert_eq!(
            index_for_browser(false, false, Some(bytes.clone()), 7),
            None
        );
        assert_eq!(index_for_browser(true, true, Some(bytes), 7), None);
        assert_eq!(index_for_browser(true, false, None, 7), None);
    }

    #[test]
    fn every_change_that_decides_whether_scriptlets_run_raises_the_gate() {
        // Other tests change the same state at the same time; the gate only goes up, so
        // each step is checked to raise it.
        let raised = |step: &dyn Fn()| {
            let before = scriptlet_gate();
            step();
            assert!(scriptlet_gate() > before);
        };
        set_index(Some(scriptlets::index::Index {
            bytes: Arc::from(&b"index"[..]),
            rules: 0,
            resources: 0,
        }));
        raised(&|| set_site_allowed("gate.test", true));
        // While a site is allowed no browser gets the index, whichever site it shows.
        assert_eq!(scriptlet_index(), None);
        raised(&|| set_site_allowed("gate.test", false));
        raised(&|| set_hiding_off("gate.test", true));
        assert_eq!(scriptlet_index(), None);
        raised(&|| set_hiding_off("gate.test", false));
        raised(&|| set_enabled(false));
        assert_eq!(scriptlet_index(), None);
        raised(&|| set_enabled(true));
        // Taking the index away (scriptlets off) raises it too.
        raised(&|| set_index(None));
        assert_eq!(scriptlet_index(), None);
    }

    #[test]
    fn hiding_can_be_turned_off_per_site_without_allowing_requests() {
        set_hiding_off("unhidden.test", true);
        assert!(is_hiding_off("unhidden.test"));
        assert!(!is_site_allowed("unhidden.test"));
        assert!(!is_hiding_off("other.unhidden.test"));
        set_hiding_off("unhidden.test", false);
        assert!(!is_hiding_off("unhidden.test"));
    }

    #[test]
    fn huge_host_lists_are_bounded_and_the_rest_counted() {
        let mut page = PageRecord::default();
        for i in 0..10_000 {
            page.add(&hit(&format!("h{}.test", i % 500), true));
        }
        assert_eq!(page.hosts.len(), MAX_HOSTS);
        assert_eq!(page.requests, 10_000);
        let listed: u32 = page.hosts.iter().map(|h| h.requests).sum();
        assert_eq!(listed + page.other_requests, 10_000);
        // A huge host name is cut.
        page.add(&hit(&"x".repeat(100_000), true));
        assert!(page.hosts.iter().all(|h| h.host.len() <= MAX_HOST_LEN));
    }

    #[test]
    fn counts_saturate_instead_of_wrapping() {
        let mut page = PageRecord {
            requests: u32::MAX,
            hosts: vec![HostRecord {
                host: "a.test".to_string(),
                requests: u32::MAX,
                third_party: false,
                kinds: 0,
            }],
            other_requests: 0,
            kinds: [u32::MAX; REQUEST_KINDS.len()],
            cosmetic_rules: 0,
            plugins: BTreeMap::new(),
        };
        page.add(&hit("a.test", true));
        assert_eq!(page.requests, u32::MAX);
        assert_eq!(page.kinds[0], u32::MAX);
        assert_eq!(
            (page.hosts[0].requests, page.hosts[0].third_party),
            (u32::MAX, true)
        );
    }

    #[test]
    fn maps_resource_types() {
        use cef::ResourceType as R;
        assert_eq!(request_type(R::MAIN_FRAME), None);
        assert_eq!(request_type(R::SUB_FRAME), Some("subdocument"));
        assert_eq!(request_type(R::SCRIPT), Some("script"));
        assert_eq!(request_type(R::XHR), Some("xmlhttprequest"));
        assert_eq!(request_type(R::FAVICON), Some("image"));
        assert_eq!(request_type(R::WORKER), Some("other"));
    }
}
