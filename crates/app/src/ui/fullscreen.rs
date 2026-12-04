//! Page fullscreen as the browser shows it (ADR 0045): the hint it draws over a page that
//! took the window, naming the site and the key that leaves.
//!
//! A page in fullscreen covers the address field, so it could draw a fake one; the hint
//! is the browser's own (a native overlay, never the page's pixels) and names the site
//! from the address the browser committed for the tab, not from anything the page says.
//! This module holds the pure parts: the words and where they go.

use std::time::Duration;

/// How long the hint stays after the page took the window.
pub const HINT_SHOWN_FOR: Duration = Duration::from_secs(4);

/// Gap between the top of the window and the hint, in DIP.
const HINT_TOP: i32 = 24;

/// Least room left on each side of the hint, in DIP.
const HINT_SIDE: i32 = 16;

/// The site a page at `url` is named by in the hint: the host as Chromium committed it
/// (lower case, an international name in its `xn--` form, so a lookalike shows as what it
/// is), without user information or port. A file is "a local file"; any other address
/// without a host (`data:`, `blob:`, `about:`) is "this page".
pub fn hint_site(url: &str) -> String {
    // `blob:https://…` has a scheme of its own before the inner address.
    let Some((scheme, rest)) = url.split_once("://").filter(|(s, _)| !s.contains(':')) else {
        return "this page".to_string();
    };
    if scheme.eq_ignore_ascii_case("file") {
        return "a local file".to_string();
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host.strip_prefix('[') {
        // An IPv6 address keeps its brackets; its port follows them.
        Some(v6) => v6.split_once(']').map(|(a, _)| format!("[{a}]")),
        None => host.split(':').next().map(str::to_string),
    };
    match host.filter(|h| !h.is_empty() && h != "[]") {
        Some(host) => host.to_ascii_lowercase(),
        None => "this page".to_string(),
    }
}

/// The hint's words for a page at `url`.
pub fn hint_text(url: &str) -> String {
    // "this page" and "a local file" start the sentence; a host keeps its case.
    let site = match hint_site(url).as_str() {
        "this page" => "This page".to_string(),
        "a local file" => "A local file".to_string(),
        host => host.to_string(),
    };
    format!("{site} is full screen. Press Esc to exit.")
}

/// Where the hint goes in a window of `window` (width, height) when it would like to be
/// `wanted` (width, height): centred at the top, narrowed to fit the window with room on
/// both sides. Returns x, y, width and height in window coordinates.
pub fn hint_bounds(window: (i32, i32), wanted: (i32, i32)) -> (i32, i32, i32, i32) {
    let width = wanted.0.min(window.0 - 2 * HINT_SIDE).max(1);
    let height = wanted.1.max(1);
    ((window.0 - width) / 2, HINT_TOP, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hint_names_the_host_the_browser_committed() {
        for (url, site) in [
            ("https://example.org/watch?v=1", "example.org"),
            ("http://127.0.0.1:8765/fs.html", "127.0.0.1"),
            ("https://WWW.Example.org:8443/", "www.example.org"),
            // User information is not the site.
            ("https://bank.example@evil.example/", "evil.example"),
            ("https://user:pass@evil.example:99/x", "evil.example"),
            // A lookalike stays in its xn-- form, as Chromium commits it.
            ("https://xn--pple-43d.com/", "xn--pple-43d.com"),
            ("http://[::1]:8080/", "[::1]"),
            ("http://[2001:db8::1]/", "[2001:db8::1]"),
        ] {
            assert_eq!(hint_site(url), site, "{url}");
        }
    }

    #[test]
    fn addresses_without_a_host_are_named_plainly() {
        for (url, site) in [
            ("file:///home/user/a.html", "a local file"),
            ("FILE:///x", "a local file"),
            ("data:text/html,<h1>bank.example</h1>", "this page"),
            ("blob:https://example.org/1234", "this page"),
            ("about:blank", "this page"),
            ("https:///nohost", "this page"),
            ("http://[]/", "this page"),
            ("", "this page"),
        ] {
            assert_eq!(hint_site(url), site, "{url}");
        }
    }

    #[test]
    fn the_hint_says_how_to_leave() {
        assert_eq!(
            hint_text("https://video.example/watch"),
            "video.example is full screen. Press Esc to exit."
        );
        assert_eq!(
            hint_text("data:text/html,x"),
            "This page is full screen. Press Esc to exit."
        );
        assert_eq!(
            hint_text("file:///tmp/a.html"),
            "A local file is full screen. Press Esc to exit."
        );
        assert_eq!(
            hint_text("http://localhost:3000/"),
            "localhost is full screen. Press Esc to exit."
        );
        assert_eq!(
            hint_text("http://[::1]/"),
            "[::1] is full screen. Press Esc to exit."
        );
    }

    #[test]
    fn the_hint_is_centred_at_the_top_and_fits_the_window() {
        assert_eq!(hint_bounds((1400, 900), (360, 36)), (520, 24, 360, 36));
        // A narrow window narrows the hint, leaving room on both sides.
        assert_eq!(hint_bounds((300, 500), (360, 36)), (16, 24, 268, 36));
        // Nothing becomes empty or negative.
        assert_eq!(hint_bounds((10, 10), (360, 0)), (4, 24, 1, 1));
    }
}
