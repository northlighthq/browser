//! Scam warnings (`docs/adr/0033-scam-prevention.md`): what the browser found about a
//! tab's page, shown in the sidebar while the tab is active, each naming the site and
//! the fact. Their actions are the browser's own; the page never sees or answers them.
//!
//! Warnings live in memory only and go with their tab. What the user dismissed is
//! remembered until the browser closes, never written to the profile (which sites the
//! user uses is browsing data, ADR 0003).

use super::*;
use crate::security::clickfix::{self, inject as clipboard_guard};
use crate::security::flood;
use crate::security::lookalike::{self, Imitation};
use crate::security::reuse;
use crate::security::scam::{WarningAnswer, WarningKind};

/// A warning waiting for the user.
pub(super) struct Warning {
    pub(super) id: u32,
    pub(super) tab: TabId,
    pub(super) kind: WarningKind,
    /// The site of the page the warning is about.
    pub(super) site: String,
    pub(super) text: String,
    /// The other sites the warning names (the sites a typed password was saved for).
    related: Vec<String>,
    /// What the warning is about, shown as written (a command a page copied).
    detail: Option<String>,
    /// The address the browser stopped, and where the user may go instead.
    stopped: Option<Stopped>,
}

/// An address the browser stopped in a tab (see `lookalike_navigation`).
#[derive(Clone)]
pub(super) struct Stopped {
    /// The address that was not loaded; continuing loads it.
    pub(super) url: String,
    /// The site it imitates and an address of that site.
    pub(super) go_to: Option<(String, String)>,
}

/// The warning shown for the active tab.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiWarning<'a> {
    pub(super) id: u32,
    pub(super) kind: WarningKind,
    pub(super) site: &'a str,
    pub(super) text: &'a str,
    pub(super) detail: Option<&'a str>,
    /// The site the stopped address imitates, to offer going there.
    pub(super) go_to: Option<&'a str>,
    /// The warning is about an address the browser stopped: it offers to go back or on.
    pub(super) stopped: bool,
}

/// Most warnings kept; a page that triggers more only replaces the oldest.
const MAX_WARNINGS: usize = 32;

/// Shows a warning for `tab` unless the same one is already waiting.
pub(super) fn warn(
    tab: TabId,
    kind: WarningKind,
    site: String,
    text: String,
    related: Vec<String>,
    detail: Option<String>,
    stopped: Option<Stopped>,
) {
    // Warnings are shown in the sidebar, which the page's fullscreen hides.
    leave_tab_fullscreen(tab);
    let added = with_shell(|s| {
        if s.warnings
            .iter()
            .any(|w| w.tab == tab && w.kind == kind && w.text == text)
        {
            return false;
        }
        if s.warnings.len() >= MAX_WARNINGS {
            s.warnings.remove(0);
        }
        s.next_warning = s.next_warning.wrapping_add(1).max(1);
        let id = s.next_warning;
        s.warnings.push(Warning {
            id,
            tab,
            kind,
            site,
            text,
            related,
            detail,
            stopped,
        });
        true
    });
    if added {
        push_state();
    }
}

/// The warning to show while `tab` is active: the oldest one waiting.
pub(super) fn ui_warning(s: &Shell, tab: Option<TabId>) -> Option<UiWarning<'_>> {
    let w = s.warnings.iter().find(|w| Some(w.tab) == tab)?;
    Some(UiWarning {
        id: w.id,
        kind: w.kind,
        site: &w.site,
        text: &w.text,
        detail: w.detail.as_deref(),
        go_to: w
            .stopped
            .as_ref()
            .and_then(|s| s.go_to.as_ref())
            .map(|(site, _)| site.as_str()),
        stopped: w.stopped.is_some(),
    })
}

/// Drops the warnings of a tab that closed.
pub(super) fn drop_warnings(tab: TabId) {
    with_shell(|s| s.warnings.retain(|w| w.tab != tab));
}

