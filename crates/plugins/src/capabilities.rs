//! Capabilities: the named rights a plugin (or one of the browser's own receivers and
//! sections) is granted, in one catalog for events, contributions and requests alike.
//!
//! One catalog means one name, one grade and one grant per right, whichever part of the
//! plugin API asks for it: the `tabs.origins` an event receiver holds is the
//! `tabs.origins` a shield card section needs. A capability's grade decides how consent
//! is asked, whether events that need it are on by default and, for the sensitive grade,
//! that the plugin runs in a plugin host of its own (`placement`, `runs_alone`). The catalog is the
//! table of `docs/plugins/permissions.md`, section 2, except `net:<host>`, which names a
//! host and is not a value of this enum (`broker::Need::Net`).

use serde::{Deserialize, Serialize};

/// A named right a plugin holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
pub enum Capability {
    /// Window focus, theme, compact mode, settings opened, closed and changed, startup,
    /// sidebar gestures.
    #[serde(rename = "browser.events")]
    BrowserEvents,
    /// Status-area notices, attributed to the plugin.
    #[serde(rename = "notify")]
    Notify,
    /// Writing text to the clipboard during a gesture on the plugin's own control.
    #[serde(rename = "clipboard.write")]
    ClipboardWrite,
    /// Applying the plugin's own themes or token overrides at run time.
    #[serde(rename = "theme.apply")]
    ThemeApply,
    /// Tab identifiers and state, without addresses or titles.
    #[serde(rename = "tabs.read")]
    TabsRead,
    /// Opening, closing, moving, pinning, muting and activating tabs; never private ones.
    #[serde(rename = "tabs.write")]
    TabsWrite,
    /// Workspace and group names, icons and colours.
    #[serde(rename = "workspaces.read")]
    WorkspacesRead,
    /// Creating, renaming and restyling workspaces and groups.
    #[serde(rename = "workspaces.write")]
    WorkspacesWrite,
    /// HTTPS to hosts the user enters in the plugin's settings, each confirmed.
    #[serde(rename = "net:user")]
    NetUser,
    /// What the user types in the address bar after the plugin's keyword.
    #[serde(rename = "omnibox.keyword")]
    OmniboxKeyword,
    /// Everything the user types in the address bar, as it is typed (ADR 0075). Listed,
    /// graded and granted; this version delivers no input for it yet.
    #[serde(rename = "omnibox.suggest")]
    OmniboxSuggest,
    /// Filter lists from its package, each off until the user turns it on, that block
    /// requests and hide page elements on every site; it reads nothing.
    #[serde(rename = "shield.lists")]
    ShieldLists,
    /// Declarative request rules from its package on the sites its scope lists:
    /// block, upgrade, a redirect within the request's site, limited request header
    /// changes; it never sees the traffic (ADR 0035).
    #[serde(rename = "page.rules")]
    PageRules,
    /// Style sheets from its package added to the pages its content scripts' match
    /// patterns name: colours, fonts, sizes, hiding; it reads nothing and runs no code
    /// (ADR 0035, tier 1).
    #[serde(rename = "page.styles")]
    PageStyles,
    /// Scripts from its package run in an isolated world of their own on the pages its
    /// content scripts' match patterns name; they read and change those pages and talk
    /// to its logic only through the browser (ADR 0035, tier 3).
    #[serde(rename = "page.scripts")]
    PageScripts,
    /// Its content scripts marked `world: "MAIN"` run in the pages' own world, where
    /// the pages see them and can change what they do; asked on a sheet of its own
    /// whatever sites they reach, beside `page.scripts` (ADR 0035, "Main-world scripts").
    #[serde(rename = "page.scripts.main")]
    PageScriptsMain,
    /// The origin (scheme, host, port) of tabs and navigations.
    #[serde(rename = "tabs.origins")]
    TabsOrigins,
    /// Full addresses of tabs and navigations, which can carry session tokens.
    #[serde(rename = "tabs.urls")]
    TabsUrls,
    /// The session's visited pages.
    #[serde(rename = "history.read")]
    HistoryRead,
    /// Download file names, sizes and states.
    #[serde(rename = "downloads.read")]
    DownloadsRead,
    /// What blocking did on the active page: counts per request type and the blocked
    /// hosts, which are browsing data.
    #[serde(rename = "shield.read")]
    ShieldRead,
    /// Drawing the ordinary interface pieces it replaces with HTML (ADR 0032).
    #[serde(rename = "ui.html")]
    UiHtml,
    /// Request rules that redirect from the sites its scope lists to a fixed address
    /// on a host it holds `net:` for, which tells that host the user visited (ADR 0035).
    #[serde(rename = "page.redirect")]
    PageRedirect,
    /// A structured snapshot of the tab the user invoked the plugin on, once per gesture.
    #[serde(rename = "page.read")]
    PageRead,
    /// Clipboard text, read during a click on the plugin's own control.
    #[serde(rename = "clipboard.read")]
    ClipboardRead,
    /// Private tabs and private groups exist for it as other tabs do, within its other
    /// grants: their events, lists and requests, and its scripts, styles, lists and
    /// rules in their pages. Without it they do not exist for the plugin at all
    /// (ADR 0062).
    #[serde(rename = "tabs.private")]
    TabsPrivate,
    /// The protected containers the user allowed for it, and only those, exist for it
    /// as other tabs do, within its other grants: their tabs' events and requests, its
    /// menu entries, shortcuts, scripts, styles, lists and rules there, and their files
    /// with `downloads.read`. Holding it allows no container by itself; without it no
    /// protected container exists for the plugin at all (ADR 0065).
    #[serde(rename = "containers.protected")]
    ContainersProtected,
    /// Driving tabs as an agent within a site scope.
    #[serde(rename = "automation")]
    Automation,
    /// Asking the browser to fill saved logins through handles.
    #[serde(rename = "credentials.fill")]
    CredentialsFill,
}

