//! The broker: what each plugin request needs, and whether the plugin holds it.
//!
//! A plugin host forwards its guests' requests as they are, so the host's word is never
//! taken: every request is checked here, in the browser, against the grants of the
//! plugin whose instance sent it (`docs/plugins/ipc.md`, section 6). The order is fixed:
//! the request's own argument checks (`PluginRequest::validate`), then the capability it
//! needs ([`required_capability`], an exhaustive `match` without a wildcard arm, so a new
//! request cannot be added without deciding what it needs), then the grant. A request
//! that fails any of them is answered with its error; nothing else happens.
//!
//! Carrying requests out is later work: a granted request other than `ack` is answered
//! with 503 ([`not_available`]) rather than pretending it was done.

use crate::capabilities::Capability;
use ipc::request::{Error, ErrorCode, PluginRequest};
use ipc::text::Text;
use std::collections::BTreeSet;

/// What a request needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    /// Nothing: the plugin's own resources (its contributions, store, timers, batches).
    Own,
    /// A capability of the catalog.
    Capability(Capability),
    /// Either of two capabilities of the catalog: answers to address-bar input, which
    /// comes with `omnibox.keyword` or with `omnibox.suggest` (ADR 0075).
    Either(Capability, Capability),
    /// `net:<host>` for this host.
    Net(String),
}

/// What the user granted a plugin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grants {
    pub capabilities: BTreeSet<Capability>,
    /// Hosts of the granted `net:<host>` capabilities, without a `:443` port.
    pub net_hosts: BTreeSet<String>,
}

impl Grants {
    /// Whether these grants cover `need`.
    pub fn allow(&self, need: &Need) -> bool {
        match need {
            Need::Own => true,
            Need::Capability(capability) => self.capabilities.contains(capability),
            Need::Either(a, b) => self.capabilities.contains(a) || self.capabilities.contains(b),
            Need::Net(host) => self.net_hosts.contains(host),
        }
    }

    /// The granted capability names as the protocol lists them (`Start::granted`,
    /// `grants_changed`), catalog capabilities first.
    pub fn names(&self) -> Vec<String> {
        let named = self.capabilities.iter().map(|c| c.name().to_string());
        let net = self.net_hosts.iter().map(|host| format!("net:{host}"));
        named.chain(net).collect()
    }
}

/// The capability `request` needs. The `net_fetch` host comes from its address, which
/// `validate` has accepted (an `https` address naming a host); an address it would
/// refuse needs a host no grant names.
pub fn required_capability(request: &PluginRequest) -> Need {
    use Capability as C;
    use PluginRequest as R;
    let need = Need::Capability;
    match request {
        R::Ack { .. }
        | R::EventsSet { .. }
        | R::WidgetRender { .. }
        | R::WidgetPatch { .. }
        | R::WidgetBadge { .. }
        | R::ModalOpen { .. }
        | R::ModalUpdate { .. }
        | R::ModalClose { .. }
        | R::MenuOpen { .. }
        | R::StorageGet { .. }
        | R::StorageSet { .. }
        | R::StorageDelete { .. }
        | R::StorageList { .. }
        | R::StorageUsage {}
        | R::ConfigGet {}
        | R::TimerSet { .. }
        | R::TimerClear { .. }
        | R::CapabilityRequest { .. }
        | R::SettingsOpen { .. }
        | R::NetCancel { .. } => Need::Own,
        R::Notify { .. } => need(C::Notify),
        R::TabsList { .. } | R::TabGet { .. } => need(C::TabsRead),
        R::TabOpen { .. }
        | R::TabClose { .. }
        | R::TabActivate { .. }
        | R::TabMove { .. }
        | R::TabPin { .. }
        | R::TabMute { .. } => need(C::TabsWrite),
        R::WorkspacesList {} | R::GroupsList {} => need(C::WorkspacesRead),
        R::WorkspaceCreate { .. }
        | R::WorkspaceRename { .. }
        | R::WorkspaceStyle { .. }
        | R::GroupCreate { .. }
        | R::GroupRename { .. }
        | R::GroupRecolour { .. } => need(C::WorkspacesWrite),
        R::DownloadsList {} => need(C::DownloadsRead),
        R::HistoryQuery { .. } => need(C::HistoryRead),
        R::ShieldPage { .. } => need(C::ShieldRead),
        R::ClipboardWrite { .. } => need(C::ClipboardWrite),
        R::PageSnapshot { .. } => need(C::PageRead),
        R::ThemeApply { .. } => need(C::ThemeApply),
        R::PagePost { .. } => need(C::PageScripts),
        R::OmniboxSuggestions { .. } => Need::Either(C::OmniboxKeyword, C::OmniboxSuggest),
        R::NetFetch { url, .. } => Need::Net(net_host(url.as_str())),
    }
}

