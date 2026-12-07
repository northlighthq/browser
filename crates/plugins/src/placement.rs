//! Which plugin host runs a plugin's logic (`docs/plugins/process-model.md`, section
//! 1.1).
//!
//! Isolation between the instances of the shared host rests on the WebAssembly runtime;
//! an escape from one instance gives the union of the co-resident plugins' grants. A
//! plugin whose manifest lists a sensitive capability, `page.scripts` or
//! `omnibox.suggest`, required or optional, therefore runs in a dedicated host, alone (`Capability::runs_alone`). The decision follows the manifest, not the grants
//! held at the moment, so a grant given while the plugin runs never moves an instance
//! between processes. It asks the catalog instead of naming capabilities, so a
//! capability graded sensitive later is covered unchanged.

use crate::capabilities::Capability;
use package::manifest::{Capability as Listed, Manifest};

/// Where a plugin's instance runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HostKind {
    /// The one shared host, with every other ordinary plugin.
    Shared,
    /// A host of its own, never shared and never reused for another plugin.
    Dedicated,
}

/// The host kind for a plugin with this manifest.
pub fn host_for(manifest: &Manifest) -> HostKind {
    host_for_capabilities(manifest.required.iter().chain(&manifest.optional))
}

/// The host kind for a plugin listing these capabilities (required and optional
/// together). A name the catalog does not know is treated as one that runs alone: a manifest
/// checked against another catalog must not land in the shared host by mistake.
pub fn host_for_capabilities<'a>(listed: impl IntoIterator<Item = &'a Listed>) -> HostKind {
    let sensitive = listed.into_iter().any(|capability| match capability {
        Listed::Net(_) => false,
        Listed::Named(name) => Capability::from_name(name).is_none_or(Capability::runs_alone),
    });
    if sensitive {
        HostKind::Dedicated
    } else {
        HostKind::Shared
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(capability: Capability) -> Listed {
        Listed::Named(capability.name().to_string())
    }

    #[test]
    fn capabilities_that_run_alone_get_a_dedicated_host_and_every_other_the_shared_one() {
        for capability in Capability::ALL {
            let expected = if capability.runs_alone() {
                HostKind::Dedicated
            } else {
                HostKind::Shared
            };
            assert_eq!(
                host_for_capabilities([&named(capability)]),
                expected,
                "{capability:?}"
            );
            // Together with every ordinary capability and a host, in either order.
            let mut listed: Vec<Listed> = Capability::ALL
                .into_iter()
                .filter(|c| !c.runs_alone())
                .map(named)
                .collect();
            listed.push(Listed::Net("api.example.org".into()));
            let mut first = vec![named(capability)];
            first.extend(listed.iter().cloned());
            listed.push(named(capability));
            assert_eq!(
                host_for_capabilities(&listed),
                expected,
                "{capability:?} last"
            );
            assert_eq!(
                host_for_capabilities(&first),
                expected,
                "{capability:?} first"
            );
        }
    }

    #[test]
    fn no_capability_and_hosts_only_share() {
        assert_eq!(host_for_capabilities([]), HostKind::Shared);
        assert_eq!(
            host_for_capabilities([&Listed::Net("api.example.org".into())]),
            HostKind::Shared
        );
    }

    /// `page.scripts` runs alone although it is graded critical, not sensitive
    /// (ADR 0035), by the catalog's rule rather than the unknown-name one.
    #[test]
    fn page_scripts_get_a_dedicated_host() {
        assert_eq!(
            Capability::from_name("page.scripts").map(Capability::grade),
            Some(crate::capabilities::Grade::Critical)
        );
        let listed = Listed::Named("page.scripts".into());
        assert_eq!(host_for_capabilities([&listed]), HostKind::Dedicated);
    }

    /// `omnibox.suggest` runs alone although it is graded critical (ADR 0075).
    #[test]
    fn live_address_bar_input_gets_a_dedicated_host() {
        assert_eq!(
            Capability::from_name("omnibox.suggest").map(Capability::grade),
            Some(crate::capabilities::Grade::Critical)
        );
        let listed = Listed::Named("omnibox.suggest".into());
        assert_eq!(host_for_capabilities([&listed]), HostKind::Dedicated);
        let keyword = Listed::Named("omnibox.keyword".into());
        assert_eq!(host_for_capabilities([&keyword]), HostKind::Shared);
    }

    #[test]
    fn an_unknown_name_is_treated_as_sensitive() {
        for name in ["Automation", "agent", "credentials", ""] {
            assert_eq!(
                host_for_capabilities([&Listed::Named(name.into())]),
                HostKind::Dedicated,
                "{name:?}"
            );
        }
    }
}
