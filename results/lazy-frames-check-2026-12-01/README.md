# Lazy loading of embedded frames: not available in CEF 158 (2026-12-01)

Candidate 2 of `../ram-breakdown-2026-12-01/README.md` was to enable Chromium's
`AutomaticLazyFrameLoadingToEmbeds` and `AutomaticLazyFrameLoadingToAds` features, which
deferred off-screen embedded players and ad frames until they came near the viewport,
and so avoid renderers such as the 101-120 MiB one that holds Figma's seventeen Vimeo
players.

No run was made: CEF 158.0.6 (Chromium 158.0.8127.89) does not know either feature.
Neither name, nor `AutomaticLazyFrameLoadingToEmbedUrls` or `LazyFrameLoading`, occurs
in `libcef.so` (`grep -c -a -w <name>` returns 0), and no other feature name containing
"Lazy" relates to frames. Chromium ignores unknown names in `--enable-features`, so a
run with them would have repeated the baseline.

The browser's own feature handling would not have been the obstacle:
`--enable-features` is accepted on throwaway profiles (it is in `guard`'s list of
switches refused on the real profile), and `app.rs` merges the user's value with the
features it enables (`tuning::merge_features`) instead of replacing it.

Remaining ways to avoid such frames (UNVERIFIED, not measured): blocking or deferring
third-party embeds in the shield (a filter or cosmetic rule that turns off-screen embeds
into placeholders), or a page-side `loading="lazy"` rewrite for cross-site iframes.
