//! The new tab page's side in the browser (ADR 0068): the page's `data:` document, the
//! answers to its calls at `https://new-tab.invalid/landing/`, and what it writes in
//! the profile (the boards in the settings, the notes in `landing-notes.json`, kept
//! background images under `landing/`).
//!
//! Who may ask is checked twice. On the IO thread (`handlers/request.rs`) only a tab's
//! main frame that shows a `data:` document gets an answer at all; here, on the UI
//! thread, the call must carry the run's token, which only the browser's own new tab
//! pages hold, and the tab must be in the profile's own session: a private tab or a
//! container gets the quiet page and nothing of the user's. Every body is read as
//! hostile input (`landing::page`, at most `page::MAX_BODY` bytes).
//!
//! Disk work never runs on the UI thread: notes are written by a thread of their own,
//! images are read, checked and copied on worker threads, and their answers come back
//! as UI tasks.

use super::*;
use crate::landing::notes::{self, Notes};
use crate::landing::page::{self as landing_page, Action, Call, NotesChange, PageState};
use crate::landing::{self, Board, Change, image};
use std::path::{Path, PathBuf};

/// Directory of kept background images, inside the profile root.
const IMAGES_DIR: &str = "landing";
/// Bookmarks the favourites widget lists.
const FAVOURITES: usize = 24;
/// Recent and closed tabs the recent widget lists.
const RECENT: usize = 8;
/// Longest search text taken from the page, in bytes: longer than any address bar input.
const MAX_SEARCH: usize = 8 * 1024;

/// The run's token, made once from the system's randomness; `None` when there is none,
/// and new tab pages then show the browser's error.
fn token() -> Option<&'static str> {
    static TOKEN: OnceLock<Option<String>> = OnceLock::new();
    TOKEN
        .get_or_init(|| {
            let mut bytes = [0u8; 16];
            match getrandom::fill(&mut bytes) {
                Ok(()) => Some(landing_page::token_of(bytes)),
                Err(e) => {
                    eprintln!("error: no randomness for the new tab page's token: {e}");
                    None
                }
            }
        })
        .as_deref()
}

/// The `data:` document of a new tab.
pub(super) fn landing_document() -> Result<String, String> {
    token()
        .map(landing_page::document)
        .ok_or_else(|| "cannot show the new tab page: no randomness for its token".to_string())
}

/// The browser's answer to one of the page's calls.
pub(super) struct Answer {
    pub(super) status: i32,
    pub(super) mime: &'static str,
    pub(super) body: Vec<u8>,
}

impl Answer {
    fn json(value: &impl Serialize) -> Answer {
        match serde_json::to_vec(value) {
            Ok(body) => Answer {
                status: 200,
                mime: "application/json",
                body,
            },
            Err(e) => Answer::refused(500, &format!("cannot write the answer: {e}")),
        }
    }

    /// A refusal, in words the page shows.
    pub(super) fn refused(status: i32, why: &str) -> Answer {
        Answer {
            status,
            mime: "text/plain",
            body: why.as_bytes().to_vec(),
        }
    }
}

/// Where a pending answer goes: the resource handler waits on `callback`.
#[derive(Clone)]
pub(super) struct LandingReply {
    pub(super) answer: Arc<Mutex<Option<Answer>>>,
    pub(super) callback: Callback,
}

impl LandingReply {
    /// Hands `answer` to the resource handler; callable from any thread.
    pub(super) fn send(self, answer: Answer) {
        match self.answer.lock() {
            Ok(mut slot) => *slot = Some(answer),
            Err(_) => eprintln!("error: the new tab page's answer could not be handed over"),
        }
        self.callback.cont();
    }
}

/// The look's tokens as a style sheet for the page and its tiles, written from typed
/// values (`ui::theme::properties`), and the style of plugins' nodes.
fn look_sheet(s: &Shell) -> String {
    let look = look_of(s);
    let scheme = match look.variant {
        theme::Variant::Light => "light",
        theme::Variant::Dark => "dark",
    };
    let properties: String = looks::properties(&look)
        .iter()
        .map(|(name, value)| format!("{name}:{value};"))
        .collect();
    // The nodes plugins' tiles are written in (`plugins::newtab::render`) are styled
    // as on a page a plugin draws.
    format!(
        "body.look{{color-scheme:{scheme};{properties}}}{}",
        error_page::plugin_style(&look)
    )
}