/// Answers warning `id`.
pub(super) fn answer_warning(id: u32, answer: WarningAnswer) -> Result<(), String> {
    let warning = with_shell(|s| {
        let index = s.warnings.iter().position(|w| w.id == id)?;
        Some(s.warnings.remove(index))
    })
    .ok_or_else(|| format!("cannot answer warning {id}: no such warning"))?;
    match answer {
        WarningAnswer::Dismiss => {
            if matches!(
                warning.kind,
                WarningKind::PasswordTyped | WarningKind::PasswordSent
            ) {
                with_shell(|s| {
                    for saved in &warning.related {
                        s.reuse_dismissed
                            .push((warning.site.clone(), saved.clone()));
                    }
                    // A "may be" warning names no saved site (`reuse_found`).
                    if warning.related.is_empty() {
                        s.reuse_maybe_dismissed.push(warning.site.clone());
                    }
                    // The same pair's other warnings go too.
                    s.warnings.retain(|w| {
                        !(w.site == warning.site
                            && matches!(
                                w.kind,
                                WarningKind::PasswordTyped | WarningKind::PasswordSent
                            ))
                    });
                });
            }
            push_state();
        }
        WarningAnswer::CloseTab => {
            push_state();
            close_tab_id(warning.tab);
        }
        WarningAnswer::GoBack | WarningAnswer::Continue | WarningAnswer::GoTo => {
            push_state();
            let stopped = warning
                .stopped
                .ok_or_else(|| format!("cannot answer warning {id} so: it stopped no address"))?;
            let browser =
                with_shell(|s| s.entries.get(&warning.tab).and_then(|e| e.browser.clone()))
                    .ok_or_else(|| format!("cannot answer warning {id}: its tab has no page"))?;
            let load = |url: &str| match browser.main_frame() {
                Some(frame) => {
                    frame.load_url(Some(&CefString::from(url)));
                    Ok(())
                }
                None => Err(format!(
                    "cannot answer warning {id}: its tab has no main frame"
                )),
            };
            match answer {
                WarningAnswer::GoBack if browser.can_go_back() == 1 => browser.go_back(),
                // Nowhere to go back to (a tab opened for the address): it closes.
                WarningAnswer::GoBack => close_tab_id(warning.tab),
                WarningAnswer::Continue => {
                    with_shell(|s| s.continued.push((warning.tab, warning.site.clone())));
                    load(&stopped.url)?;
                }
                _ => {
                    let (_, url) = stopped.go_to.ok_or_else(|| {
                        format!("cannot answer warning {id}: it names no site to go to")
                    })?;
                    load(&url)?;
                }
            }
        }
    }
    Ok(())
}

/// Replaces the scam-protection choices.
pub(super) fn set_scam_protection(choices: crate::security::scam::Choices) -> Result<(), String> {
    let reuse_changed = with_shell(|s| {
        let changed = s.scam.password_reuse != choices.password_reuse;
        s.scam = choices;
        changed
    });
    if reuse_changed {
        passwords::reuse_tags_changed();
    }
    passwords::refresh_list();
    settings_changed(Setting::Privacy)
}

