//! Plugin requests only the browser can carry out (notices, tabs, workspaces, the
//! clipboard, the settings, the theme), on the UI thread. `plugin-io` checked the grants, the
//! rates and any gesture before handing them here; this module checks what only the
//! shell knows (the tab exists and is not private) and answers every request exactly
//! once.
//!
//! Private tabs and private groups do not exist for plugins, nor protected containers'
//! tabs and downloads: reads leave them out and requests naming one get 404, the same
//! answer as for an id that never existed. A plugin holding `tabs.private` knows of
//! private tabs and groups as of other tabs, within its other grants (ADR 0062); no
//! grant reveals a protected container's (ADR 0065).

use super::*;
use ipc::events::Location;
use ipc::request::{
    CallResult, ErrorCode, GroupInfo, PluginRequest, Response, TabInfo, WorkspaceInfo,
};
use ipc::text::List;
use plugins::broker::{self, Grants};

/// Not documented: tabs in one `tabs_list` answer; the rest comes with `after`. Kept
/// well under the protocol's list limit so that an answer with long addresses still
/// fits in one message.
const TABS_PER_ANSWER: usize = 100;

fn refused(code: ErrorCode, detail: &str) -> CallResult {
    CallResult::Err(broker::error(code, detail))
}

fn no_tab() -> CallResult {
    refused(ErrorCode::NotFound, "no such tab")
}

/// What a browser function's error means for the plugin: the request did not fit the
/// browser's state.
fn failed(e: String) -> CallResult {
    eprintln!("warning: a plugin request failed: {e}");
    refused(ErrorCode::Invalid, "the browser could not do this")
}

fn done(result: Result<(), String>) -> CallResult {
    match result {
        Ok(()) => CallResult::Ok(Response::Done {}),
        Err(e) => failed(e),
    }
}

/// Whether a plugin holding `grants` may know of a tab of `scope`
/// (`Containers::plugin_scope`): private tabs exist only for plugins holding
/// `tabs.private`, protected containers' for none.
fn plugins_see(scope: Scope, grants: &Grants) -> bool {
    Reach::of(&grants.capabilities).sees(scope)
}

/// Whether a plugin holding `grants` may know of `group`: private groups exist only
/// for plugins holding `tabs.private`.
fn plugins_see_group(group: &Group, grants: &Grants) -> bool {
    group.private.is_none() || grants.capabilities.contains(&Capability::TabsPrivate)
}

/// What a plugin holding `grants` learns of the location of a tab of `scope`: `None`
/// for a tab that does not exist for it, the fields of its grade otherwise.
fn location_for(scope: Scope, url: &str, title: &str, grants: &Grants) -> Option<Location> {
    if !plugins_see(scope, grants) {
        return None;
    }
    let mut location = Location::of(url, title);
    plugins::events::redact_location(&mut location, &grants.capabilities);
    Some(location)
}

/// A tab a plugin holding `grants` may know of: it exists, and it is neither a
/// protected container's nor private, unless the plugin holds `tabs.private`.
fn visible_tab(id: TabId, grants: &Grants) -> bool {
    with_shell(|s| {
        s.entries
            .get(&id)
            .is_some_and(|e| plugins_see(s.containers.plugin_scope(e.session), grants))
    })
}

fn visible_group(s: &Shell, id: GroupId, grants: &Grants) -> bool {
    s.spaces
        .group(id)
        .is_some_and(|g| plugins_see_group(g, grants))
}