/// How much a capability reveals or allows; it decides how consent is asked, whether
/// events that need it are on by default, and where the plugin runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Grade {
    Low,
    Medium,
    High,
    Critical,
    /// Granted only through the hold-to-confirm sheet; a plugin whose manifest lists one
    /// runs in a plugin host of its own (process-model, section 1.1).
    Sensitive,
}

impl Capability {
    /// The whole catalog, so that rules over capabilities can be checked for each.
    pub const ALL: [Capability; 29] = [
        Capability::BrowserEvents,
        Capability::Notify,
        Capability::ClipboardWrite,
        Capability::ThemeApply,
        Capability::TabsRead,
        Capability::TabsWrite,
        Capability::WorkspacesRead,
        Capability::WorkspacesWrite,
        Capability::NetUser,
        Capability::OmniboxKeyword,
        Capability::OmniboxSuggest,
        Capability::ShieldLists,
        Capability::PageRules,
        Capability::PageStyles,
        Capability::TabsOrigins,
        Capability::TabsUrls,
        Capability::HistoryRead,
        Capability::DownloadsRead,
        Capability::ShieldRead,
        Capability::UiHtml,
        Capability::PageRedirect,
        Capability::PageRead,
        Capability::PageScripts,
        Capability::PageScriptsMain,
        Capability::ClipboardRead,
        Capability::TabsPrivate,
        Capability::ContainersProtected,
        Capability::Automation,
        Capability::CredentialsFill,
    ];

    pub fn grade(self) -> Grade {
        match self {
            Capability::BrowserEvents
            | Capability::Notify
            | Capability::ClipboardWrite
            | Capability::ThemeApply => Grade::Low,
            Capability::TabsRead
            | Capability::TabsWrite
            | Capability::WorkspacesRead
            | Capability::WorkspacesWrite
            | Capability::NetUser
            | Capability::OmniboxKeyword
            | Capability::ShieldLists
            | Capability::PageRules
            | Capability::PageStyles => Grade::Medium,
            Capability::TabsOrigins
            | Capability::TabsUrls
            | Capability::HistoryRead
            | Capability::DownloadsRead
            | Capability::ShieldRead
            | Capability::UiHtml
            | Capability::PageRedirect => Grade::High,
            Capability::PageRead
            | Capability::PageScripts
            | Capability::PageScriptsMain
            | Capability::ClipboardRead
            | Capability::TabsPrivate
            | Capability::ContainersProtected
            | Capability::OmniboxSuggest => Grade::Critical,
            Capability::Automation | Capability::CredentialsFill => Grade::Sensitive,
        }
    }

    /// Whether a plugin whose manifest lists it runs in a plugin host of its own: every
    /// sensitive capability; `page.scripts` (with `page.scripts.main`, which never
    /// comes without it), whose logic takes messages written by pages on every site its
    /// patterns name, the most hostile input a plugin gets (ADR 0035, "Placement"); and
    /// `omnibox.suggest`, which sees everything typed in the address bar (ADR 0075).
    pub fn runs_alone(self) -> bool {
        self.grade() == Grade::Sensitive
            || matches!(
                self,
                Capability::PageScripts | Capability::PageScriptsMain | Capability::OmniboxSuggest
            )
    }

