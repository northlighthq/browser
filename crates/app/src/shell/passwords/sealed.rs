//! Protected containers' sealed state: their tab session, and at level "cookies" their
//! cookies, sealed under their keyring
//! (`docs/adr/0025-protected-container-encryption-levels.md`), and locking them.
//!
//! At level "cookies" the container's context is memory-only. When it opens, the vault's
//! thread reads the sealed state, the cookies are set in the fresh context before any
//! tab of the container gets a browser, and the window offers to bring back the tabs.
//! While the container is unlocked its cookies and tabs are read again and sealed: every
//! [`SNAPSHOT_EVERY_MS`] when something changed, before the window closes and when it
//! locks. Locking then closes its tabs, so which tabs it had is known only to its
//! keyring. At level "passwords" only the tabs are sealed (its cookies are on disk in
//! the container's directory).
//!
//! Never overwrite what was not read: a container is snapshotted only once its state
//! was loaded (or found absent) and every cookie was set ([`Phase::Ready`]). If the
//! sealed file cannot be opened, the container's tabs do not open and the file stays.
//!
//! At level "everything" its site data is sealed too, in a file of its own
//! (`site_sealing`): put back after the cookies and before the tabs open, and exported
//! when it locks or the browser exits.

use super::*;
use crate::passwords::keys::Plain;
use crate::workspace::container_site_data::{OriginLog, SiteData};
use crate::workspace::container_state::{self, SavedCookie, SavedGroup, SavedTab, State};
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

/// How often an unlocked container's state is sealed again when it changed, in ms.
const SNAPSHOT_EVERY_MS: i64 = 120_000;

/// A protected container whose state is sealed, while its context exists.
pub(in crate::shell) struct Sealed {
    pub(super) keyring: KeyringId,
    phase: Phase,
    /// CEF initialized the container's context (`tab_views::context_ready`).
    initialized: bool,
    /// Digest of the plaintext sealed last, so an unchanged state is not written again.
    last: Option<u64>,
    /// The origins its pages were on, and those whose site data was put back: the
    /// origins whose site data is exported.
    pub(super) origins: OriginLog,
    /// Where its sealed site data stands.
    pub(super) site: Site,
    /// Browsers of its tabs that are closing for a lock: its site data is exported once
    /// they are gone, so no page writes while it is read.
    pub(super) closing: HashSet<i32>,
}

impl Sealed {
    /// Restored: snapshots may be taken.
    pub(super) fn ready(&self) -> bool {
        matches!(self.phase, Phase::Ready)
    }

    /// Its cookies are set and its tabs wait for its site data.
    pub(super) fn waiting_for_site_data(&self) -> bool {
        matches!(self.phase, Phase::SiteData)
    }
}

/// Where restoring a container stands.
enum Phase {
    /// The vault's thread is reading the sealed state.
    Loading,
    /// The state arrived; it waits for the context.
    Loaded(State),
    /// Cookies are being set: answers still to come, and how many CEF refused.
    Setting { left: usize, refused: usize },
    /// Cookies are set; its site data is being read or put back.
    SiteData,
    /// Restored: snapshots may be taken.
    Ready,
}

/// Where a container's sealed site data stands.
pub(super) enum Site {
    /// Not kept: its level keeps no site data, and nothing was read.
    Off,
    /// The vault's thread is reading the sealed site data.
    Loading,
    /// The sealed site data arrived (`None`: there is none yet).
    Loaded(Option<SiteData>),
    /// It is being put back.
    Restoring,
    /// Put back, or there was none: exported over the file when it locks.
    Kept,
    /// The file could not be read or put back: it is left as it is, and nothing is
    /// exported over it until it was put back at a later unlock.
    Untouched,
}

/// Tabs a container had open, offered to the user once it is unlocked.
pub(in crate::shell) struct RestoreOffer {
    pub(in crate::shell) container: ContainerId,
    groups: Vec<SavedGroup>,
    tabs: Vec<SavedTab>,
    active: Option<usize>,
}

/// A snapshot waiting for CEF's cookie visit.
pub(in crate::shell) struct Snapshot {
    container: ContainerId,
    keyring: KeyringId,
    state: State,
    /// Seal even if nothing changed.
    force: bool,
    /// What happens once the snapshot is handed to the vault's thread (or skipped).
    then: Option<Box<dyn FnOnce()>>,
}

/// The offer the UI shows: the first one waiting.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(in crate::shell) struct UiRestoreOffer {
    container: ContainerId,
    name: String,
    tabs: u32,
}

/// How long the window waits for the snapshots it takes before closing, in ms.
const EXIT_DEADLINE_MS: i64 = 5_000;

/// The origins the pages of protected container `id` were on while it was open, and
/// those whose site data was put back (the origins whose site data is exported); none
/// for a container that is not open.
pub(in crate::shell) fn visited_origins(s: &Shell, id: ContainerId) -> Vec<String> {
    s.passwords.sealed.get(&id).map_or_else(Vec::new, |sealed| {
        sealed
            .origins
            .origins()
            .iter()
            .map(|o| o.to_string())
            .collect()
    })
}

