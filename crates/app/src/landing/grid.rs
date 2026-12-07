//! The new tab page's grid: cells, size limits and collisions (ADR 0071).
//!
//! The page shows a preview while the user drags, but the browser decides where every
//! widget ends up: a move or resize is applied here and the page animates to the
//! answer. The rule is the one users know from dashboards: the widget goes where it
//! was put, and every widget it overlaps moves down below it, in turn pushing what it
//! then overlaps. Nothing moves up on its own, so gaps the user left stay. A change
//! that would push a widget past the last row is refused as a whole.
//!
//! The same rule repairs a board read from the profile: widgets are laid down in
//! reading order, each pushed below the ones it overlaps, so a hand-edited file with
//! overlapping widgets loads as a board without them.

use serde::{Deserialize, Serialize};

/// Columns of the grid. Twelve divides into halves, thirds and quarters.
pub const COLUMNS: u8 = 12;
/// Rows of the grid: about two screens of the tallest density.
pub const ROWS: u8 = 24;

/// A widget's rectangle in grid cells: its top left cell and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingCell"))]
pub struct Cell {
    pub x: u8,
    pub y: u8,
    pub w: u8,
    pub h: u8,
}

impl Cell {
    pub const fn new(x: u8, y: u8, w: u8, h: u8) -> Self {
        Self { x, y, w, h }
    }

    /// Whether the two rectangles share a cell.
    pub fn overlaps(&self, other: &Cell) -> bool {
        let (ax, ay, aw, ah) = self.wide();
        let (bx, by, bw, bh) = other.wide();
        ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
    }

    /// Whether the rectangle is at least one cell and lies within the grid.
    pub fn fits(&self) -> bool {
        let (x, y, w, h) = self.wide();
        w >= 1 && h >= 1 && x + w <= u16::from(COLUMNS) && y + h <= u16::from(ROWS)
    }

    /// The fields widened, so that sums cannot overflow.
    fn wide(&self) -> (u16, u16, u16, u16) {
        (
            u16::from(self.x),
            u16::from(self.y),
            u16::from(self.w),
            u16::from(self.h),
        )
    }
}

/// The sizes a kind of widget may take, in cells; `min` at most `max` on each side,
/// and `max` within the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub min: (u8, u8),
    pub max: (u8, u8),
}

impl Limits {
    /// `w` and `h` brought within the limits.
    pub fn clamp(&self, w: u8, h: u8) -> (u8, u8) {
        (
            w.clamp(self.min.0, self.max.0),
            h.clamp(self.min.1, self.max.1),
        )
    }
}

/// Why a change cannot be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The rectangle asked for leaves the grid or is not a size the widget can take.
    OutOfBounds,
    /// Making room would push a widget past the last row.
    NoRoom,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::OutOfBounds => f.write_str("the widget would leave the grid"),
            Refused::NoRoom => f.write_str("there is no room on the page for that"),
        }
    }
}

/// `cells` with the one at `index` put at `to`, and every other one that then
/// overlaps a widget moved down below it (see the module's rule). The others keep
/// their order of reading (top to bottom, then left to right). `to` must fit the grid.
pub fn arrange(cells: &[Cell], index: usize, to: Cell) -> Result<Vec<Cell>, Refused> {
    if index >= cells.len() || !to.fits() {
        return Err(Refused::OutOfBounds);
    }
    let mut out = cells.to_vec();
    out[index] = to;
    let mut order: Vec<usize> = (0..cells.len()).filter(|&i| i != index).collect();
    order.sort_by_key(|&i| (cells[i].y, cells[i].x, i));
    let mut laid = vec![to];
    for i in order {
        out[i] = settle(cells[i], &laid).ok_or(Refused::NoRoom)?;
        laid.push(out[i]);
    }
    Ok(out)
}

