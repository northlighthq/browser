//! Workspaces and tab groups: which tabs the sidebar shows together.
//!
//! The tab order lives in `TabList` and each tab entry records its workspace and group;
//! this module keeps the workspaces and groups themselves, the rules for where a tab may
//! go, and the validation of the workspaces kept in `settings.json`, which is a profile
//! file and therefore external input. Groups are not kept between sessions: they only
//! exist through their tabs, and tabs are browsing data (see ADR 0003).

use crate::session::{self, ContainerId, PrivateId, Session};
use crate::tabs::{self, TabId};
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
#[serde(deny_unknown_fields)]
pub struct SavedWorkspace {
    pub name: String,
    pub icon: Icon,
    pub color: Color,
    /// See `Workspace::container`; checked against the containers by
    /// `settings::Settings::sanitized`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<ContainerId>,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str) -> SavedWorkspace {
        SavedWorkspace {
            name: name.to_string(),
            icon: Icon::Code,
            color: Color::Red,
            container: None,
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

    #[test]
    fn groups_must_stay_in_one_block() {
        let g = Some;
        assert!(groups_contiguous(&[]));
        assert!(groups_contiguous(&[None, g(1), g(1), None, g(2), None]));
        assert!(groups_contiguous(&[g(1), g(2), g(2), g(3)]));
        assert!(!groups_contiguous(&[g(1), None, g(1)]));
        assert!(!groups_contiguous(&[g(1), g(2), g(1)]));
    }
}