/// Whether container `id` is protected: its tabs are sealed, and its context waits for
/// the sealed state before its tabs open.
pub(in crate::shell) fn is_sealed(s: &Shell, id: ContainerId) -> bool {
    s.containers
        .get(id)
        .is_some_and(|c| c.protection().is_some())
}

/// Whether container `id` keeps its cookies sealed (levels "cookies" and "everything",
/// whose context is memory-only).
fn keeps_cookies(s: &Shell, id: ContainerId) -> bool {
    s.containers
        .get(id)
        .and_then(Container::protection)
        .is_some_and(session::Protection::memory_only)
}

/// Whether container `id` keeps its site data sealed (level "everything").
fn keeps_site_data(s: &Shell, id: ContainerId) -> bool {
    s.containers
        .get(id)
        .and_then(Container::protection)
        .is_some_and(session::Protection::keeps_site_data)
}

fn keyring_of(s: &Shell, id: ContainerId) -> Option<KeyringId> {
    let keyring = s.containers.get(id)?.keyring.clone()?;
    KeyringId::from_hex(&String::from(keyring))
}

/// The context of sealed container `id` is being created: its sealed state is read.
pub(in crate::shell) fn begin_restore(id: ContainerId) -> Result<(), String> {
    let keyring = with_shell(|s| keyring_of(s, id)).ok_or("the container has no valid keyring")?;
    let site_data = with_shell(|s| keeps_site_data(s, id));
    with_shell(|s| {
        s.passwords.sealed.insert(
            id,
            Sealed {
                keyring,
                phase: Phase::Loading,
                initialized: false,
                last: None,
                origins: OriginLog::default(),
                site: if site_data { Site::Loading } else { Site::Off },
                closing: HashSet::new(),
            },
        );
    });
    let op = next_op(After::OpenState(id));
    keys::submit(Job::OpenContainer {
        op,
        keyring,
        container: id,
    })?;
    if site_data {
        open_site_data(id, keyring)?;
    }
    Ok(())
}

/// Asks the vault's thread for the sealed site data of container `id`.
fn open_site_data(id: ContainerId, keyring: KeyringId) -> Result<(), String> {
    let op = next_op(After::OpenSiteData(id));
    keys::submit(Job::OpenSiteData {
        op,
        keyring,
        container: id,
    })
    .inspect_err(|_| {
        with_shell(|s| s.passwords.afters.remove(&op));
    })
}

/// The sealed site data of container `id` arrived (`None`: it has none yet).
pub(super) fn site_data_arrived(id: ContainerId, data: Option<SiteData>) {
    let changed_level = with_shell(|s| {
        let sealed = s.passwords.sealed.get_mut(&id)?;
        if !matches!(sealed.site, Site::Loading) {
            return None;
        }
        if sealed.ready() {
            // Its level became "everything" while it was open: its pages exist, so
            // nothing is put back now. A file found then is left for the next unlock.
            let found = data.is_some();
            sealed.site = if found { Site::Untouched } else { Site::Kept };
            return Some(found);
        }
        sealed.site = Site::Loaded(data);
        None
    });
    match changed_level {
        Some(true) => {
            with_shell(|s| {
                let name = s
                    .containers
                    .get(id)
                    .map_or_else(|| format!("container {id}"), |c| format!("\"{}\"", c.name));
                s.notices.push(Level::Info, Topic::Containers, format!(
                    "Site data saved earlier for {name} comes back at its next unlock; until then its site data is not saved."
                ));
            });
            push_state();
        }
        Some(false) => {}
        None => site_sealing::restore_site_data(id),
    }
}

/// The sealed site data of container `id` cannot be opened: its tabs open without it,
/// the user is told, and the file is left as it is.
pub(super) fn site_data_failed(id: ContainerId, why: &str) {
    let loading = with_shell(|s| {
        s.passwords
            .sealed
            .get(&id)
            .is_some_and(|sealed| matches!(sealed.site, Site::Loading))
    });
    if loading {
        site_sealing::restore_failed(id, why);
    }
}

/// The site data of container `id` could not be sealed.
pub(super) fn site_seal_failed(id: ContainerId, why: &str) {
    site_sealing::site_not_saved(id, why);
}

/// A page of container `id` committed `url` in its main frame: its origin's site data is
/// exported with the container's.
pub(in crate::shell) fn visited_origin(id: ContainerId, url: &str) {
    with_shell(|s| {
        if let Some(sealed) = s.passwords.sealed.get_mut(&id) {
            sealed.origins.record(url);
        }
    });
}

/// Changes the level of protected container `id`. Only "cookies" to "everything" is
/// offered: both keep the context in memory, so nothing on disk changes; its site data
/// is sealed from its next lock on. If it is open, a site-data file left from before is
/// looked for first, so it is never overwritten unread.
pub(in crate::shell) fn set_protection(
    id: ContainerId,
    protection: session::Protection,
) -> Result<(), String> {
    let changed = containers_changed(with_shell(|s| s.containers.set_protection(id, protection)));
    changed?;
    let open = with_shell(|s| {
        let keeps = keeps_site_data(s, id);
        let sealed = s.passwords.sealed.get_mut(&id)?;
        if !matches!(sealed.site, Site::Off) || !keeps {
            return None;
        }
        sealed.site = Site::Loading;
        Some(sealed.keyring)
    });
    if let Some(keyring) = open
        && let Err(e) = open_site_data(id, keyring)
    {
        site_data_failed(id, &e);
    }
    Ok(())
}

