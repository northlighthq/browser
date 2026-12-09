//! Where each notice the window shows goes, in which order, and the queue of the
//! browser's own messages.
//!
//! A notice used to rise from the bottom of the sidebar whatever it was about, one at a
//! time, and a new browser message replaced one the user had not read. Notices now take
//! one of two places by what they are about, so that a question about the page is seen
//! next to the page and a message about the browser does not cover the tabs:
//!
//! - [`Placement::Page`]: under the address bar, at the top of the sidebar. Questions and
//!   warnings about the active tab's page, and messages about what the user just did there
//!   (an address the address bar refused, a file the page could not get).
//! - [`Placement::Tray`]: a sheet at the sidebar's bottom, over the footer. The
//!   browser's own messages: failures, offers made at start, update notices, plugins'
//!   notices. They stay until dismissed and never take the keyboard.
//! - [`Placement::Toast`]: a short line at the bottom of the sidebar for something that
//!   just happened and can be undone; the browser takes it away.
//!
//! Each place shows its first notice in front; the others wait behind it. The order is
//! decided here, as a pure function of what is waiting, so that the rule is tested and
//! the UI page only draws it.

use serde::Serialize;

/// How serious a browser message is: it orders the tray and decides how it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "NoticeLevel")
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Level {
    /// Something worth knowing that needs no action (keyrings locked after a while).
    Info,
    /// Something failed and the user may lose data or need to act.
    Error,
    /// The user's data is less protected than they expect (a copied password left on
    /// the clipboard); never shown quietly.
    Security,
}

/// What a browser message is about: its title and symbol in the window, and its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "NoticeTopic")
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Topic {
    /// Input the address bar refused.
    Address,
    /// A file chooser the page opened.
    Files,
    /// Saving a page or a file.
    Downloads,
    /// Containers' and private tabs' cookies, site data and tabs.
    Containers,
    /// Saved passwords and keyrings.
    Passwords,
    /// The developer tools' dock.
    DevTools,
    /// Snapshots of the profile's files.
    Backups,
    /// Tabs restored from earlier runs.
    Session,
    /// Something outside the browser leaves it less protected: code injected through
    /// the environment, a libcef that lets pages lock the keyboard.
    Protection,
    /// Installing this copy, or the installation's updates (ADR 0058).
    Installation,
    /// Chrome extensions, which the browser cannot install: said on the Chrome Web
    /// Store's pages, whose install buttons it turns off (`security::web_store`).
    Extensions,
    /// Keyboard navigation and accessibility features that could not be turned on.
    Accessibility,
    /// Links other programs handed to the browser that it refused
    /// (`security::relaunch`).
    OtherPrograms,
    /// A page's request for the screen that the browser cannot give
    /// (`permissions::Permission::unavailable_in`).
    ScreenSharing,
    /// Importing or exporting a bookmark file.
    Bookmarks,
    /// Links a page opened that were not opened: to another program
    /// (`shell::external_links`), or to an address that is no web page in a tab of its
    /// own.
    Links,
}

impl Topic {
    /// Where messages about this topic are shown: next to the page when they explain
    /// what just happened there or what the page shows (the Web Store's turned-off
    /// buttons), in the tray otherwise.
    pub(crate) fn placement(self) -> Placement {
        match self {
            Topic::Address
            | Topic::Files
            | Topic::Extensions
            | Topic::ScreenSharing
            | Topic::Links => Placement::Page,
            Topic::Downloads
            | Topic::Containers
            | Topic::Passwords
            | Topic::DevTools
            | Topic::Backups
            | Topic::Session
            | Topic::Protection
            | Topic::Installation
            | Topic::Accessibility
            | Topic::OtherPrograms
            | Topic::Bookmarks => Placement::Tray,
        }
    }
}

/// One of the browser's own messages, until the user dismisses it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(crate) struct Notice {
    pub(crate) id: u32,
    pub(crate) level: Level,
    pub(crate) topic: Topic,
    pub(crate) text: String,
}

/// Most browser messages kept at once. Not documented: past it the oldest message that
/// is not about security goes, since a burst of failures says the same thing many times.
const MAX_QUEUED: usize = 8;

/// The browser's messages waiting to be dismissed, oldest first.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    last_id: u32,
    items: Vec<Notice>,
}

