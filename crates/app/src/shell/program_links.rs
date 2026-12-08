//! Links other programs hand to the browser: a second start on the profile in use,
//! passed on by Chromium's process singleton (`system::app`), and the addresses of the
//! browser's own start (`lib.rs`), checked by `security::relaunch`.
//!
//! What the user sees: with "Ask before opening" (the default) a card in the window's
//! tray names the site and waits for Open or Don't open; with "Open" the tab opens at
//! once. A local page (a `file://` URL of an HTML file) is always asked about, on a
//! card that names its file and shows its whole path, once a worker thread has looked
//! at it on disk. Either way the tab is marked as opened by another program (its row,
//! its tooltip and its lock card say so) and joins the workspace's "From other apps"
//! group, which is collapsed again whenever a link joins it, so such tabs never mix
//! with the user's own. Refused links (the setting, the rate, the address) are counted
//! in one notice. The address is never logged.

use super::*;
use crate::security::relaunch::{self, Decision, Link, ProgramLinks, Refusal, Refused};
use std::collections::{BTreeMap, VecDeque};

/// Links from other programs: the setting, the rate, the questions waiting and the
/// refusals not yet dismissed.
pub(super) struct ProgramLinksState {
    pub(super) mode: ProgramLinks,
    pub(super) per_minute: u32,
    rate: relaunch::Rate,
    waiting: VecDeque<WaitingLink>,
    /// Local pages being looked at on disk before they are asked about; they count as
    /// waiting (`relaunch::MAX_WAITING`).
    checking: usize,
    last_id: u32,
    /// The group of each workspace that such tabs join, while it exists.
    groups: BTreeMap<WorkspaceId, GroupId>,
    refused: Refused,
    /// The notice counting `refused`, while it waits.
    notice: Option<u32>,
    /// The links of the browser's own start, until its first window is ready for them.
    pub(super) first_start: Option<relaunch::Handed>,
    /// The first window's initial tab, from a start that named links, until the first
    /// link opens (see `give_way`).
    initial_tab: Option<InitialTab>,
}

/// The first window's initial tab while a link may still take its place.
struct InitialTab {
    window: WindowId,
    tab: TabId,
    /// The user typed into the window's address bar since.
    address_typed: bool,
}

impl Default for ProgramLinksState {
    fn default() -> Self {
        Self {
            mode: ProgramLinks::default(),
            per_minute: relaunch::DEFAULT_PER_MINUTE,
            rate: relaunch::Rate::default(),
            waiting: VecDeque::new(),
            checking: 0,
            last_id: 0,
            groups: BTreeMap::new(),
            refused: Refused::default(),
            notice: None,
            first_start: None,
            initial_tab: None,
        }
    }
}

struct WaitingLink {
    id: u32,
    url: String,
    site: String,
    /// A local page: its path, resolved.
    file: Option<String>,
}

/// The question about the first link waiting, as the UI page draws it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiProgramLink<'a> {
    id: u32,
    /// The registrable domain, in ASCII (`relaunch::site`); for a local page, its file
    /// name.
    site: &'a str,
    /// The whole address, shown only when asked for.
    url: &'a str,
    /// A local page: its whole path, always shown.
    file: Option<&'a str>,
    /// Questions waiting behind this one.
    more: u32,
}

impl ProgramLinksState {
    pub(super) fn ui(&self) -> Option<UiProgramLink<'_>> {
        let first = self.waiting.front()?;
        Some(UiProgramLink {
            id: first.id,
            site: &first.site,
            url: &first.url,
            file: first.file.as_deref(),
            more: u32::try_from(self.waiting.len() - 1).unwrap_or(u32::MAX),
        })
    }
}

/// Switches the browser's own start adds to its command line: a start handed over
/// carries them too, and they are not worth a warning (`relaunch::read`).
fn own_switches() -> Vec<&'static str> {
    crate::security::guard::HARDENING_SWITCHES
        .iter()
        .chain(crate::system::tuning::SWITCHES)
        .chain(crate::security::privacy::BACKGROUND_SWITCHES)
        .copied()
        .chain([
            crate::security::components::NO_COMPONENT_UPDATES,
            crate::security::components::ALLOW_SWITCH,
            crate::security::components::WIDEVINE_SWITCH,
        ])
        .collect()
}

