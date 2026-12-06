//! Workspaces and tab groups: which tabs the sidebar shows together.
//!
//! The tab order lives in `TabList` and each tab entry records its workspace and group;
//! this module keeps the workspaces and groups themselves, the rules for where a tab may
//! go, and the validation of the workspaces kept in `settings.json`, which is a profile
//! file and therefore external input. Groups are not kept between sessions: they only
//! exist through their tabs, and tabs are browsing data (see ADR 0003).

use crate::landing::Board;
use crate::workspace::session::{self, ContainerId, PrivateId, Session};
use crate::workspace::tabs::{self, TabId};
use serde::{Deserialize, Serialize};

pub type WorkspaceId = u32;
pub type GroupId = u32;

/// Colours a workspace or group can have; the UI maps each to its palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Color {
    Blue,
    Green,
    Yellow,
    Orange,
    Red,
    Pink,
    Purple,
    Gray,
}

/// Every colour, in the order new workspaces and groups take them.
pub const COLORS: [Color; 8] = [
    Color::Blue,
    Color::Green,
    Color::Yellow,
    Color::Orange,
    Color::Red,
    Color::Pink,
    Color::Purple,
    Color::Gray,
];

/// Icons a workspace can have; the UI draws each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Icon {
    Home,
    Briefcase,
    Book,
    Code,
    Star,
    Heart,
}

/// Every icon, in the order new workspaces take them.
pub const ICONS: [Icon; 6] = [
    Icon::Home,
    Icon::Briefcase,
    Icon::Book,
    Icon::Code,
    Icon::Star,
    Icon::Heart,
];

/// Most workspaces kept, so a hostile `settings.json` cannot make the sidebar unusable.
pub const MAX_WORKSPACES: usize = 32;
/// Most groups at a time.
pub const MAX_GROUPS: usize = 64;

/// A named set of tabs; the sidebar shows one workspace at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub icon: Icon,
    pub color: Color,
    /// The container new tabs of this workspace open in; `None`: the default session.
    pub container: Option<ContainerId>,
    /// The new tab page of this workspace when it has one of its own (ADR 0068);
    /// `None`: the shared one. Not sent to the UI page.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub landing: Option<Board>,
}

/// Tabs of one workspace shown together under a header that can be collapsed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct Group {
    pub id: GroupId,
    pub workspace: WorkspaceId,
    pub name: String,
    pub color: Color,
    pub collapsed: bool,
    /// The private session all the group's tabs share; `None` for an ordinary group.
    pub private: Option<PrivateId>,
}

/// A workspace as kept between sessions: no id (ids last one session) and no tabs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct SavedWorkspace {
    pub name: String,
    pub icon: Icon,
    pub color: Color,
    /// See `Workspace::container`; checked against the containers by
    /// `settings::Settings::sanitized`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<ContainerId>,
    /// See `Workspace::landing`; repaired as it is read (`landing::Board`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Board>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spaces {
    workspaces: Vec<Workspace>,
    groups: Vec<Group>,
    /// Last id handed out to a workspace or a group; ids are never reused.
    last_id: u32,
}

impl Default for Spaces {
    fn default() -> Self {
        Self::restore(&[])
    }
}

impl Spaces {
    /// The workspaces of an earlier session. Names are cleaned like typed ones, unusable
    /// entries are skipped and at most `MAX_WORKSPACES` are kept; with none left, one
    /// workspace named "Main" is created.
    pub fn restore(saved: &[SavedWorkspace]) -> Self {
        let mut spaces = Self {
            workspaces: Vec::new(),
            groups: Vec::new(),
            last_id: 0,
        };
        for entry in saved.iter().take(MAX_WORKSPACES) {
            if let Some(name) = tabs::workspace_name(&entry.name) {
                let id = spaces.next_id();
                spaces.workspaces.push(Workspace {
                    id,
                    name,
                    icon: entry.icon,
                    color: entry.color,
                    container: entry.container,
                    landing: entry.landing.clone(),
                });
            }
        }
        if spaces.workspaces.is_empty() {
            let id = spaces.next_id();
            spaces.workspaces.push(Workspace {
                id,
                name: "Main".to_string(),
                icon: ICONS[0],
                color: COLORS[0],
                container: None,
                landing: None,
            });
        }
        spaces
    }

    /// The workspaces to keep for the next session.
    pub fn saved(&self) -> Vec<SavedWorkspace> {
        self.workspaces
            .iter()
            .map(|w| SavedWorkspace {
                name: w.name.clone(),
                icon: w.icon,
                color: w.color,
                container: w.container,
                landing: w.landing.clone(),
            })
            .collect()
    }