impl Queue {
    /// Adds a message and returns its id. The same text about the same topic again
    /// keeps the message already waiting (and its id) instead of showing it twice.
    pub(crate) fn push(&mut self, level: Level, topic: Topic, text: impl Into<String>) -> u32 {
        let text = text.into();
        if let Some(same) = self
            .items
            .iter_mut()
            .find(|n| n.topic == topic && n.text == text)
        {
            same.level = same.level.max(level);
            return same.id;
        }
        self.last_id = self.last_id.wrapping_add(1);
        let id = self.last_id;
        self.items.push(Notice {
            id,
            level,
            topic,
            text,
        });
        if self.items.len() > MAX_QUEUED {
            let drop = self
                .items
                .iter()
                .position(|n| n.level != Level::Security)
                .unwrap_or(0);
            self.items.remove(drop);
        }
        id
    }

    /// Replaces the text of message `id`, which keeps its place and id: a count that
    /// grew ("3 links … were refused") is one message, not a new one each time. Returns
    /// whether the message was still waiting.
    pub(crate) fn update(&mut self, id: u32, text: impl Into<String>) -> bool {
        match self.items.iter_mut().find(|n| n.id == id) {
            Some(notice) => {
                notice.text = text.into();
                true
            }
            None => false,
        }
    }

    /// Removes message `id`; `None` removes the one shown first. Returns whether one was
    /// removed.
    pub(crate) fn dismiss(&mut self, id: Option<u32>) -> bool {
        let at = match id {
            Some(id) => self.items.iter().position(|n| n.id == id),
            None => self.ordered().first().map(|first| {
                let id = first.id;
                self.items.iter().position(|n| n.id == id).unwrap_or(0)
            }),
        };
        at.map(|at| self.items.remove(at)).is_some()
    }

    /// The messages in the order they are shown: the most serious first, then the oldest.
    pub(crate) fn ordered(&self) -> Vec<&Notice> {
        let mut all: Vec<&Notice> = self.items.iter().collect();
        // A stable sort keeps the arrival order within a level.
        all.sort_by_key(|n| std::cmp::Reverse(n.level));
        all
    }
}

/// Every kind of notice the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "NoticeKind")
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    /// A page's dialog, permission request or blocked pop-up (`UiState::prompt`).
    Prompt,
    /// A scam warning about the active tab's page (`UiState::warning`).
    Warning,
    /// A WebAuthn request of the active tab's page: a security key, passkey or phone
    /// (`UiState::webauthn`, ADR 0073).
    WebAuthn,
    /// One of the browser's own messages (`UiState::notices`, by id).
    Notice,
    /// The browser started in safe mode after failing to start.
    CrashLoop,
    /// The tabs earlier runs left.
    SessionOffer,
    /// The offer to install a copy started from an AppImage (ADR 0058).
    InstallOffer,
    /// The tabs a protected container had open, once it is unlocked.
    ContainerRestore,
    /// Installed plugins wait for the Passwords keyring to be unlocked, so that the
    /// plugin-set seal is checked before they start (`UiState::plugins_waiting`).
    PluginsWaiting,
    /// Logins saved while the saved passwords were locked were merged.
    LockedSaves,
    /// A newer release exists.
    Update,
    /// No current list of releases could be had for too long.
    UpdateStale,
    /// A newer version was installed under the running copy: restart to use it.
    RestartUpdate,
    /// A plugin's notice (`UiState::plugin_notices`, by id).
    PluginNotice,
    /// "Clear" closed the window's unpinned tabs a moment ago; its Undo reopens them.
    ClearNotice,
    /// Another program handed the browser a link: open it or not (`UiState::program_link`).
    ProgramLink,
}

/// Where in the window a notice is drawn (see the module's documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "NoticePlacement")
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Placement {
    Page,
    Tray,
    Toast,
}

/// One notice in its place; `id` names which browser message or plugin notice it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "NoticeSlot")
)]
pub(crate) struct Slot {
    pub(crate) kind: Kind,
    pub(crate) placement: Placement,
    pub(crate) id: Option<u32>,
}

/// What is waiting to be shown in a window.
#[derive(Debug, Default)]
pub(crate) struct Waiting<'a> {
    pub(crate) prompt: bool,
    pub(crate) webauthn: bool,
    pub(crate) warning: bool,
    /// The browser's messages, in the queue's order (`Queue::ordered`).
    pub(crate) notices: Vec<&'a Notice>,
    pub(crate) crash_loop: bool,
    pub(crate) session_offer: bool,
    pub(crate) install_offer: bool,
    pub(crate) container_restore: bool,
    pub(crate) plugins_waiting: bool,
    pub(crate) locked_saves: bool,
    /// A newer release; `Some(true)` when this copy is below its minimum (a security fix).
    pub(crate) update: Option<bool>,
    pub(crate) update_stale: bool,
    pub(crate) restart_update: bool,
    /// Plugins' notices, oldest first.
    pub(crate) plugin_notices: Vec<u32>,
    pub(crate) clear_notice: bool,
    /// A link from another program waits for an answer.
    pub(crate) program_link: bool,
}