/// Takes the command line of a start Chromium handed to this browser. Called on the UI
/// thread from inside CEF's callback, so the work is posted: it opens tabs and changes
/// the window.
pub fn handed_over(argv: Vec<String>) {
    let mut task = HandedOverTask::new(argv);
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!(
            "warning: the browser was started again on this profile and the start could not be handled; it opens nothing"
        );
    }
}

wrap_task! {
    struct HandedOverTask {
        argv: Vec<String>,
    }

    impl Task {
        fn execute(&self) {
            receive(&self.argv);
        }
    }
}

/// Checks a start's command line, then asks about, opens or refuses each link in it.
fn receive(argv: &[String]) {
    let handed = relaunch::read(argv, &own_switches());
    eprintln!(
        "warning: the browser was started again on this profile: {} link(s) to consider, {} address(es) refused",
        handed.links.len(),
        handed.refused.len()
    );
    if !handed.switches.is_empty() {
        eprintln!(
            "warning: switches of the start handed over are ignored: --{}",
            handed.switches.join(", --")
        );
    }
    consider(handed.links, handed.refused, true);
}

/// The browser's first window is ready: the links of its own start, if it named any,
/// are considered as a start handed over is (posted: the window is still being
/// built).
pub(super) fn first_window_ready() {
    if with_shell(|s| s.program_links.first_start.is_none()) {
        return;
    }
    let mut task = FirstStartTask::new();
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!(
            "warning: the addresses this start named could not be handled; they open nothing"
        );
    }
}

wrap_task! {
    struct FirstStartTask {}

    impl Task {
        fn execute(&self) {
            let Some(handed) = with_shell(|s| s.program_links.first_start.take()) else {
                return;
            };
            // The tab the window opened with, which an opened link may replace.
            with_shell(|s| {
                let w = s.focused_window()?;
                let [tab] = s.win(w).tabs.ids() else {
                    return None;
                };
                s.program_links.initial_tab = Some(InitialTab {
                    window: w,
                    tab: *tab,
                    address_typed: false,
                });
                Some(())
            });
            eprintln!(
                "warning: the addresses this start named are links from another program: {} to consider, {} refused",
                handed.links.len(),
                handed.refused.len()
            );
            consider(handed.links, handed.refused, false);
        }
    }
}

/// Asks about, opens or refuses each of `links`, and counts `refused` in the notice.
/// `raise`: a start handed over, which brings the window forward.
fn consider(links: Vec<Link>, mut refused: Vec<Refusal>, raise_window: bool) {
    let Some(w) = with_shell(|s| s.focused_window()) else {
        refused.extend(links.iter().map(|_| Refusal::NoWindow));
        note_refused(&refused);
        return;
    };
    let now = Instant::now();
    let mut open = Vec::new();
    let mut files = Vec::new();
    let asked = with_shell(|s| {
        let state = &mut s.program_links;
        let mut asked = false;
        for link in links {
            let waiting = state.waiting.len() + state.checking;
            let decision = relaunch::decide(
                state.mode,
                &link,
                state.per_minute,
                waiting,
                &mut state.rate,
                now,
            );
            match (decision, link) {
                (Decision::Refuse(why), _) => refused.push(why),
                // Looked at on disk first; asked about once it passes.
                (Decision::Open | Decision::Ask, Link::File(path)) => {
                    state.checking += 1;
                    files.push(path);
                }
                (Decision::Open, Link::Web(url)) => open.push(url),
                (Decision::Ask, Link::Web(url)) => {
                    state.last_id += 1;
                    let site = relaunch::site(&url);
                    state.waiting.push_back(WaitingLink {
                        id: state.last_id,
                        url,
                        site,
                        file: None,
                    });
                    asked = true;
                }
            }
        }
        asked
    });
    for url in open {
        match open_link(w, &url) {
            Ok(()) => give_way(w),
            Err(why) => refused.push(why),
        }
    }
    for path in files {
        if let Err(why) = check_file(path) {
            refused.push(why);
        }
    }
    note_refused(&refused);
    push_state();
    // Something to see, or a start with nothing to open (the launcher clicked again):
    // the window comes forward.
    if raise_window {
        raise(w);
    }
    if asked {
        focus_question(w);
    }
}