/// CEF initialized the context of sealed container `id`.
pub(in crate::shell) fn restore_context_ready(id: ContainerId) {
    with_shell(|s| {
        if let Some(sealed) = s.passwords.sealed.get_mut(&id) {
            sealed.initialized = true;
        }
    });
    advance(id);
}

/// The sealed state of container `id` arrived (`None`: it has none yet).
pub(super) fn state_arrived(id: ContainerId, state: Option<State>) {
    let known = with_shell(|s| {
        let sealed = s.passwords.sealed.get_mut(&id)?;
        matches!(sealed.phase, Phase::Loading).then(|| {
            sealed.phase = Phase::Loaded(state.unwrap_or_default());
        })
    });
    if known.is_some() {
        advance(id);
    }
}

/// The sealed state of container `id` cannot be opened: its tabs do not open, and the
/// file is left as it is.
pub(super) fn state_failed(id: ContainerId, why: &str) {
    with_shell(|s| s.passwords.sealed.remove(&id));
    context_failed(Session::Container { id }, why);
}

/// Sealing the state of container `id` failed: the user is told, since a later restore
/// would bring back an older state.
pub(super) fn seal_failed(id: ContainerId, why: &str) {
    eprintln!("error: cannot seal the state of container {id}: {why}");
    with_shell(|s| {
        if let Some(sealed) = s.passwords.sealed.get_mut(&id) {
            sealed.last = None;
        }
        let name = s
            .containers
            .get(id)
            .map_or_else(|| format!("container {id}"), |c| format!("\"{}\"", c.name));
        s.notices.push(
            Level::Error,
            Topic::Containers,
            format!("The cookies and tabs of {name} could not be saved: {why}."),
        );
    });
    push_state();
}

/// Sets the loaded cookies once the context is initialized; tabs wait until every
/// cookie was answered.
fn advance(id: ContainerId) {
    let found = with_shell(|s| {
        let sealed = s.passwords.sealed.get_mut(&id)?;
        if !sealed.initialized || !matches!(sealed.phase, Phase::Loaded(_)) {
            return None;
        }
        let Phase::Loaded(state) = std::mem::replace(&mut sealed.phase, Phase::Ready) else {
            return None;
        };
        let context = s.contexts.get(&Session::Container { id }).cloned();
        Some((state, context))
    });
    let Some((state, context)) = found else {
        return;
    };
    let State {
        cookies,
        groups,
        tabs,
        active,
    } = state;
    if !tabs.is_empty() {
        with_shell(|s| {
            s.passwords.offers.retain(|o| o.container != id);
            s.passwords.offers.push(RestoreOffer {
                container: id,
                groups,
                tabs,
                active,
            });
        });
    }
    if cookies.is_empty() {
        restored(id, 0);
        return;
    }
    let Some(manager) = context.and_then(|c| c.cookie_manager(None)) else {
        state_failed(
            id,
            "its cookies cannot be set: the context has no cookie manager",
        );
        return;
    };
    with_shell(|s| {
        if let Some(sealed) = s.passwords.sealed.get_mut(&id) {
            sealed.phase = Phase::Setting {
                left: cookies.len(),
                refused: 0,
            };
        }
    });
    for cookie in &cookies {
        let restore = container_state::restore(cookie);
        let mut callback = CookieSetCallback::new(id);
        let cef_cookie = cef_cookie(cookie, &restore.domain);
        let accepted = manager.set_cookie(
            Some(&CefString::from(restore.url.as_str())),
            Some(&cef_cookie),
            Some(&mut callback),
        );
        if accepted != 1 {
            // Refused at once: no answer will come.
            cookie_set(id, false);
        }
    }
}

pub(in crate::shell) fn cef_cookie(cookie: &SavedCookie, domain: &str) -> Cookie {
    use cef::sys::{cef_cookie_priority_t as P, cef_cookie_same_site_t as S};
    let same_site = match cookie.same_site {
        1 => S::CEF_COOKIE_SAME_SITE_NO_RESTRICTION,
        2 => S::CEF_COOKIE_SAME_SITE_LAX_MODE,
        3 => S::CEF_COOKIE_SAME_SITE_STRICT_MODE,
        _ => S::CEF_COOKIE_SAME_SITE_UNSPECIFIED,
    };
    let priority = match cookie.priority {
        0 => P::CEF_COOKIE_PRIORITY_LOW,
        2 => P::CEF_COOKIE_PRIORITY_HIGH,
        _ => P::CEF_COOKIE_PRIORITY_MEDIUM,
    };
    Cookie {
        size: std::mem::size_of::<cef::sys::_cef_cookie_t>(),
        name: CefString::from(cookie.name.as_str()),
        value: CefString::from(cookie.value.as_str()),
        domain: CefString::from(domain),
        path: CefString::from(cookie.path.as_str()),
        secure: i32::from(cookie.secure),
        httponly: i32::from(cookie.http_only),
        creation: Basetime {
            val: cookie.creation,
        },
        last_access: Basetime {
            val: cookie.last_access,
        },
        has_expires: i32::from(cookie.expires.is_some()),
        expires: Basetime {
            val: cookie.expires.unwrap_or(0),
        },
        same_site: same_site.into(),
        priority: priority.into(),
    }
}

