//! Links other programs hand to the browser: a second start on the profile in use,
//! passed on by Chromium's process singleton (`system::app`), checked by
//! `security::relaunch`.
//!
//! What the user sees: with "Ask before opening" (the default) a card in the window's
//! tray names the site and waits for Open or Don't open; with "Open" the tab opens at
//! once. Either way the tab is marked as opened by another program (its row, its
//! tooltip and its lock card say so) and joins the workspace's "From other apps"
//! group, which is collapsed again whenever a link joins it, so such tabs never mix
//! with the user's own. Refused links (the setting, the rate, the address) are counted
//! in one notice. The address is never logged.

use super::*;
use crate::security::relaunch::{self, Decision, ProgramLinks, Refusal, Refused};
use std::collections::{BTreeMap, VecDeque};

/// Links from other programs: the setting, the rate, the questions waiting and the
/// refusals not yet dismissed.
pub(super) struct ProgramLinksState {
    pub(super) mode: ProgramLinks,
    pub(super) per_minute: u32,
    rate: relaunch::Rate,
    waiting: VecDeque<WaitingLink>,
    last_id: u32,
    /// The group of each workspace that such tabs join, while it exists.
    groups: BTreeMap<WorkspaceId, GroupId>,
    refused: Refused,
    /// The notice counting `refused`, while it waits.
    notice: Option<u32>,
}

impl Default for ProgramLinksState {
    fn default() -> Self {
        Self {
            mode: ProgramLinks::default(),
            per_minute: relaunch::DEFAULT_PER_MINUTE,
            rate: relaunch::Rate::default(),
            waiting: VecDeque::new(),
            last_id: 0,
            groups: BTreeMap::new(),
            refused: Refused::default(),
            notice: None,
        }
    }
}

struct WaitingLink {
    id: u32,
    url: String,
    site: String,
}

/// The question about the first link waiting, as the UI page draws it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiProgramLink<'a> {
    id: u32,
    /// The registrable domain, in ASCII (`relaunch::site`).
    site: &'a str,
    /// The whole address, shown only when asked for.
    url: &'a str,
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
        .chain([crate::security::privacy::NO_COMPONENT_UPDATES])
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
    let mut refused = handed.refused;
    let Some(w) = with_shell(|s| s.focused_window()) else {
        refused.extend(handed.links.iter().map(|_| Refusal::NoWindow));
        note_refused(&refused);
        return;
    };
    let now = Instant::now();
    let mut open = Vec::new();
    let asked = with_shell(|s| {
        let links = &mut s.program_links;
        let mut asked = false;
        for url in handed.links {
            let waiting = links.waiting.len();
            match relaunch::decide(links.mode, links.per_minute, waiting, &mut links.rate, now) {
                Decision::Open => open.push(url),
                Decision::Ask => {
                    links.last_id += 1;
                    let site = relaunch::site(&url);
                    links.waiting.push_back(WaitingLink {
                        id: links.last_id,
                        url,
                        site,
                    });
                    asked = true;
                }
                Decision::Refuse(why) => refused.push(why),
            }
        }
        asked
    });
    for url in open {
        if let Err(why) = open_link(w, &url) {
            refused.push(why);
        }
    }
    note_refused(&refused);
    push_state();
    // Something to see, or a start with nothing to open (the launcher clicked again):
    // the window comes forward.
    raise(w);
    if asked {
        // The question takes the keyboard; the card focuses "Don't open", so a key the
        // user meant for something else does not open the link.
        if let Some(view) = with_shell(|s| s.win(w).ui_view.clone()) {
            View::from(&view).request_focus();
        }
    }
}

/// Brings window `w` to the front. On X11 the window manager decides; on Wayland the
/// compositor may refuse without an activation token, which the browser cannot pass
/// on through CEF (see ADR 0062).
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
    if open && let Err(why) = open_link(w, &link.url) {
        note_refused(&[why]);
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