    pub fn workspaces(&self) -> &[Workspace] {
        &self.workspaces
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    /// The first workspace; there is always at least one.
    pub fn first(&self) -> WorkspaceId {
        self.workspaces.first().map_or(0, |w| w.id)
    }

    pub fn has_workspace(&self, id: WorkspaceId) -> bool {
        self.workspaces.iter().any(|w| w.id == id)
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    fn next_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    fn workspace_mut(&mut self, id: WorkspaceId) -> Result<&mut Workspace, String> {
        self.workspaces
            .iter_mut()
            .find(|w| w.id == id)
            .ok_or_else(|| format!("no workspace {id}"))
    }

    fn group_mut(&mut self, id: GroupId) -> Result<&mut Group, String> {
        self.groups
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or_else(|| format!("no group {id}"))
    }

    /// Adds a workspace named after its position, with the first icon and colour no
    /// other workspace uses.
    pub fn add_workspace(&mut self) -> Result<WorkspaceId, String> {
        if self.workspaces.len() >= MAX_WORKSPACES {
            return Err(format!("at most {MAX_WORKSPACES} workspaces"));
        }
        let unused_icon = ICONS
            .into_iter()
            .find(|i| !self.workspaces.iter().any(|w| w.icon == *i));
        let unused_color = COLORS
            .into_iter()
            .find(|c| !self.workspaces.iter().any(|w| w.color == *c));
        let n = self.workspaces.len();
        let id = self.next_id();
        self.workspaces.push(Workspace {
            id,
            name: format!("Space {}", n + 1),
            icon: unused_icon.unwrap_or(ICONS[n % ICONS.len()]),
            color: unused_color.unwrap_or(COLORS[n % COLORS.len()]),
            container: None,
            landing: None,
        });
        Ok(id)
    }

    /// The container new tabs of `id` open in, if any.
    pub fn container_of(&self, id: WorkspaceId) -> Option<ContainerId> {
        self.workspaces
            .iter()
            .find(|w| w.id == id)
            .and_then(|w| w.container)
    }

    /// Makes new tabs of `id` open in `container` (`None`: the default session). The
    /// caller checks that the container may be a default (`session::Containers::bindable`).
    pub fn set_container(
        &mut self,
        id: WorkspaceId,
        container: Option<ContainerId>,
    ) -> Result<(), String> {
        self.workspace_mut(id)?.container = container;
        Ok(())
    }

    /// The new tab page `id` has of its own, if any (ADR 0068).
    pub fn landing_of(&self, id: WorkspaceId) -> Option<&Board> {
        self.workspaces
            .iter()
            .find(|w| w.id == id)
            .and_then(|w| w.landing.as_ref())
    }

    /// Gives `id` a new tab page of its own, or takes it away (`None`).
    pub fn set_landing(&mut self, id: WorkspaceId, board: Option<Board>) -> Result<(), String> {
        self.workspace_mut(id)?.landing = board;
        Ok(())
    }

    /// The workspaces' own new tab pages, mutably.
    pub fn landings_mut(&mut self) -> impl Iterator<Item = &mut Board> {
        self.workspaces
            .iter_mut()
            .filter_map(|w| w.landing.as_mut())
    }

    /// Workspace `id`'s own new tab board, if it has one.
    pub fn landings_mut_of(&mut self, id: WorkspaceId) -> Option<&mut Board> {
        self.workspaces
            .iter_mut()
            .find(|w| w.id == id)
            .and_then(|w| w.landing.as_mut())
    }

    /// Unbinds every workspace from a container that was deleted.
    pub fn forget_container(&mut self, container: ContainerId) {
        for w in self
            .workspaces
            .iter_mut()
            .filter(|w| w.container == Some(container))
        {
            w.container = None;
        }
    }

    pub fn rename_workspace(&mut self, id: WorkspaceId, name: &str) -> Result<(), String> {
        let name = tabs::workspace_name(name).ok_or("the name is empty")?;
        self.workspace_mut(id)?.name = name;
        Ok(())
    }

    pub fn style_workspace(
        &mut self,
        id: WorkspaceId,
        icon: Icon,
        color: Color,
    ) -> Result<(), String> {
        let workspace = self.workspace_mut(id)?;
        workspace.icon = icon;
        workspace.color = color;
        Ok(())
    }

    /// Removes a workspace and its groups. The last workspace cannot be removed; the
    /// caller closes the workspace's tabs.
    pub fn remove_workspace(&mut self, id: WorkspaceId) -> Result<(), String> {
        if !self.has_workspace(id) {
            return Err(format!("no workspace {id}"));
        }
        if self.workspaces.len() == 1 {
            return Err("the last workspace cannot be removed".to_string());
        }
        self.workspaces.retain(|w| w.id != id);
        self.groups.retain(|g| g.workspace != id);
        Ok(())
    }

    /// Moves a workspace to just before `before`, or to the end when it is `None`.
    pub fn move_workspace(
        &mut self,
        id: WorkspaceId,
        before: Option<WorkspaceId>,
    ) -> Result<(), String> {
        if before == Some(id) {
            return Ok(());
        }
        if before.is_some_and(|b| !self.has_workspace(b)) {
            return Err(format!("no workspace {before:?}"));
        }
        let index = self
            .workspaces
            .iter()
            .position(|w| w.id == id)
            .ok_or_else(|| format!("no workspace {id}"))?;
        let workspace = self.workspaces.remove(index);
        let at = before
            .and_then(|b| self.workspaces.iter().position(|w| w.id == b))
            .unwrap_or(self.workspaces.len());
        self.workspaces.insert(at, workspace);
        Ok(())
    }

    /// Adds an empty group to `workspace`, with the first colour no other group of that
    /// workspace uses; `private` is the private session its tabs will share. The caller
    /// puts a tab in it.
    pub fn add_group(
        &mut self,
        workspace: WorkspaceId,
        private: Option<PrivateId>,
    ) -> Result<GroupId, String> {
        if !self.has_workspace(workspace) {
            return Err(format!("no workspace {workspace}"));
        }
        if self.groups.len() >= MAX_GROUPS {
            return Err(format!("at most {MAX_GROUPS} groups"));
        }
        let siblings: Vec<Color> = self
            .groups
            .iter()
            .filter(|g| g.workspace == workspace)
            .map(|g| g.color)
            .collect();
        let color = COLORS
            .into_iter()
            .find(|c| !siblings.contains(c))
            .unwrap_or(COLORS[siblings.len() % COLORS.len()]);
        let id = self.next_id();
        self.groups.push(Group {
            id,
            workspace,
            name: if private.is_some() {
                "Private"
            } else {
                "Group"
            }
            .to_string(),
            color,
            collapsed: false,
            private,
        });
        Ok(id)
    }

    pub fn rename_group(&mut self, id: GroupId, name: &str) -> Result<(), String> {
        let name = tabs::workspace_name(name).ok_or("the name is empty")?;
        self.group_mut(id)?.name = name;
        Ok(())
    }

    pub fn color_group(&mut self, id: GroupId, color: Color) -> Result<(), String> {
        self.group_mut(id)?.color = color;
        Ok(())
    }

    pub fn collapse_group(&mut self, id: GroupId, collapsed: bool) -> Result<(), String> {
        self.group_mut(id)?.collapsed = collapsed;
        Ok(())
    }

    pub fn remove_group(&mut self, id: GroupId) -> Result<(), String> {
        let before = self.groups.len();
        self.groups.retain(|g| g.id != id);
        if self.groups.len() == before {
            return Err(format!("no group {id}"));
        }
        Ok(())
    }

    /// Removes the groups no tab belongs to any more.
    pub fn prune_groups(&mut self, in_use: impl Fn(GroupId) -> bool) {
        self.groups.retain(|g| in_use(g.id));
    }

    /// Whether a tab of `session` may be placed in `group` of `workspace`: the group exists
    /// and belongs to that workspace, the tab is not pinned (pinned tabs are listed apart)
    /// and its session may join the group (see `session::may_join`).
    pub fn check_placement(
        &self,
        workspace: WorkspaceId,
        group: Option<GroupId>,
        pinned: bool,
        session: Session,
    ) -> Result<(), String> {
        if !self.has_workspace(workspace) {
            return Err(format!("no workspace {workspace}"));
        }
        let Some(group) = group else {
            return Ok(());
        };
        if pinned {
            return Err("pinned tabs cannot be in a group".to_string());
        }
        match self.group(group) {
            Some(g) if g.workspace == workspace => session::may_join(session, g.private),
            Some(_) => Err(format!("group {group} belongs to another workspace")),
            None => Err(format!("no group {group}")),
        }
    }

    /// Moves group `id` with all its tabs to just before `before` (`None`: the end of
    /// the list) in `workspace` (`None`: the group's own). `tabs` lists every tab in
    /// list order; the result is that list after the move (see `move_group`), and the
    /// group then belongs to the target workspace. On error nothing changes.
    pub fn move_group(
        &mut self,
        id: GroupId,
        before: Option<TabId>,
        workspace: Option<WorkspaceId>,
        tabs: &[Placement],
    ) -> Result<Vec<Placement>, String> {
        let group = self.group(id).ok_or_else(|| format!("no group {id}"))?;
        let to = workspace.unwrap_or(group.workspace);
        if !self.has_workspace(to) {
            return Err(format!("no workspace {to}"));
        }
        let moved = move_group(tabs, id, before, to)?;
        self.group_mut(id)?.workspace = to;
        Ok(moved)
    }
}

/// Where a tab is, as the placement rules see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub tab: TabId,
    pub workspace: WorkspaceId,
    pub group: Option<GroupId>,
    pub pinned: bool,
}

/// The tabs `tabs` (every tab, in list order) after moving the tabs of `group`, in their
/// order, to just before `before` (`None`: the end of the list) in workspace `to`.
///
/// A group lands only between blocks: before an ungrouped tab, before another group's
/// first tab or at the end, never among pinned tabs or inside another group (hidden tabs
/// of a collapsed group count). Landing before one of its own tabs changes nothing.
/// Fails when the group has no tabs or `before` is not a tab of `to`.
pub fn move_group(
    tabs: &[Placement],
    group: GroupId,
    before: Option<TabId>,
    to: WorkspaceId,
) -> Result<Vec<Placement>, String> {
    let (mut members, mut rest): (Vec<Placement>, Vec<Placement>) =
        tabs.iter().partition(|t| t.group == Some(group));
    let Some(from) = members.first().map(|t| t.workspace) else {
        return Err(format!("group {group} has no tabs"));
    };
    let at = match before {
        None => rest.len(),
        Some(b) => match rest.iter().position(|t| t.tab == b) {
            Some(i) if rest[i].workspace == to => i,
            Some(_) => return Err(format!("tab {b} is not in workspace {to}")),
            None if members.iter().any(|t| t.tab == b) && from == to => {
                return Ok(tabs.to_vec());
            }
            None if members.iter().any(|t| t.tab == b) => {
                return Err(format!("tab {b} is not in workspace {to}"));
            }
            None => return Err(format!("no tab {b}")),
        },
    };
    for member in &mut members {
        member.workspace = to;
    }
    rest.splice(at..at, members);
    if !tabs::pinned_first(&rest.iter().map(|t| t.pinned).collect::<Vec<_>>()) {
        return Err("pinned tabs stay first".to_string());
    }
    let blocks_ok = [from, to].iter().all(|&w| {
        groups_contiguous(
            &rest
                .iter()
                .filter(|t| t.workspace == w)
                .map(|t| t.group)
                .collect::<Vec<_>>(),
        )
    });
    if !blocks_ok {
        return Err("a group's tabs stay together".to_string());
    }
    Ok(rest)
}

/// The `before` target that puts a tab at the end of a group: the tab that follows the
/// group's last member in `order`, or `None` (end of the list). `members` are the tabs
/// already in the group, in any order; with none, the end of the list.
pub fn group_end(order: &[TabId], members: &[TabId]) -> Option<TabId> {
    let last = order.iter().rposition(|t| members.contains(t))?;
    order.get(last + 1).copied()
}

/// Whether the tabs of each group form one block, given the group of each tab of one
/// workspace in list order. The sidebar draws a group as a header with its tabs below,
/// so moves must keep this.
pub fn groups_contiguous(groups: &[Option<GroupId>]) -> bool {
    let mut closed: Vec<GroupId> = Vec::new();
    let mut current: Option<GroupId> = None;
    for &group in groups {
        if group != current {
            if let Some(previous) = current {
                closed.push(previous);
            }
            if group.is_some_and(|g| closed.contains(&g)) {
                return false;
            }
            current = group;
        }
    }
    true
}

/// The tabs a new group made from several selected tabs takes, given each tab's pinned
/// flag and session in list order: the first tab that is not pinned leads (the group
/// is private when it is, see `Spaces::add_group`), followed by every other unpinned
/// tab that may join a group of the leader's session (see `session::may_join`).
/// Pinned tabs (never in a group) and tabs of other sessions stay where they are.
/// `None` when every tab is pinned.
pub fn new_group_members(tabs: &[(TabId, bool, Session)]) -> Option<(TabId, Vec<TabId>)> {
    let &(leader, _, session) = tabs.iter().find(|(_, pinned, _)| !pinned)?;
    let private = session.private_id();
    let members = tabs
        .iter()
        .filter(|&&(id, pinned, s)| {
            id != leader && !pinned && session::may_join(s, private).is_ok()
        })
        .map(|&(id, _, _)| id)
        .collect();
    Some((leader, members))
}

/// Where a link opened from a tab goes (the "Links opened from a tab" setting). A link
/// always opens in its opener's session (see `session::Open::FromOpener`); this only
/// decides its place in the list and its group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum LinkTabs {
    /// In the opener's group; an opener in no group forms a new one with the link.
    #[default]
    InGroup,
    /// Just after the opener, in its group if it has one.
    NextToOpener,
    /// At the end of the opener's workspace, in no group.
    AtEnd,
}