/// CEF answered one cookie of container `id`.
fn cookie_set(id: ContainerId, success: bool) {
    let done = with_shell(|s| {
        let sealed = s.passwords.sealed.get_mut(&id)?;
        let Phase::Setting { left, refused } = &mut sealed.phase else {
            return None;
        };
        *left = left.saturating_sub(1);
        *refused += usize::from(!success);
        (*left == 0).then_some(*refused)
    });
    if let Some(refused) = done {
        restored(id, refused);
    }
}

/// Every cookie of container `id` was answered: its site data is put back, then its
/// tabs open.
fn restored(id: ContainerId, refused: usize) {
    with_shell(|s| {
        if let Some(sealed) = s.passwords.sealed.get_mut(&id) {
            sealed.phase = Phase::SiteData;
        }
        if refused > 0 {
            let name = s
                .containers
                .get(id)
                .map_or_else(|| format!("container {id}"), |c| format!("\"{}\"", c.name));
            eprintln!("warning: {refused} cookies of container {id} could not be set again");
            s.notices.push(Level::Error, Topic::Containers, format!(
                "{refused} saved cookies of {name} could not be restored; some sites may ask you to sign in again."
            ));
        }
    });
    site_sealing::restore_site_data(id);
}

/// Container `id` is restored: its tabs open, and snapshots may be taken from now on.
pub(super) fn open_container(id: ContainerId) {
    let known = with_shell(|s| {
        let sealed = s.passwords.sealed.get_mut(&id)?;
        sealed.phase = Phase::Ready;
        Some(())
    });
    if known.is_some() {
        open_waiting(Session::Container { id });
    }
    push_state();
}

wrap_set_cookie_callback! {
    struct CookieSetCallback {
        container: ContainerId,
    }

    impl SetCookieCallback {
        fn on_complete(&self, success: i32) {
            let mut task = CookieSetTask::new(self.container, success == 1);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a restored cookie's answer; the container's tabs stay waiting");
            }
        }
    }
}

wrap_task! {
    struct CookieSetTask {
        container: ContainerId,
        success: bool,
    }

    impl Task {
        fn execute(&self) {
            cookie_set(self.container, self.success);
        }
    }
}

/// The context of container `id` is gone (deleted, locked): nothing more is sealed for
/// it until it opens again.
pub(in crate::shell) fn forget_sealed(id: ContainerId) {
    with_shell(|s| {
        s.passwords.sealed.remove(&id);
        s.passwords.offers.retain(|o| o.container != id);
    });
    site_sealing::cancel_site_job(id);
}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

/// Reads the cookies and tabs of sealed container `id` and hands them to the vault's
/// thread to seal (only when they changed, unless `force`), then runs `then`. Nothing is
/// read or sealed, and `then` runs at once, when the container is not restored (its
/// state was never read, so sealing would overwrite it) or its keyring is locked.
pub(in crate::shell) fn snapshot(id: ContainerId, force: bool, then: Option<Box<dyn FnOnce()>>) {
    let session = Session::Container { id };
    let prepared = with_shell(|s| {
        let sealed = s.passwords.sealed.get(&id)?;
        if !matches!(sealed.phase, Phase::Ready) || !is_unlocked(s, sealed.keyring) {
            return None;
        }
        let context = s.contexts.get(&session).cloned()?;
        let keyring = sealed.keyring;
        let mut state = tabs_of(s, session);
        // Tabs offered but not brought back yet stay sealed with the open ones, so an
        // offer that is ignored or declined is made again at the next unlock.
        if let Some(offer) = s.passwords.offers.iter().find(|o| o.container == id) {
            append_offer(&mut state, offer);
        }
        s.passwords.next_snapshot = s.passwords.next_snapshot.wrapping_add(1);
        let token = s.passwords.next_snapshot;
        Some((context, keyring, state, token, keeps_cookies(s, id)))
    });
    let Some((context, keyring, state, token, with_cookies)) = prepared else {
        if let Some(then) = then {
            then();
        }
        return;
    };
    with_shell(|s| {
        s.passwords.snapshots.insert(
            token,
            Snapshot {
                container: id,
                keyring,
                state,
                force,
                then,
            },
        );
    });
    // Level "passwords": its cookies are in its own directory, only the tabs are sealed.
    if !with_cookies {
        visited(token, Vec::new());
        return;
    }
    let then_of =
        |token: u32| with_shell(|s| s.passwords.snapshots.remove(&token)).and_then(|p| p.then);
    let Some(manager) = context.cookie_manager(None) else {
        let then = then_of(token);
        seal_failed(id, "the context has no cookie manager");
        if let Some(then) = then {
            then();
        }
        return;
    };
    let visit = Arc::new(Visit {
        token,
        found: Mutex::new(Vec::new()),
        started: AtomicBool::new(false),
    });
    let mut visitor = StateCookieVisitor::new(visit.clone());
    if manager.visit_all_cookies(Some(&mut visitor)) != 1 {
        let then = then_of(token);
        seal_failed(id, "CEF refused to list its cookies");
        if let Some(then) = then {
            then();
        }
        return;
    }
    visit.started.store(true, Ordering::Release);
}

