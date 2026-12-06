//! The open tabs kept between runs (ADR 0048), and what the window says about how the
//! last run ended.
//!
//! While the browser runs, every change of the window's state (`push_state`) marks the
//! session changed; [`SAVE_AFTER_MS`] later the tabs are captured
//! (`saved_session::capture`: never private tabs, never protected containers' tabs,
//! which their keyrings keep themselves) and handed, encoded, to the session's thread,
//! which seals them to the Passwords keyring's public key and writes them. Nothing here
//! touches the disk, and nothing is sealed when the profile has no Passwords keyring.
//!
//! At start the sessions earlier runs left (`saved_session::files::prepare`, before CEF
//! started) are offered. Opening them needs the keyring's secret, so restoring asks for
//! an unlock first; the tabs then come back asleep, as discarded tabs, except the one
//! that was shown. Ignoring the offer keeps them for the next start.

use super::*;
use crate::system::exits;
use crate::ui::commands::SessionAnswer;
use crate::workspace::saved_session::files::RestoreMode;
use crate::workspace::saved_session::writer::{self, Message, Status};
use crate::workspace::saved_session::{
    self, GroupFacts, LeftOut, Plan, SavedSession, TabFacts, WindowFacts, WorkspaceFacts,
};

/// How long after a change the session is written, in ms: a page that loads changes the
/// state many times in a second, and one write covers them.
const SAVE_AFTER_MS: i64 = 3_000;

/// What the start learnt about the last runs, from `lib.rs` (see `Launch`).
#[derive(Debug, Clone, Copy, Default)]
pub struct LastRun {
    /// This process owns the profile's run record (`exits::begin`): it marks the run
    /// stable and asks for a normal start there.
    pub recorded: bool,
    /// The last run did not close properly.
    pub unclean: bool,
    /// Failed starts in a row that made this run start in safe mode.
    pub crash_loop: Option<usize>,
    /// Sessions of earlier runs waiting to be restored.
    pub waiting: usize,
}

/// The session's state in the window.
#[derive(Default)]
pub(super) struct SessionRestore {
    pub(super) mode: RestoreMode,
    last_run: LastRun,
    /// The session's thread runs.
    running: bool,
    /// The offer is being answered (an unlock or the opening is under way).
    answering: bool,
    /// Why the last answer failed, for the offer.
    error: Option<String>,
    /// The user put the offer off: only the settings show it in this run.
    later: bool,
    /// The crash-loop notice was dismissed.
    crash_loop_seen: bool,
    /// The session last handed to the thread, with `saved_at` 0: an unchanged one is
    /// not written again.
    last: Option<SavedSession>,
    left_out: LeftOut,
    /// The window is closing: its final session was handed over and nothing more is.
    finished: bool,
}

/// The offer of the tabs of earlier runs.
#[derive(Serialize, Clone, PartialEq, Eq, Debug)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSessionOffer {
    /// The window shows it (the user did not put it off).
    shown: bool,
    /// How many runs left tabs.
    sessions: u32,
    /// The last run did not close properly.
    unclean: bool,
    /// Restoring needs the Passwords keyring unlocked first.
    locked: bool,
    /// An unlock or the opening is under way.
    answering: bool,
    /// Why restoring failed.
    error: Option<String>,
}

/// Restoring as the settings and the window show it.
#[derive(Serialize, Clone, PartialEq, Eq, Debug)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSessionRestore {
    mode: RestoreMode,
    /// The open tabs are written, sealed.
    saved: bool,
    /// Why they are not, when they are not.
    problem: Option<String>,
    /// Tabs the session leaves out (too many, or too long an address).
    left_out: u32,
    /// The last run did not close properly.
    unclean: bool,
    offer: Option<UiSessionOffer>,
    /// The browser started in safe mode after this many failed starts in a row.
    crash_loop: Option<u32>,
}

impl UiSessionRestore {
    /// Whether the window shows the safe mode notice, and the offer of earlier runs'
    /// tabs (see `ui::notices`).
    pub(super) fn waiting(&self) -> (bool, bool) {
        (
            self.crash_loop.is_some(),
            self.offer.as_ref().is_some_and(|o| o.shown),
        )
    }
}

/// Takes what the start learnt and, unless restoring is off, starts the session's
/// thread for the profile at `root`.
impl SessionRestore {
    /// How the last runs ended, as found at start.
    pub(super) fn last_run(&self) -> LastRun {
        self.last_run
    }
}

