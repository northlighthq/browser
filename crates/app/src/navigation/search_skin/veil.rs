//! The skeleton the browser shows over the page area the moment a search with "Search"
//! is submitted, before anything came back from DuckDuckGo (ADR 0068).
//!
//! It is a still image drawn here, in the browser process, so it is on screen in the
//! same task that starts the search, with no round trip to the interface or the
//! network. Its shapes sit exactly where the skin draws its own skeleton in the page
//! (`skin.css`): when the page has painted and the veil goes, the same pixels stay, and
//! the results then replace the page's skeleton rows.

use theme::Rgba;

/// Left edge of the results column, and the room kept on its right, in DIP.
pub const COLUMN_LEFT: i32 = 56;
/// Widest results column, in DIP.
pub const COLUMN_MAX: i32 = 680;
/// Top of the search field and its height, in DIP.
pub const FIELD_TOP: i32 = 28;
pub const FIELD_HEIGHT: i32 = 44;
/// Width of each of DuckDuckGo's two filters (region, time) right of the field, and the
/// gap between the three.
pub const SELECT_WIDTH: i32 = 128;
pub const GAP: i32 = 8;
/// Top of the first skeleton row, the rows' height and their number.
pub const ROWS_TOP: i32 = 104;
pub const ROW_HEIGHT: i32 = 92;
pub const ROWS: i32 = 6;

/// What a shape is drawn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The search field and the filters: the surface colour inside a hairline.
    Field,
    /// A line of a skeleton row.
    Bar,
}

/// A rounded rectangle, in DIP from the page area's top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub radius: i32,
    pub kind: Kind,
}

/// The skeleton's shapes for a page area `width` by `height` DIP: the field and its two
/// filters, then the rows that fit, each a title, an address and a line of text.
pub fn shapes(width: i32, height: i32) -> Vec<Shape> {
    let column = COLUMN_MAX.min(width - 2 * COLUMN_LEFT);
    if column <= 0 || height <= 0 {
        return Vec::new();
    }
    let field = column - 2 * SELECT_WIDTH - 2 * GAP;
    let mut out = vec![Shape {
        x: COLUMN_LEFT,
        y: FIELD_TOP,
        width: field.max(0),
        height: FIELD_HEIGHT,
        radius: 12,
        kind: Kind::Field,
    }];
    for i in 0..2 {
        out.push(Shape {
            x: COLUMN_LEFT + field + GAP + i * (SELECT_WIDTH + GAP),
            y: FIELD_TOP,
            width: SELECT_WIDTH,
            height: FIELD_HEIGHT,
            radius: 10,
            kind: Kind::Field,
        });
    }
    // Inside a row (padding 14 and 16): a 16 DIP title over 58 % of the width, then two
    // 12 DIP lines over 32 % and 88 %, 10 DIP apart.
    let inner = column - 32;
    for row in 0..ROWS {
        let top = ROWS_TOP + row * ROW_HEIGHT;
        if top >= height {
            break;
        }
        for (dy, h, share) in [(14, 16, 58), (40, 12, 32), (62, 12, 88)] {
            out.push(Shape {
                x: COLUMN_LEFT + 16,
                y: top + dy,
                width: inner * share / 100,
                height: h,
                radius: 6,
                kind: Kind::Bar,
            });
        }
    }
    out
}

/// The theme's colours the skeleton is drawn in.
#[derive(Debug, Clone, Copy)]
pub struct Colours {
    pub ground: Rgba,
    pub surface: Rgba,
    pub hairline: Rgba,
    pub fill: Rgba,
}

/// `top` over the opaque `bottom`.
fn over(top: Rgba, bottom: [u8; 3]) -> [u8; 3] {
    let a = u32::from(top.a);
    let mix = |t: u8, b: u8| ((u32::from(t) * a + u32::from(b) * (255 - a) + 127) / 255) as u8;
    [
        mix(top.r, bottom[0]),
        mix(top.g, bottom[1]),
        mix(top.b, bottom[2]),
    ]
}

/// Whether pixel centre (`px`, `py`), in DIP, is inside `s` with its rounded corners.
fn inside(s: &Shape, px: f32, py: f32) -> bool {
    let (x0, y0) = (s.x as f32, s.y as f32);
    let (x1, y1) = (x0 + s.width as f32, y0 + s.height as f32);
    if px < x0 || px >= x1 || py < y0 || py >= y1 {
        return false;
    }
    let r = (s.radius as f32)
        .min(s.width as f32 / 2.0)
        .min(s.height as f32 / 2.0);
    let cx = px.clamp(x0 + r, x1 - r);
    let cy = py.clamp(y0 + r, y1 - r);
    (px - cx).powi(2) + (py - cy).powi(2) <= r * r
}

