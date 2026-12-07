//! The new tab page's layout: boards of widgets on a grid, their backgrounds, and the
//! changes the page asks for (ADR 0069).
//!
//! Everything here is pure: the shell reads the board a tab shows, hands the page's
//! changes to [`Board::apply`] and saves the result. A change comes from the page,
//! which is a renderer and therefore hostile input: every change is checked here and
//! refused as a whole when it would break a rule (a size the widget cannot take, a
//! widget pushed off the grid, a second clock). A board read from the profile is
//! repaired by the same rules, dropping only what cannot be kept.
//!
//! The shared board, the motion choice and the format's version are a field of the
//! settings ([`Landing`]); a workspace's own board is kept with the workspace
//! (`spaces::SavedWorkspace::landing`), so that it follows the workspace when it is
//! moved and goes with it when it is deleted.

pub mod grid;
pub mod image;
pub mod notes;
pub mod page;

use grid::{COLUMNS, Cell, Limits};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// The format of [`Landing`] and of the boards kept with workspaces.
pub const LANDING_FORMAT_VERSION: u32 = 1;
/// Most widgets on one board.
pub const MAX_WIDGETS: usize = 24;
/// Strongest blur of a background image, in CSS pixels.
pub const MAX_BLUR: u8 = 40;
/// Most a background image is dimmed, in percent.
pub const MAX_DIM: u8 = 80;

/// What a widget shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingKind"))]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Clock,
    Search,
    /// Bookmarks, then the workspace's pinned tabs.
    Favourites,
    /// The workspace's recent tabs and the recently closed ones.
    Recent,
    Workspaces,
    Notes,
    Todo,
    /// What the browser counted: ads and trackers blocked, tabs asleep.
    Stats,
    /// A plugin's widget placed in `newtab.grid`; [`Widget::plugin`] names the copy.
    Plugin,
}

impl Kind {
    /// The built-in kinds, in the order the page offers them.
    pub const BUILT_IN: [Kind; 8] = [
        Kind::Clock,
        Kind::Search,
        Kind::Favourites,
        Kind::Recent,
        Kind::Workspaces,
        Kind::Notes,
        Kind::Todo,
        Kind::Stats,
    ];

    /// The sizes the kind can take. A plugin's widget has its copy's size
    /// ([`plugin_cells`]); these bound a board read from the profile.
    pub fn limits(self) -> Limits {
        let (min, max) = match self {
            Kind::Clock => ((2, 1), (12, 4)),
            Kind::Search => ((4, 1), (12, 1)),
            Kind::Favourites => ((2, 2), (12, 8)),
            Kind::Recent => ((3, 3), (12, 10)),
            Kind::Workspaces => ((3, 2), (12, 6)),
            Kind::Notes => ((2, 2), (12, 10)),
            Kind::Todo => ((3, 3), (12, 10)),
            Kind::Stats => ((3, 1), (12, 2)),
            Kind::Plugin => ((3, 2), (6, 4)),
        };
        Limits { min, max }
    }

    /// The size a new widget of the kind takes.
    pub fn default_size(self) -> (u8, u8) {
        match self {
            Kind::Clock => (6, 2),
            Kind::Search => (8, 1),
            Kind::Favourites => (8, 2),
            Kind::Recent => (4, 6),
            Kind::Workspaces => (4, 3),
            Kind::Notes => (4, 4),
            Kind::Todo => (4, 5),
            Kind::Stats => (6, 1),
            Kind::Plugin => (3, 2),
        }
    }

    /// Whether a board shows at most one widget of the kind: two clocks or two search
    /// boxes say nothing more than one.
    pub fn once(self) -> bool {
        !matches!(self, Kind::Notes | Kind::Todo | Kind::Plugin)
    }
}

/// The cells a plugin's copy takes for its size in `newtab.grid` (`1x1`, `2x1`,
/// `2x2`): a quarter of the grid wide per unit, two rows high per unit.
pub fn plugin_cells(size: ipc::delivery::SizeClass) -> (u8, u8) {
    use ipc::delivery::SizeClass as S;
    match size {
        S::Grid2x1 => (6, 2),
        S::Grid2x2 => (6, 4),
        _ => (3, 2),
    }
}

