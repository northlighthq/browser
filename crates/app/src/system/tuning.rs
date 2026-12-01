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
];

/// Merges `ours` into a comma-separated feature list, keeping existing entries.
pub fn merge_features(existing: &str, ours: &[&str]) -> String {
    let mut features: Vec<&str> = existing
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .collect();
    for feature in ours {
        if !features.contains(feature) {
            features.push(feature);
        }
    }
    features.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_features_to_empty_value() {
        assert_eq!(
            merge_features("", DISABLED_FEATURES),
            "SpareRendererForSitePerProcess,BackForwardCache,FedCm"
        );
    }

    #[test]
    fn keeps_existing_features_and_avoids_duplicates() {
        assert_eq!(
            merge_features("Foo, BackForwardCache", DISABLED_FEATURES),
            "Foo,BackForwardCache,SpareRendererForSitePerProcess,FedCm"
        );
    }
}