/// A tab of the opener's window, in list order, as `link_landing` sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed {
    pub tab: TabId,
    pub group: Option<GroupId>,
    pub pinned: bool,
    /// The tab it was opened from as a link, if any.
    pub opener: Option<TabId>,
}

/// Where a link opened from a tab lands (see `link_landing`). `before` is the tab it is
/// placed just before; `None`: the end of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkLanding {
    /// In `group` (`None`: in no group).
    Place {
        group: Option<GroupId>,
        before: Option<TabId>,
    },
    /// In a new group of its own with the opener, which joins it where it is.
    NewGroup { before: Option<TabId> },
}

/// Where a link opened from tab `opener` lands, given `setting`, the tabs of the
/// opener's workspace in list order (the opener among them) and whether one more group
/// may be added (`MAX_GROUPS`).
///
/// - A pinned opener is never grouped, and pinned tabs stay first: the link takes the
///   first place after the pinned tabs (at the end with `AtEnd`), in no group.
/// - Next to the opener means after it and after the links it opened before that still
///   follow it in its group, so links opened one after another keep their order.
/// - `InGroup` with an opener in no group forms a new group of the two; without room
///   for one more group, the link goes next to the opener instead.
/// - An opener missing from `tabs` (it closed meanwhile) sends the link to the end.
pub fn link_landing(
    setting: LinkTabs,
    opener: TabId,
    tabs: &[Listed],
    room_for_group: bool,
) -> LinkLanding {
    let end = LinkLanding::Place {
        group: None,
        before: None,
    };
    let Some(at) = tabs.iter().position(|t| t.tab == opener) else {
        return end;
    };
    let o = tabs[at];
    if setting == LinkTabs::AtEnd {
        return end;
    }
    if o.pinned {
        return LinkLanding::Place {
            group: None,
            before: tabs.iter().find(|t| !t.pinned).map(|t| t.tab),
        };
    }
    // Skip the links the opener opened before, as long as they follow it in its block.
    let run = tabs[at + 1..]
        .iter()
        .take_while(|t| t.opener == Some(opener) && t.group == o.group)
        .count();
    let after_run = tabs.get(at + 1 + run).map(|t| t.tab);
    match (setting, o.group) {
        (LinkTabs::InGroup, None) if room_for_group => LinkLanding::NewGroup {
            before: tabs.get(at + 1).map(|t| t.tab),
        },
        _ => LinkLanding::Place {
            group: o.group,
            before: after_run,
        },
    }
}