/// Adds the tabs and groups of `offer` after those of `state`.
fn append_offer(state: &mut State, offer: &RestoreOffer) {
    let base = state.groups.len();
    let room = container_state::MAX_GROUPS.saturating_sub(base);
    state.groups.extend(offer.groups.iter().take(room).cloned());
    for tab in &offer.tabs {
        if state.tabs.len() >= container_state::MAX_TABS {
            break;
        }
        let mut tab = tab.clone();
        tab.group = tab.group.filter(|g| *g < room).map(|g| g + base);
        state.tabs.push(tab);
    }
}

/// The container's tabs, in the order of the tab strip, with their groups and which
/// one is active. Addresses longer than the format keeps are left out.
fn tabs_of(s: &Shell, session: Session) -> State {
    let mut state = State::default();
    let mut group_index: HashMap<GroupId, usize> = HashMap::new();
    // Every window's tabs, window by window.
    for id in &s.all_tabs() {
        let Some(entry) = s.entries.get(id).filter(|e| e.session == session) else {
            continue;
        };
        let url = entry.awaiting.as_deref().unwrap_or(&entry.url);
        if url.is_empty() || url.len() > container_state::MAX_URL_LEN {
            continue;
        }
        if state.tabs.len() >= container_state::MAX_TABS {
            break;
        }
        let group = entry.group.and_then(|g| {
            if let Some(&i) = group_index.get(&g) {
                return Some(i);
            }
            let group = s.spaces.group(g)?;
            if state.groups.len() >= container_state::MAX_GROUPS {
                return None;
            }
            state.groups.push(SavedGroup {
                name: container_state::cut(&group.name, container_state::MAX_TITLE_LEN),
                color: group.color,
            });
            group_index.insert(g, state.groups.len() - 1);
            Some(state.groups.len() - 1)
        });
        if state.active.is_none() && s.windows.values().any(|win| win.tabs.active() == Some(*id)) {
            state.active = Some(state.tabs.len());
        }
        state.tabs.push(SavedTab {
            url: url.to_string(),
            title: container_state::cut(&entry.title, container_state::MAX_TITLE_LEN),
            pinned: entry.pinned,
            group,
        });
    }
    state
}

/// One visit of a container's cookie jar. CEF calls the visitor once per cookie (or not
/// at all for an empty jar) and releases it when the visit is over; the last reference
/// going away hands the cookies to [`visited`].
struct Visit {
    token: u32,
    found: Mutex<Vec<SavedCookie>>,
    /// CEF accepted the visit; a refused one is reported by its caller.
    started: AtomicBool,
}

impl Drop for Visit {
    fn drop(&mut self) {
        if !*self.started.get_mut() {
            return;
        }
        let found = std::mem::take(self.found.get_mut().unwrap_or_else(|e| e.into_inner()));
        let mut task = CookiesReadTask::new(self.token, Arc::new(Mutex::new(Some(found))));
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post a protected container's cookies to be sealed");
        }
    }
}

wrap_cookie_visitor! {
    struct StateCookieVisitor {
        visit: Arc<Visit>,
    }

    impl CookieVisitor {
        fn visit(&self, cookie: Option<&Cookie>, _count: i32, _total: i32, _delete_cookie: Option<&mut i32>) -> i32 {
            let Some(cookie) = cookie else { return 1 };
            let saved = SavedCookie {
                name: cookie.name.to_string(),
                value: Zeroizing::new(cookie.value.to_string()),
                domain: cookie.domain.to_string(),
                path: cookie.path.to_string(),
                secure: cookie.secure == 1,
                http_only: cookie.httponly == 1,
                same_site: (*cookie.same_site.as_ref() as i32).clamp(0, 3) as u8,
                priority: (*cookie.priority.as_ref() as i32 + 1).clamp(0, 2) as u8,
                creation: cookie.creation.val,
                last_access: cookie.last_access.val,
                expires: (cookie.has_expires == 1).then_some(cookie.expires.val),
            };
            if let Ok(mut found) = self.visit.found.lock()
                && found.len() < container_state::MAX_COOKIES
            {
                found.push(saved);
            }
            1
        }
    }
}

wrap_task! {
    struct CookiesReadTask {
        token: u32,
        cookies: Arc<Mutex<Option<Vec<SavedCookie>>>>,
    }

    impl Task {
        fn execute(&self) {
            let Some(cookies) = self.cookies.lock().ok().and_then(|mut c| c.take()) else {
                return;
            };
            visited(self.token, cookies);
        }
    }
}