/// The host a `net_fetch` address names, as `net:<host>` grants store it. An address
/// `validate` refuses yields an empty host, which no grant names.
fn net_host(url: &str) -> String {
    match ipc::url::parse_web_url(url) {
        Ok(parsed) if parsed.scheme == "https" && matches!(parsed.port, None | Some(443)) => {
            parsed.host.to_string()
        }
        _ => String::new(),
    }
}

/// Checks `request` for a plugin holding `grants`: its arguments, then the capability it
/// needs. `Err` is the error the plugin gets: 400 or 413 from the argument checks, 403
/// when the capability is not granted. The detail never repeats a request value.
pub fn check(request: &PluginRequest, grants: &Grants) -> Result<(), Error> {
    request
        .validate()
        .map_err(|refusal| error(refusal.code, refusal.detail))?;
    let need = required_capability(request);
    if grants.allow(&need) {
        return Ok(());
    }
    let detail = match &need {
        Need::Capability(capability) => format!("needs the {} capability", capability.name()),
        Need::Either(a, b) => format!("needs the {} or {} capability", a.name(), b.name()),
        // The host is the request's own value; the plugin knows which host it asked for.
        Need::Net(_) => "needs net access to the address's host".to_string(),
        Need::Own => "denied".to_string(),
    };
    Err(error(ErrorCode::Denied, &detail))
}

/// The answer to a granted request the browser cannot carry out yet.
pub fn not_available(request: &PluginRequest) -> Error {
    error(
        ErrorCode::Unavailable,
        &format!("{} is not available yet", request.kind().name()),
    )
}

