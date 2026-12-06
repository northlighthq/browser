//! Which tabs, groups and downloads a plugin may know of at all, before its other grants
//! are looked at.
//!
//! Every tab lives in a session, and the session decides who may know of it: the
//! profile's own session and plain containers are open to every plugin (within its
//! grants), private tabs and groups exist only for plugins holding `tabs.private` (ADR
//! 0062), and a protected container's tabs exist only for plugins holding
//! `containers.protected` that the user allowed that container (ADR 0065): a protected
//! container is where the user keeps what must not leak, so the grant opens nothing by
//! itself and the user chooses container by container. `tabs.private` is a grant about
//! private tabs, not about protected containers.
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

/// What one plugin may know of, from its grants and the protected containers the user
/// allowed for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// It holds `tabs.private`: private tabs and groups exist for it.
    pub private: bool,
    /// The protected containers that exist for it: those the user allowed, while it
    /// holds `containers.protected`; empty without the grant.
    pub containers: BTreeSet<ContainerId>,
}

impl Reach {
    /// The reach of a plugin holding `grants`, for which the user allowed the protected
    /// containers `allowed`. Without `containers.protected` no container is allowed,
    /// whatever `allowed` says, so a list left behind by a revoked grant opens nothing.
    pub fn of(grants: &BTreeSet<Capability>, allowed: &BTreeSet<ContainerId>) -> Reach {
        let containers = if grants.contains(&Capability::ContainersProtected) {
            allowed.clone()
        } else {
            BTreeSet::new()
        };
        Reach {
            private: grants.contains(&Capability::TabsPrivate),
            containers,
        }
    }

    /// Whether a tab or group of `scope` exists for the plugin.
    pub fn sees(&self, scope: Scope) -> bool {
        match scope {
            Scope::Open => true,
            Scope::Private => self.private,
            Scope::Protected(id) => self.containers.contains(&id),
        }
    }

    /// Whether everything that exists for `self` exists for `wider` too; when it does
    /// not, the plugin lost sight of something and what it had queued must go.
    pub fn is_within(&self, wider: &Reach) -> bool {
        (!self.private || wider.private) && self.containers.is_subset(&wider.containers)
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

    /// One scope of every kind: open, private, the allowed container 4, the container
    /// 5 that is never allowed, and 99, an id no container has.
    const SCOPES: [Scope; 5] = [
        Scope::Open,
        Scope::Private,
        Scope::Protected(4),
        Scope::Protected(5),
        Scope::Protected(99),
    ];

    /// Every set of grants that can matter: none, each of the two grants about scopes
    /// alone and together, every capability of the catalog but those two, and all.
    fn every_grant_set() -> Vec<BTreeSet<Capability>> {
        let scoped = [Capability::TabsPrivate, Capability::ContainersProtected];
        let all: BTreeSet<Capability> = Capability::ALL.into_iter().collect();
        let others: BTreeSet<Capability> = all
            .iter()
            .copied()
            .filter(|c| !scoped.contains(c))
            .collect();
        let mut sets = vec![BTreeSet::new(), others.clone(), all];
        for held in [&scoped[..1], &scoped[1..], &scoped[..]] {
            sets.push(held.iter().copied().collect());
            sets.push(others.iter().chain(held).copied().collect());
        }
        sets
    }

    /// The containers the user may have allowed: none, container 4, and 4 with an id
    /// that no container has.
    fn every_allowed() -> [BTreeSet<ContainerId>; 3] {
        [BTreeSet::new(), [4].into(), [4, 99].into()]
    }

    /// The reach of every set of grants with every allowed list.
    fn every_reach() -> Vec<(BTreeSet<Capability>, BTreeSet<ContainerId>, Reach)> {
        let mut out = Vec::new();
        for grants in every_grant_set() {
            for allowed in every_allowed() {
                let reach = Reach::of(&grants, &allowed);
                out.push((grants.clone(), allowed, reach));
            }
        }
        out
    }

    #[test]
    fn a_protected_container_exists_only_with_the_grant_and_the_container_allowed() {
        for (grants, allowed, reach) in every_reach() {
            let holds = grants.contains(&Capability::ContainersProtected);
            for id in [4, 5, 99] {
                let expected = holds && allowed.contains(&id);
                assert_eq!(
                    reach.sees(Scope::Protected(id)),
                    expected,
                    "{grants:?} {allowed:?} {id}"
                );
                assert_eq!(
                    reach.sees_files_of(Scope::Protected(id)),
                    expected,
                    "{grants:?} {allowed:?} {id}"
                );
            }
        }
    }

    #[test]
    fn a_container_still_allowed_opens_nothing_once_the_grant_is_revoked() {
        let allowed: BTreeSet<ContainerId> = [4].into();
        let mut grants: BTreeSet<Capability> = Capability::ALL.into_iter().collect();
        assert!(Reach::of(&grants, &allowed).sees(Scope::Protected(4)));
        grants.remove(&Capability::ContainersProtected);
        let reach = Reach::of(&grants, &allowed);
        assert!(reach.containers.is_empty());
        assert!(!reach.sees(Scope::Protected(4)));
        assert!(!reach.sees_files_of(Scope::Protected(4)));
    }

    #[test]
    fn the_grant_with_no_container_allowed_opens_none() {
        let grants: BTreeSet<Capability> = [Capability::ContainersProtected].into();
        let reach = Reach::of(&grants, &BTreeSet::new());
        for scope in SCOPES {
            assert_eq!(reach.sees(scope), scope == Scope::Open, "{scope:?}");
        }
    }

    #[test]
    fn tabs_private_opens_no_protected_container() {
        for (grants, allowed, reach) in every_reach() {
            if grants.contains(&Capability::ContainersProtected) {
                continue;
            }
            for id in [4, 5, 99] {
                assert!(!reach.sees(Scope::Protected(id)), "{grants:?} {allowed:?}");
            }
        }
    }

    #[test]
    fn private_tabs_exist_only_with_tabs_private_and_their_files_never() {
        for (grants, allowed, reach) in every_reach() {
            let holds = grants.contains(&Capability::TabsPrivate);
            assert_eq!(reach.sees(Scope::Private), holds, "{grants:?} {allowed:?}");
            assert!(!reach.sees_files_of(Scope::Private), "{grants:?}");
        }
    }

    #[test]
    fn open_tabs_and_their_files_exist_for_every_plugin() {
        for (grants, allowed, reach) in every_reach() {
            assert!(reach.sees(Scope::Open), "{grants:?} {allowed:?}");
            assert!(reach.sees_files_of(Scope::Open), "{grants:?} {allowed:?}");
        }
    }

    #[test]
    fn a_plugin_sees_several_tabs_only_when_it_sees_each() {
        for (_, _, reach) in every_reach() {
            assert!(reach.sees_all([]));
            for scope in SCOPES {
                assert_eq!(reach.sees_all([Scope::Open, scope]), reach.sees(scope));
                assert!(!reach.sees_all([scope, Scope::Protected(5)]));
            }
        }
    }

    #[test]
    fn a_reach_is_within_another_only_when_the_other_sees_all_it_sees() {
        let reaches = every_reach();
        for (_, _, narrow) in &reaches {
            for (_, _, wide) in &reaches {
                let sees_all = SCOPES
                    .into_iter()
                    .all(|scope| !narrow.sees(scope) || wide.sees(scope));
                assert_eq!(narrow.is_within(wide), sees_all, "{narrow:?} {wide:?}");
            }
        }
    }
}