/// The theme's tokens, for any frame of the browser's own pages.
pub(super) fn answer_look(reply: LandingReply) {
    let sheet = with_shell(|s| look_sheet(s));
    reply.send(Answer {
        status: 200,
        mime: "text/css",
        body: sheet.into_bytes(),
    });
}

/// The tab showing `browser_id`'s page, its window and session.
fn tab_of_browser(s: &Shell, browser_id: i32) -> Option<(TabId, WindowId, Session)> {
    let (&id, entry) = s.entries.iter().find(|(_, e)| {
        e.browser
            .as_ref()
            .is_some_and(|b| b.identifier() == browser_id)
    })?;
    Some((id, s.window_of_tab(id)?, entry.session))
}

/// Answers call `call` with `token` and `body` from the page of `browser_id` (a GET
/// when `body` is `None`), now or, for work on disk or the file chooser, later.
pub(super) fn answer_call(
    browser_id: i32,
    token: String,
    call: Call,
    body: Option<Vec<u8>>,
    reply: LandingReply,
) {
    let Some(expected) = self::token() else {
        return reply.send(Answer::refused(500, "the new tab page has no token"));
    };
    // Compared without stopping at the first difference.
    let same = expected.len() == token.len()
        && expected
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if !same {
        return reply.send(Answer::refused(403, "this page may not ask that"));
    }
    if landing_page::is_post(&call) != body.is_some() {
        return reply.send(Answer::refused(405, "wrong method"));
    }
    let Some((tab, w, session)) = with_shell(|s| tab_of_browser(s, browser_id)) else {
        return reply.send(Answer::refused(404, "no tab shows this page"));
    };
    let quiet = session != Session::Default;
    if quiet && !matches!(call, Call::State | Call::Search) {
        return reply.send(Answer::refused(
            403,
            "a private tab's new tab page cannot be changed",
        ));
    }
    let text = match body.as_deref().map(std::str::from_utf8) {
        Some(Ok(text)) => Some(text.to_string()),
        Some(Err(_)) => return reply.send(Answer::refused(400, "the request is not text")),
        None => None,
    };
    let text = text.as_deref().unwrap_or_default();
    match call {
        Call::State => reply.send(Answer::json(&state_now(tab))),
        Call::Image(file) => send_image(tab, &file, reply),
        Call::Change => {
            let answer = serde_json::from_str::<Change>(text)
                .map_err(|e| format!("the change is not one the page can ask for: {e}"))
                .and_then(|change| apply_change(tab, change));
            reply.send(state_or_refusal(tab, answer));
        }
        Call::Notes => {
            let answer = serde_json::from_str::<NotesChange>(text)
                .map_err(|e| format!("the note is not one the page can save: {e}"))
                .and_then(change_notes);
            reply.send(state_or_refusal(tab, answer));
        }
        Call::Search => {
            let answer = serde_json::from_str::<landing_page::SearchRequest>(text)
                .map_err(|e| format!("the search is not one the page can ask for: {e}"))
                .and_then(|search| run_search(tab, w, search.text));
            reply.send(match answer {
                Ok(()) => Answer::json(&serde_json::json!({})),
                Err(why) => Answer::refused(400, &why),
            });
        }
        Call::Act => {
            let answer = serde_json::from_str::<Action>(text)
                .map_err(|e| format!("the action is not one the page can ask for: {e}"))
                .and_then(|action| act(tab, w, action));
            reply.send(state_or_refusal(tab, answer));
        }
        Call::ChooseImage => choose_image(tab, w, reply),
    }
}

fn state_or_refusal(tab: TabId, result: Result<(), String>) -> Answer {
    match result {
        Ok(()) => Answer::json(&state_now(tab)),
        Err(why) => Answer::refused(400, &why),
    }
}

/// The workspace of `tab` and whether it shows a board of its own.
fn workspace_of(s: &Shell, tab: TabId) -> Option<WorkspaceId> {
    s.entries.get(&tab).map(|e| e.workspace)
}