/// Handles a key of a tab's page for the password-reuse check (see `reuse`): typed
/// characters are kept per tab, and once enough are there their end is compared with
/// the saved passwords. Tab or Enter in a password field compares its text with the
/// saved passwords' tags while they are locked. Called from the tab's keyboard handler
/// for every key event.
pub(super) fn typed_key(browser: Option<&Browser>, event: &KeyEvent) {
    let Some(browser) = browser else { return };
    if !with_shell(|s| s.scam.password_reuse) {
        return;
    }
    const CONTROL_ALT: u32 = (1 << 2) | (1 << 3);
    let Some(tab) = tab_of(browser) else { return };
    if event.type_ == KeyEventType::RAWKEYDOWN && reuse::key_leaves(event.windows_key_code) {
        let left = with_shell(|s| {
            let entry = s.entries.get_mut(&tab)?;
            let typed = entry.typed.leave_field();
            entry.typed.leave();
            Some((typed?, entry.session, entry.url.clone()))
        });
        if let Some((typed, session, url)) = left {
            passwords::check_reuse_locked(
                tab,
                session,
                &url,
                crate::passwords::keys::Secret(typed),
            );
        }
        return;
    }
    let check = with_shell(|s| {
        let entry = s.entries.get_mut(&tab)?;
        match event.type_ {
            KeyEventType::CHAR
                if event.focus_on_editable_field == 1 && event.modifiers & CONTROL_ALT == 0 =>
            {
                let c = char::from_u32(u32::from(event.character))?;
                entry.typed.push(c);
                let typed = entry.typed.checkable()?;
                Some((
                    crate::passwords::keys::Secret::new(typed.to_string()),
                    entry.session,
                    entry.url.clone(),
                ))
            }
            KeyEventType::RAWKEYDOWN if event.windows_key_code == reuse::BACKSPACE => {
                entry.typed.backspace();
                None
            }
            KeyEventType::RAWKEYDOWN if reuse::key_clears(event.windows_key_code) => {
                entry.typed.clear();
                None
            }
            _ => None,
        }
    });
    if let Some((typed, session, url)) = check {
        passwords::check_reuse(tab, session, &url, typed, false);
    }
}

/// The login script reported that a login field of `tab` got the focus (`password`: a
/// password field): the keys typed next are that field's (see `reuse::Typed`).
pub(super) fn login_field_focused(tab: TabId, password: bool) {
    with_shell(|s| {
        if let Some(entry) = s.entries.get_mut(&tab) {
            entry.typed.focus_field(password);
        }
    });
}

/// The login script reported that the login field of `tab` lost the focus: a password
/// field's text is compared with the saved passwords' tags while they are locked, once
/// per text (a scroll also reports this while the field keeps the focus).
pub(super) fn login_field_left(tab: TabId) {
    let left = with_shell(|s| {
        if !s.scam.password_reuse {
            return None;
        }
        let entry = s.entries.get_mut(&tab)?;
        Some((entry.typed.leave_field()?, entry.session, entry.url.clone()))
    });
    if let Some((typed, session, url)) = left {
        passwords::check_reuse_locked(tab, session, &url, crate::passwords::keys::Secret(typed));
    }
}

/// What a password-reuse check found.
#[derive(Clone, Copy)]
pub(super) enum Matched<'a> {
    /// The sites whose saved password it is (the keyring is unlocked).
    Sites(&'a [String]),
    /// Its tag matched a login of another site, and none of the page's own, while the
    /// keyring is locked (`logins::tags`): it may be a password saved there.
    Maybe,
}

/// A check of the password typed (`sent` false) or submitted on `url` in `tab` found
/// `matched`: warns if that is worth it (see `reuse::sites_to_warn`). Returns whether it
/// warned.
pub(super) fn reuse_found(tab: TabId, url: &str, sent: bool, matched: Matched) -> bool {
    let Some(page_site) = crate::security::sites::site_of(url) else {
        return false;
    };
    let current = with_shell(|s| s.entries.get(&tab).map(|e| e.url.clone()));
    // The tab went elsewhere since: the answer is about another page.
    if !sent
        && current
            .as_deref()
            .and_then(crate::security::sites::site_of)
            .as_deref()
            != Some(&page_site)
    {
        return false;
    }
    let (sites, text) = match matched {
        Matched::Sites(matched) => {
            let dismissed = with_shell(|s| s.reuse_dismissed.clone());
            let sites = reuse::sites_to_warn(&page_site, matched, &dismissed);
            if sites.is_empty() {
                return false;
            }
            let text = reuse::warning_text(&sites, &page_site, sent);
            (sites, text)
        }
        Matched::Maybe => {
            if with_shell(|s| s.reuse_maybe_dismissed.contains(&page_site)) {
                return false;
            }
            // No saved site to name: a warning without one is a "may be" (see
            // `answer_warning`).
            (Vec::new(), reuse::maybe_warning_text(&page_site, sent))
        }
    };
    let kind = if sent {
        WarningKind::PasswordSent
    } else {
        WarningKind::PasswordTyped
    };
    warn(tab, kind, page_site, text, sites, None, None);
    true
}