/// The cookies of snapshot `token` were read: the state is sealed if it changed.
fn visited(token: u32, cookies: Vec<SavedCookie>) {
    let Some(snapshot) = with_shell(|s| s.passwords.snapshots.remove(&token)) else {
        return;
    };
    let Snapshot {
        container,
        keyring,
        mut state,
        force,
        then,
    } = snapshot;
    // A cookie the format cannot hold is left out rather than losing the whole state.
    state.cookies = cookies
        .into_iter()
        .filter(|c| {
            State {
                cookies: vec![c.clone()],
                ..State::default()
            }
            .encode()
            .is_ok()
        })
        .collect();
    match state.encode() {
        Ok(plain) => {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            plain.hash(&mut hasher);
            let digest = hasher.finish();
            let changed = with_shell(|s| {
                let sealed = s.passwords.sealed.get_mut(&container)?;
                let changed = sealed.last != Some(digest);
                sealed.last = Some(digest);
                Some(changed)
            });
            if changed.is_some_and(|changed| changed || force) {
                let op = next_op(After::SealState(container));
                if let Err(e) = keys::submit(Job::SealContainer {
                    op,
                    keyring,
                    container,
                    plain: Plain(plain),
                }) {
                    with_shell(|s| s.passwords.afters.remove(&op));
                    seal_failed(container, &e);
                }
            }
        }
        Err(e) => seal_failed(container, &e),
    }
    if let Some(then) = then {
        then();
    }
}

/// Starts the periodic snapshots of unlocked sealed containers.
pub(in crate::shell) fn start_snapshots() {
    schedule(SnapshotTimerTask::new(), SNAPSHOT_EVERY_MS);
}

wrap_task! {
    struct SnapshotTimerTask {}

    impl Task {
        fn execute(&self) {
            let ids: Vec<ContainerId> = with_shell(|s| s.passwords.sealed.keys().copied().collect());
            for id in ids {
                snapshot(id, false, None);
            }
            schedule(SnapshotTimerTask::new(), SNAPSHOT_EVERY_MS);
        }
    }
}

/// Called when the window is asked to close: seals every restored container first.
/// Returns whether the window must wait; it is closed again once every snapshot was
/// handed to the vault's thread.
pub(in crate::shell) fn seal_before_exit(w: WindowId) -> bool {
    let (ids, waiting) = with_shell(|s| {
        let ids: Vec<ContainerId> = s
            .passwords
            .sealed
            .iter()
            .filter(|(_, sealed)| matches!(sealed.phase, Phase::Ready))
            .map(|(id, _)| *id)
            .collect();
        (ids, s.passwords.exit_snapshots)
    });
    match waiting {
        Some(0) => return false,
        Some(_) => return true,
        None => {}
    }
    if ids.is_empty() {
        with_shell(|s| s.passwords.exit_snapshots = Some(0));
        return false;
    }
    with_shell(|s| s.passwords.exit_snapshots = Some(ids.len()));
    // A snapshot whose cookie visit never ends must not keep the window open.
    schedule(ExitDeadlineTask::new(w), EXIT_DEADLINE_MS);
    let since = Instant::now();
    for id in ids {
        let done = Box::new(move || {
            let done = with_shell(|s| {
                let left = s.passwords.exit_snapshots.as_mut()?;
                *left = left.saturating_sub(1);
                (*left == 0).then(|| s.win(w).window.clone()).flatten()
            });
            if let Some(window) = done {
                window.close();
            }
        });
        // At level "everything" its site data follows its cookies, within the same
        // deadline; its pages are still open while it is read.
        snapshot(
            id,
            true,
            Some(Box::new(move || {
                site_sealing::seal_site_data(id, since, EXIT_DEADLINE_MS as u64, done);
            })),
        );
    }
    true
}