/// The board `tab` shows, mutably: its workspace's own, or the shared one.
fn board_mut(s: &mut Shell, tab: TabId) -> Result<&mut Board, String> {
    let workspace = workspace_of(s, tab).ok_or("the tab is gone")?;
    if s.spaces.landing_of(workspace).is_some() {
        return s
            .spaces
            .landings_mut_of(workspace)
            .ok_or_else(|| "the workspace is gone".to_string());
    }
    Ok(&mut s.landing.board)
}

/// A function handing out widget ids after every board's.
fn id_source(s: &Shell) -> impl FnMut() -> u32 + use<> {
    let boards = std::iter::once(&s.landing.board).chain(
        s.spaces
            .workspaces()
            .iter()
            .filter_map(|w| w.landing.as_ref()),
    );
    let mut next = landing::next_id(boards);
    move || {
        let id = next;
        next = next.saturating_add(1);
        id
    }
}

/// Every widget id on any board.
fn all_ids(s: &Shell) -> std::collections::BTreeSet<u32> {
    std::iter::once(&s.landing.board)
        .chain(
            s.spaces
                .workspaces()
                .iter()
                .filter_map(|w| w.landing.as_ref()),
        )
        .flat_map(Board::ids)
        .collect()
}

/// Applies the page's `change` to the board `tab` shows and saves it; removes the
/// plugin copies that left the board.
fn apply_change(tab: TabId, change: Change) -> Result<(), String> {
    let removed = with_shell(|s| {
        let mut ids = id_source(s);
        let board = board_mut(s, tab)?;
        board.apply(change, &mut ids)
    })?;
    for key in &removed {
        if let Err(e) = plugin_widgets::remove(key) {
            eprintln!("warning: cannot remove a plugin's widget from the new tab page: {e}");
        }
    }
    after_board_change();
    Ok(())
}

/// Saves the boards, and drops the notes of widgets that are gone and the images no
/// board shows.
fn after_board_change() {
    let (notes_changed, images) = with_shell(|s| {
        let ids = all_ids(s);
        let changed = s.landing_notes.as_mut().is_some_and(|n| n.retain(&ids));
        let images: Vec<String> = std::iter::once(&s.landing.board)
            .chain(
                s.spaces
                    .workspaces()
                    .iter()
                    .filter_map(|w| w.landing.as_ref()),
            )
            .filter_map(|b| b.image().map(str::to_string))
            .collect();
        (changed, images)
    });
    save_settings();
    if notes_changed {
        save_notes();
    }
    let dir = with_shell(|s| s.data_dir.join(IMAGES_DIR));
    sweep_images(dir, images);
}

