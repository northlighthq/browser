//! Widgets: the placement catalog with its size contracts and limits, widget files
//! (`docs/plugins/widgets.md`, sections 1.1 to 3), and the placed copies the user
//! arranged.
//!
//! A widget file comes from a plugin, so it is parsed strictly: unknown fields are
//! refused, every placement must be in the catalog with sizes from its contract, and
//! every layout is checked by `layout::validate` before the browser keeps it. Placed
//! copies are a preference kept in the settings file, which other programs can write:
//! they are checked again on load, and copies of a plugin that is loaded but no longer
//! declares the widget, placement or size are dropped with a warning. Copies of plugins
//! that are not loaded are kept as they are, so a session without a plugin does not
//! forget where its widgets were.

use crate::components::safe_text;
use crate::layout::{self, WidgetNode};
use ipc::delivery::SizeClass;
use package::path::{FileKind, PackagePath};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Longest widget title, in characters.
pub const MAX_TITLE: usize = 48;
/// Most placed copies in all, over every plugin: a bound on what the settings file may
/// make the browser draw.
pub const MAX_PLACED: usize = 64;

/// A place in the window that can hold widgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacementSpec {
    pub name: &'static str,
    /// The sizes it accepts.
    pub sizes: &'static [SizeClass],
    /// Most copies of one plugin.
    pub per_plugin: usize,
    /// Most copies of all plugins together.
    pub total: usize,
    /// The browser draws it today. Widget files may name any placement of the catalog;
    /// the others are kept for when they are drawn and never offered.
    pub drawn: bool,
}

use SizeClass as S;

/// The catalog (widgets, section 3). Renaming or removing an entry is an `api` change.
pub const PLACEMENTS: &[PlacementSpec] = &[
    PlacementSpec {
        name: "titlebar.leading",
        sizes: &[S::Icon, S::Chip],
        per_plugin: 1,
        total: 3,
        drawn: true,
    },
    PlacementSpec {
        name: "titlebar.center",
        sizes: &[S::Chip],
        per_plugin: 1,
        total: 1,
        drawn: false,
    },
    PlacementSpec {
        name: "titlebar.trailing",
        sizes: &[S::Icon, S::Chip],
        per_plugin: 2,
        total: 6,
        drawn: true,
    },
    PlacementSpec {
        name: "sidebar.top",
        sizes: &[S::Small, S::Medium, S::Large],
        per_plugin: 3,
        total: 8,
        drawn: true,
    },
    PlacementSpec {
        name: "sidebar.between",
        sizes: &[S::Row, S::Small],
        per_plugin: 1,
        total: 3,
        drawn: false,
    },
    PlacementSpec {
        name: "sidebar.bottom",
        sizes: &[S::Row, S::Small, S::Medium, S::Large],
        per_plugin: 3,
        total: 8,
        drawn: true,
    },
    PlacementSpec {
        name: "sidebar.panel",
        sizes: &[S::Panel],
        per_plugin: 1,
        total: 1,
        drawn: false,
    },
    PlacementSpec {
        name: "sidebar.compact",
        sizes: &[S::Icon],
        per_plugin: 2,
        total: 6,
        drawn: true,
    },
    PlacementSpec {
        name: "footer",
        sizes: &[S::Icon],
        per_plugin: 2,
        total: 4,
        drawn: true,
    },
    // Shown one at a time, rotating; the total bounds the rotation.
    PlacementSpec {
        name: "status",
        sizes: &[S::Row],
        per_plugin: 1,
        total: 8,
        drawn: true,
    },
    PlacementSpec {
        name: "tab.accessory",
        sizes: &[S::Icon],
        per_plugin: 1,
        total: 2,
        drawn: false,
    },
    PlacementSpec {
        name: "group.header",
        sizes: &[S::Icon],
        per_plugin: 1,
        total: 2,
        drawn: false,
    },
    PlacementSpec {
        name: "workspace.switcher",
        sizes: &[S::Icon],
        per_plugin: 1,
        total: 2,
        drawn: false,
    },
    PlacementSpec {
        name: "omnibox.leading",
        sizes: &[S::Icon],
        per_plugin: 1,
        total: 1,
        drawn: false,
    },
    PlacementSpec {
        name: "omnibox.trailing",
        sizes: &[S::Icon, S::Chip],
        per_plugin: 2,
        total: 2,
        drawn: false,
    },
    PlacementSpec {
        name: "newtab.grid",
        sizes: &[S::Grid1x1, S::Grid2x1, S::Grid2x2],
        per_plugin: 4,
        total: 12,
        drawn: true,
    },
    // The whole new tab page of the plugin that replaces it (ADR 0032): never placed
    // by the user, whose consent to the `new_tab_page` piece decides which plugin
    // draws it (`shell::plugin_widgets`).
    PlacementSpec {
        name: "newtab.page",
        sizes: &[S::Page],
        per_plugin: 1,
        total: 1,
        drawn: false,
    },
    PlacementSpec {
        name: "settings.section",
        sizes: &[S::Small, S::Medium, S::Large],
        per_plugin: 2,
        total: 2,
        drawn: false,
    },
    PlacementSpec {
        name: "menu.header",
        sizes: &[S::Row],
        per_plugin: 1,
        total: 1,
        drawn: false,
    },
    PlacementSpec {
        name: "downloads.sheet",
        sizes: &[S::Row, S::Icon],
        per_plugin: 1,
        total: 4,
        drawn: false,
    },
    PlacementSpec {
        name: "page.floating",
        sizes: &[S::FloatSmall, S::FloatMedium],
        per_plugin: 1,
        total: 1,
        drawn: false,
    },
    PlacementSpec {
        name: "dock.panel",
        sizes: &[S::Panel],
        per_plugin: 1,
        total: 4,
        drawn: false,
    },
];