/// The name of a group a link forms with its opener: the opener's host without
/// `www.`, cleaned like a typed name; `None` for an address that is not `http(s)`
/// (a new tab page, a file), which names no site.
pub fn site_group_name(opener_url: &str) -> Option<String> {
    let lower = opener_url
        .get(..8)
        .unwrap_or(opener_url)
        .to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return None;
    }
    tabs::workspace_name(crate::navigation::history::host_of(opener_url))
}

/// Whether `name` is the site name (`site_group_name`) of one of `urls`. Plugins that
/// may not see tabs' origins are not told such a group name (see the plugin requests):
/// it would tell them the site of a tab.
pub fn names_a_site<'a>(name: &str, urls: impl IntoIterator<Item = &'a str>) -> bool {
    urls.into_iter()
        .any(|url| site_group_name(url).is_some_and(|site| site.eq_ignore_ascii_case(name)))
}

/// The groups that go with tabs `moved` (in the order they move) to another window,
/// given every tab with its group: those whose tabs all move, one right after another,
/// so they arrive in one block. A group that keeps a tab behind, or whose tabs move
/// apart, stays where it is, and its moved tabs arrive in no group.
pub fn whole_groups(moved: &[TabId], tabs: &[(TabId, Option<GroupId>)]) -> Vec<GroupId> {
    let mut out: Vec<GroupId> = Vec::new();
    for group in tabs
        .iter()
        .filter_map(|&(t, g)| g.filter(|_| moved.contains(&t)))
    {
        if out.contains(&group) {
            continue;
        }
        let members: Vec<TabId> = tabs
            .iter()
            .filter(|&&(_, g)| g == Some(group))
            .map(|&(t, _)| t)
            .collect();
        let at: Vec<usize> = members
            .iter()
            .filter_map(|m| moved.iter().position(|t| t == m))
            .collect();
        let together = at.len() == members.len()
            && at
                .iter()
                .max()
                .zip(at.iter().min())
                .is_some_and(|(hi, lo)| hi - lo + 1 == at.len());
        if together {
            out.push(group);
        }
    }
    out
}