/// Deletes, on a worker thread, the kept images in `dir` that are not in `used`. Only
/// names of the kept images' form are ever touched.
fn sweep_images(dir: PathBuf, used: Vec<String>) {
    let spawned = std::thread::Builder::new()
        .name("landing-sweep".into())
        .spawn(move || {
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(e) => return eprintln!("warning: cannot list {}: {e}", dir.display()),
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if landing::image_file(&name).is_some()
                    && !used.contains(&name)
                    && let Err(e) = std::fs::remove_file(entry.path())
                {
                    eprintln!("warning: cannot delete the unused image {name}: {e}");
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("warning: cannot start removing unused new tab images: {e}");
    }
}

/// Saves a note or to-do list.
fn change_notes(change: NotesChange) -> Result<(), String> {
    with_shell(|s| {
        let ids = all_ids(s);
        let notes = s
            .landing_notes
            .as_mut()
            .ok_or("the notes are not read yet; try again in a moment")?;
        let (id, result) = match change {
            NotesChange::Note { id, text } => (id, notes.set_note(id, &text)),
            NotesChange::Todos { id, items } => (id, notes.set_todos(id, &items)),
        };
        if !ids.contains(&id) {
            return Err(format!("no widget {id} on the page"));
        }
        result.map_err(|e| e.to_string())
    })?;
    save_notes();
    Ok(())
}

/// Runs the search box's text through the address bar's own path, in `tab`, which is
/// the tab on screen in window `w` (the user typed into it).
fn run_search(tab: TabId, w: WindowId, text: String) -> Result<(), String> {
    if text.len() > MAX_SEARCH {
        return Err("the search is too long".into());
    }
    if text.trim().is_empty() {
        return Ok(());
    }
    if with_shell(|s| s.win(w).tabs.active()) != Some(tab) {
        return Err("the page is not the tab on screen".into());
    }
    dispatch::post(w, Command::Navigate { input: text });
    Ok(())
}

/// Carries out one of the page's actions.
fn act(tab: TabId, w: WindowId, action: Action) -> Result<(), String> {
    match action {
        Action::ShowTab { id } => {
            let same = with_shell(|s| {
                let (from, to) = (s.entries.get(&tab)?, s.entries.get(&id)?);
                Some(from.workspace == to.workspace && to.session == Session::Default)
            });
            if same != Some(true) {
                return Err("that tab is not in this workspace".into());
            }
            dispatch::post(w, Command::Activate { id, focus: true });
        }
        Action::Reopen { index } => {
            let entry = with_shell(|s| {
                let i = usize::try_from(index).ok()?;
                matches!(s.closed.get(i), Some((_, Session::Default))).then(|| s.closed.remove(i))
            })
            .ok_or("that tab is no longer in the closed tabs")?;
            new_tab(w, &entry.0, Open::FromOpener(entry.1), None)?;
        }
        Action::ShowWorkspace { id } => {
            if !with_shell(|s| s.spaces.workspaces().iter().any(|ws| ws.id == id)) {
                return Err("no such workspace".into());
            }
            dispatch::post(w, Command::SwitchWorkspace { id, focus: true });
        }
        Action::OwnBoard { own } => {
            let copied = with_shell(|s| {
                let workspace = workspace_of(s, tab).ok_or("the tab is gone")?;
                let has = s.spaces.landing_of(workspace).is_some();
                if own == has {
                    return Ok(Vec::new());
                }
                if !own {
                    s.spaces.set_landing(workspace, None)?;
                    return Ok(Vec::new());
                }
                let mut ids = id_source(s);
                let (board, pairs) = s.landing.board.copied(&mut ids);
                s.spaces.set_landing(workspace, Some(board))?;
                Ok::<_, String>(pairs)
            })?;
            if !copied.is_empty() {
                with_shell(|s| {
                    if let Some(notes) = s.landing_notes.as_mut() {
                        for (from, to) in &copied {
                            notes.copy(*from, *to);
                        }
                    }
                });
                save_notes();
            }
            after_board_change();
        }
        Action::AddPlugin {
            plugin,
            widget,
            size,
        } => {
            let key = plugin_widgets::place(&plugin, &widget, "newtab.grid", &size)?;
            let cells = plugin_widgets::size_class(&size).map(landing::plugin_cells)?;
            let added = with_shell(|s| {
                let mut ids = id_source(s);
                board_mut(s, tab)?.add_plugin(&key, cells, &mut ids)
            });
            if let Err(e) = added {
                // The copy has no place on the page: it is not kept either.
                if let Err(removed) = plugin_widgets::remove(&key) {
                    eprintln!("warning: {removed}");
                }
                return Err(e);
            }
            save_settings();
        }
        Action::Motion { motion } => {
            with_shell(|s| s.landing.motion = motion);
            save_settings();
        }
    }
    Ok(())
}

/// The page's state for `tab` now, after matching the boards to the plugins' copies.
fn state_now(tab: TabId) -> PageState {
    let copies = plugin_widgets::new_tab_copies();
    let changed = with_shell(|s| {
        let mut changed = s.landing.board.reconcile(&copies);
        for board in s.spaces.landings_mut() {
            changed |= board.reconcile(&copies);
        }
        // A copy placed from the widget library shows on the shared board.
        let shown = all_plugin_keys(s);
        let mut ids = id_source(s);
        for (key, cells) in copies.iter().filter(|(k, _)| !shown.contains(k)) {
            match s.landing.board.add_plugin(key, *cells, &mut ids) {
                Ok(_) => changed = true,
                Err(e) => eprintln!("warning: a plugin's widget is not on the new tab page: {e}"),
            }
        }
        changed
    });
    if changed {
        save_settings();
    }
    let from_plugins = plugin_widgets::new_tab_from_plugins(Instant::now());
    let offers = plugin_widgets::new_tab_offers();
    with_shell(|s| page_state(s, tab, from_plugins, offers))
}

/// The plugin keys on any board.
fn all_plugin_keys(s: &Shell) -> Vec<String> {
    std::iter::once(&s.landing.board)
        .chain(
            s.spaces
                .workspaces()
                .iter()
                .filter_map(|w| w.landing.as_ref()),
        )
        .flat_map(|b| b.widgets.iter().filter_map(|w| w.plugin.clone()))
        .collect()
}

/// A favicon the page may show: a PNG `data:` URL of base64 characters only.
fn safe_favicon(favicon: Option<&str>) -> Option<String> {
    favicon
        .filter(|f| {
            f.strip_prefix("data:image/png;base64,")
                .is_some_and(|data| {
                    !data.is_empty()
                        && data
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
                })
        })
        .map(str::to_string)
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn page_state(
    s: &mut Shell,
    tab: TabId,
    from_plugins: plugin_widgets::NewTabFromPlugins,
    offers: Vec<landing_page::Offer>,
) -> PageState {
    let entry = s.entries.get(&tab);
    let workspace = entry.map(|e| e.workspace).unwrap_or_default();
    let quiet = entry.is_none_or(|e| e.session != Session::Default);
    let own = s.spaces.landing_of(workspace);
    let board = landing::board_for(&s.landing.board, own).clone();
    let engine = default_engine(s).name.to_string();
    let light = matches!(look_of(s).variant, theme::Variant::Light);
    let workspace_name = s
        .spaces
        .workspaces()
        .iter()
        .find(|w| w.id == workspace)
        .map(|w| w.name.clone())
        .unwrap_or_default();
    let mut state = PageState {
        quiet,
        board: if quiet { board.quiet() } else { board },
        own: !quiet && own.is_some(),
        workspace: if quiet { String::new() } else { workspace_name },
        motion: s.landing.motion,
        light,
        edit: false,
        engine,
        favourites: Vec::new(),
        pinned: Vec::new(),
        recent: Vec::new(),
        closed: Vec::new(),
        workspaces: Vec::new(),
        notes: Default::default(),
        todos: Default::default(),
        stats: landing_page::Stats::default(),
        plugins: Vec::new(),
        offers: Vec::new(),
        notice: None,
        limits: landing_page::limits(),
    };
    if quiet {
        return state;
    }
    // Only the tab opened for it: another new tab page asking first keeps its mode.
    state.edit = s.landing_edit_next == Some(tab);
    if state.edit {
        s.landing_edit_next = None;
    }
    // A bookmark saved before it kept a favicon shows the one of an open tab of the
    // profile's session on the same host, if any.
    let favicon_of = |url: &str| {
        let host = history::host_of(url);
        s.entries
            .values()
            .filter(|e| e.session == Session::Default && history::host_of(&e.url) == host)
            .find_map(|e| e.favicon.as_deref())
    };
    state.favourites = s
        .bookmarks
        .iter()
        .filter(|b| is_web(&b.url))
        .take(FAVOURITES)
        .map(|b| landing_page::Site {
            title: b.title.clone(),
            url: b.url.clone(),
            favicon: safe_favicon(b.favicon.as_deref().or_else(|| favicon_of(&b.url))),
        })
        .collect();
    let w = s.window_of_tab(tab).unwrap_or_default();
    let in_workspace = |e: &&TabEntry| e.workspace == workspace && e.session == Session::Default;
    state.pinned = s
        .win(w)
        .tabs
        .ids()
        .iter()
        .filter_map(|t| s.entries.get(t))
        .filter(in_workspace)
        .filter(|e| e.pinned && is_web(&e.url))
        .map(|e| landing_page::Site {
            title: e.title.clone(),
            url: e.url.clone(),
            favicon: safe_favicon(e.favicon.as_deref()),
        })
        .collect();
    let mut recent: Vec<(&TabId, &TabEntry)> = s
        .entries
        .iter()
        .filter(|(id, e)| **id != tab && in_workspace(e) && is_web(&e.url))
        .collect();
    // Most recently shown first: tabs never hidden (another window's) before none.
    recent.sort_by_key(|(_, e)| std::cmp::Reverse(e.background_since));
    state.recent = recent
        .into_iter()
        .take(RECENT)
        .map(|(id, e)| landing_page::RecentTab {
            id: *id,
            title: e.title.clone(),
            url: e.url.clone(),
            favicon: safe_favicon(e.favicon.as_deref()),
            asleep: e.frozen || e.discarded() || e.discarded_in_place,
        })
        .collect();
    state.closed = s
        .closed
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, (url, session))| *session == Session::Default && is_web(url))
        .take(RECENT)
        .filter_map(|(i, (url, _))| {
            Some(landing_page::ClosedTab {
                index: u32::try_from(i).ok()?,
                url: url.clone(),
            })
        })
        .collect();
    state.workspaces = s
        .spaces
        .workspaces()
        .iter()
        .map(|ws| landing_page::Space {
            id: ws.id,
            name: ws.name.clone(),
            icon: serde_json::to_value(ws.icon)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            color: serde_json::to_value(ws.color)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            tabs: u32::try_from(s.entries.values().filter(|e| e.workspace == ws.id).count())
                .unwrap_or(u32::MAX),
            current: ws.id == workspace,
        })
        .collect();
    if let Some(notes) = &s.landing_notes {
        let shown: std::collections::BTreeSet<u32> = state.board.ids().collect();
        state.notes = notes
            .notes
            .iter()
            .filter(|(id, _)| shown.contains(id))
            .map(|(id, text)| (*id, text.clone()))
            .collect();
        state.todos = notes
            .todos
            .iter()
            .filter(|(id, _)| shown.contains(id))
            .map(|(id, items)| (*id, items.clone()))
            .collect();
    }
    state.stats = landing_page::Stats {
        blocked: s
            .entries
            .values()
            .filter_map(|e| e.browser.as_ref())
            .map(|b| shield::blocked(b.identifier()))
            .sum(),
        asleep: u32::try_from(
            s.entries
                .values()
                .filter(|e| e.frozen || e.discarded() || e.discarded_in_place)
                .count(),
        )
        .unwrap_or(u32::MAX),
        tabs: u32::try_from(s.entries.len()).unwrap_or(u32::MAX),
    };
    state.plugins = from_plugins
        .tiles
        .into_iter()
        .map(|t| landing_page::PluginTile {
            key: t.key,
            plugin: t.plugin,
            title: t.title,
            html: t.body.as_ref().ok().cloned(),
            why: t.body.err(),
        })
        .collect();
    state.offers = offers;
    state.notice = from_plugins.page.and_then(|(name, page)| match page {
        plugins::newtab::Page::Instead(why) => {
            Some(format!("{name}'s new tab page is not shown: {why}."))
        }
        plugins::newtab::Page::Drawn(_) => None,
    });
    state
}

/// Sends kept image `file` to `tab`'s page, if the board it shows uses it: read on a
/// worker thread, with the type its header names and `nosniff`.
fn send_image(tab: TabId, file: &str, reply: LandingReply) {
    let found = with_shell(|s| {
        let workspace = workspace_of(s, tab)?;
        let board = landing::board_for(&s.landing.board, s.spaces.landing_of(workspace));
        (board.image() == Some(file)).then(|| s.data_dir.join(IMAGES_DIR).join(file))
    });
    let (Some(path), Some(format)) = (found, landing::image_file(file)) else {
        return reply.send(Answer::refused(404, "no such image"));
    };
    let spawned = std::thread::Builder::new()
        .name("landing-image".into())
        .spawn({
            let reply = reply.clone();
            move || {
                reply.send(match read_image(&path) {
                    Ok(bytes) => Answer {
                        status: 200,
                        mime: format.mime(),
                        body: bytes,
                    },
                    Err(e) => Answer::refused(404, &e),
                })
            }
        });
    if let Err(e) = spawned {
        reply.send(Answer::refused(
            500,
            &format!("cannot start reading the image: {e}"),
        ));
    }
}

/// The bytes of the image file at `path`, if it is a regular file of at most
/// `image::MAX_BYTES` (a device or a pipe is never read; opening does not wait on one).
fn read_image(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > image::MAX_BYTES {
        return Err(image::Refusal::TooLarge.to_string());
    }
    let mut bytes = Vec::new();
    file.take(image::MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(bytes)
}

/// Opens the system's file chooser for a background image of `tab`'s board, from the
/// window's UI page, and answers once the image is kept (or nothing was chosen).
fn choose_image(tab: TabId, w: WindowId, reply: LandingReply) {
    let host = with_shell(|s| s.win(w).ui_browser.clone()).and_then(|b| b.host());
    let Some(host) = host else {
        return reply.send(Answer::refused(
            500,
            "the browser's interface has no host to show a file chooser",
        ));
    };
    let mut filters = CefStringList::new();
    for filter in ["image/png", "image/jpeg", "image/webp"] {
        filters.append(filter);
    }
    let mut callback = LandingImageChosen::new(tab, Arc::new(Mutex::new(Some(reply))));
    host.run_file_dialog(
        FileDialogMode::OPEN,
        Some(&CefString::from("Choose a background image")),
        None,
        Some(&mut filters),
        Some(&mut callback),
    );
}

wrap_run_file_dialog_callback! {
    struct LandingImageChosen {
        tab: TabId,
        // Taken once: the page's pending answer.
        reply: Arc<Mutex<Option<LandingReply>>>,
    }

    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            let Some(reply) = self.reply.lock().ok().and_then(|mut r| r.take()) else {
                return;
            };
            let picked = file_paths.and_then(|list| {
                let raw: *mut cef::sys::_cef_string_list_t = list.into();
                CefStringList::from(raw).into_iter().next()
            });
            match picked {
                // Nothing chosen: nothing changes.
                None => reply.send(Answer::json(&state_now(self.tab))),
                Some(path) => import_image(self.tab, PathBuf::from(path), reply),
            }
        }
    }
}