/// The catalog entry named `name`.
pub fn placement(name: &str) -> Option<&'static PlacementSpec> {
    PLACEMENTS.iter().find(|p| p.name == name)
}

/// A size's name as widget files write it (`s`, `chip`, `1x1`).
pub fn size_name(size: SizeClass) -> &'static str {
    match size {
        S::Icon => "icon",
        S::Chip => "chip",
        S::Row => "row",
        S::Small => "s",
        S::Medium => "m",
        S::Large => "l",
        S::Panel => "panel",
        S::Grid1x1 => "1x1",
        S::Grid2x1 => "2x1",
        S::Grid2x2 => "2x2",
        S::FloatSmall => "float-s",
        S::FloatMedium => "float-m",
        S::Page => "page",
    }
}

fn size_named(name: &str) -> Option<SizeClass> {
    serde_json::from_value(serde_json::Value::String(name.to_string())).ok()
}

/// A parsed widget file.
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetFile {
    pub id: String,
    pub title: String,
    /// Placements and the sizes the widget supports in each, in the file's order.
    pub placements: Vec<(String, Vec<SizeClass>)>,
    pub default_placement: Option<(String, SizeClass)>,
    /// One tree per size. A widget without logic has one for every size it declares; a
    /// logic widget may have some, shown until its logic renders.
    pub layouts: Vec<(SizeClass, WidgetNode)>,
    pub data: Option<String>,
    pub config: Option<String>,
    pub logic: bool,
    pub multiple: bool,
    pub pause_when_hidden: bool,
}

impl WidgetFile {
    /// The sizes it supports in `placement`; empty when it does not go there.
    pub fn sizes_in(&self, placement: &str) -> &[SizeClass] {
        self.placements
            .iter()
            .find(|(p, _)| p == placement)
            .map_or(&[], |(_, sizes)| sizes.as_slice())
    }