/// The tabs and groups `request` names, each of which the plugin must know of before
/// the request is looked at (`carry`). Every kind of request is listed, so a new one
/// does not compile until it says what it names.
fn named(request: &PluginRequest) -> (Vec<TabId>, Vec<GroupId>) {
    use PluginRequest as R;
    match request {
        R::TabsList { after, .. } => (after.iter().copied().collect(), Vec::new()),
        R::TabGet { tab }
        | R::TabClose { tab }
        | R::TabActivate { tab }
        | R::TabPin { tab, .. }
        | R::TabMute { tab, .. }
        | R::GroupCreate { tab }
        | R::ShieldPage { tab }
        | R::PageSnapshot { tab, .. }
        | R::PagePost { tab, .. } => (vec![*tab], Vec::new()),
        R::TabMove {
            tab, before, group, ..
        } => (
            std::iter::once(*tab).chain(*before).collect(),
            group.iter().copied().collect(),
        ),
        R::GroupRename { group, .. } | R::GroupRecolour { group, .. } => (Vec::new(), vec![*group]),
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
        | R::StorageUsage { .. }
        | R::ConfigGet { .. }
        | R::TimerSet { .. }
        | R::TimerClear { .. }
        | R::CapabilityRequest { .. }
        | R::SettingsOpen { .. }
        | R::Notify { .. }
        | R::TabOpen { .. }
        | R::WorkspacesList { .. }
        | R::GroupsList { .. }
        | R::WorkspaceCreate { .. }
        | R::WorkspaceRename { .. }
        | R::WorkspaceStyle { .. }
        | R::DownloadsList { .. }
        | R::HistoryQuery { .. }
        | R::ClipboardWrite { .. }
        | R::ThemeApply { .. }
        | R::OmniboxSuggestions { .. }
        | R::NetFetch { .. }
        | R::NetCancel { .. } => (Vec::new(), Vec::new()),
    }
}