/// A tab's page put text on the clipboard (`clickfix::inject`): a disguised command is
/// removed from the clipboard, if the clipboard still holds it (`clickfix::removal`),
/// and explained (see `clickfix`). Returns whether the
/// message was this one. The renderer is not trusted: the text is judged here, bounded
/// again, and only for a tab.
pub(super) fn clipboard_written(
    browser: &Browser,
    frame: &Frame,
    message: &ProcessMessage,
) -> bool {
    if CefString::from(&message.name()).to_string() != clipboard_guard::MSG_WRITE {
        return false;
    }
    if !with_shell(|s| s.scam.clipboard_commands) {
        return true;
    }
    let Some(args) = message.argument_list() else {
        return true;
    };
    let how = CefString::from(&args.string(0)).to_string();
    if !clipboard_guard::WAYS.contains(&how.as_str()) {
        return true;
    }
    let text = CefString::from(&args.string(1)).to_string();
    let Some(verdict) = clickfix::judge(clipboard_guard::bounded(&text)) else {
        return true;
    };
    let Some(tab) = tab_of(browser) else {
        return true;
    };
    let opened = with_shell(|s| {
        s.clipboard_removals.entry(tab).or_default().written(
            &how,
            clipboard_guard::bounded(&text),
            flood_clock(),
        )
    });
    if opened {
        // In a task of its own, not inside the CEF handler that found the command.
        schedule(RemovalTask::new(tab), 0);
    }
    // The frame that wrote is named; a frame without a site of its own (`about:blank`,
    // `data:`) by its tab's page.
    let top = with_shell(|s| s.entries.get(&tab).map(|e| e.url.clone()));
    let site = crate::security::sites::site_of(&CefString::from(&frame.url()).to_string())
        .or_else(|| top.as_deref().and_then(crate::security::sites::site_of))
        .unwrap_or_else(|| "This page".to_string());
    let text = clickfix::warning_text(&site, &verdict);
    warn(
        tab,
        WarningKind::ClipboardCommand,
        site,
        text,
        Vec::new(),
        Some(verdict.command),
        None,
    );
    true
}

// A check of tab `tab`'s round (`clickfix::removal`): the UI page empties the clipboard
// if it holds what the round expects; the task comes again while the round is open. The
// round's state stays when the tab closes, until its last check.
wrap_task! {
    struct RemovalTask {
        tab: TabId,
    }

    impl Task {
        fn execute(&self) {
            let tab = self.tab;
            let step = with_shell(|s| {
                let step = s.clipboard_removals.get_mut(&tab)?.check(flood_clock());
                if matches!(step, Some((_, None))) {
                    s.clipboard_removals.remove(&tab);
                }
                step
            });
            let Some((check, again)) = step else { return };
            let w = with_shell(|s| s.focused_window()).unwrap_or_default();
            passwords::remove_page_text(w, &check);
            if let Some(again) = again {
                let ms = i64::try_from(again.as_millis()).unwrap_or(i64::MAX);
                schedule(RemovalTask::new(tab), ms);
            }
        }
    }
}