    /// The layout for `size`, if the file has one.
    pub fn layout(&self, size: SizeClass) -> Option<&WidgetNode> {
        self.layouts
            .iter()
            .find(|(s, _)| *s == size)
            .map(|(_, tree)| tree)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWidget {
    id: String,
    title: String,
    placements: BTreeMap<String, RawSizes>,
    #[serde(default)]
    default_placement: Option<RawDefault>,
    #[serde(default)]
    layouts: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    config: Option<String>,
    #[serde(default)]
    logic: bool,
    #[serde(default)]
    multiple: bool,
    #[serde(default)]
    pause_when_hidden: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSizes {
    sizes: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDefault {
    placement: String,
    size: String,
}

/// What a widget file is checked against: the manifest's contribution that names it.
pub struct Declared<'a> {
    /// The id the manifest gives the widget.
    pub id: &'a str,
    /// The manifest has a logic module.
    pub has_logic: bool,
    /// The manifest's data source ids.
    pub data_sources: &'a [String],
}

/// Parses a widget file. The error names the field and what is wrong; it never repeats
/// a value of the file but the names the catalog knows.
pub fn parse(bytes: &[u8], declared: &Declared) -> Result<WidgetFile, String> {
    let raw: RawWidget =
        serde_json::from_slice(bytes).map_err(|e| format!("not a widget file: {e}"))?;
    if raw.id != declared.id {
        return Err("id: differs from the id the manifest gives the widget".to_string());
    }
    let title_len = raw.title.chars().count();
    if title_len == 0
        || title_len > MAX_TITLE
        || !safe_text(&raw.title)
        || raw.title.trim() != raw.title
    {
        return Err(format!(
            "title: is not plain text of 1 to {MAX_TITLE} characters"
        ));
    }
    if raw.placements.is_empty() {
        return Err("placements: names none".to_string());
    }
    let mut placements = Vec::new();
    let mut declared_sizes: BTreeSet<&'static str> = BTreeSet::new();
    for (name, sizes) in &raw.placements {
        let spec = placement(name).ok_or_else(|| {
            "placements: names a placement that is not in the catalog".to_string()
        })?;
        if sizes.sizes.is_empty() {
            return Err(format!("placements.{}: lists no size", spec.name));
        }
        let mut parsed = Vec::new();
        for size in &sizes.sizes {
            let size = size_named(size)
                .filter(|s| spec.sizes.contains(s))
                .ok_or_else(|| {
                    format!(
                        "placements.{}: a size it does not take (it takes {})",
                        spec.name,
                        spec.sizes
                            .iter()
                            .map(|s| size_name(*s))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
            if parsed.contains(&size) {
                return Err(format!("placements.{}: a size listed twice", spec.name));
            }
            declared_sizes.insert(size_name(size));
            parsed.push(size);
        }
        placements.push((spec.name.to_string(), parsed));
    }
    let default_placement = match &raw.default_placement {
        None => None,
        Some(d) => {
            let size = size_named(&d.size);
            let found = placements
                .iter()
                .find(|(p, _)| *p == d.placement)
                .and_then(|(p, sizes)| size.filter(|s| sizes.contains(s)).map(|s| (p.clone(), s)));
            Some(found.ok_or(
                "default_placement: not a placement and size the widget declares".to_string(),
            )?)
        }
    };
    let mut layouts = Vec::new();
    for (size, tree) in &raw.layouts {
        let parsed = size_named(size)
            .filter(|s| declared_sizes.contains(size_name(*s)))
            .ok_or("layouts: a layout for a size the widget does not declare")?;
        let node: WidgetNode = serde_json::from_value(tree.clone())
            .map_err(|e| format!("layouts.{}: {e}", size_name(parsed)))?;
        layout::validate(&node).map_err(|e| format!("layouts.{}: {e}", size_name(parsed)))?;
        if is_new_tab_size(parsed) && has_control(&node) {
            return Err(format!(
                "layouts.{}: has a control, and the new tab page has none",
                size_name(parsed)
            ));
        }
        layouts.push((parsed, node));
    }
    if !raw.logic {
        if let Some(missing) = declared_sizes
            .iter()
            .find(|s| !layouts.iter().any(|(l, _)| size_name(*l) == **s))
        {
            return Err(format!(
                "layouts: no layout for size {missing}, which a widget without logic needs"
            ));
        }
    } else if !declared.has_logic {
        return Err("logic: the manifest has no logic module".to_string());
    }
    if let Some(data) = &raw.data
        && !declared.data_sources.contains(data)
    {
        return Err("data: not a data source of the manifest".to_string());
    }
    if let Some(config) = &raw.config {
        PackagePath::parse(config, FileKind::Json).map_err(|e| format!("config: {e}"))?;
    }
    Ok(WidgetFile {
        id: raw.id,
        title: raw.title,
        placements,
        default_placement,
        layouts,
        data: raw.data,
        config: raw.config,
        logic: raw.logic,
        multiple: raw.multiple,
        pause_when_hidden: raw.pause_when_hidden,
    })
}

/// The sizes of the new tab page, which is HTML without script: controls cannot work
/// there (`newtab`).
pub fn is_new_tab_size(size: SizeClass) -> bool {
    matches!(size, S::Grid1x1 | S::Grid2x1 | S::Grid2x2 | S::Page)
}

/// Whether `node` or anything under it, in either branch of a `when`, is a control.
fn has_control(node: &WidgetNode) -> bool {
    match node {
        WidgetNode::Toggle { .. }
        | WidgetNode::Button { .. }
        | WidgetNode::Select { .. }
        | WidgetNode::TextInput { .. } => true,
        WidgetNode::Stack { children, .. }
        | WidgetNode::Grid { children, .. }
        | WidgetNode::ListItem { children, .. } => children.iter().any(has_control),
        WidgetNode::List { items } => items.iter().any(has_control),
        WidgetNode::When {
            then, otherwise, ..
        } => has_control(then) || otherwise.as_deref().is_some_and(has_control),
        WidgetNode::Each { item, .. } => has_control(item),
        _ => false,
    }
}

/// A placed copy of a widget, as the settings keep it. The order of copies in one
/// placement is their order in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    pub plugin: String,
    pub widget: String,
    /// Random, chosen by the browser; names the copy in deliveries
    /// (`ipc::names::InstanceKey`).
    pub instance_key: String,
    pub placement: String,
    pub size: SizeClass,
}

/// Whether `placed` (new, or moved from where it was) may go where it says, among
/// `others` (every other placed copy): the widget declares the placement and size, the
/// browser draws the placement, its limits per plugin and in total hold, and a widget
/// that is not `multiple` has no other copy. The error says why, for the user.
pub fn check_place(others: &[Placed], placed: &Placed, widget: &WidgetFile) -> Result<(), String> {
    let spec = placement(&placed.placement)
        .ok_or_else(|| format!("{} is not a place for widgets", placed.placement))?;
    if !spec.drawn {
        return Err(format!("{} does not show widgets yet", spec.name));
    }
    if !widget.sizes_in(spec.name).contains(&placed.size) {
        return Err(format!(
            "{} does not go in {} at size {}",
            widget.title,
            spec.name,
            size_name(placed.size)
        ));
    }
    if ipc::names::InstanceKey::new(placed.instance_key.clone()).is_err() {
        return Err("the copy's key is not an instance key".to_string());
    }
    let others: Vec<&Placed> = others
        .iter()
        .filter(|p| !(p.plugin == placed.plugin && p.instance_key == placed.instance_key))
        .collect();
    if !widget.multiple
        && others
            .iter()
            .any(|p| p.plugin == placed.plugin && p.widget == placed.widget)
    {
        return Err(format!("{} can be placed once", widget.title));
    }
    let here: Vec<&&Placed> = others.iter().filter(|p| p.placement == spec.name).collect();
    if here.len() >= spec.total {
        return Err(format!("{} is full ({} widgets)", spec.name, spec.total));
    }
    if here.iter().filter(|p| p.plugin == placed.plugin).count() >= spec.per_plugin {
        return Err(format!(
            "{} holds at most {} of one plugin's widgets",
            spec.name, spec.per_plugin
        ));
    }
    if others.len() >= MAX_PLACED {
        return Err(format!("at most {MAX_PLACED} widgets can be placed"));
    }
    Ok(())
}

/// Checks the copies read from the settings against the widgets of the plugins loaded
/// now (`loaded`: plugin id to its widget files). Copies of a loaded plugin that do not
/// fit (unknown widget, placement or size, over a limit, a key used twice) are dropped
/// with a warning each; copies of plugins not loaded are kept unchecked, but for their
/// keys.
pub fn restore(
    stored: &[Placed],
    loaded: &BTreeMap<String, Vec<WidgetFile>>,
) -> (Vec<Placed>, Vec<String>) {
    let mut kept: Vec<Placed> = Vec::new();
    let mut warnings = Vec::new();
    for copy in stored {
        let duplicate = kept
            .iter()
            .any(|p| p.plugin == copy.plugin && p.instance_key == copy.instance_key);
        if duplicate || ipc::names::InstanceKey::new(copy.instance_key.clone()).is_err() {
            warnings.push(format!(
                "dropping a placed widget of plugin {}: its key is invalid or used twice",
                printable(&copy.plugin)
            ));
            continue;
        }
        let Some(files) = loaded.get(&copy.plugin) else {
            if kept.len() < MAX_PLACED {
                kept.push(copy.clone());
            } else {
                warnings.push(format!("dropping placed widgets past {MAX_PLACED}"));
            }
            continue;
        };
        let checked = files
            .iter()
            .find(|w| w.id == copy.widget)
            .ok_or_else(|| "the plugin has no such widget".to_string())
            .and_then(|widget| check_place(&kept, copy, widget));
        match checked {
            Ok(()) => kept.push(copy.clone()),
            Err(e) => warnings.push(format!(
                "dropping a placed widget of plugin {}: {e}",
                printable(&copy.plugin)
            )),
        }
    }
    (kept, warnings)
}

/// Text read from the settings file, cut short and without control characters, for a
/// warning.
fn printable(text: &str) -> String {
    text.chars()
        .take(64)
        .map(|c| {
            if safe_text(c.encode_utf8(&mut [0; 4])) {
                c
            } else {
                '?'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
