//! Chromium switches applied by the browser process to reduce memory and CPU use.
//!
//! Each entry was measured with `tools/bench/memory.mjs` unless its comment says
//! otherwise; none weakens the sandbox or site isolation.
//!
//! Measured and rejected: `--process-per-site` halves memory while every tab is alive,
//! but a renderer shared by same-site tabs keeps the memory of discarded tabs for as
//! long as one of them stays open, which defeats the tab governor.
//! `--enable-low-end-device-mode`, `--js-flags=--optimize-for-size`, Skia cache limits
//! (`--skia-font-cache-limit-mb`, `--skia-resource-cache-limit-mb`) and the
//! `MemoryPurgeOnFreeze` feature made no measurable difference; retested after the glibc
//! heap tuning, `MemoryPurgeOnFreeze` still changes nothing, because Chromium already
//! shrinks a hidden renderer before the governor freezes it
//! (`results/tabpurge-screen-2026-11-29`, `results/tp-base-1-mixed5-2026-11-29`).
//! Kernel samepage merging was not tried: merging pages across renderers enables
//! timing side channels between sites.

/// Switches added to the browser process command line.
pub const SWITCHES: &[&str] = &[
    // No extension system beyond the built-in PDF viewer (which keeps working). Removes
    // a component extension whose service worker kept a renderer alive at all times:
    // 56 MB less PSS and two fewer processes with one blank tab, and less attack
    // surface. Third-party extensions are not supported.
    "disable-extensions",
    // `disable-extensions` does not stop component extensions with a background
    // service worker. CEF 158 still loads Chrome's "Gemini in Chrome" component
    // extension, whose worker runs in its own renderer and accepts messages from
    // google.com pages. This switch stops it; the PDF viewer keeps working. Checked
    // with the DevTools target list (`tools/e2e/smoke.mjs`): the worker was running
    // 15 s after start and gone after 30 s, so it barely shows in steady-state memory.
    "disable-component-extensions-with-background-pages",
];

/// Chromium features disabled by the browser process.
pub const DISABLED_FEATURES: &[&str] = &[
    // Pre-launched renderer kept warm for the next navigation: one idle process.
    "SpareRendererForSitePerProcess",
    // Keeps the previous page of every tab alive in memory for instant back navigation.
    "BackForwardCache",
    // Federated sign-in (FedCM) shows a Chrome dialog that the Alloy runtime does not
    // provide; a site calling the API crashed the browser in IdentityDialogController.
    "FedCm",
    // The platform keyboard grab behind a page's `navigator.keyboard.lock()`
    // (`ui/aura/window_tree_host.cc`): with it, a page in fullscreen that a stock
    // libcef lets lock the keyboard also takes the desktop's own shortcuts. It does not
    // stop the lock inside the browser, which only the libcef patch refuses (ADR 0052);
    // a second layer for a stock libcef. Chromium 158 names the feature after its
    // identifier (`kSystemKeyboardLock`), so `strings libcef.so` shows it with a `k`.
    "SystemKeyboardLock",
];

/// Chromium features disabled by the browser process on this platform only.
pub const PLATFORM_DISABLED_FEATURES: &[&str] = if cfg!(target_os = "linux") {
    // Linux, where CEF hands print jobs to the browser's print handler: out-of-process
    // printing sends the rendered job to a print backend service that knows nothing of
    // that handler. Every job failed there ("Error rendering printed document via
    // service", then Chromium's own error dialog) and the handler never received the
    // PDF. In process, CEF writes the job's PDF to a file and hands it to
    // `shell::handlers::print` (ADR 0043). Kept on elsewhere: on Windows the system's
    // print dialog and printer drivers are used, which the service isolates. Checked by
    // the end-to-end check `downloads.printSavesPdf`.
    &["EnableOopPrintDrivers"]
} else {
    &[]
};

/// Chromium features enabled by the browser process.
pub const ENABLED_FEATURES: &[&str] = &[
    // Chromium's background purge: Blink's `MemoryPurgeManager` sends a hidden renderer
    // a critical memory-pressure signal at a random time between the two delays after
    // it was hidden (1 and 4 min by default), and V8 and Oilpan then mark the whole
    // heap. Compressing a tab before that wastes the compression: the collection read
    // 70 % of the compressed memory back from zram within 150 s
    // (`results/frozen-touch-2026-12-01`). At 15-20 s the purge is over before the
    // governor freezes a tab (30 s) and before it compresses one, which waits for
    // `governor::BACKGROUND_PURGE_MAX_DELAY` plus a margin for the collection; a test
    // keeps the maximum here equal to that constant. Memory only: no protection changes.
    "MemoryPurgeInBackground:memory_purge_background_min_delay/15s/memory_purge_background_max_delay/20s",
];