/// One widget on a board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingWidget"))]
#[serde(deny_unknown_fields)]
pub struct Widget {
    /// Unique among every board of the profile, so that notes stay with their widget.
    pub id: u32,
    pub kind: Kind,
    /// The plugin copy's instance key, for [`Kind::Plugin`] only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub plugin: Option<String>,
    pub cell: Cell,
}

/// The theme's gradients, written from its tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingGradient"))]
#[serde(rename_all = "snake_case")]
pub enum Gradient {
    Dawn,
    Dusk,
    Mist,
}

/// The animated backgrounds, drawn with CSS that changes only `transform` and
/// `opacity` of layers drawn once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingAnimation"))]
#[serde(rename_all = "snake_case")]
pub enum Animation {
    /// Soft fields of the theme's colours drifting.
    Drift,
    /// Bands rising and falling slowly.
    Tide,
    /// A slow glow behind the middle of the page.
    Glow,
}

/// What a board is drawn over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingBackground"))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Background {
    /// The theme's ground.
    Theme,
    Gradient {
        style: Gradient,
    },
    Animated {
        style: Animation,
    },
    /// The photo the browser carries (`assets/new-tab-cabin.jpg`).
    Photo,
    /// An image the user chose, kept in the profile under `file` (see [`image_file`]),
    /// blurred by `blur` pixels and dimmed by `dim` percent.
    Image {
        file: String,
        blur: u8,
        dim: u8,
    },
}

impl Background {
    /// Whether the background is one this build can draw with these values.
    fn valid(&self) -> bool {
        match self {
            Background::Image { file, blur, dim } => {
                image_file(file).is_some() && *blur <= MAX_BLUR && *dim <= MAX_DIM
            }
            _ => true,
        }
    }
}

/// The format of a kept image's name: the SHA-256 of its bytes in lower-case hex and
/// its format's extension. Anything else is refused, so a name read from the profile
/// or sent by the page can never name another file.
pub fn image_file(name: &str) -> Option<image::Format> {
    let (hash, extension) = name.split_once('.')?;
    let hex = hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    hex.then(|| image::Format::from_extension(extension))
        .flatten()
}

/// The space between widgets and the height of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingDensity"))]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

/// Where the grid sits on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingAlign"))]
#[serde(rename_all = "snake_case")]
pub enum Align {
    /// In the middle of the page.
    #[default]
    Centre,
    /// Centred across, from the top.
    Top,
    /// From the top left.
    Start,
}

/// When animated backgrounds move. Never while the page is hidden, and never when the
/// system asks for reduced motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingMotion"))]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    Always,
    /// Not while the computer runs on battery, as far as the page can tell.
    #[default]
    OnMains,
    /// The first frame, still.
    Never,
}

/// Arrangements the user can start from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingPreset"))]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// The page as it was before it could be arranged: clock, search, favourites and
    /// the counts.
    Classic,
    /// The clock and search.
    Minimal,
    /// Search, the clock, a to-do list and notes.
    Focus,
    /// Every built-in widget.
    Dashboard,
}

