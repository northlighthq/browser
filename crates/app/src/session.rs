//! Sessions: which cookie jar, storage and cache a tab uses.
//!
//! Every tab belongs to one session for its whole life; a session never changes under a
//! loaded page, because cookies and storage cannot be moved between CEF request contexts
//! and a silent move would mix what the user meant to keep apart. Each session other than
//! the default one is a CEF request context of its own (created in `shell.rs`); this
//! module holds the rules, free of CEF so they can be tested: which session a new tab
//! gets, which groups a tab may join, and when a session ends. See
//! `docs/adr/0007-session-isolation.md`.

use serde::Serialize;

/// Identifies a private session for the life of the browser process; never reused.
pub type PrivateId = u32;

/// The storage partition of a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Session {
    /// The profile's own session (CEF's global request context).
    Default,
    /// A temporary session kept in memory only. It ends, with its cookies, storage,
    /// cache and permissions, when its last tab closes.
    Private { id: PrivateId },
}

impl Session {
    /// Whether the session's pages may appear in the address bar's suggestions and the
    /// reopen-closed-tab list. Private pages leave no trace in either.
    pub fn records_history(self) -> bool {
        !matches!(self, Session::Private { .. })
    }

    /// The private session a group created from a tab of this session shares, if any.
    pub fn private_id(self) -> Option<PrivateId> {
        match self {
            Session::Private { id } => Some(id),
            Session::Default => None,
        }
    }
}

/// How a new tab comes to be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Open {
    /// A new tab from the user: Ctrl+T, the new-tab row, the first tab of a workspace.
    Normal,
    /// A link or popup opened from a page: it keeps that page's session, or a page could
    /// carry its cookies out of a private tab just by opening a window.
    FromOpener(Session),
    /// A new private tab: a private session of its own.
    Private,
    /// A new tab in a group whose tabs share the private session `id`.
    InPrivateGroup(PrivateId),
}

/// The session of a new tab. `new_private` hands out a fresh private session id; it is
/// called only when the tab needs one.
pub fn session_for(open: Open, new_private: impl FnOnce() -> PrivateId) -> Session {
    match open {
        Open::Normal => Session::Default,
        Open::FromOpener(session) => session,
        Open::Private => Session::Private { id: new_private() },
        Open::InPrivateGroup(id) => Session::Private { id },
    }
}

/// Whether a tab of `session` may join a group whose tabs share the private session
/// `group_private` (`None`: an ordinary group). A private group holds only tabs of its
/// own session, and private tabs join no ordinary group, so a group header never hides
/// which session its tabs are in. Every tab may stand outside any group.
pub fn may_join(session: Session, group_private: Option<PrivateId>) -> Result<(), String> {
    match (session, group_private) {
        (Session::Private { id }, Some(group)) if id == group => Ok(()),
        (_, Some(_)) => Err("only tabs of its private session can join a private group".into()),
        (Session::Private { .. }, None) => {
            Err("a private tab can only join a group of its own private session".into())
        }
        (Session::Default, None) => Ok(()),
    }
}

/// Whether closing a tab of `closed` ends that session, given the sessions of the tabs
/// left (discarded tabs included: their session must survive until they are reloaded).
/// Only private sessions end; the default one lasts as long as the browser.
pub fn ends_with(closed: Session, remaining: impl IntoIterator<Item = Session>) -> bool {
    matches!(closed, Session::Private { .. }) && !remaining.into_iter().any(|s| s == closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn private(id: PrivateId) -> Session {
        Session::Private { id }
    }

    #[test]
    fn new_tabs_from_the_user_use_the_default_session() {
        let session = session_for(Open::Normal, || panic!("no private session needed"));
        assert_eq!(session, Session::Default);
    }

    #[test]
    fn opened_pages_keep_their_openers_session() {
        for opener in [Session::Default, private(3)] {
            let session = session_for(Open::FromOpener(opener), || panic!("not needed"));
            assert_eq!(session, opener);
        }
    }

    #[test]
    fn each_private_tab_gets_a_new_session_and_group_tabs_share_theirs() {
        let mut next = 0;
        let mut fresh = || {
            next += 1;
            next
        };
        let a = session_for(Open::Private, &mut fresh);
        let b = session_for(Open::Private, &mut fresh);
        assert_ne!(a, b);
        assert_eq!(a, private(1));
        let grouped = session_for(Open::InPrivateGroup(1), || panic!("shares the group's"));
        assert_eq!(grouped, a);
    }

    #[test]
    fn private_groups_hold_only_their_own_session() {
        assert!(may_join(private(1), Some(1)).is_ok());
        assert!(may_join(private(2), Some(1)).is_err());
        assert!(may_join(Session::Default, Some(1)).is_err());
        assert!(may_join(private(1), None).is_err(), "ordinary group");
        assert!(may_join(Session::Default, None).is_ok());
    }

    #[test]
    fn a_private_session_ends_with_its_last_tab_only() {
        assert!(ends_with(private(1), []));
        assert!(ends_with(private(1), [Session::Default, private(2)]));
        assert!(!ends_with(private(1), [private(2), private(1)]));
        assert!(!ends_with(Session::Default, []));
    }

    #[test]
    fn private_pages_leave_no_history() {
        assert!(Session::Default.records_history());
        assert!(!private(1).records_history());
        assert_eq!(private(4).private_id(), Some(4));
        assert_eq!(Session::Default.private_id(), None);
    }
}