    /// Whether a plugin holding it learns browsing data, which `local` storage would
    /// keep on disk: grade High and above, and `omnibox.keyword`, which receives what
    /// the user types after its keyword (packages, section 1.2).
    pub fn reveals_browsing_data(self) -> bool {
        self.grade() >= Grade::High || self == Capability::OmniboxKeyword
    }

    /// The name users and plugin manifests know it by, as it is serialized.
    pub fn name(self) -> &'static str {
        match self {
            Capability::BrowserEvents => "browser.events",
            Capability::Notify => "notify",
            Capability::ClipboardWrite => "clipboard.write",
            Capability::ThemeApply => "theme.apply",
            Capability::TabsRead => "tabs.read",
            Capability::TabsWrite => "tabs.write",
            Capability::WorkspacesRead => "workspaces.read",
            Capability::WorkspacesWrite => "workspaces.write",
            Capability::NetUser => "net:user",
            Capability::OmniboxKeyword => "omnibox.keyword",
            Capability::OmniboxSuggest => "omnibox.suggest",
            Capability::ShieldLists => "shield.lists",
            Capability::PageRules => "page.rules",
            Capability::PageStyles => "page.styles",
            Capability::TabsOrigins => "tabs.origins",
            Capability::TabsUrls => "tabs.urls",
            Capability::HistoryRead => "history.read",
            Capability::DownloadsRead => "downloads.read",
            Capability::ShieldRead => "shield.read",
            Capability::UiHtml => "ui.html",
            Capability::PageRedirect => "page.redirect",
            Capability::PageRead => "page.read",
            Capability::PageScripts => "page.scripts",
            Capability::PageScriptsMain => "page.scripts.main",
            Capability::ClipboardRead => "clipboard.read",
            Capability::TabsPrivate => "tabs.private",
            Capability::ContainersProtected => "containers.protected",
            Capability::Automation => "automation",
            Capability::CredentialsFill => "credentials.fill",
        }
    }

    /// The capability named exactly `name`, as manifests and the protocol spell it.
    pub fn from_name(name: &str) -> Option<Capability> {
        Capability::ALL.into_iter().find(|c| c.name() == name)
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
            assert_eq!(Capability::from_name(capability.name()), Some(capability));
        }
    }

    #[test]
    fn names_are_matched_exactly() {
        for name in [
            "Automation",
            "automation ",
            " tabs.read",
            "TABS.READ",
            "net:",
            "net:example.org",
            "credentials",
            "",
        ] {
            assert_eq!(Capability::from_name(name), None, "{name:?}");
        }
    }

    #[test]
    fn the_catalog_has_each_capability_once() {
        let mut names: Vec<&str> = Capability::ALL.iter().map(|c| c.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Capability::ALL.len());
    }

    #[test]
    fn grades_follow_the_permissions_table() {
        // permissions.md, section 2: only these two need the hold-to-confirm sheet.
        let sensitive: Vec<Capability> = Capability::ALL
            .into_iter()
            .filter(|c| c.grade() == Grade::Sensitive)
            .collect();
        assert_eq!(
            sensitive,
            [Capability::Automation, Capability::CredentialsFill]
        );
        assert_eq!(Capability::PageRead.grade(), Grade::Critical);
        assert_eq!(Capability::ClipboardRead.grade(), Grade::Critical);
        assert_eq!(Capability::TabsPrivate.grade(), Grade::Critical);
        assert_eq!(Capability::ContainersProtected.grade(), Grade::Critical);
        assert_eq!(Capability::OmniboxSuggest.grade(), Grade::Critical);
        assert_eq!(Capability::OmniboxKeyword.grade(), Grade::Medium);
        assert_eq!(Capability::TabsUrls.grade(), Grade::High);
        assert_eq!(Capability::NetUser.grade(), Grade::Medium);
        assert_eq!(Capability::Notify.grade(), Grade::Low);
        assert_eq!(Capability::ShieldLists.grade(), Grade::Medium);
        assert_eq!(Capability::PageRules.grade(), Grade::Medium);
        assert_eq!(Capability::PageStyles.grade(), Grade::Medium);
        assert_eq!(Capability::PageRedirect.grade(), Grade::High);
    }

    #[test]
    fn only_sensitive_capabilities_page_scripts_and_live_address_bar_input_run_alone() {
        for capability in Capability::ALL {
            let expected = capability.grade() == Grade::Sensitive
                || matches!(
                    capability,
                    Capability::PageScripts
                        | Capability::PageScriptsMain
                        | Capability::OmniboxSuggest
                );
            assert_eq!(capability.runs_alone(), expected, "{capability:?}");
        }
    }
}