/// `cell` moved down until it overlaps none of `laid`, or `None` past the last row.
fn settle(mut cell: Cell, laid: &[Cell]) -> Option<Cell> {
    while let Some(below) = laid
        .iter()
        .filter(|l| l.overlaps(&cell))
        .map(|l| l.y.saturating_add(l.h))
        .max()
    {
        cell.y = below;
        if !cell.fits() {
            return None;
        }
    }
    cell.fits().then_some(cell)
}

/// Lays `cells` down in reading order, each pushed below the ones before it that it
/// overlaps: what a board read from the profile becomes. A cell that leaves the grid
/// to the right is moved left; one that no longer fits below is `None` (the caller
/// drops that widget).
pub fn repair(cells: &[Cell]) -> Vec<Option<Cell>> {
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by_key(|&i| (cells[i].y, cells[i].x, i));
    let mut out = vec![None; cells.len()];
    let mut laid = Vec::new();
    for i in order {
        let mut cell = cells[i];
        cell.w = cell.w.clamp(1, COLUMNS);
        cell.h = cell.h.clamp(1, ROWS);
        cell.x = cell.x.min(COLUMNS - cell.w);
        if let Some(placed) = settle(cell, &laid) {
            laid.push(placed);
            out[i] = Some(placed);
        }
    }
    out
}