impl Preset {
    /// Its built-in widgets.
    fn widgets(self) -> &'static [(Kind, Cell)] {
        match self {
            Preset::Classic => &[
                (
                    Kind::Clock,
                    Cell {
                        x: 2,
                        y: 0,
                        w: 8,
                        h: 3,
                    },
                ),
                (
                    Kind::Search,
                    Cell {
                        x: 2,
                        y: 3,
                        w: 8,
                        h: 1,
                    },
                ),
                (
                    Kind::Favourites,
                    Cell {
                        x: 1,
                        y: 5,
                        w: 10,
                        h: 3,
                    },
                ),
                (
                    Kind::Stats,
                    Cell {
                        x: 3,
                        y: 9,
                        w: 6,
                        h: 1,
                    },
                ),
            ],
            Preset::Minimal => &[
                (
                    Kind::Clock,
                    Cell {
                        x: 2,
                        y: 0,
                        w: 8,
                        h: 3,
                    },
                ),
                (
                    Kind::Search,
                    Cell {
                        x: 2,
                        y: 3,
                        w: 8,
                        h: 1,
                    },
                ),
            ],
            Preset::Focus => &[
                (
                    Kind::Clock,
                    Cell {
                        x: 3,
                        y: 0,
                        w: 6,
                        h: 2,
                    },
                ),
                (
                    Kind::Search,
                    Cell {
                        x: 2,
                        y: 2,
                        w: 8,
                        h: 1,
                    },
                ),
                (
                    Kind::Todo,
                    Cell {
                        x: 2,
                        y: 4,
                        w: 4,
                        h: 6,
                    },
                ),
                (
                    Kind::Notes,
                    Cell {
                        x: 6,
                        y: 4,
                        w: 4,
                        h: 6,
                    },
                ),
            ],
            Preset::Dashboard => &[
                (
                    Kind::Clock,
                    Cell {
                        x: 0,
                        y: 0,
                        w: 4,
                        h: 3,
                    },
                ),
                (
                    Kind::Search,
                    Cell {
                        x: 4,
                        y: 0,
                        w: 8,
                        h: 1,
                    },
                ),
                (
                    Kind::Favourites,
                    Cell {
                        x: 4,
                        y: 1,
                        w: 8,
                        h: 2,
                    },
                ),
                (
                    Kind::Recent,
                    Cell {
                        x: 0,
                        y: 3,
                        w: 4,
                        h: 6,
                    },
                ),
                (
                    Kind::Todo,
                    Cell {
                        x: 4,
                        y: 3,
                        w: 4,
                        h: 6,
                    },
                ),
                (
                    Kind::Notes,
                    Cell {
                        x: 8,
                        y: 3,
                        w: 4,
                        h: 6,
                    },
                ),
                (
                    Kind::Workspaces,
                    Cell {
                        x: 0,
                        y: 9,
                        w: 4,
                        h: 3,
                    },
                ),
                (
                    Kind::Stats,
                    Cell {
                        x: 4,
                        y: 9,
                        w: 8,
                        h: 1,
                    },
                ),
            ],
        }
    }
}

/// A page of widgets: what a new tab shows in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingBoard"))]
pub struct Board {
    pub widgets: Vec<Widget>,
    pub background: Background,
    pub density: Density,
    pub align: Align,
    /// What [`Board::repair`] or reading dropped, as warnings; never written.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub rejected: Vec<String>,
}

impl Default for Board {
    /// The page as it was before it could be arranged, over its photo.
    fn default() -> Self {
        let mut last = 0;
        Board::preset(Preset::Classic, Background::Photo, &mut || {
            last += 1;
            last
        })
    }
}

/// A board as written, read field by field so that one bad value costs only itself.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct RawBoard {
    widgets: Vec<Value>,
    background: Option<Value>,
    density: Option<Value>,
    align: Option<Value>,
}

impl<'de> Deserialize<'de> for Board {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawBoard::deserialize(deserializer)?;
        let mut rejected = Vec::new();
        fn read<T: serde::de::DeserializeOwned>(
            value: Option<Value>,
            name: &str,
            rejected: &mut Vec<String>,
        ) -> Option<T> {
            let value = value?;
            serde_json::from_value(value)
                .inspect_err(|e| rejected.push(format!("new tab page: {name} dropped: {e}")))
                .ok()
        }
        let widgets = raw
            .widgets
            .into_iter()
            .filter_map(|w| read::<Widget>(Some(w), "a widget", &mut rejected))
            .collect();
        let background = read::<Background>(raw.background, "the background", &mut rejected)
            .unwrap_or(Background::Theme);
        let mut board = Board {
            widgets,
            background,
            density: read(raw.density, "the density", &mut rejected).unwrap_or_default(),
            align: read(raw.align, "the alignment", &mut rejected).unwrap_or_default(),
            rejected,
        };
        board.repair();
        Ok(board)
    }
}

/// What the page asks to change on the board it shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingChange"))]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    /// Puts widget `id`'s top left cell at `x`, `y`.
    Move {
        id: u32,
        x: u8,
        y: u8,
    },
    /// Gives widget `id` the size `w` by `h`, keeping its top left cell.
    Resize {
        id: u32,
        w: u8,
        h: u8,
    },
    /// Adds a built-in widget where there is room, or at `x`, `y` if given.
    Add {
        kind: Kind,
        #[cfg_attr(test, ts(optional))]
        at: Option<(u8, u8)>,
    },
    Remove {
        id: u32,
    },
    Preset {
        preset: Preset,
    },
    Background {
        background: Background,
    },
    Density {
        density: Density,
    },
    Align {
        align: Align,
    },
}