/// Reads, checks and keeps the image at `path` on a worker thread, then shows it on
/// `tab`'s board.
fn import_image(tab: TabId, path: PathBuf, reply: LandingReply) {
    let dir = with_shell(|s| s.data_dir.join(IMAGES_DIR));
    let spawned = std::thread::Builder::new()
        .name("landing-image".into())
        .spawn({
            let reply = reply.clone();
            move || {
                let kept = keep_image(&path, &dir);
                let mut task =
                    LandingImageKept::new(tab, Arc::new(Mutex::new(Some((kept, reply.clone())))));
                if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                    reply.send(Answer::refused(500, "cannot hand the image to the browser"));
                }
            }
        });
    if let Err(e) = spawned {
        reply.send(Answer::refused(
            500,
            &format!("cannot start reading the image: {e}"),
        ));
    }
}

/// Copies the image at `path` into `dir` under its hash, after checking it
/// (`landing::image::check`); the kept file's name.
fn keep_image(path: &Path, dir: &Path) -> Result<String, String> {
    let bytes = read_image(path)?;
    let header = image::check(&bytes).map_err(|e| e.to_string())?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    let hash: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let name = format!("{hash}.{}", header.format.extension());
    let target = dir.join(&name);
    if !target.is_file() {
        crate::passwords::logins::store::write_private(&target, &bytes)
            .map_err(|e| format!("cannot keep the image in {}: {e}", dir.display()))?;
    }
    Ok(name)
}