/// The first place, in reading order, where a `w` by `h` widget overlaps none of
/// `cells`; `None` when the grid has no such place.
pub fn first_free(cells: &[Cell], w: u8, h: u8) -> Option<Cell> {
    if w == 0 || h == 0 || w > COLUMNS || h > ROWS {
        return None;
    }
    (0..=ROWS - h)
        .flat_map(|y| (0..=COLUMNS - w).map(move |x| Cell::new(x, y, w, h)))
        .find(|c| cells.iter().all(|o| !o.overlaps(c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_overlap_only_when_they_share_a_cell() {
        let a = Cell::new(0, 0, 4, 2);
        assert!(a.overlaps(&Cell::new(3, 1, 2, 2)));
        // Touching edges is not overlapping.
        assert!(!a.overlaps(&Cell::new(4, 0, 2, 2)));
        assert!(!a.overlaps(&Cell::new(0, 2, 4, 1)));
        // Containment overlaps both ways.
        assert!(a.overlaps(&Cell::new(1, 0, 1, 1)));
        assert!(Cell::new(1, 0, 1, 1).overlaps(&a));
    }

    #[test]
    fn a_cell_fits_only_inside_the_grid_and_with_a_size() {
        assert!(Cell::new(0, 0, COLUMNS, ROWS).fits());
        assert!(!Cell::new(1, 0, COLUMNS, 1).fits());
        assert!(!Cell::new(0, ROWS, 1, 1).fits());
        assert!(!Cell::new(0, 0, 0, 1).fits());
        assert!(!Cell::new(0, 0, 1, 0).fits());
        // Sums past u8 do not wrap into the grid.
        assert!(!Cell::new(250, 0, 10, 1).fits());
        assert!(!Cell::new(0, 250, 1, 10).fits());
    }

    #[test]
    fn a_move_onto_free_cells_changes_nothing_else() {
        let cells = [Cell::new(0, 0, 4, 2), Cell::new(4, 0, 4, 2)];
        let out = arrange(&cells, 0, Cell::new(8, 0, 4, 2)).unwrap();
        assert_eq!(out, vec![Cell::new(8, 0, 4, 2), Cell::new(4, 0, 4, 2)]);
    }

    #[test]
    fn a_widget_put_over_another_pushes_it_below() {
        // A at the top, B below it; B is dragged onto A's place.
        let cells = [Cell::new(0, 0, 6, 2), Cell::new(0, 4, 6, 3)];
        let out = arrange(&cells, 1, Cell::new(0, 1, 6, 3)).unwrap();
        assert_eq!(out[1], Cell::new(0, 1, 6, 3));
        assert_eq!(out[0], Cell::new(0, 4, 6, 2));
    }

    #[test]
    fn pushes_cascade_through_the_widgets_below() {
        let cells = [
            Cell::new(0, 0, 4, 2),
            Cell::new(0, 2, 4, 2),
            Cell::new(0, 4, 4, 2),
            // Beside the column: untouched.
            Cell::new(6, 0, 4, 2),
        ];
        let out = arrange(&cells, 0, Cell::new(0, 0, 4, 3)).unwrap();
        assert_eq!(
            out,
            vec![
                Cell::new(0, 0, 4, 3),
                Cell::new(0, 3, 4, 2),
                Cell::new(0, 5, 4, 2),
                Cell::new(6, 0, 4, 2),
            ]
        );
    }

    #[test]
    fn nothing_moves_up_to_fill_a_gap() {
        let cells = [Cell::new(0, 0, 4, 2), Cell::new(0, 6, 4, 2)];
        let out = arrange(&cells, 0, Cell::new(6, 0, 4, 2)).unwrap();
        assert_eq!(out[1], Cell::new(0, 6, 4, 2));
    }

    #[test]
    fn a_push_past_the_last_row_is_refused_as_a_whole() {
        let cells = [Cell::new(0, 0, 12, 2), Cell::new(0, ROWS - 2, 12, 2)];
        assert_eq!(
            arrange(&cells, 0, Cell::new(0, ROWS - 3, 12, 2)),
            Err(Refused::NoRoom)
        );
    }

    #[test]
    fn a_rectangle_outside_the_grid_is_refused() {
        let cells = [Cell::new(0, 0, 2, 2)];
        assert_eq!(
            arrange(&cells, 0, Cell::new(11, 0, 2, 2)),
            Err(Refused::OutOfBounds)
        );
        assert_eq!(
            arrange(&cells, 3, Cell::new(0, 0, 2, 2)),
            Err(Refused::OutOfBounds)
        );
    }

    #[test]
    fn limits_clamp_each_side() {
        let limits = Limits {
            min: (3, 2),
            max: (8, 6),
        };
        assert_eq!(limits.clamp(1, 1), (3, 2));
        assert_eq!(limits.clamp(12, 24), (8, 6));
        assert_eq!(limits.clamp(5, 4), (5, 4));
        assert_eq!(
            Limits {
                min: (6, 4),
                max: (6, 4)
            }
            .clamp(1, 9),
            (6, 4)
        );
    }

    #[test]
    fn repair_pushes_overlapping_widgets_down_in_reading_order() {
        let cells = [
            Cell::new(0, 1, 4, 2),
            Cell::new(0, 0, 4, 2),
            // Too wide for its column: moved left.
            Cell::new(10, 0, 4, 1),
        ];
        assert_eq!(
            repair(&cells),
            vec![
                Some(Cell::new(0, 2, 4, 2)),
                Some(Cell::new(0, 0, 4, 2)),
                Some(Cell::new(8, 0, 4, 1)),
            ]
        );
    }

    #[test]
    fn repair_drops_what_no_longer_fits() {
        let cells = [Cell::new(0, 0, 12, ROWS), Cell::new(0, 0, 1, 1)];
        assert_eq!(repair(&cells), vec![Some(Cell::new(0, 0, 12, ROWS)), None]);
    }

    #[test]
    fn repair_clamps_sizes_into_the_grid() {
        let cells = [Cell::new(0, 0, 0, 200)];
        assert_eq!(repair(&cells), vec![Some(Cell::new(0, 0, 1, ROWS))]);
    }

    #[test]
    fn the_first_free_place_is_found_in_reading_order() {
        let cells = [Cell::new(0, 0, 6, 2), Cell::new(6, 0, 6, 1)];
        assert_eq!(first_free(&cells, 6, 1), Some(Cell::new(6, 1, 6, 1)));
        assert_eq!(first_free(&cells, 12, 2), Some(Cell::new(0, 2, 12, 2)));
        assert_eq!(first_free(&[Cell::new(0, 0, 12, ROWS)], 1, 1), None);
        assert_eq!(first_free(&[], 13, 1), None);
        assert_eq!(first_free(&[], 0, 1), None);
    }
}