impl Board {
    /// A board of `preset`'s widgets over `background`, with ids from `next_id`.
    pub fn preset(
        preset: Preset,
        background: Background,
        next_id: &mut impl FnMut() -> u32,
    ) -> Self {
        Board {
            widgets: preset
                .widgets()
                .iter()
                .map(|&(kind, cell)| Widget {
                    id: next_id(),
                    kind,
                    plugin: None,
                    cell,
                })
                .collect(),
            background,
            density: Density::default(),
            align: Align::default(),
            rejected: Vec::new(),
        }
    }

    /// The widgets' ids.
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.widgets.iter().map(|w| w.id)
    }

    fn index(&self, id: u32) -> Result<usize, String> {
        self.widgets
            .iter()
            .position(|w| w.id == id)
            .ok_or_else(|| format!("no widget {id} on the page"))
    }

    fn cells(&self) -> Vec<Cell> {
        self.widgets.iter().map(|w| w.cell).collect()
    }

    fn set_cells(&mut self, cells: Vec<Cell>) {
        for (widget, cell) in self.widgets.iter_mut().zip(cells) {
            widget.cell = cell;
        }
    }

    /// Applies `change` as a whole or not at all, and returns the instance keys of the
    /// plugin copies that left the board, which the shell removes. `next_id` hands out
    /// ids for new widgets (unique among all boards: see [`next_id`]). A plugin's
    /// widget is never added here (the shell places the copy first, then
    /// [`Board::add_plugin`]) and keeps its copy's size.
    pub fn apply(
        &mut self,
        change: Change,
        next_id: &mut impl FnMut() -> u32,
    ) -> Result<Vec<String>, String> {
        match change {
            Change::Move { id, x, y } => {
                let i = self.index(id)?;
                let Cell { w, h, .. } = self.widgets[i].cell;
                let cells = grid::arrange(&self.cells(), i, Cell::new(x, y, w, h))
                    .map_err(|e| e.to_string())?;
                self.set_cells(cells);
            }
            Change::Resize { id, w, h } => {
                let i = self.index(id)?;
                let widget = &self.widgets[i];
                if widget.kind == Kind::Plugin {
                    return Err(
                        "a plugin's widget takes the size chosen for it in the widget library"
                            .into(),
                    );
                }
                if widget.kind.limits().clamp(w, h) != (w, h) {
                    return Err(format!("{w} by {h} is not a size this widget can take"));
                }
                let Cell { x, y, .. } = widget.cell;
                let cells = grid::arrange(&self.cells(), i, Cell::new(x, y, w, h))
                    .map_err(|e| e.to_string())?;
                self.set_cells(cells);
            }
            Change::Add { kind, at } => {
                if kind == Kind::Plugin {
                    return Err("a plugin's widget is added from the plugin's widgets".into());
                }
                self.add(kind, None, kind.default_size(), at, next_id)?;
            }
            Change::Remove { id } => {
                let i = self.index(id)?;
                let removed = self.widgets.remove(i);
                return Ok(removed.plugin.into_iter().collect());
            }
            Change::Preset { preset } => {
                // Notes and to-do lists keep their id, and so their text.
                let mut reuse: Vec<(Kind, u32)> = self
                    .widgets
                    .iter()
                    .filter(|w| matches!(w.kind, Kind::Notes | Kind::Todo))
                    .map(|w| (w.kind, w.id))
                    .collect();
                let mut fresh = Board::preset(preset, self.background.clone(), &mut || 0);
                for widget in &mut fresh.widgets {
                    widget.id = match reuse.iter().position(|(k, _)| *k == widget.kind) {
                        Some(at) => reuse.remove(at).1,
                        None => next_id(),
                    };
                }
                let plugins: Vec<Widget> = self
                    .widgets
                    .iter()
                    .filter(|w| w.kind == Kind::Plugin)
                    .cloned()
                    .collect();
                fresh.density = self.density;
                fresh.align = self.align;
                let mut removed = Vec::new();
                for plugin in plugins {
                    let (w, h) = (plugin.cell.w, plugin.cell.h);
                    // A copy that finds no room leaves the board, and the shell removes it.
                    match grid::first_free(&fresh.cells(), w, h) {
                        Some(cell) if fresh.widgets.len() < MAX_WIDGETS => {
                            fresh.widgets.push(Widget { cell, ..plugin })
                        }
                        _ => removed.extend(plugin.plugin),
                    }
                }
                *self = fresh;
                return Ok(removed);
            }
            Change::Background { background } => {
                if !background.valid() {
                    return Err("that background has values out of range".into());
                }
                // The page may only adjust the image this board already shows: a new
                // one comes through the file chooser.
                if let Background::Image { file, .. } = &background
                    && !matches!(&self.background, Background::Image { file: kept, .. } if kept == file)
                {
                    return Err("an image is chosen with the file chooser".into());
                }
                self.background = background;
            }
            Change::Density { density } => self.density = density,
            Change::Align { align } => self.align = align,
        }
        Ok(Vec::new())
    }

    /// Adds a widget of `kind` (`plugin`: its copy's key) of size `size` at `at`, or
    /// where there is room; `Err` when the board has no room or already has one of a
    /// kind it shows [`Kind::once`].
    fn add(
        &mut self,
        kind: Kind,
        plugin: Option<String>,
        size: (u8, u8),
        at: Option<(u8, u8)>,
        next_id: &mut impl FnMut() -> u32,
    ) -> Result<u32, String> {
        if self.widgets.len() >= MAX_WIDGETS {
            return Err(format!("a page holds at most {MAX_WIDGETS} widgets"));
        }
        if kind.once() && self.widgets.iter().any(|w| w.kind == kind) {
            return Err("the page already shows that widget".into());
        }
        let (w, h) = size;
        let id = next_id();
        let widget = |cell| Widget {
            id,
            kind,
            plugin: plugin.clone(),
            cell,
        };
        match at {
            Some((x, y)) => {
                self.widgets.push(widget(Cell::new(0, 0, w, h)));
                let last = self.widgets.len() - 1;
                match grid::arrange(&self.cells(), last, Cell::new(x, y, w, h)) {
                    Ok(cells) => self.set_cells(cells),
                    Err(e) => {
                        self.widgets.pop();
                        return Err(e.to_string());
                    }
                }
            }
            None => {
                let cell = grid::first_free(&self.cells(), w, h)
                    .ok_or_else(|| grid::Refused::NoRoom.to_string())?;
                self.widgets.push(widget(cell));
            }
        }
        Ok(id)
    }

    /// Adds plugin copy `key` of `size` cells where there is room; its widget's id.
    pub fn add_plugin(
        &mut self,
        key: &str,
        size: (u8, u8),
        next_id: &mut impl FnMut() -> u32,
    ) -> Result<u32, String> {
        self.add(Kind::Plugin, Some(key.to_string()), size, None, next_id)
    }

    /// Matches the board's plugin widgets to `copies`, the `newtab.grid` copies placed
    /// now with their cells: widgets of copies that are gone leave, the others take
    /// their copy's size, pushing what they then overlap down. Returns whether the
    /// board changed.
    pub fn reconcile(&mut self, copies: &[(String, (u8, u8))]) -> bool {
        let before = self.clone();
        self.widgets.retain(|w| {
            w.kind != Kind::Plugin
                || w.plugin
                    .as_ref()
                    .is_some_and(|key| copies.iter().any(|(k, _)| k == key))
        });
        for widget in &mut self.widgets {
            if let Some((_, (w, h))) = copies
                .iter()
                .find(|(k, _)| Some(k) == widget.plugin.as_ref())
            {
                widget.cell.w = *w;
                widget.cell.h = *h;
            }
        }
        self.repair();
        *self != before
    }

    /// Repairs the board by the rules every change keeps: unique ids, a plugin key on
    /// plugin widgets only, one widget of each kind shown once, at most
    /// [`MAX_WIDGETS`], sizes within each kind's limits, no overlaps (pushed down in
    /// reading order), and a background this build can draw. What is dropped is added
    /// to [`Board::rejected`].
    pub fn repair(&mut self) {
        let mut ids = BTreeSet::new();
        let mut kinds = BTreeSet::new();
        let mut kept = Vec::new();
        for mut widget in std::mem::take(&mut self.widgets) {
            let why = if !ids.insert(widget.id) {
                Some("its id is used twice")
            } else if (widget.kind == Kind::Plugin) != widget.plugin.is_some() {
                Some("a plugin key belongs to plugin widgets only")
            } else if widget.kind.once() && !kinds.insert(widget.kind) {
                Some("the page shows one of its kind")
            } else if kept.len() >= MAX_WIDGETS {
                Some("the page holds too many widgets")
            } else {
                None
            };
            if let Some(why) = why {
                self.rejected
                    .push(format!("new tab page: widget {} dropped: {why}", widget.id));
                continue;
            }
            let (w, h) = widget.kind.limits().clamp(widget.cell.w, widget.cell.h);
            widget.cell.w = w.min(COLUMNS);
            widget.cell.h = h;
            kept.push(widget);
        }
        let cells: Vec<Cell> = kept.iter().map(|w| w.cell).collect();
        self.widgets = kept
            .into_iter()
            .zip(grid::repair(&cells))
            .filter_map(|(mut widget, cell)| match cell {
                Some(cell) => {
                    widget.cell = cell;
                    Some(widget)
                }
                None => {
                    self.rejected.push(format!(
                        "new tab page: widget {} dropped: no room left for it",
                        widget.id
                    ));
                    None
                }
            })
            .collect();
        if !self.background.valid() {
            self.rejected
                .push("new tab page: its background had values out of range".to_string());
            self.background = Background::Theme;
        }
    }

    /// A copy of the board for a workspace of its own, with new ids from `next_id`,
    /// and the pairs of old and new ids, so that notes can be copied along. Plugin
    /// widgets are not copied: a copy belongs to one board.
    pub fn copied(&self, next_id: &mut impl FnMut() -> u32) -> (Board, Vec<(u32, u32)>) {
        let mut pairs = Vec::new();
        let widgets = self
            .widgets
            .iter()
            .filter(|w| w.kind != Kind::Plugin)
            .map(|w| {
                let id = next_id();
                pairs.push((w.id, id));
                Widget { id, ..w.clone() }
            })
            .collect();
        let board = Board {
            widgets,
            rejected: Vec::new(),
            ..self.clone()
        };
        (board, pairs)
    }

    /// The image file the board shows, if any.
    pub fn image(&self) -> Option<&str> {
        match &self.background {
            Background::Image { file, .. } => Some(file),
            _ => None,
        }
    }

    /// The quiet board of a private tab or a container: the clock and search only,
    /// over the board's background unless that is the user's image, which stays out
    /// of sessions that must not show the profile's things.
    pub fn quiet(&self) -> Board {
        let mut last = 0;
        let background = match &self.background {
            Background::Image { .. } => Background::Gradient {
                style: Gradient::Dusk,
            },
            other => other.clone(),
        };
        Board {
            density: self.density,
            align: self.align,
            ..Board::preset(Preset::Minimal, background, &mut || {
                last += 1;
                last
            })
        }
    }
}

