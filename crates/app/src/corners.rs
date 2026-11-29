//! Rounded corners for the page area.
//!
//! CEF Views has no way to clip a view to rounded corners, and a browser view is a
//! native surface that the UI page cannot paint over. The page corners are therefore
//! covered by small overlay views in the window background colour: per row of a corner,
//! one opaque strip plus one partly transparent pixel at the curve, so the edge is
//! anti-aliased. The masks are native panels and cost no renderer process.

/// One row of a top-left corner mask, in DIP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaskRow {
    /// Width of the fully covered strip from the outer edge.
    pub solid: i32,
    /// Coverage of the pixel just after the strip, 0 (none) to 255 (full).
    pub edge_alpha: u8,
}

/// Rows of a top-left corner mask for a corner of `radius` DIP; row 0 is the top edge.
/// The other corners mirror these rows.
///
/// A row is covered up to where the circle of `radius` centred at `(radius, radius)`
/// crosses the row's vertical centre; the fractional part becomes the edge pixel's
/// coverage.
///
/// ```text
/// radius 4 -> covered widths 2.06, 0.88, 0.29, 0.03
///          -> (2, 16), (0, 224), (0, 74), (0, 8)
/// ```
pub fn mask_rows(radius: i32) -> Vec<MaskRow> {
    let r = f64::from(radius.max(0));
    (0..radius.max(0))
        .map(|row| {
            let dy = r - (f64::from(row) + 0.5);
            let covered = r - (r * r - dy * dy).sqrt();
            let solid = covered.floor();
            MaskRow {
                // Bounded by `radius`, which fits in i32.
                solid: solid as i32,
                // The fraction is in [0, 1), so the product fits in u8.
                edge_alpha: ((covered - solid) * 255.0).round() as u8,
            }
        })
        .collect()
}

/// `color` (ARGB) with its alpha replaced by `alpha`.
pub fn with_alpha(color: u32, alpha: u8) -> u32 {
    (color & 0x00FF_FFFF) | (u32::from(alpha) << 24)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_radius_means_no_mask() {
        assert!(mask_rows(0).is_empty());
        assert!(mask_rows(-3).is_empty());
    }

    #[test]
    fn small_radius_matches_hand_computed_rows() {
        // r = 4: row centres at 0.5, 1.5, 2.5, 3.5 -> dy = 3.5, 2.5, 1.5, 0.5
        // covered = 4 - sqrt(16 - dy^2) = 2.0635, 0.8775, 0.2919, 0.0314
        let row = |solid, edge_alpha| MaskRow { solid, edge_alpha };
        assert_eq!(
            mask_rows(4),
            vec![row(2, 16), row(0, 224), row(0, 74), row(0, 8)]
        );
    }

    #[test]
    fn coverage_shrinks_towards_the_straight_edge() {
        let rows = mask_rows(10);
        assert_eq!(rows.len(), 10);
        let covered: Vec<u32> = rows
            .iter()
            .map(|r| r.solid as u32 * 255 + u32::from(r.edge_alpha))
            .collect();
        assert!(covered.windows(2).all(|w| w[0] >= w[1]), "{covered:?}");
        assert!(rows[0].solid < 10);
    }

    #[test]
    fn alpha_replaces_only_the_alpha_channel() {
        assert_eq!(with_alpha(0xFF1C_1C1E, 0x80), 0x801C_1C1E);
        assert_eq!(with_alpha(0x001C_1C1E, 0xFF), 0xFF1C_1C1E);
    }
}