/// The question takes the keyboard; the card focuses "Don't open", so a key the user
/// meant for something else does not open the link.
fn focus_question(w: WindowId) {
    if let Some(view) = with_shell(|s| s.win(w).ui_view.clone()) {
        View::from(&view).request_focus();
    }
}

/// Looks at the local page `path` on a worker thread (`relaunch::judge_file`), which
/// posts the result back; it is then asked about or refused.
fn check_file(path: String) -> Result<(), Refusal> {
    let profile = with_shell(|s| s.data_dir.clone());
    std::thread::Builder::new()
        .name("program-link-file".into())
        .spawn(move || {
            let judged = relaunch::judge_file(
                &path,
                &profile,
                |p: &std::path::Path| std::fs::canonicalize(p),
                |p: &std::path::Path| std::fs::metadata(p).is_ok_and(|m| m.is_file()),
            );
            let mut task = FileJudgedTask::new(judged);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post what a local page from another program is");
            }
        })
        .map(drop)
        .map_err(|e| {
            eprintln!("error: cannot look at a local page from another program: {e}");
            with_shell(|s| s.program_links.checking = s.program_links.checking.saturating_sub(1));
            Refusal::Failed
        })
}

wrap_task! {
    struct FileJudgedTask {
        judged: Result<String, Refusal>,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|s| s.program_links.checking = s.program_links.checking.saturating_sub(1));
            let url = self
                .judged
                .clone()
                .and_then(|path| match downloads::file_url(std::path::Path::new(&path)) {
                    Some(url) => Ok((path, url)),
                    None => Err(Refusal::Malformed),
                });
            let (path, url) = match url {
                Ok(found) => found,
                Err(why) => {
                    note_refused(&[why]);
                    push_state();
                    return;
                }
            };
            let Some(w) = with_shell(|s| s.focused_window()) else {
                note_refused(&[Refusal::NoWindow]);
                push_state();
                return;
            };
            with_shell(|s| {
                let state = &mut s.program_links;
                state.last_id += 1;
                state.waiting.push_back(WaitingLink {
                    id: state.last_id,
                    url,
                    site: relaunch::file_name(&path),
                    file: Some(path),
                });
            });
            push_state();
            focus_question(w);
        }
    }
}

/// Brings window `w` to the front. On X11 the window manager decides; on Wayland the
/// compositor may refuse without an activation token, which the browser cannot pass
/// on through CEF (see ADR 0063).
fn raise(w: WindowId) {
    if let Some(window) = with_shell(|s| s.win(w).window.clone()) {
        window.activate();
    }
}

/// Opens `url` in window `w`, in the default session (never a container's: another
/// program must not reach a protected container's cookies or make it ask for its
/// keyring), marked, at the end of the workspace's group for such tabs, which is
/// created when needed and collapsed again.
fn open_link(w: WindowId, url: &str) -> Result<(), Refusal> {
    let (group, workspace, created) = with_shell(|s| {
        let workspace = s.win(w).active_workspace;
        let kept = s.program_links.groups.get(&workspace).copied().filter(|g| {
            s.spaces
                .group(*g)
                .is_some_and(|g| g.workspace == workspace && g.private.is_none())
        });
        if let Some(group) = kept {
            return Ok((group, workspace, false));
        }
        let group = s.spaces.add_group(workspace, None).map_err(|e| {
            eprintln!("warning: a link from another program is not opened: {e}");
            Refusal::NoGroup
        })?;
        if let Err(e) = s.spaces.rename_group(group, relaunch::GROUP_NAME) {
            eprintln!("warning: cannot name the group of links from other programs: {e}");
        }
        s.program_links.groups.insert(workspace, group);
        Ok((group, workspace, true))
    })?;
    if let Err(e) = with_shell(|s| s.spaces.collapse_group(group, true)) {
        eprintln!("warning: cannot collapse the group of links from other programs: {e}");
    }
    let place = Place {
        group: Some(group),
        workspace: None,
        before: None,
        opener: None,
        show: true,
        from_program: true,
    };
    match open_tab(w, url, Open::FromOpener(Session::Default), place) {
        Ok(()) => {
            if created {
                emit(EventKind::GroupCreated, || Event::GroupCreated {
                    group,
                    workspace,
                });
            }
            Ok(())
        }
        Err(_) => {
            // The error names the address, which is not logged.
            eprintln!("error: cannot open a tab for a link from another program");
            if created {
                with_shell(|s| {
                    if let Err(e) = s.spaces.remove_group(group) {
                        eprintln!("warning: cannot remove an empty group: {e}");
                    }
                });
            }
            Err(Refusal::Failed)
        }
    }
}

