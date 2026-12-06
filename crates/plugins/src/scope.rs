//! Which tabs, groups and downloads a plugin may know of at all, before its other grants
//! are looked at.
//!
//! Every tab lives in a session, and the session decides who may know of it: the
//! profile's own session and plain containers are open to every plugin (within its
//! grants), private tabs and groups exist only for plugins holding `tabs.private` (ADR
//! 0062), and protected containers' tabs exist for no plugin (ADR 0065), whatever it
//! holds: a protected container is where the user keeps what must not leak, and
//! `tabs.private` is a grant about private tabs, not about them.
//!
//! Files (downloads, saved pages, prints) follow the tab they came from, except that a
//! private tab's files reach no plugin even with `tabs.private` (ADR 0062). The browser
//! records each item's [`Scope`] when it first sees it; an item it did not record
//! counts as hidden, so a path that forgets to record one leaks nothing.

use crate::capabilities::Capability;
use std::collections::BTreeSet;

/// A container's id, as the browser numbers them.
pub type ContainerId = u32;

/// Where a tab, group or file lives, as far as plugins are concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// The profile's own session or a container without protection.
    Open,
    /// A private tab or group.
    Private,
    /// A tab of protected container `id`, or a file from one.
    Protected(ContainerId),
}

/// What one plugin may know of, from its grants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// It holds `tabs.private`: private tabs and groups exist for it.
    pub private: bool,
}

impl Reach {
    /// The reach of a plugin holding `grants`.
    pub fn of(grants: &BTreeSet<Capability>) -> Reach {
        Reach {
            private: grants.contains(&Capability::TabsPrivate),
        }
    }

    /// Whether a tab or group of `scope` exists for the plugin.
    pub fn sees(&self, scope: Scope) -> bool {
        match scope {
            Scope::Open => true,
            Scope::Private => self.private,
            Scope::Protected(_) => false,
        }
    }

    /// Whether the plugin may learn of a file (a download, a saved page, a print) from
    /// a page of `scope`: never from a private one, even with `tabs.private`.
    pub fn sees_files_of(&self, scope: Scope) -> bool {
        match scope {
            Scope::Private => false,
            Scope::Open | Scope::Protected(_) => self.sees(scope),
        }
    }

    /// Whether every one of `scopes` exists for the plugin (a menu about several tabs
    /// is offered only when all of them do).
    pub fn sees_all(&self, scopes: impl IntoIterator<Item = Scope>) -> bool {
        scopes.into_iter().all(|scope| self.sees(scope))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One scope of every kind.
    const SCOPES: [Scope; 3] = [Scope::Open, Scope::Private, Scope::Protected(4)];

    /// The reach of every set of grants that can matter: with and without
    /// `tabs.private`, and with every other capability of the catalog.
    fn every_reach() -> Vec<(BTreeSet<Capability>, Reach)> {
        let all: BTreeSet<Capability> = Capability::ALL.into_iter().collect();
        let without: BTreeSet<Capability> = all
            .iter()
            .copied()
            .filter(|c| *c != Capability::TabsPrivate)
            .collect();
        [
            BTreeSet::new(),
            [Capability::TabsPrivate].into(),
            without,
            all,
        ]
        .into_iter()
        .map(|grants| {
            let reach = Reach::of(&grants);
            (grants, reach)
        })
        .collect()
    }

    #[test]
    fn protected_containers_exist_for_no_plugin_whatever_it_holds() {
        for (grants, reach) in every_reach() {
            assert!(!reach.sees(Scope::Protected(4)), "{grants:?}");
            assert!(!reach.sees_files_of(Scope::Protected(4)), "{grants:?}");
        }
    }

    #[test]
    fn private_tabs_exist_only_with_tabs_private_and_their_files_never() {
        for (grants, reach) in every_reach() {
            let holds = grants.contains(&Capability::TabsPrivate);
            assert_eq!(reach.sees(Scope::Private), holds, "{grants:?}");
            assert!(!reach.sees_files_of(Scope::Private), "{grants:?}");
        }
    }

    #[test]
    fn open_tabs_and_their_files_exist_for_every_plugin() {
        for (grants, reach) in every_reach() {
            assert!(reach.sees(Scope::Open), "{grants:?}");
            assert!(reach.sees_files_of(Scope::Open), "{grants:?}");
        }
    }

    #[test]
    fn a_plugin_sees_several_tabs_only_when_it_sees_each() {
        for (_, reach) in every_reach() {
            assert!(reach.sees_all([]));
            for scope in SCOPES {
                assert_eq!(reach.sees_all([Scope::Open, scope]), reach.sees(scope));
            }
        }
    }
}