/// The feature an entry of a feature list names: `*Name<Study.Group:param/value`
/// names `Name`.
pub(crate) fn feature_name(entry: &str) -> &str {
    let entry = entry.trim().trim_start_matches('*');
    entry.split(['<', ':']).next().unwrap_or(entry).trim()
}

/// Merges `ours` into a comma-separated feature list, keeping existing entries. An entry
/// of ours is left out when the list already names its feature, with or without
/// parameters: the value given on the command line wins, and Chromium never sees one
/// feature twice. (A feature in `--disable-features` stays disabled whatever
/// `--enable-features` says: Chromium registers the disabled list first.)
pub fn merge_features(existing: &str, ours: &[&str]) -> String {
    let mut features: Vec<&str> = existing
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .collect();
    for feature in ours {
        let name = feature_name(feature);
        if !features.iter().any(|f| feature_name(f) == name) {
            features.push(feature);
        }
    }
    features.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::governor::BACKGROUND_PURGE_MAX_DELAY;
    use std::time::Duration;

    #[test]
    fn printing_stays_out_of_process_except_on_linux() {
        assert_eq!(
            PLATFORM_DISABLED_FEATURES.contains(&"EnableOopPrintDrivers"),
            cfg!(target_os = "linux")
        );
    }

    #[test]
    fn adds_features_to_empty_value() {
        assert_eq!(
            merge_features("", DISABLED_FEATURES),
            "SpareRendererForSitePerProcess,BackForwardCache,FedCm,SystemKeyboardLock"
        );
    }

    #[test]
    fn keeps_existing_features_and_avoids_duplicates() {
        assert_eq!(
            merge_features("Foo, BackForwardCache", DISABLED_FEATURES),
            "Foo,BackForwardCache,SpareRendererForSitePerProcess,FedCm,SystemKeyboardLock"
        );
    }

    const PURGE: &str = "MemoryPurgeInBackground:memory_purge_background_min_delay/15s/memory_purge_background_max_delay/20s";

    #[test]
    fn a_feature_given_on_the_command_line_keeps_its_value() {
        for existing in [
            "MemoryPurgeInBackground",
            " MemoryPurgeInBackground ",
            "*MemoryPurgeInBackground",
            "MemoryPurgeInBackground<Study",
            "MemoryPurgeInBackground<Study.Group:memory_purge_background_max_delay/1s",
            "MemoryPurgeInBackground:memory_purge_background_min_delay/10s",
            "Foo,MemoryPurgeInBackground:memory_purge_background_max_delay/4m,Bar",
            PURGE,
        ] {
            let merged = merge_features(existing, ENABLED_FEATURES);
            assert_eq!(
                merged.matches("MemoryPurgeInBackground").count(),
                1,
                "{existing:?} -> {merged:?}"
            );
            assert!(
                merged.starts_with(existing.trim().split(',').next().unwrap()),
                "{existing:?} -> {merged:?}"
            );
        }
    }

    #[test]
    fn features_that_only_share_a_prefix_are_different_features() {
        assert_eq!(
            merge_features("MemoryPurge,MemoryPurgeInBackgroundX", &[PURGE]),
            format!("MemoryPurge,MemoryPurgeInBackgroundX,{PURGE}")
        );
        assert_eq!(merge_features("", &[PURGE]), PURGE);
    }

    #[test]
    fn the_background_purge_ends_by_the_governors_assumed_maximum() {
        assert!(ENABLED_FEATURES.contains(&PURGE));
        let (name, params) = PURGE.split_once(':').unwrap();
        assert_eq!(name, "MemoryPurgeInBackground");
        let params: Vec<&str> = params.split('/').collect();
        let seconds = |key: &str| {
            let at = params.iter().position(|p| *p == key).unwrap();
            let value = params[at + 1].strip_suffix('s').unwrap();
            Duration::from_secs(value.parse().unwrap())
        };
        let min = seconds("memory_purge_background_min_delay");
        let max = seconds("memory_purge_background_max_delay");
        assert!(min <= max);
        assert_eq!(max, BACKGROUND_PURGE_MAX_DELAY);
    }
}