/// The notices in the order each place shows them: the first slot of a placement is in
/// front, the others wait behind it in order.
///
/// - Page: a warning about the page before its questions (a lookalike site asking for the
///   camera is warned about first), its WebAuthn request before its other question (the
///   user usually just asked to sign in, and the request times out), then messages about
///   what the user just did there.
/// - Tray: a link another program handed over first, since the user just asked that
///   program to open it and is waiting to answer (a standing message about the
///   browser's protection would otherwise hide every question; the questions are few,
///   one at a time, and the message comes back as soon as they are answered), then
///   security (a message about the browser's protection), then a security update, then what the start offers (safe mode, tabs to restore, an unlock for plugins that wait for it), then failures,
///   then information, and plugins' notices last, after the browser's own.
/// - Toast: the notice that "Clear" closed tabs.
pub(crate) fn arrange(w: &Waiting) -> Vec<Slot> {
    let slot = |kind, placement, id| Slot {
        kind,
        placement,
        id,
    };
    let notices = |placement: Placement, level: Level| {
        w.notices
            .iter()
            .filter(move |n| n.topic.placement() == placement && n.level == level)
            .map(move |n| slot(Kind::Notice, placement, Some(n.id)))
    };
    let mut out = Vec::new();
    // Page.
    if w.warning {
        out.push(slot(Kind::Warning, Placement::Page, None));
    }
    if w.webauthn {
        out.push(slot(Kind::WebAuthn, Placement::Page, None));
    }
    if w.prompt {
        out.push(slot(Kind::Prompt, Placement::Page, None));
    }
    for level in [Level::Security, Level::Error, Level::Info] {
        out.extend(notices(Placement::Page, level));
    }
    // Tray.
    if w.program_link {
        out.push(slot(Kind::ProgramLink, Placement::Tray, None));
    }
    out.extend(notices(Placement::Tray, Level::Security));
    if w.update == Some(true) {
        out.push(slot(Kind::Update, Placement::Tray, None));
    }
    // A release is installed and waits for the restart, often a security fix.
    for (waiting, kind) in [
        (w.restart_update, Kind::RestartUpdate),
        (w.crash_loop, Kind::CrashLoop),
        (w.session_offer, Kind::SessionOffer),
        (w.install_offer, Kind::InstallOffer),
        (w.container_restore, Kind::ContainerRestore),
        (w.plugins_waiting, Kind::PluginsWaiting),
    ] {
        if waiting {
            out.push(slot(kind, Placement::Tray, None));
        }
    }
    out.extend(notices(Placement::Tray, Level::Error));
    if w.locked_saves {
        out.push(slot(Kind::LockedSaves, Placement::Tray, None));
    }
    if w.update == Some(false) {
        out.push(slot(Kind::Update, Placement::Tray, None));
    }
    if w.update_stale {
        out.push(slot(Kind::UpdateStale, Placement::Tray, None));
    }
    out.extend(notices(Placement::Tray, Level::Info));
    out.extend(
        w.plugin_notices
            .iter()
            .map(|id| slot(Kind::PluginNotice, Placement::Tray, Some(*id))),
    );
    // Toast.
    if w.clear_notice {
        out.push(slot(Kind::ClearNotice, Placement::Toast, None));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_TOPIC: [Topic; 12] = [
        Topic::Address,
        Topic::Files,
        Topic::Downloads,
        Topic::Containers,
        Topic::Passwords,
        Topic::DevTools,
        Topic::Backups,
        Topic::Session,
        Topic::Protection,
        Topic::Installation,
        Topic::Extensions,
        Topic::OtherPrograms,
    ];

    fn kinds(slots: &[Slot], placement: Placement) -> Vec<(Kind, Option<u32>)> {
        slots
            .iter()
            .filter(|s| s.placement == placement)
            .map(|s| (s.kind, s.id))
            .collect()
    }

    #[test]
    fn only_messages_about_what_happened_in_the_page_are_shown_next_to_it() {
        for topic in EVERY_TOPIC {
            let expected = if matches!(topic, Topic::Address | Topic::Files | Topic::Extensions) {
                Placement::Page
            } else {
                Placement::Tray
            };
            assert_eq!(topic.placement(), expected, "{topic:?}");
        }
    }

    #[test]
    fn a_new_message_does_not_replace_one_not_yet_read() {
        let mut q = Queue::default();
        let a = q.push(Level::Error, Topic::Files, "the file chooser failed");
        let b = q.push(Level::Error, Topic::Containers, "cookies not saved");
        assert_ne!(a, b);
        let texts: Vec<&str> = q.ordered().iter().map(|n| n.text.as_str()).collect();
        assert_eq!(texts, ["the file chooser failed", "cookies not saved"]);
    }

    #[test]
    fn the_same_message_twice_is_shown_once_and_keeps_its_id() {
        let mut q = Queue::default();
        let a = q.push(Level::Info, Topic::Passwords, "keyrings locked");
        let b = q.push(Level::Info, Topic::Passwords, "keyrings locked");
        assert_eq!(a, b);
        assert_eq!(q.ordered().len(), 1);
        // The same words about another topic are another message.
        q.push(Level::Info, Topic::Containers, "keyrings locked");
        assert_eq!(q.ordered().len(), 2);
    }

    #[test]
    fn a_repeated_message_takes_the_more_serious_level() {
        let mut q = Queue::default();
        q.push(
            Level::Info,
            Topic::Passwords,
            "the copied password could not be cleared",
        );
        q.push(
            Level::Security,
            Topic::Passwords,
            "the copied password could not be cleared",
        );
        assert_eq!(q.ordered()[0].level, Level::Security);
    }

    #[test]
    fn the_most_serious_message_is_shown_first_then_the_oldest() {
        let mut q = Queue::default();
        q.push(Level::Info, Topic::Passwords, "info 1");
        q.push(Level::Error, Topic::Containers, "error 1");
        q.push(Level::Security, Topic::Passwords, "security");
        q.push(Level::Error, Topic::Backups, "error 2");
        q.push(Level::Info, Topic::Session, "info 2");
        let texts: Vec<&str> = q.ordered().iter().map(|n| n.text.as_str()).collect();
        assert_eq!(
            texts,
            ["security", "error 1", "error 2", "info 1", "info 2"]
        );
    }

    #[test]
    fn dismissing_without_an_id_removes_the_one_shown_first() {
        let mut q = Queue::default();
        q.push(Level::Info, Topic::Passwords, "info");
        q.push(Level::Error, Topic::Containers, "error");
        assert!(q.dismiss(None));
        let texts: Vec<&str> = q.ordered().iter().map(|n| n.text.as_str()).collect();
        assert_eq!(texts, ["info"]);
        assert!(q.dismiss(None));
        assert!(!q.dismiss(None), "nothing left to dismiss");
    }

    #[test]
    fn dismissing_by_id_removes_that_message_only() {
        let mut q = Queue::default();
        let a = q.push(Level::Error, Topic::Files, "a");
        let b = q.push(Level::Error, Topic::Files, "b");
        assert!(q.dismiss(Some(b)));
        assert!(!q.dismiss(Some(b)), "already gone");
        assert_eq!(q.ordered().iter().map(|n| n.id).collect::<Vec<_>>(), [a]);
    }

    #[test]
    fn past_the_limit_the_oldest_message_not_about_security_goes() {
        let mut q = Queue::default();
        q.push(Level::Security, Topic::Passwords, "clipboard not cleared");
        for i in 0..MAX_QUEUED {
            q.push(Level::Error, Topic::Containers, format!("error {i}"));
        }
        let texts: Vec<String> = q.ordered().iter().map(|n| n.text.clone()).collect();
        assert_eq!(texts.len(), MAX_QUEUED);
        assert_eq!(
            texts[0], "clipboard not cleared",
            "the security message stays"
        );
        assert!(
            !texts.contains(&"error 0".to_string()),
            "the oldest error went: {texts:?}"
        );
        assert!(texts.contains(&format!("error {}", MAX_QUEUED - 1)));
    }

    #[test]
    fn a_warning_about_the_page_comes_before_its_question() {
        let w = Waiting {
            prompt: true,
            warning: true,
            ..Waiting::default()
        };
        assert_eq!(
            kinds(&arrange(&w), Placement::Page),
            [(Kind::Warning, None), (Kind::Prompt, None)]
        );
    }

    #[test]
    fn a_webauthn_request_comes_after_the_warning_and_before_other_questions() {
        let w = Waiting {
            prompt: true,
            warning: true,
            webauthn: true,
            ..Waiting::default()
        };
        assert_eq!(
            kinds(&arrange(&w), Placement::Page),
            [
                (Kind::Warning, None),
                (Kind::WebAuthn, None),
                (Kind::Prompt, None)
            ]
        );
    }

    #[test]
    fn a_refused_address_waits_behind_the_pages_own_question() {
        let mut q = Queue::default();
        let id = q.push(
            Level::Error,
            Topic::Address,
            "addresses with a user name are not opened",
        );
        let w = Waiting {
            prompt: true,
            notices: q.ordered(),
            ..Waiting::default()
        };
        let slots = arrange(&w);
        assert_eq!(
            kinds(&slots, Placement::Page),
            [(Kind::Prompt, None), (Kind::Notice, Some(id))]
        );
        assert!(kinds(&slots, Placement::Tray).is_empty());
    }

    #[test]
    fn the_tray_orders_a_program_link_security_offers_failures_information_then_plugins() {
        let mut q = Queue::default();
        let info = q.push(
            Level::Info,
            Topic::Passwords,
            "keyrings locked after a while",
        );
        let error = q.push(Level::Error, Topic::Containers, "site data not saved");
        let security = q.push(
            Level::Security,
            Topic::Passwords,
            "the copied password could not be cleared",
        );
        let w = Waiting {
            notices: q.ordered(),
            crash_loop: true,
            session_offer: true,
            install_offer: true,
            container_restore: true,
            plugins_waiting: true,
            locked_saves: true,
            update: Some(true),
            update_stale: true,
            restart_update: true,
            plugin_notices: vec![7, 9],
            program_link: true,
            ..Waiting::default()
        };
        assert_eq!(
            kinds(&arrange(&w), Placement::Tray),
            [
                (Kind::ProgramLink, None),
                (Kind::Notice, Some(security)),
                (Kind::Update, None),
                (Kind::RestartUpdate, None),
                (Kind::CrashLoop, None),
                (Kind::SessionOffer, None),
                (Kind::InstallOffer, None),
                (Kind::ContainerRestore, None),
                (Kind::PluginsWaiting, None),
                (Kind::Notice, Some(error)),
                (Kind::LockedSaves, None),
                (Kind::UpdateStale, None),
                (Kind::Notice, Some(info)),
                (Kind::PluginNotice, Some(7)),
                (Kind::PluginNotice, Some(9)),
            ]
        );
    }

    #[test]
    fn an_ordinary_update_waits_behind_failures_and_a_security_update_does_not() {
        let mut q = Queue::default();
        let error = q.push(
            Level::Error,
            Topic::Backups,
            "settings restored from a snapshot",
        );
        let quiet = Waiting {
            notices: q.ordered(),
            update: Some(false),
            ..Waiting::default()
        };
        assert_eq!(
            kinds(&arrange(&quiet), Placement::Tray),
            [(Kind::Notice, Some(error)), (Kind::Update, None)]
        );
        let required = Waiting {
            notices: q.ordered(),
            update: Some(true),
            ..Waiting::default()
        };
        assert_eq!(
            kinds(&arrange(&required), Placement::Tray),
            [(Kind::Update, None), (Kind::Notice, Some(error))]
        );
    }

    #[test]
    fn only_the_clear_notice_is_a_toast() {
        let mut q = Queue::default();
        for topic in EVERY_TOPIC {
            q.push(Level::Info, topic, format!("{topic:?}"));
        }
        let w = Waiting {
            prompt: true,
            warning: true,
            webauthn: true,
            notices: q.ordered(),
            crash_loop: true,
            session_offer: true,
            install_offer: true,
            container_restore: true,
            plugins_waiting: true,
            locked_saves: true,
            update: Some(false),
            update_stale: true,
            restart_update: true,
            plugin_notices: vec![1],
            clear_notice: true,
            program_link: true,
        };
        let queued = w.notices.len();
        let slots = arrange(&w);
        assert_eq!(kinds(&slots, Placement::Toast), [(Kind::ClearNotice, None)]);
        // Every waiting notice has exactly one slot.
        assert_eq!(slots.len(), 3 + queued + 10 + 1 + 1);
    }

    #[test]
    fn a_message_whose_count_grew_keeps_its_place_and_id() {
        let mut q = Queue::default();
        let first = q.push(Level::Info, Topic::OtherPrograms, "A link was refused.");
        let later = q.push(Level::Info, Topic::Passwords, "keyrings locked");
        assert!(q.update(first, "2 links were refused."));
        let shown: Vec<(u32, &str)> = q
            .ordered()
            .iter()
            .map(|n| (n.id, n.text.as_str()))
            .collect();
        assert_eq!(
            shown,
            [(first, "2 links were refused."), (later, "keyrings locked")]
        );
        // Once dismissed there is nothing to update: the caller pushes a new one.
        assert!(q.dismiss(Some(first)));
        assert!(!q.update(first, "3 links were refused."));
    }

    #[test]
    fn nothing_waiting_shows_nothing() {
        assert!(arrange(&Waiting::default()).is_empty());
    }
}
