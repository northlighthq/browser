//! The PNG files of a plugin's package that its address-bar rows may name as their
//! icon (ADR 0075, `SuggestionRow::icon`).
//!
//! A row names a package path; no image ever travels in a message. The browser takes
//! the candidates when the plugin loads, from the package it verified (or the unpacked
//! directory it read), and decodes and re-encodes them itself. What is taken is bounded
//! here, before anything is decoded: only plugins that contribute to the address bar,
//! only paths a row could name, at most [`MAX_BYTES`] each and [`MAX_ICONS`] in all.
//! Pure: the caller passes the files in.

use ipc::names::RowIcon;
use package::manifest::Manifest;

/// Largest row icon file taken, in bytes, before decoding.
pub const MAX_BYTES: usize = 32 * 1024;

/// Most row icon files taken from one package: they are decoded when the plugin loads
/// and kept while it runs.
pub const MAX_ICONS: usize = 32;

/// Whether the plugin of `manifest` may name row icons: only one that contributes to
/// the address bar has rows.
pub fn wanted(manifest: &Manifest) -> bool {
    manifest.contributes.omnibox.is_some()
}

/// Whether a row could name `path` as its icon (`RowIcon::package_path`).
pub fn is_icon_path(path: &str) -> bool {
    RowIcon::new(path).is_ok_and(|icon| icon.package_path().is_some())
}

/// The row icon candidates among `files` (`(path, size)`), in path order: paths a row
/// could name, at most [`MAX_BYTES`] each, the first [`MAX_ICONS`]. Also returns why
/// the others that a row could name were left out, one line each, for the log.
pub fn select<'a>(
    files: impl IntoIterator<Item = (&'a str, usize)>,
) -> (Vec<&'a str>, Vec<String>) {
    let mut paths: Vec<(&str, usize)> = files
        .into_iter()
        .filter(|(path, _)| is_icon_path(path))
        .collect();
    paths.sort();
    let mut taken = Vec::new();
    let mut left = Vec::new();
    for (path, size) in paths {
        if size > MAX_BYTES {
            left.push(format!(
                "{path} is {size} bytes, more than the {MAX_BYTES} a row icon may have"
            ));
        } else if taken.len() == MAX_ICONS {
            left.push(format!(
                "{path} is left out: a package's rows use at most {MAX_ICONS} icons"
            ));
        } else {
            taken.push(path);
        }
    }
    (taken, left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_small_pngs_a_row_could_name_are_taken_in_path_order() {
        let files = [
            ("icons/b.png", 100),
            ("icon.png", 10),
            ("icons/a.png", MAX_BYTES),
            ("icons/big.png", MAX_BYTES + 1),
            ("logic.wasm", 10),
            ("widgets/w.json", 10),
            ("a/b/c/d/e.png", 10),
            ("Icons/x.png", 10),
        ];
        let (taken, left) = select(files);
        assert_eq!(taken, ["icon.png", "icons/a.png", "icons/b.png"]);
        assert_eq!(left.len(), 1);
        assert!(left[0].starts_with("icons/big.png "), "{left:?}");
    }

    #[test]
    fn at_most_the_limit_of_icons_is_taken() {
        let names: Vec<String> = (0..MAX_ICONS + 3).map(|i| format!("i{i:03}.png")).collect();
        let (taken, left) = select(names.iter().map(|n| (n.as_str(), 1)));
        assert_eq!(taken.len(), MAX_ICONS);
        assert_eq!(taken[0], "i000.png");
        assert_eq!(left.len(), 3);
    }
}