/// A link just opened in window `w`: the first window's initial tab closes if nothing
/// happened in it (`relaunch::initial_tab_gives_way`), so a link that started the
/// browser leaves no empty tab behind. Decided once, for the first link that opens.
fn give_way(w: WindowId) {
    let closing = with_shell(|s| {
        let initial = s.program_links.initial_tab.take()?;
        let tab = s.entries.get(&initial.tab).map(|e| relaunch::InitialTab {
            url: e.url.clone(),
            navigated: e.can_go_back || e.can_go_forward,
            typed: e.user_input || initial.address_typed,
            beside: initial.window == w && e.workspace == s.win(w).active_workspace,
        });
        relaunch::initial_tab_gives_way(tab.as_ref()).then_some(initial.tab)
    });
    if let Some(tab) = closing {
        close_tab_unprompted(tab);
    }
}

/// The user typed `input` into window `w`'s address bar: its initial tab no longer
/// gives way to a link (see `give_way`).
pub(super) fn address_typed(w: WindowId, input: &str) {
    if input.is_empty() {
        return;
    }
    with_shell(|s| {
        if let Some(initial) = s
            .program_links
            .initial_tab
            .as_mut()
            .filter(|i| i.window == w)
        {
            initial.address_typed = true;
        }
    });
}

/// Counts `refused` in the notice that says links were refused: the one still waiting
/// gets the new count, otherwise a new one starts from these.
fn note_refused(refused: &[Refusal]) {
    if refused.is_empty() {
        return;
    }
    eprintln!(
        "warning: {} link(s) from other programs refused",
        refused.len()
    );
    with_shell(|s| {
        let waiting = s
            .program_links
            .notice
            .filter(|id| s.notices.ordered().iter().any(|n| n.id == *id));
        if waiting.is_none() {
            s.program_links.refused = Refused::default();
        }
        for why in refused {
            s.program_links.refused.add(*why);
        }
        let text = s.program_links.refused.text(s.program_links.per_minute);
        match waiting {
            Some(id) => {
                s.notices.update(id, text);
            }
            None => {
                let id = s.notices.push(Level::Info, Topic::OtherPrograms, text);
                s.program_links.notice = Some(id);
            }
        }
    });
}

/// Answers question `id` from window `w`: opens its link there, or forgets it.
pub(super) fn answer_program_link(w: WindowId, id: u32, open: bool) -> Result<(), String> {
    let link = with_shell(|s| {
        let waiting = &mut s.program_links.waiting;
        let at = waiting.iter().position(|l| l.id == id)?;
        waiting.remove(at)
    })
    .ok_or_else(|| format!("no link from another program waits as {id}"))?;
    if open {
        match open_link(w, &link.url) {
            Ok(()) => give_way(w),
            Err(why) => note_refused(&[why]),
        }
    }
    push_state();
    Ok(())
}

/// Chooses what links from other programs do.
pub(super) fn set_program_links(mode: ProgramLinks) -> Result<(), String> {
    with_shell(|s| s.program_links.mode = mode);
    push_state();
    save_settings();
    Ok(())
}

/// Chooses how many links from other programs a minute are opened or asked about.
pub(super) fn set_program_links_per_minute(limit: u32) -> Result<(), String> {
    if let (_, Some(why)) = relaunch::per_minute(limit) {
        return Err(why);
    }
    with_shell(|s| s.program_links.per_minute = limit);
    push_state();
    save_settings();
    Ok(())
}