pub(super) fn start(root: &std::path::Path, mode: RestoreMode, last_run: LastRun) {
    if let Some(failures) = last_run.crash_loop {
        eprintln!(
            "warning: the browser failed to start {failures} times in a row; it runs in safe mode, without plugins' interface pieces and themes' layouts, until it closes properly"
        );
    }
    if last_run.unclean {
        eprintln!("warning: the browser did not close properly last time");
    }
    let notify = Box::new(|| {
        let mut task = StatusTask::new();
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the session's state to the UI thread");
        }
    });
    let running = match writer::start(root.to_path_buf(), notify) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("warning: the open tabs are not saved: {e}");
            false
        }
    };
    with_shell(|s| {
        s.session_restore.mode = mode;
        s.session_restore.last_run = last_run;
        s.session_restore.running = running;
    });
    if last_run.recorded {
        schedule(StableTask::new(), exits_stable_ms());
    }
}

fn exits_stable_ms() -> i64 {
    i64::try_from(exits::STABLE_AFTER.as_millis()).unwrap_or(i64::MAX)
}

wrap_task! {
    struct StatusTask {}

    impl Task {
        fn execute(&self) {
            push_state();
        }
    }
}

wrap_task! {
    struct StableTask {}

    impl Task {
        fn execute(&self) {
            let root = with_shell(|s| s.data_dir.clone());
            record_in_background(root, exits::on_stable, "the run's stable start");
        }
    }
}