/// Carries out `request` for `plugin`, which holds `grants`.
pub(in crate::shell) fn carry(
    w: WindowId,
    plugin: &str,
    grants: &Grants,
    request: PluginRequest,
) -> CallResult {
    let (tabs, groups) = named(&request);
    if !tabs.iter().all(|&tab| visible_tab(tab, grants))
        || !groups
            .iter()
            .all(|&g| with_shell(|s| visible_group(s, g, grants)))
    {
        return refused(ErrorCode::NotFound, "no such tab or group");
    }
    match request {
        PluginRequest::Notify { text, actions } => {
            let actions = actions
                .map(|a| a.iter().cloned().collect())
                .unwrap_or_default();
            super::super::plugin_hosts::notify(plugin, text.as_str(), actions);
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::ClipboardWrite { text, .. } => {
            copy_text(w, text.as_str());
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::ThemeApply { theme } => apply_theme(plugin, theme.as_str()),
        PluginRequest::PagePost { tab, frame, data } => {
            if !visible_tab(tab, grants) {
                return no_tab();
            }
            match super::super::page_scripts::post(
                plugin,
                tab,
                frame.as_ref().map(|f| f.as_str()),
                data.as_str(),
            ) {
                Ok(()) => CallResult::Ok(Response::Done {}),
                Err(why) => refused(ErrorCode::NotFound, &why),
            }
        }
        PluginRequest::DownloadsList {} => {
            let reach = Reach::of(&grants.capabilities);
            let downloads = with_shell(|s| plugin_downloads(&s.downloads, &reach));
            match List::new(downloads) {
                Ok(downloads) => CallResult::Ok(Response::Downloads { downloads }),
                Err(e) => failed(format!("too many downloads for one answer: {e}")),
            }
        }
        PluginRequest::OmniboxSuggestions { input, rows } => {
            plugin_omnibox::answer(plugin, input, rows.into_vec());
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::SettingsOpen { .. } => {
            show_settings(w, true);
            super::super::plugin_hosts::show_category(w, plugin);
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::TabsList { workspace, after } => tabs_list(grants, workspace, after),
        PluginRequest::TabGet { tab } => match tab_info(grants, tab) {
            Some(tab) => CallResult::Ok(Response::Tab { tab }),
            None => no_tab(),
        },
        PluginRequest::TabOpen {
            url,
            workspace,
            background,
        } => tab_open(w, url.as_str(), workspace, background),
        PluginRequest::TabClose { tab } if visible_tab(tab, grants) => {
            close_tab(w, Some(tab));
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::TabActivate { tab } if visible_tab(tab, grants) => {
            let workspace = with_shell(|s| s.entries.get(&tab).map(|e| e.workspace));
            if workspace != Some(with_shell(|s| s.win(w).active_workspace)) {
                return refused(
                    ErrorCode::Invalid,
                    "the tab is in another workspace than the one on screen",
                );
            }
            activate(tab, true);
            CallResult::Ok(Response::Done {})
        }
        PluginRequest::TabMove {
            tab,
            before,
            workspace,
            group,
        } if visible_tab(tab, grants) => {
            if before.is_some_and(|b| !visible_tab(b, grants))
                || group.is_some_and(|g| !with_shell(|s| visible_group(s, g, grants)))
            {
                return refused(ErrorCode::NotFound, "no such tab or group");
            }
            done(place_tab(w, tab, before, Some(workspace), group))
        }
        PluginRequest::TabPin { tab, pinned } if visible_tab(tab, grants) => {
            done(set_pinned(w, tab, pinned))
        }
        PluginRequest::TabMute { tab, muted } if visible_tab(tab, grants) => {
            done(set_muted(tab, muted))
        }
        PluginRequest::TabClose { .. }
        | PluginRequest::TabActivate { .. }
        | PluginRequest::TabMove { .. }
        | PluginRequest::TabPin { .. }
        | PluginRequest::TabMute { .. } => no_tab(),
        PluginRequest::WorkspacesList {} => workspaces_list(w),
        PluginRequest::GroupsList {} => groups_list(grants),
        PluginRequest::WorkspaceCreate { name } => workspace_create(name.as_str()),
        PluginRequest::WorkspaceRename { workspace, name } => {
            done(rename_workspace(workspace, name.as_str().to_string()))
        }
        PluginRequest::WorkspaceStyle {
            workspace,
            icon,
            color,
        } => match (wire_value(icon.as_str()), wire_value(color.as_str())) {
            (Some(icon), Some(color)) => done(style_workspace(workspace, icon, color)),
            _ => refused(ErrorCode::Invalid, "not an icon or colour of the browser"),
        },
        PluginRequest::GroupCreate { tab } if visible_tab(tab, grants) => match group_tab(w, tab) {
            Ok(()) => match with_shell(|s| s.entries.get(&tab).and_then(|e| e.group)) {
                Some(group) => CallResult::Ok(Response::Created { id: group }),
                None => failed(format!("tab {tab} has no group after grouping it")),
            },
            Err(e) => failed(e),
        },
        PluginRequest::GroupCreate { .. } => no_tab(),
        PluginRequest::GroupRename { group, name }
            if with_shell(|s| visible_group(s, group, grants)) =>
        {
            done(rename_group(group, name.as_str().to_string()))
        }
        PluginRequest::GroupRecolour { group, color }
            if with_shell(|s| visible_group(s, group, grants)) =>
        {
            match wire_value(color.as_str()) {
                Some(color) => done(set_group_color(group, color)),
                None => refused(ErrorCode::Invalid, "not a colour of the browser"),
            }
        }
        PluginRequest::GroupRename { .. } | PluginRequest::GroupRecolour { .. } => {
            refused(ErrorCode::NotFound, "no such group")
        }
        other => refused(
            ErrorCode::Unavailable,
            &format!("{} is not carried out by the browser", other.kind().name()),
        ),
    }
}

/// Switches to `theme` when it is one of `plugin`'s own themes and in the gallery. An
/// id outside the plugin's is refused before the gallery is looked at, so a plugin
/// learns nothing of other themes; one that the user's own changes do not fit is
/// refused as when the user chooses it.
fn apply_theme(plugin: &str, theme: &str) -> CallResult {
    if crate::installed::check_theme_id(plugin, theme).is_err() {
        return refused(ErrorCode::Denied, "only the plugin's own themes");
    }
    if !with_shell(|s| s.themes.iter().any(|t| t.id == theme)) {
        return refused(ErrorCode::NotFound, "no such theme of the plugin");
    }
    if with_shell(|s| s.theme == theme) {
        return CallResult::Ok(Response::Done {});
    }
    match choose_theme(theme) {
        Ok(()) => CallResult::Ok(Response::Done {}),
        Err(e) => {
            eprintln!("warning: plugin {plugin}: its theme {theme} was not applied: {e}");
            refused(
                ErrorCode::Invalid,
                "the theme does not fit the user's changes",
            )
        }
    }
}

/// An icon or colour from its wire name (`wire_name`'s inverse).
fn wire_value<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(name.to_string())).ok()
}

fn info_of(s: &Shell, grants: &Grants, id: TabId) -> Option<TabInfo> {
    let entry = s.entries.get(&id)?;
    let scope = s.containers.plugin_scope(entry.session);
    let location = location_for(scope, &entry.url, &entry.title, grants)?;
    Some(TabInfo {
        tab: id,
        workspace: entry.workspace,
        group: entry.group,
        // Active in its own window.
        active: s
            .window_of_tab(id)
            .is_some_and(|w| s.win(w).tabs.active() == Some(id)),
        pinned: entry.pinned,
        muted: entry.muted,
        audible: entry.audible,
        sleeping: entry.view.is_none() || entry.frozen,
        location,
    })
}

fn tab_info(grants: &Grants, id: TabId) -> Option<TabInfo> {
    with_shell(|s| info_of(s, grants, id))
}

fn tabs_list(grants: &Grants, workspace: Option<WorkspaceId>, after: Option<TabId>) -> CallResult {
    let (tabs, more) = with_shell(|s| {
        // Every window's tabs, window by window.
        let all = s.all_tabs();
        let start = match after {
            Some(after) => match all.iter().position(|t| *t == after) {
                Some(i) => i + 1,
                None => return Err(()),
            },
            None => 0,
        };
        let mut listed = all[start..]
            .iter()
            .filter_map(|id| info_of(s, grants, *id))
            .filter(|t| workspace.is_none_or(|w| t.workspace == w));
        let tabs: Vec<TabInfo> = listed.by_ref().take(TABS_PER_ANSWER).collect();
        let more = listed.next().is_some();
        Ok((tabs, more))
    })
    .unwrap_or_default();
    if after.is_some_and(|a| !visible_tab(a, grants)) {
        return no_tab();
    }
    match List::new(tabs) {
        Ok(tabs) => CallResult::Ok(Response::Tabs { tabs, more }),
        Err(e) => failed(format!("too many tabs for one answer: {e}")),
    }
}

fn tab_open(
    w: WindowId,
    url: &str,
    workspace: Option<WorkspaceId>,
    background: bool,
) -> CallResult {
    match ipc::url::parse_web_url(url) {
        Ok(parsed) if parsed.scheme == "https" || parsed.scheme == "http" => {}
        _ => {
            return refused(
                ErrorCode::Invalid,
                "plugins open http and https addresses only",
            );
        }
    }
    let (active_workspace, before, previous) =
        with_shell(|s| (s.win(w).active_workspace, s.next_id, s.win(w).tabs.active()));
    if workspace.is_some_and(|w| w != active_workspace) {
        return refused(
            ErrorCode::Unavailable,
            "opening a tab in another workspace than the one on screen is not available yet",
        );
    }
    if let Err(e) = new_tab(w, url, Open::Normal, None) {
        return failed(e);
    }
    let opened = with_shell(|s| s.next_id);
    if opened == before {
        // The workspace's container is locked: the browser asked the user to unlock it.
        return refused(ErrorCode::Locked, "the workspace's container is locked");
    }
    if background && let Some(previous) = previous {
        activate(previous, false);
    }
    CallResult::Ok(Response::Opened { tab: opened })
}

fn workspaces_list(w: WindowId) -> CallResult {
    let workspaces: Vec<WorkspaceInfo> = with_shell(|s| {
        s.spaces
            .workspaces()
            .iter()
            .map(|space| WorkspaceInfo {
                workspace: space.id,
                name: ipc::text::Text::truncated(&space.name),
                icon: ipc::text::Text::truncated(&wire_name(space.icon)),
                color: ipc::text::Text::truncated(&wire_name(space.color)),
                active: space.id == s.win(w).active_workspace,
            })
            .collect()
    });
    match List::new(workspaces) {
        Ok(workspaces) => CallResult::Ok(Response::Workspaces { workspaces }),
        Err(e) => failed(format!("too many workspaces for one answer: {e}")),
    }
}

/// The groups plugins may know of. A group named after the site of one of its tabs (a
/// group a link formed, see `spaces::site_group_name`) is listed as "Group" to a plugin
/// that may not see tabs' origins: its name would tell the plugin a tab's site.
fn groups_list(grants: &Grants) -> CallResult {
    let sees_origins = grants.capabilities.contains(&Capability::TabsOrigins)
        || grants.capabilities.contains(&Capability::TabsUrls);
    let groups: Vec<GroupInfo> = with_shell(|s| {
        s.spaces
            .groups()
            .iter()
            .filter(|g| plugins_see_group(g, grants))
            .map(|g| {
                let urls = s
                    .entries
                    .values()
                    .filter(|e| e.group == Some(g.id))
                    .map(|e| e.url.as_str());
                let name = if sees_origins || !spaces::names_a_site(&g.name, urls) {
                    g.name.as_str()
                } else {
                    "Group"
                };
                (g, name)
            })
            .map(|(g, name)| GroupInfo {
                group: g.id,
                workspace: g.workspace,
                name: ipc::text::Text::truncated(name),
                color: ipc::text::Text::truncated(&wire_name(g.color)),
                collapsed: g.collapsed,
            })
            .collect()
    });
    match List::new(groups) {
        Ok(groups) => CallResult::Ok(Response::Groups { groups }),
        Err(e) => failed(format!("too many groups for one answer: {e}")),
    }
}

/// Adds a workspace without switching to it: a plugin never changes what is on screen
/// by creating one.
fn workspace_create(name: &str) -> CallResult {
    let Some(name) = crate::workspace::tabs::workspace_name(name) else {
        return refused(ErrorCode::Invalid, "not a workspace name");
    };
    let added = with_shell(|s| {
        let id = s.spaces.add_workspace()?;
        s.spaces.rename_workspace(id, &name)?;
        Ok::<_, String>(id)
    });
    match added {
        Ok(workspace) => {
            save_settings();
            push_state();
            emit(EventKind::WorkspaceCreated, || Event::WorkspaceCreated {
                workspace,
            });
            CallResult::Ok(Response::Created { id: workspace })
        }
        Err(e) => failed(format!("cannot add a workspace: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plugins::capabilities::Capability;

    const URL: &str = "https://example.org/inbox?id=7";
    const TITLE: &str = "Inbox";

    fn grants(list: &[Capability]) -> Grants {
        Grants {
            capabilities: list.iter().copied().collect(),
            net_hosts: Default::default(),
        }
    }

    /// Every capability that reveals anything about a tab, all at once.
    fn everything() -> Grants {
        grants(&[
            Capability::TabsRead,
            Capability::TabsWrite,
            Capability::TabsOrigins,
            Capability::TabsUrls,
            Capability::WorkspacesRead,
            Capability::WorkspacesWrite,
        ])
    }

    #[test]
    fn private_tabs_do_not_exist_for_plugins_whatever_they_were_granted() {
        let private = Scope::Private;
        assert!(!plugins_see(private, &everything()));
        assert_eq!(location_for(private, URL, TITLE, &everything()), None);
        assert!(plugins_see(Scope::Open, &everything()));
        assert!(location_for(Scope::Open, URL, TITLE, &everything()).is_some());
    }

    #[test]
    fn protected_containers_tabs_do_not_exist_for_plugins_even_with_tabs_private() {
        let mut holder = everything();
        holder.capabilities.insert(Capability::TabsPrivate);
        for grants in [everything(), holder] {
            assert!(!plugins_see(Scope::Protected(2), &grants));
            assert_eq!(location_for(Scope::Protected(2), URL, TITLE, &grants), None);
        }
    }

    #[test]
    fn private_tabs_exist_for_a_plugin_holding_tabs_private_within_its_grade() {
        let private = Scope::Private;
        let with = |list: &[Capability]| {
            let mut g = grants(list);
            g.capabilities.insert(Capability::TabsPrivate);
            g
        };
        assert!(plugins_see(private, &with(&[])));
        let location = location_for(private, URL, TITLE, &with(&[Capability::TabsRead]));
        assert_eq!(location, Some(Location::default()));
        let location = location_for(
            private,
            URL,
            TITLE,
            &with(&[Capability::TabsRead, Capability::TabsOrigins]),
        )
        .unwrap();
        assert_eq!(
            location.origin.as_ref().map(|o| o.as_str()),
            Some("https://example.org")
        );
        assert_eq!(location.url, None);
    }

    #[test]
    fn every_request_names_the_tabs_and_groups_its_fields_hold() {
        // Read from each request's own fields as the protocol spells them, apart from
        // `named`: a request kind that names a tab or group must be listed there.
        for request in ipc::samples::requests() {
            let json = serde_json::to_value(&request).unwrap();
            let ids = |keys: &[&str]| -> Vec<u32> {
                keys.iter()
                    .filter_map(|k| json.get(*k).and_then(|v| v.as_u64()))
                    .map(|v| v as u32)
                    .collect()
            };
            let (mut tabs, mut groups) = named(&request);
            let (mut want_tabs, mut want_groups) =
                (ids(&["tab", "before", "after"]), ids(&["group"]));
            for list in [&mut tabs, &mut groups, &mut want_tabs, &mut want_groups] {
                list.sort_unstable();
            }
            assert_eq!((tabs, groups), (want_tabs, want_groups), "{json}");
        }
    }

    #[test]
    fn a_tabs_location_has_the_fields_of_the_plugins_grade() {
        let seen = |list: &[Capability]| {
            let location = location_for(Scope::Open, URL, TITLE, &grants(list)).unwrap();
            let text = |t: Option<&str>| t.map(str::to_string);
            (
                text(location.origin.as_ref().map(|t| t.as_str())),
                text(location.url.as_ref().map(|t| t.as_str())),
                text(location.title.as_ref().map(|t| t.as_str())),
            )
        };
        assert_eq!(seen(&[Capability::TabsRead]), (None, None, None));
        assert_eq!(
            seen(&[Capability::TabsRead, Capability::TabsOrigins]),
            (Some("https://example.org".to_string()), None, None)
        );
        assert_eq!(
            seen(&[Capability::TabsRead, Capability::TabsUrls]),
            (
                Some("https://example.org".to_string()),
                Some(URL.to_string()),
                Some(TITLE.to_string())
            )
        );
    }

    #[test]
    fn private_groups_do_not_exist_for_plugins() {
        let group = |private| Group {
            id: 1,
            workspace: 1,
            name: "Group".to_string(),
            color: spaces::Color::Blue,
            collapsed: false,
            private,
        };
        assert!(plugins_see_group(&group(None), &everything()));
        assert!(!plugins_see_group(&group(Some(4)), &everything()));
        let mut holder = everything();
        holder.capabilities.insert(Capability::TabsPrivate);
        assert!(plugins_see_group(&group(Some(4)), &holder));
    }
}