/// A tab's frame is about to load `url` (`on_before_browse`, redirects included): an
/// address of the main frame that imitates a site the user uses (see `lookalike`) is not
/// loaded; the browser's own page and a warning take its place. Returns whether the
/// navigation is cancelled. Nothing is looked up: the known sites are the bookmarks, the
/// saved logins' sites while they are unlocked, and this session's history.
pub(super) fn lookalike_navigation(browser: &Browser, frame: &Frame, url: &str) -> bool {
    if frame.is_main() != 1 {
        return false;
    }
    let Some(site) = crate::security::sites::site_of(url) else {
        return false;
    };
    let Some(tab) = tab_of(browser) else {
        return false;
    };
    let found = with_shell(|s| {
        if !s.scam.lookalikes || s.continued.iter().any(|(t, h)| *t == tab && *h == site) {
            return None;
        }
        let saved = passwords::saved_origins(s);
        let known = lookalike::known_sites(
            saved.iter().map(String::as_str),
            s.bookmarks.iter().map(|b| b.url.as_str()),
            s.history.iter().map(|v| v.url.as_str()),
        );
        let imitation = lookalike::imitation(&site, &known)?;
        let go_to = match &imitation {
            Imitation::LooksLike { known: k, .. } | Imitation::OneEdit { known: k, .. } => known
                .iter()
                .find(|x| x.site == *k)
                .map(|x| (x.site.clone(), x.url.clone())),
            _ => None,
        };
        Some((lookalike::warning_text(&site, &imitation), go_to))
    });
    let Some((text, go_to)) = found else {
        return false;
    };
    let mut task = StopTask::new(
        tab,
        WarningKind::Lookalike,
        "This address imitates another site".to_string(),
        site,
        text,
        Stopped {
            url: url.to_string(),
            go_to,
        },
    );
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post the look-alike warning to the UI thread");
    }
    true
}

/// A tab's frame is about to load `url`: an address of the main frame that a threat
/// list the user turned on names is not loaded (see `shield::threat_of`); the browser's
/// own page names the list and its date, and the sidebar offers to go back or on.
/// Returns whether the navigation is cancelled.
pub(super) fn threat_navigation(browser: &Browser, frame: &Frame, url: &str) -> bool {
    if frame.is_main() != 1 {
        return false;
    }
    let host = crate::navigation::history::host_of(url).to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    let Some(tab) = tab_of(browser) else {
        return false;
    };
    if with_shell(|s| s.continued.iter().any(|(t, h)| *t == tab && *h == host)) {
        return false;
    }
    let Some((list, updated)) = shield::threat_of(url) else {
        return false;
    };
    let updated = updated
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let Some(text) = list.threat_text(&host, updated) else {
        eprintln!("error: {list:?} named an address but is not a threat list");
        return false;
    };
    let mut task = StopTask::new(
        tab,
        WarningKind::ThreatList,
        "This site is on a threat list".to_string(),
        host,
        text,
        Stopped {
            url: url.to_string(),
            go_to: None,
        },
    );
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot post the threat-list warning to the UI thread");
    }
    true
}

wrap_task! {
    struct StopTask {
        tab: TabId,
        kind: WarningKind,
        heading: String,
        site: String,
        text: String,
        stopped: Stopped,
    }

    impl Task {
        fn execute(&self) {
            let page = with_shell(|s| {
                data_url(&error_page::stopped(
                    &self.stopped.url,
                    &self.heading,
                    &self.text,
                    &look_of(s),
                ))
            });
            let frame = with_shell(|s| s.entries.get(&self.tab).and_then(|e| e.browser.clone()))
                .and_then(|b| b.main_frame());
            match frame {
                Some(frame) => frame.load_url(Some(&CefString::from(page.as_str()))),
                None => eprintln!("warning: the tab of a stopped look-alike address is gone"),
            }
            warn(
                self.tab,
                self.kind,
                self.site.clone(),
                self.text.clone(),
                Vec::new(),
                None,
                Some(self.stopped.clone()),
            );
        }
    }
}

/// The time `flood` counts in: a monotonic clock, from the first call.
fn flood_clock() -> std::time::Duration {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
}

/// The site `flood` counts a tab's page as: the registrable domain of its address, or
/// the address itself for a page without one.
fn page_site(s: &Shell, tab: TabId) -> String {
    s.entries
        .get(&tab)
        .map(|e| crate::security::sites::site_of(&e.url).unwrap_or_else(|| e.url.clone()))
        .unwrap_or_default()
}