/// The next unused widget id after every board in `boards`.
pub fn next_id<'a>(boards: impl IntoIterator<Item = &'a Board>) -> u32 {
    boards
        .into_iter()
        .flat_map(Board::ids)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

/// The board a workspace shows: its own if it has one, else the shared one.
pub fn board_for<'a>(shared: &'a Board, own: Option<&'a Board>) -> &'a Board {
    own.unwrap_or(shared)
}

/// The new tab page's settings: the shared board, the format's version and when
/// backgrounds move. Kept in `settings.json` as `landing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingSettings"))]
#[serde(default, deny_unknown_fields)]
pub struct Landing {
    pub version: u32,
    /// What every workspace without a board of its own shows.
    pub board: Board,
    pub motion: Motion,
}

impl Default for Landing {
    /// What a profile from before the page could be arranged gets: the page as it was.
    fn default() -> Self {
        Self {
            version: LANDING_FORMAT_VERSION,
            board: Board::default(),
            motion: Motion::default(),
        }
    }
}

impl Landing {
    /// The settings repaired after reading: a version this build does not know is
    /// refused by the profile's generation before this runs, so one here is a
    /// hand-edited file, which starts over with a warning.
    pub fn sanitized(mut self) -> (Self, Vec<String>) {
        let mut rejected = std::mem::take(&mut self.board.rejected);
        if self.version != LANDING_FORMAT_VERSION {
            rejected.push(format!(
                "new tab page: format {} is not one this version reads; the page starts over",
                self.version
            ));
            return (Self::default(), rejected);
        }
        (self, rejected)
    }
}

#[cfg(test)]
mod tests;