/// Changes the run record on a short-lived thread: the UI thread never touches the
/// disk.
fn record_in_background(
    root: std::path::PathBuf,
    change: fn(exits::Record) -> exits::Record,
    what: &'static str,
) {
    let spawned = std::thread::Builder::new()
        .name("run-record".into())
        .spawn(move || {
            if let Err(e) = exits::update(&root, change) {
                eprintln!("warning: cannot record {what}: {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("warning: cannot record {what}: {e}");
    }
}

thread_local! {
    /// A save is scheduled.
    static SCHEDULED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The window's state changed (called by `push_state`, which may run while the shell is
/// borrowed: nothing here borrows it).
pub(super) fn changed() {
    if !SCHEDULED.with(|s| s.replace(true)) {
        schedule(SaveTask::new(), SAVE_AFTER_MS);
    }
}

wrap_task! {
    struct SaveTask {}

    impl Task {
        fn execute(&self) {
            SCHEDULED.with(|s| s.set(false));
            save();
        }
    }
}

/// Captures the window's tabs and hands them to the session's thread if they changed.
fn save() {
    let keyring = passwords::passwords_keyring().map(|(id, _)| id);
    // Asked of CEF before the state is borrowed.
    let bounds: HashMap<WindowId, (i32, i32, i32, i32)> = with_shell(|s| s.window_ids())
        .into_iter()
        .filter_map(|w| Some((w, window_bounds(w)?)))
        .collect();
    let message = with_shell(|s| {
        let st = &s.session_restore;
        if !st.running || st.finished || st.mode == RestoreMode::Never {
            return None;
        }
        // Fail closed: without a keyring there is no key to seal to, and nothing is
        // written (the settings say why).
        let keyring = keyring?;
        let (mut session, left_out) = capture(s, &bounds);
        s.session_restore.left_out = left_out;
        let saved_at = std::mem::take(&mut session.saved_at);
        if s.session_restore.last.as_ref() == Some(&session) {
            return None;
        }
        s.session_restore.last = Some(session.clone());
        if session.tabs.is_empty() {
            return Some(Ok(Message::Remove));
        }
        session.saved_at = saved_at;
        Some(
            session
                .encode()
                .map(|plain| Message::Write { keyring, plain }),
        )
    });
    match message {
        Some(Ok(message)) => send(message),
        Some(Err(e)) => eprintln!("error: the open tabs cannot be saved: {e}"),
        None => {}
    }
}

fn send(message: Message) {
    if let Err(e) = writer::send(message) {
        eprintln!("warning: the open tabs are not saved: {e}");
    }
}

/// The windows' tabs as the session keeps them; `bounds` are the windows' on the screen.
fn capture(s: &Shell, bounds: &HashMap<WindowId, (i32, i32, i32, i32)>) -> (SavedSession, LeftOut) {
    let focused = s.focused_window();
    let windows: Vec<WindowFacts> = s
        .window_ids()
        .iter()
        .map(|w| WindowFacts {
            bounds: bounds.get(w).copied(),
            workspace: s.win(*w).active_workspace,
            focused: Some(*w) == focused,
        })
        .collect();
    let (workspaces, groups, tabs) = facts(s);
    saved_session::capture(exits::now(), &windows, &workspaces, &groups, &tabs)
}

/// The workspaces, groups and tabs of every window (window by window, each in its
/// list's order; `TabFacts::window` indexes `Shell::window_ids`), as the session and
/// sync (`syncing::tabs`) take them.
pub(super) fn facts(s: &Shell) -> (Vec<WorkspaceFacts>, Vec<GroupFacts>, Vec<TabFacts>) {
    let ids = s.window_ids();
    let workspaces: Vec<WorkspaceFacts> = s
        .spaces
        .workspaces()
        .iter()
        .map(|w| WorkspaceFacts {
            id: w.id,
            name: w.name.clone(),
        })
        .collect();
    let groups: Vec<GroupFacts> = s
        .spaces
        .groups()
        .iter()
        .map(|g| GroupFacts {
            id: g.id,
            workspace: g.workspace,
            name: g.name.clone(),
            color: g.color,
            collapsed: g.collapsed,
            private: g.private.is_some(),
        })
        .collect();
    // Window by window, each in its list's order.
    let tabs: Vec<TabFacts> = ids
        .iter()
        .enumerate()
        .flat_map(|(i, w)| s.win(*w).tabs.ids().iter().map(move |id| (i, *w, *id)))
        .filter_map(|(window, w, id)| {
            let e = s.entries.get(&id)?;
            Some(TabFacts {
                workspace: e.workspace,
                session: e.session,
                // A container that is gone counts as protected: kept out.
                protected: match e.session {
                    Session::Container { id } => {
                        s.containers.get(id).is_none_or(|c| c.keyring.is_some())
                    }
                    _ => false,
                },
                url: e.awaiting.clone().unwrap_or_else(|| e.url.clone()),
                title: e.title.clone(),
                pinned: e.pinned,
                group: e.group,
                active: s.win(w).tabs.active() == Some(id),
                window,
            })
        })
        .collect();
    (workspaces, groups, tabs)
}

/// The window is closing: its last session is handed over now, while every tab still
/// exists, and nothing is written after. When the setting keeps tabs only after a
/// crash, a clean exit removes them.
pub(super) fn window_closing() {
    let after_crash = with_shell(|s| s.session_restore.mode == RestoreMode::AfterCrash);
    if after_crash {
        with_shell(|s| s.session_restore.finished = true);
        if with_shell(|s| s.session_restore.running) {
            send(Message::Remove);
        }
        return;
    }
    // A save already scheduled finds `finished` and does nothing.
    with_shell(|s| s.session_restore.last = None);
    save();
    with_shell(|s| s.session_restore.finished = true);
}

/// Called after the message loop ended: waits for the session's thread to write.
pub fn finish(root: &std::path::Path, recorded: bool) {
    if let Err(e) = writer::flush(std::time::Duration::from_secs(10)) {
        eprintln!("error: {e}");
    }
    if recorded && let Err(e) = exits::update(root, exits::on_clean_exit) {
        eprintln!("warning: cannot record that the browser closed properly: {e}");
    }
}

/// Changes when the tabs of the last run are offered again; `Never` removes what was
/// kept.
pub(super) fn set_mode(mode: RestoreMode) -> Result<(), String> {
    let running = with_shell(|s| {
        s.session_restore.mode = mode;
        s.session_restore.last = None;
        if mode == RestoreMode::Never {
            s.session_restore.last_run.waiting = 0;
            s.session_restore.error = None;
        }
        s.session_restore.running
    });
    if mode == RestoreMode::Never && running {
        send(Message::Forget);
    } else {
        changed();
    }
    push_state();
    save_settings();
    Ok(())
}

/// Answers the offer: restoring opens the waiting sessions, after an unlock when the
/// Passwords keyring is locked; discarding removes them; later keeps them for the next
/// start.
pub(super) fn answer(w: WindowId, answer: SessionAnswer) -> Result<(), String> {
    let (waiting, answering) = with_shell(|s| {
        let st = &s.session_restore;
        (st.last_run.waiting, st.answering)
    });
    if waiting == 0 {
        return Err("no tabs of an earlier run are offered".into());
    }
    if answering {
        return Ok(());
    }
    if answer == SessionAnswer::Later {
        with_shell(|s| s.session_restore.later = true);
        push_state();
        return Ok(());
    }
    if answer == SessionAnswer::Discard {
        with_shell(|s| {
            s.session_restore.last_run.waiting = 0;
            s.session_restore.error = None;
        });
        send(Message::DiscardWaiting);
        push_state();
        return Ok(());
    }
    let (keyring, unlocked) = passwords::passwords_keyring()
        .ok_or("the tabs of earlier runs are sealed to saved passwords' keyring, which this profile no longer has")?;
    set_answering(true, None);
    let asked = if unlocked {
        open_waiting(keyring)
    } else {
        passwords::unlock_passwords_then(
            w,
            Box::new(move || {
                if let Err(e) = open_waiting(keyring) {
                    set_answering(false, Some(e));
                }
            }),
        )
    };
    if let Err(e) = &asked {
        set_answering(false, Some(e.clone()));
    }
    asked
}

fn set_answering(answering: bool, error: Option<String>) {
    with_shell(|s| {
        s.session_restore.answering = answering;
        s.session_restore.error = error.map(|e| passwords::capitalized(&e));
    });
    push_state();
}

fn open_waiting(keyring: vault::KeyringId) -> Result<(), String> {
    passwords::open_sessions(keyring, Box::new(sessions_opened))
}

/// The waiting sessions were opened (or not): their tabs come back.
fn sessions_opened(result: Result<passwords::Opened, crate::passwords::keys::Failure>) {
    let (opened, failed) = match result {
        Ok(opened) => opened,
        Err(e) => {
            set_answering(false, Some(format!("the tabs could not be opened: {e}")));
            return;
        }
    };
    let paths: Vec<std::path::PathBuf> = opened.iter().map(|(p, _)| p.clone()).collect();
    let session = saved_session::merge(opened.into_iter().map(|(_, s)| s).collect());
    // Into the window the user last activated.
    let Some(w) = with_shell(|s| s.focused_window()) else {
        set_answering(
            false,
            Some("there is no window to bring the tabs back into".into()),
        );
        return;
    };
    let plan = with_shell(|s| {
        let workspaces: Vec<WorkspaceFacts> = s
            .spaces
            .workspaces()
            .iter()
            .map(|w| WorkspaceFacts {
                id: w.id,
                name: w.name.clone(),
            })
            .collect();
        let containers = &s.containers;
        saved_session::plan(&session, &workspaces, s.win(w).active_workspace, |id| {
            containers.get(id).is_some_and(|c| c.keyring.is_none())
        })
    });
    let dropped = plan.dropped;
    // The window that showed the shown tab comes back into this one; the others open
    // where they were.
    let main = plan.main_window();
    let mut restored = insert(w, plan.part(main));
    for i in (0..plan.windows.len()).filter(|&i| i != main) {
        let part = plan.part(i);
        let count = part.tabs.len();
        let window = plan.windows[i];
        let start = Start::Restored {
            plan: part,
            workspace: window.workspace,
        };
        match open_window(start, window.bounds.and_then(on_display)) {
            Ok(_) => restored += count,
            Err(e) => eprintln!("warning: a window of the restored session did not open: {e}"),
        }
    }
    for (path, why) in &failed {
        eprintln!(
            "warning: the saved session {} could not be opened: {why}",
            path.display()
        );
    }
    with_shell(|s| {
        let st = &mut s.session_restore;
        st.answering = false;
        st.last_run.waiting = failed.len();
        st.error = (!failed.is_empty()).then(|| {
            format!(
                "{} saved session(s) could not be opened; they are kept until you discard them.",
                failed.len()
            )
        });
        if dropped > 0 {
            s.notices.push(Level::Error, Topic::Session, format!(
                "{dropped} tab(s) were not restored: their container was deleted or is protected now."
            ));
        }
        // Written at once, before the restored sessions are removed.
        st.last = None;
    });
    if restored > 0 || !paths.is_empty() {
        save();
    }
    send(Message::Discard(paths));
    push_state();
}

/// Adds the planned tabs to the window, asleep, after the open ones; shows the one that
/// was shown (in a window that shows none yet, the first). Returns how many were added.
pub(super) fn insert(w: WindowId, plan: Plan) -> usize {
    let lone_blank = with_shell(|s| {
        let ids = s.win(w).tabs.ids();
        match ids {
            [only] => s
                .entries
                .get(only)
                .is_some_and(|e| e.url == NEW_TAB_URL && !e.pinned)
                .then_some(*only),
            _ => None,
        }
    });
    let added: Vec<(TabId, WorkspaceId, String)> = with_shell(|s| {
        let groups: Vec<Option<GroupId>> = plan
            .groups
            .iter()
            .map(|g| {
                let id = s.add_group(g.workspace, None).ok()?;
                // A name `rename_group` refuses keeps the default one.
                let _ = s.spaces.rename_group(id, &g.name);
                let _ = s.spaces.color_group(id, g.color);
                let _ = s.spaces.collapse_group(id, g.collapsed);
                Some(id)
            })
            .collect();
        let mut added = Vec::new();
        for tab in &plan.tabs {
            s.next_id += 1;
            let id = s.next_id;
            let mut entry = TabEntry::new(&tab.url, tab.session);
            entry.title = tab.title.clone();
            entry.loading = false;
            entry.workspace = tab.workspace;
            entry.pinned = tab.pinned;
            entry.group = tab
                .group
                .and_then(|g| groups.get(g).copied().flatten())
                .filter(|_| !tab.pinned);
            s.insert_tab(id, entry);
            s.win_mut(w).tabs.add(id);
            if tab.pinned {
                // Pinned tabs lead the list: after the pinned ones already there.
                let first_unpinned = s
                    .win(w)
                    .tabs
                    .ids()
                    .iter()
                    .copied()
                    .find(|&t| t != id && s.entries.get(&t).is_some_and(|e| !e.pinned));
                s.win_mut(w).tabs.move_before(id, first_unpinned);
            } else {
                s.win_mut(w).tabs.move_before(id, None);
            }
            added.push((id, tab.workspace, tab.url.clone()));
        }
        let entries = &s.entries;
        s.spaces
            .prune_groups(|g| entries.values().any(|e| e.group == Some(g)));
        added
    });
    for (tab, workspace, url) in &added {
        emit(EventKind::TabCreated, || Event::TabCreated {
            tab: *tab,
            workspace: *workspace,
            location: Location::of_tab(url, "", false),
            opener: None,
        });
    }
    if let Some(&(shown, _, _)) = plan.active.and_then(|i| added.get(i)) {
        activate(shown, true);
        if let Some(blank) = lone_blank {
            close_tab_unprompted(blank);
        }
    } else if let Some(&(first, _, _)) = added.first()
        && with_shell(|s| s.win(w).tabs.active().is_none())
    {
        activate(first, true);
    }
    push_state();
    added.len()
}

/// Hides the crash-loop notice; `start_normally` forgets the failed starts, so the next
/// start is a normal one even if this run does not close properly.
pub(super) fn dismiss_crash_loop(start_normally: bool) -> Result<(), String> {
    let (root, recorded) = with_shell(|s| {
        s.session_restore.crash_loop_seen = true;
        (s.data_dir.clone(), s.session_restore.last_run.recorded)
    });
    if start_normally && recorded {
        record_in_background(
            root,
            exits::on_start_normally,
            "the request for a normal start",
        );
    }
    push_state();
    Ok(())
}

pub(super) fn ui_session_restore(s: &Shell) -> UiSessionRestore {
    let st = &s.session_restore;
    let keyring = passwords::passwords_keyring_of(s);
    let (saved, problem) = match (st.mode, keyring, writer::status()) {
        (RestoreMode::Never, _, _) => (false, None),
        (_, None, _) => (
            false,
            Some(
                "Open tabs are not kept: there is no keyring to seal them to. Set up saved passwords under Passwords & keys, and the tabs are kept sealed from then on."
                    .to_string(),
            ),
        ),
        _ if !st.running => (
            false,
            Some("Open tabs are not kept: the browser could not start saving them.".into()),
        ),
        (_, _, Status::Saved) => (true, None),
        (_, _, Status::NotSaved(why)) => (false, Some(passwords::capitalized(&why))),
        (_, _, Status::Idle) => (false, None),
    };
    let u32_of = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    UiSessionRestore {
        mode: st.mode,
        saved,
        problem,
        left_out: u32_of(st.left_out.tabs),
        unclean: st.last_run.unclean,
        offer: (st.last_run.waiting > 0).then(|| UiSessionOffer {
            shown: !st.later,
            sessions: u32_of(st.last_run.waiting),
            unclean: st.last_run.unclean,
            locked: keyring.is_some_and(|(_, unlocked)| !unlocked),
            answering: st.answering,
            error: st.error.clone(),
        }),
        crash_loop: st
            .last_run
            .crash_loop
            .filter(|_| !st.crash_loop_seen)
            .map(u32_of),
    }
}
