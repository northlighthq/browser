//! The ids of the DevTools messages the browser's own features send through
//! `send_dev_tools_message`, one range per feature.
//!
//! A browser's DevTools message observers see the answers to every message sent to that
//! browser, whoever sent it, and each feature recognises its answers by their id alone.
//! Two features whose ids met on the same browser would take each other's answers, so
//! every feature gets a range of its own here, apart from the ids CEF gives
//! `execute_dev_tools_method` calls (which count up from 1 on each browser) and the ones
//! DevTools' frontend sends through the dock's bridge (which also count up from 1). A
//! test proves that no two ranges overlap.

use std::ops::RangeInclusive;

/// The one message that gives DevTools' frontend the browser's theme (`inspector`).
pub(super) const DEVTOOLS_THEME: RangeInclusive<i32> = 1 << 22..=1 << 22;
/// Search's skin on DuckDuckGo's results pages (`search_skin`).
pub(super) const SEARCH_SKIN: RangeInclusive<i32> = (1 << 22) + 1..=(1 << 23) - 1;
/// The lock questions to background pages (`lock_probe`).
pub(super) const LOCK_PROBE: RangeInclusive<i32> = 1 << 23..=(1 << 24) - 1;
/// The upload menu next to a page's file input (`upload_menu`).
pub(super) const UPLOAD_MENU: RangeInclusive<i32> = 1 << 24..=(1 << 25) - 1;
/// Vim mode's actions in pages (`vim_mode`).
pub(super) const VIM_MODE: RangeInclusive<i32> = 1 << 25..=(1 << 26) - 1;
/// Link hints (`link_hints`).
pub(super) const LINK_HINTS: RangeInclusive<i32> = 1 << 26..=(1 << 27) - 1;
/// "Save page" snapshots (`page_save`).
pub(super) const PAGE_SAVE: RangeInclusive<i32> = 1 << 27..=(3 << 26) - 1;
/// Finished downloads lent to the UI page for dragging (`download_drag`).
pub(super) const DOWNLOAD_DRAG: RangeInclusive<i32> = 3 << 26..=(1 << 28) - 1;
/// "Copy image" (`image_copy`).
pub(super) const IMAGE_COPY: RangeInclusive<i32> = 1 << 28..=(3 << 27) - 1;
/// Plugins' content script sessions (`page_scripts`).
pub(super) const PAGE_SCRIPTS: RangeInclusive<i32> = 3 << 27..=(1 << 29) - 1;
/// The PDF viewer's appearance (`pdf_viewer`).
pub(super) const PDF_VIEWER: RangeInclusive<i32> = 1 << 29..=(1 << 30) - 1;
/// The dock bridge's own requests in DevTools' session (`devtools::ID_OFFSET` up).
pub(super) const INSPECTOR: RangeInclusive<i32> = 1 << 30..=i32::MAX;

/// Takes the id `next` holds (a feature's counter, outside `range` at first) and moves
/// `next` on, back to the range's first id after its last.
pub(super) fn take(range: &RangeInclusive<i32>, next: &mut i32) -> i32 {
    let id = if range.contains(next) {
        *next
    } else {
        *range.start()
    };
    *next = if id == *range.end() {
        *range.start()
    } else {
        id + 1
    };
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CEF's own ids and DevTools' frontend's: no feature's range starts below this.
    const RESERVED: RangeInclusive<i32> = 0..=(1 << 22) - 1;

    const ALL: [(&str, RangeInclusive<i32>); 13] = [
        ("reserved", RESERVED),
        ("devtools theme", DEVTOOLS_THEME),
        ("search skin", SEARCH_SKIN),
        ("lock probe", LOCK_PROBE),
        ("upload menu", UPLOAD_MENU),
        ("vim mode", VIM_MODE),
        ("link hints", LINK_HINTS),
        ("page save", PAGE_SAVE),
        ("download drag", DOWNLOAD_DRAG),
        ("image copy", IMAGE_COPY),
        ("page scripts", PAGE_SCRIPTS),
        ("pdf viewer", PDF_VIEWER),
        ("inspector", INSPECTOR),
    ];

    #[test]
    fn no_two_ranges_overlap() {
        for (i, (a, ra)) in ALL.iter().enumerate() {
            assert!(ra.start() <= ra.end(), "{a} is empty");
            for (b, rb) in &ALL[i + 1..] {
                assert!(
                    ra.end() < rb.start() || rb.end() < ra.start(),
                    "{a} {ra:?} overlaps {b} {rb:?}"
                );
            }
        }
    }

    #[test]
    fn the_bridge_and_the_frontend_keep_to_their_ranges() {
        // The bridge numbers its own requests from `ID_OFFSET`, and lets the frontend
        // use the reserved ids only.
        assert_eq!(
            i64::from(*INSPECTOR.start()),
            crate::developer::devtools::ID_OFFSET
        );
        let frontend = crate::developer::devtools::FRONTEND_IDS;
        assert_eq!(frontend.start, i64::from(*RESERVED.start()));
        assert_eq!(frontend.end, i64::from(*RESERVED.end()) + 1);
    }

    #[test]
    fn ids_wrap_within_their_range() {
        let first = *LOCK_PROBE.start();
        // A counter that starts at 0 begins at the range's first id.
        let mut next = 0;
        assert_eq!(take(&LOCK_PROBE, &mut next), first);
        assert_eq!(take(&LOCK_PROBE, &mut next), first + 1);
        // After the last id comes the first again.
        next = *LOCK_PROBE.end();
        assert_eq!(take(&LOCK_PROBE, &mut next), *LOCK_PROBE.end());
        assert_eq!(take(&LOCK_PROBE, &mut next), first);
        // A counter outside the range never hands out an id outside it.
        next = *UPLOAD_MENU.start();
        assert_eq!(take(&LOCK_PROBE, &mut next), first);
        let mut one = 0;
        assert_eq!(take(&DEVTOOLS_THEME, &mut one), *DEVTOOLS_THEME.start());
        assert_eq!(take(&DEVTOOLS_THEME, &mut one), *DEVTOOLS_THEME.start());
    }
}