/// The skeleton as opaque RGBA pixels, `pixel_width` by `pixel_height` at `scale`
/// device pixels per DIP.
pub fn paint(pixel_width: u32, pixel_height: u32, scale: f32, colours: &Colours) -> Vec<u8> {
    let ground = [colours.ground.r, colours.ground.g, colours.ground.b];
    let field = over(colours.surface, ground);
    let edge = over(colours.hairline, field);
    let bar = over(colours.fill, ground);
    let (width, height) = (
        (pixel_width as f32 / scale).ceil() as i32,
        (pixel_height as f32 / scale).ceil() as i32,
    );
    let shapes = shapes(width, height);
    let mut pixels = Vec::with_capacity(pixel_width as usize * pixel_height as usize * 4);
    for y in 0..pixel_height {
        let py = (y as f32 + 0.5) / scale;
        for x in 0..pixel_width {
            let px = (x as f32 + 0.5) / scale;
            let mut colour = ground;
            for s in &shapes {
                if !inside(s, px, py) {
                    continue;
                }
                colour = match s.kind {
                    Kind::Bar => bar,
                    // One DIP of hairline inside the field's edge.
                    Kind::Field => {
                        let inner = Shape {
                            x: s.x + 1,
                            y: s.y + 1,
                            width: s.width - 2,
                            height: s.height - 2,
                            radius: s.radius - 1,
                            kind: s.kind,
                        };
                        if inside(&inner, px, py) { field } else { edge }
                    }
                };
                break;
            }
            pixels.extend_from_slice(&[colour[0], colour[1], colour[2], 255]);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_skeleton_has_the_skins_geometry() {
        // A page area of 1000 by 500 DIP: a 680 DIP column, the field 680 - 2 * 128 -
        // 2 * 8 = 408 wide, then rows at 104, 196, 288 and 380 (472 + 14 is inside
        // too: row 5 starts at 472 < 500).
        let s = shapes(1000, 500);
        assert_eq!((s[0].x, s[0].y, s[0].width, s[0].height), (56, 28, 408, 44));
        assert_eq!((s[1].x, s[1].width), (56 + 408 + 8, 128));
        assert_eq!((s[2].x, s[2].width), (56 + 408 + 8 + 136, 128));
        assert_eq!(s[2].x + s[2].width, 56 + 680);
        let bars: Vec<&Shape> = s.iter().filter(|s| s.kind == Kind::Bar).collect();
        assert_eq!(bars.len(), 5 * 3);
        // The first row's title: 58 % of 680 - 32 = 648 is 375.
        assert_eq!(
            (bars[0].x, bars[0].y, bars[0].width, bars[0].height),
            (72, 118, 375, 16)
        );
        assert_eq!(
            (bars[3].y, bars[4].y, bars[5].y),
            (196 + 14, 196 + 40, 196 + 62)
        );
    }

    #[test]
    fn a_narrow_page_area_gets_a_narrow_column_or_nothing() {
        let s = shapes(400, 300);
        assert_eq!(s[0].x + s[0].width + 2 * (GAP + SELECT_WIDTH), 400 - 56);
        assert!(shapes(100, 300).is_empty());
        assert!(shapes(1000, 0).is_empty());
    }

    #[test]
    fn pixels_are_ground_field_edge_and_bars() {
        let colours = Colours {
            ground: Rgba {
                r: 10,
                g: 10,
                b: 10,
                a: 255,
            },
            surface: Rgba {
                r: 50,
                g: 50,
                b: 50,
                a: 255,
            },
            hairline: Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            },
            fill: Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 51,
            },
        };
        let (w, h) = (1000u32, 300u32);
        let p = paint(w, h, 1.0, &colours);
        assert_eq!(p.len(), (w * h * 4) as usize);
        let at = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [p[i], p[i + 1], p[i + 2], p[i + 3]]
        };
        assert_eq!(at(5, 5), [10, 10, 10, 255]);
        // Inside the field, on its top edge, and on a bar (20 % white over the ground:
        // 10 + 0.2 * 245 = 59).
        assert_eq!(at(200, 50), [50, 50, 50, 255]);
        assert_eq!(at(200, 28), [255, 255, 255, 255]);
        assert_eq!(at(100, 125), [59, 59, 59, 255]);
        // A rounded corner of the field stays ground.
        assert_eq!(at(56, 28), [10, 10, 10, 255]);
        // At scale 2 the same DIP point is at twice the pixel.
        let p2 = paint(2 * w, 2 * h, 2.0, &colours);
        let i = (((250 * 2 * w) + 400) * 4) as usize;
        assert_eq!(&p2[i..i + 4], &[59, 59, 59, 255]);
    }
}