/// Splits a dropped stack (each tab with its session, in the stack's order) into the
/// tabs that land and those that stay where they are: dropped into a group whose tabs
/// share the private session `group` (`Some(None)`: an ordinary group; `None`: no
/// group, where every tab lands), a tab that may not join it (see `session::may_join`)
/// stays, as a group's tabs stay together and the tab cannot land inside it.
pub fn stack_landing(
    stack: &[(TabId, Session)],
    group: Option<Option<PrivateId>>,
) -> (Vec<TabId>, Vec<TabId>) {
    let (lands, stays): (Vec<_>, Vec<_>) = stack
        .iter()
        .partition(|&&(_, s)| group.is_none_or(|private| session::may_join(s, private).is_ok()));
    let ids = |v: Vec<&(TabId, Session)>| v.into_iter().map(|&(id, _)| id).collect();
    (ids(lands), ids(stays))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str) -> SavedWorkspace {
        SavedWorkspace {
            name: name.to_string(),
            icon: Icon::Code,
            color: Color::Red,
            container: None,
            landing: None,
        }
    }

    #[test]
    fn starts_with_one_main_workspace() {
        let spaces = Spaces::default();
        assert_eq!(spaces.workspaces().len(), 1);
        assert_eq!(spaces.workspaces()[0].name, "Main");
        assert!(spaces.groups().is_empty());
    }

    #[test]
    fn restores_saved_workspaces_cleaning_hostile_entries() {
        let long = "x".repeat(200);
        let spaces = Spaces::restore(&[saved("  Work\n\tstuff "), saved("   "), saved(&long)]);
        let names: Vec<&str> = spaces
            .workspaces()
            .iter()
            .map(|w| w.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["Work stuff", &"x".repeat(tabs::MAX_WORKSPACE_NAME)]
        );
        assert_eq!(spaces.workspaces()[0].icon, Icon::Code);
        assert_eq!(spaces.workspaces()[0].color, Color::Red);
        let many: Vec<SavedWorkspace> = (0..100).map(|i| saved(&format!("w{i}"))).collect();
        assert_eq!(Spaces::restore(&many).workspaces().len(), MAX_WORKSPACES);
        assert_eq!(Spaces::restore(&[saved(" ")]).workspaces()[0].name, "Main");
    }

    #[test]
    fn saved_workspaces_round_trip_through_json_and_reject_unknown_fields() {
        let mut spaces = Spaces::default();
        let id = spaces.add_workspace().unwrap();
        spaces.rename_workspace(id, "Reading").unwrap();
        let json = serde_json::to_string(&spaces.saved()).unwrap();
        let back: Vec<SavedWorkspace> = serde_json::from_str(&json).unwrap();
        assert_eq!(Spaces::restore(&back).saved(), spaces.saved());
        let tabs = r#"[{"name":"a","icon":"home","color":"blue","tabs":["https://x"]}]"#;
        assert!(serde_json::from_str::<Vec<SavedWorkspace>>(tabs).is_err());
        assert!(
            serde_json::from_str::<Vec<SavedWorkspace>>(
                r#"[{"name":"a","icon":"rocket","color":"blue"}]"#
            )
            .is_err()
        );
    }

    #[test]
    fn workspaces_keep_their_container_and_lose_it_when_it_is_deleted() {
        let mut bound = saved("Work");
        bound.container = Some(3);
        let mut spaces = Spaces::restore(&[bound, saved("Home")]);
        let (work, home) = (spaces.workspaces()[0].id, spaces.workspaces()[1].id);
        assert_eq!(spaces.container_of(work), Some(3));
        assert_eq!(spaces.container_of(home), None);
        spaces.set_container(home, Some(3)).unwrap();
        assert!(spaces.set_container(99, Some(3)).is_err());
        let json = serde_json::to_string(&spaces.saved()).unwrap();
        let back: Vec<SavedWorkspace> = serde_json::from_str(&json).unwrap();
        assert_eq!(back[1].container, Some(3));
        spaces.forget_container(3);
        assert_eq!(spaces.container_of(work), None);
        assert_eq!(spaces.container_of(home), None);
        // Unbound workspaces are written as before, so older files stay valid.
        assert!(
            !serde_json::to_string(&spaces.saved())
                .unwrap()
                .contains("container")
        );
        assert!(
            serde_json::from_str::<Vec<SavedWorkspace>>(
                r#"[{"name":"a","icon":"home","color":"blue","container":"../x"}]"#
            )
            .is_err()
        );
    }

    #[test]
    fn new_workspaces_take_unused_icons_and_colors_up_to_the_limit() {
        let mut spaces = Spaces::default();
        let id = spaces.add_workspace().unwrap();
        let w = spaces.workspaces().iter().find(|w| w.id == id).unwrap();
        assert_eq!(
            (w.name.as_str(), w.icon, w.color),
            ("Space 2", ICONS[1], COLORS[1])
        );
        while spaces.workspaces().len() < MAX_WORKSPACES {
            spaces.add_workspace().unwrap();
        }
        assert!(spaces.add_workspace().is_err());
    }

    #[test]
    fn the_last_workspace_cannot_be_removed_and_groups_go_with_theirs() {
        let mut spaces = Spaces::default();
        let main = spaces.first();
        assert!(spaces.remove_workspace(main).is_err());
        let other = spaces.add_workspace().unwrap();
        let group = spaces.add_group(other, None).unwrap();
        spaces.remove_workspace(other).unwrap();
        assert!(spaces.group(group).is_none());
        assert!(spaces.remove_workspace(other).is_err());
    }

    #[test]
    fn workspaces_can_be_reordered() {
        let mut spaces = Spaces::default();
        let a = spaces.first();
        let b = spaces.add_workspace().unwrap();
        let c = spaces.add_workspace().unwrap();
        let ids = |s: &Spaces| s.workspaces().iter().map(|w| w.id).collect::<Vec<_>>();
        spaces.move_workspace(c, Some(a)).unwrap();
        assert_eq!(ids(&spaces), vec![c, a, b]);
        spaces.move_workspace(c, None).unwrap();
        assert_eq!(ids(&spaces), vec![a, b, c]);
        spaces.move_workspace(b, Some(b)).unwrap();
        assert_eq!(ids(&spaces), vec![a, b, c]);
        assert!(spaces.move_workspace(a, Some(99)).is_err());
        assert!(spaces.move_workspace(99, None).is_err());
        assert_eq!(ids(&spaces), vec![a, b, c]);
    }

    #[test]
    fn groups_get_distinct_colors_and_clean_names() {
        let mut spaces = Spaces::default();
        let w = spaces.first();
        let g1 = spaces.add_group(w, None).unwrap();
        let g2 = spaces.add_group(w, None).unwrap();
        assert_ne!(
            spaces.group(g1).unwrap().color,
            spaces.group(g2).unwrap().color
        );
        spaces.rename_group(g1, " Research\u{7}  papers ").unwrap();
        assert_eq!(spaces.group(g1).unwrap().name, "Research papers");
        assert!(spaces.rename_group(g1, "\n").is_err());
        spaces.collapse_group(g1, true).unwrap();
        assert!(spaces.group(g1).unwrap().collapsed);
        assert!(spaces.add_group(99, None).is_err());
    }

    #[test]
    fn empty_groups_are_pruned() {
        let mut spaces = Spaces::default();
        let w = spaces.first();
        let kept = spaces.add_group(w, None).unwrap();
        let empty = spaces.add_group(w, None).unwrap();
        spaces.prune_groups(|g| g == kept);
        assert!(spaces.group(kept).is_some());
        assert!(spaces.group(empty).is_none());
    }

    #[test]
    fn placement_rules() {
        let normal = Session::Default;
        let mut spaces = Spaces::default();
        let a = spaces.first();
        let b = spaces.add_workspace().unwrap();
        let ga = spaces.add_group(a, None).unwrap();
        assert!(spaces.check_placement(a, None, true, normal).is_ok());
        assert!(spaces.check_placement(a, Some(ga), false, normal).is_ok());
        assert!(
            spaces.check_placement(a, Some(ga), true, normal).is_err(),
            "pinned"
        );
        assert!(
            spaces.check_placement(b, Some(ga), false, normal).is_err(),
            "other workspace"
        );
        assert!(spaces.check_placement(a, Some(99), false, normal).is_err());
        assert!(spaces.check_placement(99, None, false, normal).is_err());
    }

    #[test]
    fn private_groups_take_only_tabs_of_their_session() {
        let mut spaces = Spaces::default();
        let w = spaces.first();
        let private = spaces.add_group(w, Some(7)).unwrap();
        let ordinary = spaces.add_group(w, None).unwrap();
        assert_eq!(spaces.group(private).unwrap().private, Some(7));
        assert_eq!(spaces.group(private).unwrap().name, "Private");
        let own = Session::Private { id: 7 };
        let other = Session::Private { id: 8 };
        assert!(spaces.check_placement(w, Some(private), false, own).is_ok());
        assert!(
            spaces
                .check_placement(w, Some(private), false, other)
                .is_err()
        );
        assert!(
            spaces
                .check_placement(w, Some(private), false, Session::Default)
                .is_err()
        );
        assert!(
            spaces
                .check_placement(w, Some(ordinary), false, own)
                .is_err()
        );
        // Out of any group, every session is fine.
        assert!(spaces.check_placement(w, None, false, own).is_ok());
    }

    #[test]
    fn group_end_follows_the_last_member() {
        let order = [1, 2, 3, 4, 5];
        assert_eq!(group_end(&order, &[2, 3]), Some(4));
        assert_eq!(group_end(&order, &[3, 2]), Some(4));
        assert_eq!(group_end(&order, &[5]), None);
        assert_eq!(group_end(&order, &[]), None);
    }

    /// Workspaces `a` and `b` (and an empty `c`), groups `g1` and `g2` in `a`, and tabs:
    /// 1 pinned, 2, 3 and 4 in g1, 5, 6 and 7 in g2 (all in `a`), then 8 in `b`.
    struct Fixture {
        spaces: Spaces,
        a: WorkspaceId,
        b: WorkspaceId,
        c: WorkspaceId,
        g1: GroupId,
        g2: GroupId,
        tabs: Vec<Placement>,
    }

    fn fixture() -> Fixture {
        let mut spaces = Spaces::default();
        let a = spaces.first();
        let b = spaces.add_workspace().unwrap();
        let c = spaces.add_workspace().unwrap();
        let g1 = spaces.add_group(a, None).unwrap();
        let g2 = spaces.add_group(a, None).unwrap();
        let tab = |tab, workspace, group, pinned| Placement {
            tab,
            workspace,
            group,
            pinned,
        };
        let tabs = vec![
            tab(1, a, None, true),
            tab(2, a, None, false),
            tab(3, a, Some(g1), false),
            tab(4, a, Some(g1), false),
            tab(5, a, None, false),
            tab(6, a, Some(g2), false),
            tab(7, a, Some(g2), false),
            tab(8, b, None, false),
        ];
        Fixture {
            spaces,
            a,
            b,
            c,
            g1,
            g2,
            tabs,
        }
    }

    fn order(tabs: &[Placement]) -> Vec<TabId> {
        tabs.iter().map(|t| t.tab).collect()
    }

    #[test]
    fn a_group_moves_to_the_start_after_the_pinned_tabs() {
        let f = fixture();
        let moved = move_group(&f.tabs, f.g2, Some(2), f.a).unwrap();
        assert_eq!(order(&moved), vec![1, 6, 7, 2, 3, 4, 5, 8]);
        assert!(move_group(&f.tabs, f.g2, Some(1), f.a).is_err(), "pinned");
    }

    #[test]
    fn a_group_moves_to_the_end_of_the_list() {
        let f = fixture();
        let moved = move_group(&f.tabs, f.g1, None, f.a).unwrap();
        assert_eq!(order(&moved), vec![1, 2, 5, 6, 7, 8, 3, 4]);
        assert!(
            moved
                .iter()
                .all(|t| t.workspace == f.tabs[t.tab as usize - 1].workspace)
        );
    }

    #[test]
    fn a_group_lands_between_ungrouped_tabs_or_just_before_another_group() {
        let f = fixture();
        let moved = move_group(&f.tabs, f.g1, Some(6), f.a).unwrap();
        assert_eq!(order(&moved), vec![1, 2, 5, 3, 4, 6, 7, 8]);
        let moved = move_group(&f.tabs, f.g2, Some(3), f.a).unwrap();
        assert_eq!(order(&moved), vec![1, 2, 6, 7, 3, 4, 5, 8]);
        let moved = move_group(&f.tabs, f.g2, Some(5), f.a).unwrap();
        assert_eq!(order(&moved), vec![1, 2, 3, 4, 6, 7, 5, 8]);
    }

    #[test]
    fn a_group_never_lands_inside_another_even_a_collapsed_one() {
        let mut f = fixture();
        assert!(move_group(&f.tabs, f.g2, Some(4), f.a).is_err());
        // Collapsed, g1 shows one row, but its hidden tab 4 still splits it.
        f.spaces.collapse_group(f.g1, true).unwrap();
        let before = f.spaces.clone();
        assert!(f.spaces.move_group(f.g2, Some(4), None, &f.tabs).is_err());
        assert_eq!(f.spaces, before, "nothing changes on error");
    }

    #[test]
    fn landing_on_itself_changes_nothing() {
        let f = fixture();
        for target in [Some(3), Some(4), Some(5)] {
            let moved = move_group(&f.tabs, f.g1, target, f.a).unwrap();
            assert_eq!(moved, f.tabs, "before {target:?}");
        }
        // Already last in `a`: the order of `a` stays (the list's end is after `b`'s tab).
        let moved = move_group(&f.tabs, f.g2, None, f.a).unwrap();
        assert_eq!(order(&moved), vec![1, 2, 3, 4, 5, 8, 6, 7]);
    }

    #[test]
    fn a_group_moves_to_another_workspace_even_an_empty_one() {
        let mut f = fixture();
        let moved = f.spaces.move_group(f.g1, None, Some(f.c), &f.tabs).unwrap();
        assert_eq!(order(&moved), vec![1, 2, 5, 6, 7, 8, 3, 4]);
        assert!(
            moved[6..]
                .iter()
                .all(|t| t.workspace == f.c && t.group == Some(f.g1))
        );
        assert_eq!(f.spaces.group(f.g1).unwrap().workspace, f.c);
        // Before a tab of another workspace that holds tabs.
        let moved = f
            .spaces
            .move_group(f.g2, Some(8), Some(f.b), &f.tabs)
            .unwrap();
        assert_eq!(order(&moved), vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(moved[5..7].iter().all(|t| t.workspace == f.b));
        assert_eq!(f.spaces.group(f.g2).unwrap().workspace, f.b);
    }

    #[test]
    fn a_collapsed_group_stays_collapsed_and_takes_its_hidden_tabs() {
        let mut f = fixture();
        f.spaces.collapse_group(f.g2, true).unwrap();
        let moved = f.spaces.move_group(f.g2, None, Some(f.b), &f.tabs).unwrap();
        let members: Vec<&Placement> = moved.iter().filter(|t| t.group == Some(f.g2)).collect();
        assert_eq!(
            members.iter().map(|t| t.tab).collect::<Vec<_>>(),
            vec![6, 7]
        );
        assert!(members.iter().all(|t| t.workspace == f.b));
        assert!(f.spaces.group(f.g2).unwrap().collapsed);
    }

    #[test]
    fn group_moves_with_unknown_or_foreign_targets_are_refused() {
        let mut f = fixture();
        let before = f.spaces.clone();
        let tabs = f.tabs.clone();
        assert!(f.spaces.move_group(99, None, None, &tabs).is_err(), "group");
        assert!(
            f.spaces.move_group(f.g1, None, Some(99), &tabs).is_err(),
            "workspace"
        );
        assert!(
            f.spaces.move_group(f.g1, Some(99), None, &tabs).is_err(),
            "tab"
        );
        assert!(
            f.spaces.move_group(f.g1, Some(8), None, &tabs).is_err(),
            "tab of b"
        );
        assert!(
            f.spaces
                .move_group(f.g1, Some(2), Some(f.b), &tabs)
                .is_err(),
            "tab of a"
        );
        assert!(
            f.spaces
                .move_group(f.g1, Some(3), Some(f.b), &tabs)
                .is_err(),
            "own tab, b"
        );
        let empty = f.spaces.add_group(f.a, None).unwrap();
        assert!(
            f.spaces.move_group(empty, None, None, &tabs).is_err(),
            "no tabs"
        );
        f.spaces.remove_group(empty).unwrap();
        assert_eq!(f.spaces.groups(), before.groups());
    }

    #[test]
    fn groups_must_stay_in_one_block() {
        let g = Some;
        assert!(groups_contiguous(&[]));
        assert!(groups_contiguous(&[None, g(1), g(1), None, g(2), None]));
        assert!(groups_contiguous(&[g(1), g(2), g(2), g(3)]));
        assert!(!groups_contiguous(&[g(1), None, g(1)]));
        assert!(!groups_contiguous(&[g(1), g(2), g(1)]));
    }

    #[test]
    fn a_group_of_selected_tabs_leaves_pinned_tabs_and_other_sessions_out() {
        let normal = Session::Default;
        let container = Session::Container { id: 3 };
        let own = Session::Private { id: 7 };
        let other = Session::Private { id: 8 };
        // An ordinary group takes default and container tabs, not private ones.
        assert_eq!(
            new_group_members(&[
                (1, true, normal),
                (2, false, normal),
                (3, false, own),
                (4, false, container)
            ]),
            Some((2, vec![4]))
        );
        // Led by a private tab, the group is private: only tabs of its session join.
        assert_eq!(
            new_group_members(&[
                (1, false, own),
                (2, false, normal),
                (3, false, other),
                (4, false, own)
            ]),
            Some((1, vec![4]))
        );
        assert_eq!(
            new_group_members(&[(1, true, normal), (2, true, own)]),
            None
        );
    }

    /// Tabs of a window in list order: (id, group, pinned, opener).
    fn listed(tabs: &[(TabId, Option<GroupId>, bool, Option<TabId>)]) -> Vec<Listed> {
        tabs.iter()
            .map(|&(tab, group, pinned, opener)| Listed {
                tab,
                group,
                pinned,
                opener,
            })
            .collect()
    }

    fn place(group: Option<GroupId>, before: Option<TabId>) -> LinkLanding {
        LinkLanding::Place { group, before }
    }

    /// 1 pinned, 2 ungrouped, 3 and 4 in group 9, 5 ungrouped.
    fn window() -> Vec<Listed> {
        listed(&[
            (1, None, true, None),
            (2, None, false, None),
            (3, Some(9), false, None),
            (4, Some(9), false, None),
            (5, None, false, None),
        ])
    }

    #[test]
    fn a_link_from_a_grouped_tab_joins_its_group_right_after_it() {
        let tabs = window();
        assert_eq!(
            link_landing(LinkTabs::InGroup, 3, &tabs, true),
            place(Some(9), Some(4))
        );
        // The group's last tab: the link closes the group, before the next block.
        assert_eq!(
            link_landing(LinkTabs::InGroup, 4, &tabs, true),
            place(Some(9), Some(5))
        );
        // Next to it, a grouped opener's link is in its group too (groups stay whole).
        assert_eq!(
            link_landing(LinkTabs::NextToOpener, 3, &tabs, true),
            place(Some(9), Some(4))
        );
        // Without room for another group nothing changes: no group is made.
        assert_eq!(
            link_landing(LinkTabs::InGroup, 3, &tabs, false),
            place(Some(9), Some(4))
        );
    }

    #[test]
    fn a_link_from_a_tab_in_no_group_forms_a_group_with_it_by_default() {
        let tabs = window();
        assert_eq!(
            link_landing(LinkTabs::InGroup, 2, &tabs, true),
            LinkLanding::NewGroup { before: Some(3) }
        );
        assert_eq!(
            link_landing(LinkTabs::InGroup, 5, &tabs, true),
            LinkLanding::NewGroup { before: None }
        );
        // At the group limit the link goes next to the opener, in no group.
        assert_eq!(
            link_landing(LinkTabs::InGroup, 2, &tabs, false),
            place(None, Some(3))
        );
    }

    #[test]
    fn next_to_the_opener_and_at_the_end_never_form_a_group() {
        let tabs = window();
        assert_eq!(
            link_landing(LinkTabs::NextToOpener, 2, &tabs, true),
            place(None, Some(3))
        );
        assert_eq!(
            link_landing(LinkTabs::NextToOpener, 5, &tabs, true),
            place(None, None)
        );
        for opener in [1, 2, 3, 4, 5] {
            assert_eq!(
                link_landing(LinkTabs::AtEnd, opener, &tabs, true),
                place(None, None),
                "opener {opener}"
            );
        }
    }

    #[test]
    fn a_pinned_tab_is_never_grouped_and_its_links_lead_the_unpinned_tabs() {
        let tabs = window();
        for setting in [LinkTabs::InGroup, LinkTabs::NextToOpener] {
            assert_eq!(
                link_landing(setting, 1, &tabs, true),
                place(None, Some(2)),
                "{setting:?}"
            );
        }
        let only_pinned = listed(&[(1, None, true, None), (2, None, true, None)]);
        assert_eq!(
            link_landing(LinkTabs::InGroup, 2, &only_pinned, true),
            place(None, None)
        );
    }

    #[test]
    fn links_opened_one_after_another_keep_their_order() {
        // 2 opened 6 and 7 before, which follow it; 8 was opened by another tab.
        let tabs = listed(&[
            (2, Some(9), false, None),
            (6, Some(9), false, Some(2)),
            (7, Some(9), false, Some(2)),
            (8, Some(9), false, Some(3)),
            (5, None, false, Some(2)),
        ]);
        assert_eq!(
            link_landing(LinkTabs::InGroup, 2, &tabs, true),
            place(Some(9), Some(8))
        );
        // A link that left the opener's group no longer counts (5 is in no group).
        let tabs = listed(&[
            (2, Some(9), false, None),
            (6, Some(9), false, Some(2)),
            (5, None, false, Some(2)),
        ]);
        assert_eq!(
            link_landing(LinkTabs::NextToOpener, 2, &tabs, true),
            place(Some(9), Some(5))
        );
        // A new group takes only the opener and the new link, right after the opener.
        let tabs = listed(&[(2, None, false, None), (6, None, false, Some(2))]);
        assert_eq!(
            link_landing(LinkTabs::InGroup, 2, &tabs, true),
            LinkLanding::NewGroup { before: Some(6) }
        );
    }

    #[test]
    fn a_link_whose_opener_closed_goes_to_the_end() {
        assert_eq!(
            link_landing(LinkTabs::InGroup, 42, &window(), true),
            place(None, None)
        );
    }

    #[test]
    fn a_group_formed_by_a_link_is_named_after_the_opener_site() {
        let name = site_group_name;
        assert_eq!(
            name("https://www.example.org:8443/a?b#c"),
            Some("example.org".into())
        );
        assert_eq!(
            name("HTTP://user:pw@Docs.Example.com/x"),
            Some("Docs.Example.com".into())
        );
        assert_eq!(name("about:blank"), None);
        assert_eq!(name("file:///home/me/a.html"), None);
        assert_eq!(name("data:text/html,hi"), None);
        assert_eq!(name("https://"), None, "no host");
        let long = format!("https://{}.example/", "a".repeat(80));
        assert_eq!(
            name(&long).map(|n| n.chars().count()),
            Some(tabs::MAX_WORKSPACE_NAME)
        );
    }

    #[test]
    fn a_group_name_that_names_a_tab_site_is_recognised() {
        let urls = ["https://www.example.org/a", "about:blank"];
        assert!(names_a_site("example.org", urls));
        assert!(names_a_site("EXAMPLE.org", urls));
        assert!(!names_a_site("Research", urls));
        assert!(!names_a_site("about", urls));
        assert!(!names_a_site("example.org", []));
    }

    #[test]
    fn a_group_goes_to_another_window_only_with_all_its_tabs_together() {
        // Group 9: tabs 2 and 3; group 8: tabs 5 and 6; 4 in no group.
        let tabs = [
            (2, Some(9)),
            (3, Some(9)),
            (4, None),
            (5, Some(8)),
            (6, Some(8)),
        ];
        assert_eq!(whole_groups(&[2, 3], &tabs), vec![9]);
        assert_eq!(
            whole_groups(&[3, 2, 4], &tabs),
            vec![9],
            "any order, one block"
        );
        assert_eq!(whole_groups(&[2, 3, 5, 6], &tabs), vec![9, 8]);
        assert!(whole_groups(&[2], &tabs).is_empty(), "a tab stays behind");
        assert!(whole_groups(&[2, 4, 3], &tabs).is_empty(), "apart");
        assert!(whole_groups(&[4], &tabs).is_empty());
        assert!(whole_groups(&[], &tabs).is_empty());
    }

    #[test]
    fn tabs_that_may_not_join_the_group_a_stack_lands_in_stay() {
        let normal = Session::Default;
        let own = Session::Private { id: 7 };
        let other = Session::Private { id: 8 };
        let stack = [(5, own), (2, normal), (9, other), (4, own)];
        assert_eq!(
            stack_landing(&stack, None),
            (vec![5, 2, 9, 4], vec![]),
            "no group"
        );
        assert_eq!(
            stack_landing(&stack, Some(None)),
            (vec![2], vec![5, 9, 4]),
            "ordinary group"
        );
        assert_eq!(
            stack_landing(&stack, Some(Some(7))),
            (vec![5, 4], vec![2, 9]),
            "private group"
        );
    }
}