/// An error with a detail cut to the protocol's limit.
pub fn error(code: ErrorCode, detail: &str) -> Error {
    Error {
        code,
        detail: Text::truncated(detail),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::Grade;
    use ipc::request::RequestKind;
    use ipc::samples::requests;

    fn all_granted() -> Grants {
        Grants {
            capabilities: Capability::ALL.into_iter().collect(),
            net_hosts: ["api.example.org".to_string()].into(),
        }
    }

    #[test]
    fn the_samples_cover_every_request_kind() {
        let seen: BTreeSet<&str> = requests().iter().map(|r| r.kind().name()).collect();
        for kind in RequestKind::ALL {
            assert!(seen.contains(kind.name()), "no sample of {}", kind.name());
        }
    }

    #[test]
    fn every_request_needs_what_the_host_api_table_says() {
        // host-api.md, sections 3.1 to 3.3, written out by hand.
        let expected = |kind: &str| -> Option<Capability> {
            use Capability as C;
            Some(match kind {
                "notify" => C::Notify,
                "tabs_list" | "tab_get" => C::TabsRead,
                "tab_open" | "tab_close" | "tab_activate" | "tab_move" | "tab_pin" | "tab_mute" => {
                    C::TabsWrite
                }
                "workspaces_list" | "groups_list" => C::WorkspacesRead,
                "workspace_create" | "workspace_rename" | "workspace_style" | "group_create"
                | "group_rename" | "group_recolour" => C::WorkspacesWrite,
                "downloads_list" => C::DownloadsRead,
                "history_query" => C::HistoryRead,
                "shield_page" => C::ShieldRead,
                "clipboard_write" => C::ClipboardWrite,
                "page_snapshot" => C::PageRead,
                "theme_apply" => C::ThemeApply,
                "page_post" => C::PageScripts,
                _ => return None,
            })
        };
        for request in requests() {
            let kind = request.kind().name();
            let need = required_capability(&request);
            match (kind, expected(kind)) {
                ("net_fetch", _) => assert!(matches!(need, Need::Net(_)), "{kind}"),
                ("omnibox_suggestions", _) => assert_eq!(
                    need,
                    Need::Either(Capability::OmniboxKeyword, Capability::OmniboxSuggest),
                    "{kind}"
                ),
                (_, Some(capability)) => assert_eq!(need, Need::Capability(capability), "{kind}"),
                (_, None) => assert_eq!(need, Need::Own, "{kind}"),
            }
        }
    }

    #[test]
    fn no_request_needs_a_sensitive_capability_yet() {
        // The requests of `automation` and `credentials.fill` are not defined; until
        // they are, nothing a plugin can send reaches them.
        for request in requests() {
            if let Need::Capability(c) = required_capability(&request) {
                assert!(c.grade() < Grade::Sensitive, "{:?}", request.kind());
            }
        }
    }

    #[test]
    fn a_request_without_its_capability_is_denied_and_with_it_passes() {
        for request in requests() {
            let need = required_capability(&request);
            let mut grants = all_granted();
            assert_eq!(check(&request, &grants), Ok(()), "{:?}", request.kind());
            match &need {
                Need::Own => {
                    // Own requests pass with nothing granted.
                    assert_eq!(check(&request, &Grants::default()), Ok(()));
                    continue;
                }
                Need::Capability(c) => {
                    grants.capabilities.remove(c);
                }
                Need::Either(a, b) => {
                    // Either one alone is enough; neither is denied.
                    for (kept, removed) in [(a, b), (b, a)] {
                        let mut one = grants.clone();
                        one.capabilities.remove(removed);
                        assert!(one.capabilities.contains(kept));
                        assert_eq!(check(&request, &one), Ok(()), "{:?}", request.kind());
                    }
                    grants.capabilities.remove(a);
                    grants.capabilities.remove(b);
                }
                Need::Net(host) => {
                    grants.net_hosts.remove(host);
                }
            }
            let refused = check(&request, &grants).unwrap_err();
            assert_eq!(refused.code, ErrorCode::Denied, "{:?}", request.kind());
        }
    }

    #[test]
    fn net_grants_are_per_exact_host() {
        let fetch = |url: &str| PluginRequest::NetFetch {
            url: Text::new(url).unwrap(),
            method: ipc::request::Method::Get,
            headers: ipc::text::List::new(vec![]).unwrap(),
            stream: false,
        };
        let grants = Grants {
            capabilities: BTreeSet::new(),
            net_hosts: ["api.example.org".to_string()].into(),
        };
        assert_eq!(check(&fetch("https://api.example.org/v1"), &grants), Ok(()));
        assert_eq!(
            check(&fetch("https://api.example.org:443/v1"), &grants),
            Ok(())
        );
        for other in [
            "https://example.org/",
            "https://evil.api.example.org/",
            "https://api.example.org.evil.test/",
        ] {
            let refused = check(&fetch(other), &grants).unwrap_err();
            assert_eq!(refused.code, ErrorCode::Denied, "{other}");
            assert!(!refused.detail.as_str().contains("example"), "{other}");
        }
        // Refused by the argument checks before any grant is looked at.
        let refused = check(&fetch("http://api.example.org/"), &grants).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Invalid);
    }

    #[test]
    fn grant_names_list_capabilities_and_hosts() {
        let grants = Grants {
            capabilities: [Capability::TabsRead, Capability::Notify].into(),
            net_hosts: ["api.example.org".to_string()].into(),
        };
        assert_eq!(
            grants.names(),
            ["notify", "tabs.read", "net:api.example.org"]
        );
    }
}
