//! Capabilities: the named rights a plugin (or one of the browser's own receivers and
//! sections) is granted, in one catalog for events and contributions alike.
//!
//! One catalog means one name, one grade and one grant per right, whichever part of the
//! plugin API asks for it: the `tabs.origins` an event receiver holds is the
//! `tabs.origins` a shield card section needs. A capability's grade decides how consent
//! is asked and whether events that need it are on by default.

use serde::{Deserialize, Serialize};

/// A named right a plugin holds. Only the capabilities events and shield card sections
/// use; the request capabilities of the plugin API come with plugin hosts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
pub enum Capability {
    /// Window focus, theme, compact mode, settings opened, closed and changed, startup,
    /// sidebar gestures.
    #[serde(rename = "browser.events")]
    BrowserEvents,
    /// Tab identifiers and state, without addresses or titles.
    #[serde(rename = "tabs.read")]
    TabsRead,
    /// Workspace and group names, icons and colours.
    #[serde(rename = "workspaces.read")]
    WorkspacesRead,
    /// The origin (scheme, host, port) of tabs and navigations.
    #[serde(rename = "tabs.origins")]
    TabsOrigins,
    /// Full addresses of tabs and navigations, which can carry session tokens.
    #[serde(rename = "tabs.urls")]
    TabsUrls,
    /// Download file names, sizes and states.
    #[serde(rename = "downloads.read")]
    DownloadsRead,
    /// What blocking did on the active page: counts per request type and the blocked
    /// hosts, which are browsing data.
    #[serde(rename = "shield.read")]
    ShieldRead,
}

/// How much a capability reveals; it decides how consent is asked and whether events
/// that need it are on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Grade {
    Low,
    Medium,
    High,
}

impl Capability {
    #[cfg(test)]
    pub const ALL: [Capability; 7] = [
        Capability::BrowserEvents,
        Capability::TabsRead,
        Capability::WorkspacesRead,
        Capability::TabsOrigins,
        Capability::TabsUrls,
        Capability::DownloadsRead,
        Capability::ShieldRead,
    ];

    pub fn grade(self) -> Grade {
        match self {
            Capability::BrowserEvents => Grade::Low,
            Capability::TabsRead | Capability::WorkspacesRead => Grade::Medium,
            Capability::TabsOrigins
            | Capability::TabsUrls
            | Capability::DownloadsRead
            | Capability::ShieldRead => Grade::High,
        }
    }

    /// The name users and plugin manifests know it by, as it is serialized.
    pub fn name(self) -> &'static str {
        match self {
            Capability::BrowserEvents => "browser.events",
            Capability::TabsRead => "tabs.read",
            Capability::WorkspacesRead => "workspaces.read",
            Capability::TabsOrigins => "tabs.origins",
            Capability::TabsUrls => "tabs.urls",
            Capability::DownloadsRead => "downloads.read",
            Capability::ShieldRead => "shield.read",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_capability_is_named_as_it_is_serialized() {
        for capability in Capability::ALL {
            let json = serde_json::to_value(capability).unwrap();
            assert_eq!(json, capability.name(), "{capability:?}");
            let back: Capability = serde_json::from_value(json).unwrap();
            assert_eq!(back, capability);
        }
    }
}