/// A page of `tab` asks to show a dialog: whether it is shown. Over the limit (see
/// `flood`) it is not, nor any later one of that site in that tab, and the sidebar says
/// so once. After the escape chord stopped the page, none is shown, whatever the
/// setting. Dialogs are counted with the setting off too, for the escape chord.
pub(super) fn dialog_allowed(tab: TabId) -> bool {
    let (verdict, site) = with_shell(|s| {
        let site = page_site(s, tab);
        let floods = s.scam.dialog_floods;
        let verdict = s
            .pressure
            .entry(tab)
            .or_default()
            .dialog(&site, flood_clock(), floods);
        (verdict, site)
    });
    match verdict {
        flood::Dialog::Show => true,
        flood::Dialog::Suppress => false,
        flood::Dialog::Stop { count } => {
            let text = flood::warning_text(&site, count);
            warn(
                tab,
                WarningKind::DialogFlood,
                site,
                text,
                Vec::new(),
                None,
                None,
            );
            false
        }
    }
}

/// Whether a permission request for `what` from `origin` in `tab` is denied without
/// asking: the same request already waits in that tab, or the user refused it on that
/// site in that tab before (see `flood`).
pub(super) fn permission_pressed(tab: TabId, origin: &str, what: &str) -> bool {
    with_shell(|s| {
        if !s.scam.dialog_floods {
            return false;
        }
        let waiting = s.prompts.iter().any(|p| {
            p.tab == tab
                && p.kind == PromptKind::Permission
                && p.origin == origin
                && p.message == what
        });
        let site = page_site(s, tab);
        waiting
            || s.pressure
                .get(&tab)
                .is_some_and(|p| p.was_refused(&site, origin, what))
    })
}

/// `tab` committed a new address: refusals of the site it showed before stop counting
/// once it shows another site (see `flood::Pressure::visit`).
pub(super) fn pressure_follows_site(tab: TabId) {
    with_shell(|s| {
        let site = page_site(s, tab);
        if let Some(pressure) = s.pressure.get_mut(&tab) {
            pressure.visit(&site);
        }
    });
}

/// The user refused `what` to `origin` in `tab`; remembered for `permission_pressed`.
pub(super) fn permission_refused(tab: TabId, origin: &str, what: &str) {
    with_shell(|s| {
        let site = page_site(s, tab);
        s.pressure
            .entry(tab)
            .or_default()
            .refused(&site, origin, what);
    });
}

/// The escape chord, on a page that shows signs of trapping the user (fullscreen, a
/// dialog shown or waiting, or more dialogs than the limit; see `flood::Trap`): the
/// page leaves fullscreen, its waiting dialogs are declined and its later ones are not
/// shown, whatever the setting. On any other page it changes nothing about dialogs.
pub(super) fn escape_page(w: WindowId) {
    let Some((tab, browser)) = with_shell(|s| {
        s.win(w)
            .tabs
            .active()
            .map(|tab| (tab, s.entries.get(&tab).and_then(|e| e.browser.clone())))
    }) else {
        return;
    };
    // Asked before any state is borrowed: CEF calls can run handlers of ours.
    let host = browser.and_then(|b| b.host());
    let fullscreen = host.as_ref().is_some_and(|h| h.is_fullscreen() == 1);
    let trapped = with_shell(|s| {
        let site = page_site(s, tab);
        let dialog_waiting = s
            .prompts
            .iter()
            .any(|p| p.tab == tab && p.kind != PromptKind::Permission);
        s.pressure.entry(tab).or_default().escape(
            &site,
            flood::Trap {
                fullscreen,
                dialog_waiting,
            },
        )
    });
    if !trapped {
        return;
    }
    drop_prompts(|p| p.tab == tab && p.kind != PromptKind::Permission);
    if !leave_tab_fullscreen(tab)
        && let Some(host) = host.filter(|_| fullscreen)
    {
        // A page the browser refused the window to kept its view's size (see
        // `fullscreen`).
        host.exit_fullscreen(0);
    }
}