/// A kept image's name or why it was not kept, and the page's pending answer; taken once.
type KeptOutcome = Arc<Mutex<Option<(Result<String, String>, LandingReply)>>>;

wrap_task! {
    struct LandingImageKept {
        tab: TabId,
        outcome: KeptOutcome,
    }

    impl Task {
        fn execute(&self) {
            let Some((kept, reply)) = self.outcome.lock().ok().and_then(|mut o| o.take()) else {
                return;
            };
            let shown = kept.and_then(|file| {
                with_shell(|s| {
                    let board = board_mut(s, self.tab)?;
                    board.background = landing::Background::Image { file, blur: 0, dim: 20 };
                    Ok::<_, String>(())
                })
            });
            if shown.is_ok() {
                after_board_change();
            }
            reply.send(state_or_refusal(self.tab, shown));
        }
    }
}

/// The writer of `landing-notes.json`: one thread, so that saves reach the file in
/// order; a save waiting behind another is replaced by the newer one.
static NOTES_WRITER: Mutex<Option<std::sync::mpsc::Sender<(PathBuf, String)>>> = Mutex::new(None);

/// Saves the notes on the notes thread.
fn save_notes() {
    let (file, text) = with_shell(|s| {
        (
            s.data_dir.join(notes::FILE_NAME),
            s.landing_notes.as_ref().map(Notes::to_json),
        )
    });
    let Some(text) = text else { return };
    let Ok(mut writer) = NOTES_WRITER.lock() else {
        return eprintln!("error: the notes thread's lock is poisoned; notes are not kept");
    };
    if writer.is_none() {
        let (send, receive) = std::sync::mpsc::channel::<(PathBuf, String)>();
        let started = std::thread::Builder::new()
            .name("landing-notes".into())
            .spawn(move || {
                while let Ok(mut next) = receive.recv() {
                    while let Ok(newer) = receive.try_recv() {
                        next = newer;
                    }
                    let (file, text) = next;
                    if let Err(e) =
                        crate::passwords::logins::store::write_private(&file, text.as_bytes())
                    {
                        eprintln!("warning: cannot save the new tab page's notes: {e}");
                    }
                }
            });
        match started {
            Ok(_) => *writer = Some(send),
            Err(e) => {
                return eprintln!(
                    "warning: cannot start the notes thread ({e}); notes are not kept"
                );
            }
        }
    }
    if let Some(Err(e)) = writer.as_ref().map(|w| w.send((file, text))) {
        eprintln!("warning: the notes thread stopped ({e}); notes are not kept");
    }
}

