//! The application icon, Nyzuri's dark tile (`docs/brand/`), as the PNG files the
//! packages install (`packaging/icons/`). The window takes them as they are, so the
//! browser decodes no image of its own and needs no image crate.

/// The window icon at a device scale factor of 1: 64 by 64 pixels.
pub const PNG_1X: &[u8] = include_bytes!("../../../../packaging/icons/icon-64.png");
/// The same at a scale factor of 2: 128 by 128 pixels.
pub const PNG_2X: &[u8] = include_bytes!("../../../../packaging/icons/icon-128.png");

#[cfg(test)]
mod tests {
    use super::*;

    /// Width and height from a PNG's header (the IHDR chunk follows the signature).
    fn png_size(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "not a PNG");
        assert_eq!(&png[12..16], b"IHDR");
        let read = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
        (read(16), read(20))
    }

    #[test]
    fn window_icons_have_the_size_of_their_scale_factor() {
        assert_eq!(png_size(PNG_1X), (64, 64));
        assert_eq!(png_size(PNG_2X), (128, 128));
    }

    #[test]
    fn every_packaged_png_has_the_size_in_its_name() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/icons");
        let mut checked = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            let Some(size) = name
                .strip_prefix("icon-")
                .and_then(|n| n.strip_suffix(".png"))
            else {
                continue;
            };
            let size: u32 = size.parse().unwrap();
            assert_eq!(
                png_size(&std::fs::read(&path).unwrap()),
                (size, size),
                "{name}"
            );
            checked += 1;
        }
        assert!(checked >= 8, "only {checked} icons in {dir}");
    }

    /// The tile is kept in three places, each read by its own build: the brand set, the
    /// packages' scalable icon and the UI page's assets. They must not drift apart.
    #[test]
    fn copies_of_the_tile_match_the_brand_set() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let read = |path: &str| std::fs::read(format!("{root}/{path}")).unwrap();
        for variant in ["dark", "light"] {
            let brand = read(&format!("docs/brand/nyzuri-icon-{variant}.svg"));
            let ui = read(&format!(
                "crates/app/ui/src/assets/brand/nyzuri-icon-{variant}.svg"
            ));
            assert!(
                brand == ui,
                "the UI's {variant} tile differs from docs/brand"
            );
        }
        assert!(
            read("docs/brand/nyzuri-icon-dark.svg") == read("packaging/icons/icon.svg"),
            "packaging/icons/icon.svg differs from docs/brand/nyzuri-icon-dark.svg"
        );
    }
}