wrap_task! {
    struct ExitDeadlineTask {
        window: WindowId,
    }

    impl Task {
        fn execute(&self) {
            let w = self.window;
            let late = with_shell(|s| {
                let left = s.passwords.exit_snapshots.filter(|left| *left > 0)?;
                s.passwords.exit_snapshots = Some(0);
                Some((left, s.win(w).window.clone()))
            });
            if let Some((left, window)) = late {
                eprintln!(
                    "error: {left} protected containers were not sealed within {EXIT_DEADLINE_MS} ms; their last changes are lost"
                );
                if let Some(window) = window {
                    window.close();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Locking
// ---------------------------------------------------------------------------

/// Locks `keyring`, or every keyring with `None`. Each protected container of a keyring
/// being locked is snapshotted first; its tabs are closed at once (without asking the
/// page: a `beforeunload` prompt must not keep a locked container on screen), its
/// context is released once its cookies were read, and the keyrings are locked after
/// every snapshot was handed to the vault's thread, which seals them before it locks.
pub(in crate::shell) fn lock_keyrings(keyring: Option<KeyringId>) {
    let targets: Vec<ContainerId> = with_shell(|s| {
        s.containers
            .list()
            .iter()
            .filter(|c| c.protection().is_some())
            .filter(|c| keyring.is_none_or(|k| keyring_of(s, c.id) == Some(k)))
            .map(|c| c.id)
            .filter(|id| {
                let session = Session::Container { id: *id };
                s.contexts.contains_key(&session)
                    || s.preparing.contains(&session)
                    || s.entries.values().any(|e| e.session == session)
            })
            .collect()
    });
    if targets.is_empty() {
        finish_lock(keyring);
        return;
    }
    // Locking must not close a window: a window where only locked tabs are open keeps a
    // blank tab of the default session.
    let sessions: Vec<Session> = targets
        .iter()
        .map(|&id| Session::Container { id })
        .collect();
    let only_locked: Vec<WindowId> = with_shell(|s| {
        s.windows
            .iter()
            .filter(|(_, win)| {
                win.tabs.ids().iter().all(|t| {
                    s.entries
                        .get(t)
                        .is_some_and(|e| sessions.contains(&e.session))
                })
            })
            .map(|(&w, _)| w)
            .collect()
    });
    for w in only_locked {
        if let Err(e) = new_tab(w, NEW_TAB_URL, Open::Normal, None) {
            eprintln!("error: {e}");
        }
    }
    let lock = with_shell(|s| {
        s.passwords.next_lock = s.passwords.next_lock.wrapping_add(1);
        let lock = s.passwords.next_lock;
        s.passwords.locks.insert(
            lock,
            PendingLock {
                keyring,
                left: targets.len(),
                targets: targets.clone(),
                cookies: HashSet::new(),
            },
        );
        lock
    });
    // A cookie visit that never ends must not leave the keyring unlocked.
    schedule(LockDeadlineTask::new(lock), LOCK_DEADLINE_MS);
    let since = Instant::now();
    for id in targets {
        // The tab list is taken when the snapshot starts; the tabs close right after.
        // At level "everything" its site data is exported once they closed, within the
        // same deadline, and its context released after that.
        snapshot(
            id,
            true,
            Some(Box::new(move || {
                with_shell(|s| {
                    if let Some(pending) = s.passwords.locks.get_mut(&lock) {
                        pending.cookies.insert(id);
                    }
                });
                site_sealing::seal_site_data(
                    id,
                    since,
                    LOCK_DEADLINE_MS as u64,
                    Box::new(move || {
                        release_container(id);
                        lock_step(lock);
                    }),
                );
            })),
        );
        close_container_tabs(id);
    }
}

/// A lock waiting for its containers' snapshots.
pub(in crate::shell) struct PendingLock {
    keyring: Option<KeyringId>,
    /// Snapshots still to be handed to the vault's thread.
    left: usize,
    targets: Vec<ContainerId>,
    /// Containers whose cookies and tabs were handed to the vault's thread; at level
    /// "everything" their site data may still be on its way.
    cookies: HashSet<ContainerId>,
}

/// How long a lock waits for its containers' snapshots before it locks anyway, in ms.
const LOCK_DEADLINE_MS: i64 = 5_000;

/// One container of lock `lock` was snapshotted; the last one locks the keyrings.
fn lock_step(lock: u32) {
    let done = with_shell(|s| {
        let pending = s.passwords.locks.get_mut(&lock)?;
        pending.left = pending.left.saturating_sub(1);
        if pending.left > 0 {
            return None;
        }
        s.passwords.locks.remove(&lock)
    });
    if let Some(pending) = done {
        finish_lock(pending.keyring);
    }
}

/// Locks the keyrings, after the snapshots were handed to the vault's thread (which
/// seals them first).
fn finish_lock(keyring: Option<KeyringId>) {
    submit(Job::Lock { keyring });
    with_shell(|s| {
        s.passwords.logins.clear();
        s.passwords.origins.clear();
    });
    close_dropdown();
    push_state();
}

wrap_task! {
    struct LockDeadlineTask {
        lock: u32,
    }

    impl Task {
        fn execute(&self) {
            let Some(pending) = with_shell(|s| s.passwords.locks.remove(&self.lock)) else {
                return;
            };
            eprintln!(
                "error: {} protected containers were not sealed within {LOCK_DEADLINE_MS} ms; locking anyway",
                pending.left
            );
            for &id in &pending.targets {
                release_container(id);
            }
            // Only site data was late when every container's cookies and tabs were
            // handed over: those are sealed before the keyrings lock.
            let only_site_data = pending.targets.iter().all(|id| pending.cookies.contains(id));
            with_shell(|s| {
                s.notices.push(Level::Error, Topic::Containers, if only_site_data {
                    "The keyrings were locked, but the latest site data of a protected container could not be saved in time. Its cookies and tabs were saved; the site data saved before, if any, comes back when it is unlocked."
                } else {
                    "The keyrings were locked, but the latest tabs and cookies of a protected container could not be saved first."
                }
                );
            });
            finish_lock(pending.keyring);
        }
    }
}

/// Closes every tab of container `id` without asking the pages, and forgets what the
/// container's pages were allowed.
fn close_container_tabs(id: ContainerId) {
    let session = Session::Container { id };
    let tabs: Vec<(TabId, Option<Browser>)> = with_shell(|s| {
        s.permission_answers.retain(|a| a.session != session);
        // Its remembered site permissions are kept in memory only, until it locks;
        // what Chromium holds for the visits goes as its tabs close.
        s.site_permissions.forget_session(session);
        s.passwords.offers.retain(|o| o.container != id);
        let tabs: Vec<(TabId, Option<Browser>)> = s
            .entries
            .iter()
            .filter(|(_, e)| e.session == session)
            .map(|(&tab, e)| (tab, e.browser.clone()))
            .collect();
        if let Some(sealed) = s.passwords.sealed.get_mut(&id) {
            sealed.closing = tabs
                .iter()
                .filter_map(|(_, b)| b.as_ref().map(Browser::identifier))
                .collect();
        }
        tabs
    });
    for (tab, browser) in tabs {
        tab_closed(tab);
        match browser.and_then(|b| b.host()) {
            Some(host) => host.close_browser(1),
            None => close_tab_id(tab),
        }
    }
}

/// Releases the context of locked container `id`; it is created again, and its sealed
/// state read again, when the container is next opened.
fn release_container(id: ContainerId) {
    let session = Session::Container { id };
    let (context, ready) = with_shell(|s| {
        let ready = s.ready.remove(&session);
        s.preparing.remove(&session);
        s.zoom_watches.remove(&session);
        (s.contexts.remove(&session), ready)
    });
    // A context on disk (level "passwords") writes its preferences when it goes.
    if let Some(context) = context.as_ref().filter(|_| ready) {
        clear_site_records(context);
    }
    drop(context);
    forget_sealed(id);
    // Its sites leave the settings with its sealed state.
    sites_session_ended(session);
}

/// A keyring was unlocked: its protected containers open their context at once, so
/// their sealed state is read and their tabs are offered without a tab being opened
/// first.
pub(in crate::shell) fn keyrings_unlocked(unlocked: &[KeyringId]) {
    let ids: Vec<ContainerId> = with_shell(|s| {
        s.containers
            .list()
            .iter()
            .filter(|c| c.protection().is_some())
            .filter(|c| keyring_of(s, c.id).is_some_and(|k| unlocked.contains(&k)))
            .map(|c| c.id)
            .filter(|id| !s.contexts.contains_key(&Session::Container { id: *id }))
            .collect()
    });
    for id in ids {
        if let Err(e) = session_context(Session::Container { id }) {
            eprintln!("error: {e}");
        }
    }
}

// ---------------------------------------------------------------------------
// Bringing tabs back
// ---------------------------------------------------------------------------

/// The offer the UI shows, if any.
pub(in crate::shell) fn ui_offer(s: &Shell) -> Option<UiRestoreOffer> {
    let offer = s.passwords.offers.first()?;
    Some(UiRestoreOffer {
        container: offer.container,
        name: s
            .containers
            .get(offer.container)
            .map_or_else(String::new, |c| c.name.clone()),
        tabs: u32::try_from(offer.tabs.len()).unwrap_or(u32::MAX),
    })
}

/// Answers the offer of container `id`: with `restore`, its tabs open again in the
/// active workspace, with their groups, pinned state and active tab.
pub(in crate::shell) fn answer_offer(
    w: WindowId,
    id: ContainerId,
    restore: bool,
) -> Result<(), String> {
    let offer = with_shell(|s| {
        let at = s.passwords.offers.iter().position(|o| o.container == id)?;
        Some(s.passwords.offers.remove(at))
    })
    .ok_or("no tabs of that container are offered")?;
    if !restore {
        push_state();
        return Ok(());
    }
    let workspace = with_shell(|s| s.win(w).active_workspace);
    let groups: Vec<Option<GroupId>> = offer
        .groups
        .iter()
        .map(|g| {
            with_shell(|s| {
                let id = s.spaces.add_group(workspace, None).ok()?;
                // A name the format kept but `rename_group` refuses keeps "Group".
                let _ = s.spaces.rename_group(id, &g.name);
                let _ = s.spaces.color_group(id, g.color);
                Some(id)
            })
        })
        .collect();
    let mut active = None;
    for (i, tab) in offer.tabs.iter().enumerate() {
        let group = tab.group.and_then(|g| groups.get(g).copied().flatten());
        new_tab(w, &tab.url, Open::InContainer(id), group)?;
        let opened = with_shell(|s| s.win(w).tabs.active());
        if let Some(opened) = opened {
            if tab.pinned {
                set_pinned(w, opened, true)?;
            }
            if offer.active == Some(i) {
                active = Some(opened);
            }
        }
    }
    if let Some(active) = active {
        activate(active, true);
    }
    push_state();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::spaces::Color;

    fn tab(url: &str, group: Option<usize>) -> SavedTab {
        SavedTab {
            url: url.into(),
            title: String::new(),
            pinned: false,
            group,
        }
    }

    #[test]
    fn offered_tabs_are_sealed_again_after_the_open_ones_with_their_groups() {
        let group = |name: &str| SavedGroup {
            name: name.into(),
            color: Color::Red,
        };
        let mut state = State {
            groups: vec![group("open")],
            tabs: vec![tab("https://a.test/", Some(0))],
            active: Some(0),
            ..State::default()
        };
        let offer = RestoreOffer {
            container: 1,
            groups: vec![group("offered")],
            tabs: vec![
                tab("https://b.test/", Some(0)),
                tab("https://c.test/", None),
            ],
            active: Some(1),
        };
        append_offer(&mut state, &offer);
        let urls: Vec<&str> = state.tabs.iter().map(|t| t.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://a.test/", "https://b.test/", "https://c.test/"]
        );
        assert_eq!(
            state.tabs[1].group,
            Some(1),
            "the offered tab keeps its own group"
        );
        assert_eq!(state.groups[1].name, "offered");
        assert_eq!(state.tabs[2].group, None);
        assert_eq!(state.active, Some(0), "the open tab stays the active one");
        assert!(state.encode().is_ok());
    }
}