/// Reads `landing-notes.json` in `data_dir` on a worker thread. A file that cannot be
/// read is moved aside (`.unreadable`) and the page starts without notes, so that
/// nothing it holds is overwritten.
pub(super) fn load_notes(data_dir: &Path) {
    let file = data_dir.join(notes::FILE_NAME);
    let spawned = std::thread::Builder::new()
        .name("landing-notes".into())
        .spawn(move || {
            let notes = match std::fs::read_to_string(&file) {
                Ok(text) => match Notes::parse(&text) {
                    Ok((notes, warnings)) => {
                        for w in warnings {
                            eprintln!("warning: {}: {w}", file.display());
                        }
                        Some(notes)
                    }
                    Err(e) => {
                        let aside = file.with_extension("json.unreadable");
                        eprintln!(
                            "warning: cannot read {} ({e}); it is kept as {} and the new tab page starts without notes",
                            file.display(),
                            aside.display()
                        );
                        match std::fs::rename(&file, &aside) {
                            Ok(()) => Some(Notes::new()),
                            // Kept where it is, and never overwritten: notes stay off.
                            Err(e) => {
                                eprintln!("error: cannot move {} aside: {e}; notes cannot be saved this run", file.display());
                                None
                            }
                        }
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Notes::new()),
                Err(e) => {
                    eprintln!("error: cannot read {}: {e}; notes cannot be saved this run", file.display());
                    None
                }
            };
            let mut task = NotesLoaded::new(Arc::new(Mutex::new(notes)));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot hand the new tab page's notes to the browser");
            }
        });
    if let Err(e) = spawned {
        eprintln!("error: cannot start reading the new tab page's notes: {e}");
    }
}

wrap_task! {
    struct NotesLoaded {
        notes: Arc<Mutex<Option<Notes>>>,
    }

    impl Task {
        fn execute(&self) {
            let notes = self.notes.lock().ok().and_then(|mut n| n.take());
            with_shell(|s| s.landing_notes = notes);
        }
    }
}

/// Opens a new tab whose page starts in edit mode (the settings' "Customize").
pub(super) fn open_landing_editor(w: WindowId) -> Result<(), String> {
    show_settings(w, false);
    new_tab(w, NEW_TAB_URL, Open::Normal, None)?;
    // The page asks for its state from a later task, once it runs.
    with_shell(|s| s.landing_edit_next = s.win(w).tabs.active());
    Ok(())
}

/// When animated backgrounds move, from the settings.
pub(super) fn set_landing_motion(motion: landing::Motion) -> Result<(), String> {
    with_shell(|s| s.landing.motion = motion);
    save_settings();
    push_state();
    Ok(())
}
