//! The new tab page as the browser serves it: the small `data:` document a new tab
//! loads, the addresses the page asks the browser at, and what the browser answers
//! with (ADR 0071).
//!
//! The document is only a shell, so that each new tab's address stays a few hundred
//! bytes (an address of 450 KB cost about 19 MiB of the browser process per new tab,
//! `results/ntp-after-1-newtab10-2026-12-01`). Its code, styles and data come from
//! `https://new-tab.invalid/`, which never resolves and which the browser answers
//! itself, only to its own pages (`shell/handlers/request.rs`). Everything here is
//! pure: the shell decides who may ask and fills in the answers.

use super::notes::Todo;
use super::{Board, Kind, Motion};
use serde::Serialize;
use std::collections::BTreeMap;

/// The origin the page's code, styles and data come from.
pub const ORIGIN: &str = "https://new-tab.invalid";
/// The page's code and style, built by Vite into `ui/dist/landing/`.
pub const SCRIPT_URL: &str = "https://new-tab.invalid/landing.js";
pub const STYLE_URL: &str = "https://new-tab.invalid/landing.css";
/// The theme's tokens as a style sheet, written from the resolved look.
pub const LOOK_URL: &str = "https://new-tab.invalid/look.css";
/// The page's favicon, Nyzuri's mark, which the tab shows in place of the globe of a
/// page without one. It has no tile, so one image suits the dark and the light theme
/// and a tab opened before the theme changed still matches.
pub const ICON_URL: &str = "https://new-tab.invalid/icon.png";

/// The page's Content-Security-Policy: its code, styles, data and images from the
/// browser's origin and nowhere else, no inline code or style (positions are set
/// through CSSOM, which the policy does not cover), no forms, and frames only for the
/// plugins' tiles, which are `srcdoc` documents without scripts.
pub const POLICY: &str = "default-src 'none'; script-src https://new-tab.invalid/landing.js; \
     style-src https://new-tab.invalid/landing.css https://new-tab.invalid/look.css; \
     img-src data: https://new-tab.invalid; font-src data:; \
     connect-src https://new-tab.invalid; frame-src about:; form-action 'none'; \
     base-uri 'none'";

/// The `data:` document of a new tab: the policy, the run's `token` (hex digits, see
/// [`token_valid`]) for the page to send back, and the references to its code and
/// styles. The look comes after the page's style so that the theme's tokens win.
pub fn document(token: &str) -> String {
    debug_assert!(token_valid(token));
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{POLICY}\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <meta name=\"landing-token\" content=\"{token}\"><title>New tab</title>\
         <link rel=\"icon\" href=\"{ICON_URL}\">\
         <link rel=\"stylesheet\" href=\"{STYLE_URL}\"><link rel=\"stylesheet\" href=\"{LOOK_URL}\">\
         <script defer src=\"{SCRIPT_URL}\"></script></head><body class=\"look\"></body></html>"
    )
}

/// Length of the run's token in hex digits: 128 bits.
pub const TOKEN_LEN: usize = 32;

/// Whether `token` has the token's form: lower-case hex of [`TOKEN_LEN`] digits.
pub fn token_valid(token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The token's text for 16 random bytes.
pub fn token_of(bytes: [u8; 16]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A file the browser serves to its new tab pages from the executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asset {
    Script,
    Style,
    /// The bundled photo (`assets/new-tab-cabin.jpg`).
    Photo,
    /// The favicon (`assets/new-tab-icon.png`).
    Icon,
}

/// What the page asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Files anyone of the browser's own pages may load, including the plugins' tile
    /// frames: nothing in them is the user's.
    Asset(Asset),
    /// The theme's tokens, likewise.
    Look,
    /// The rest needs the page's token: the user's things or changes to them.
    Private { token: String, call: Call },
}

/// The calls that need the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// GET: the page's [`PageState`].
    State,
    /// GET: a kept background image, by its name (checked by `image_file`).
    Image(String),
    /// POST: a [`super::Change`] to the board.
    Change,
    /// POST: a note or a to-do list ([`NotesChange`]).
    Notes,
    /// POST: what the search box holds ([`SearchRequest`]).
    Search,
    /// POST: one of the page's actions ([`Action`]).
    Act,
    /// POST: choose a background image with the system's file chooser.
    ChooseImage,
}

/// The call addressed by `url`, `None` for any other address (which the browser then
/// leaves to the network, where `.invalid` fails like an unknown host). Calls carry
/// the token as their only query parameter, `t`.
pub fn route(url: &str) -> Option<Route> {
    let path = url.strip_prefix(ORIGIN)?.strip_prefix('/')?;
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    if path.contains(['#', '%', '\\']) || path.split('/').any(|s| s == ".." || s == ".") {
        return None;
    }
    let plain = |route: Route| query.is_empty().then_some(route);
    match path {
        "landing.js" => return plain(Route::Asset(Asset::Script)),
        "landing.css" => return plain(Route::Asset(Asset::Style)),
        "cabin.jpg" => return plain(Route::Asset(Asset::Photo)),
        "icon.png" => return plain(Route::Asset(Asset::Icon)),
        "look.css" => return plain(Route::Look),
        _ => {}
    }
    let token = query.strip_prefix("t=")?;
    if !token_valid(token) {
        return None;
    }
    let call = match path {
        "landing/state" => Call::State,
        "landing/change" => Call::Change,
        "landing/notes" => Call::Notes,
        "landing/search" => Call::Search,
        "landing/act" => Call::Act,
        "landing/choose-image" => Call::ChooseImage,
        _ => {
            let name = path.strip_prefix("landing/bg/")?;
            super::image_file(name)?;
            Call::Image(name.to_string())
        }
    };
    Some(Route::Private {
        token: token.to_string(),
        call,
    })
}

/// Whether `call` changes something and so must be a POST, the others a GET.
pub fn is_post(call: &Call) -> bool {
    !matches!(call, Call::State | Call::Image(_))
}

/// Largest request body read from the page.
pub const MAX_BODY: usize = 64 * 1024;

/// A note or to-do list the page saves.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingNotesChange"))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotesChange {
    Note { id: u32, text: String },
    Todos { id: u32, items: Vec<Todo> },
}

/// The search box's text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingSearch"))]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    pub text: String,
}

/// What a click on the page asks the browser to do, besides following a link.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingAction"))]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Show tab `id` (one of [`PageState::recent`]).
    ShowTab { id: u32 },
    /// Reopen the closed tab at `index` in [`PageState::closed`].
    Reopen { index: u32 },
    /// Show workspace `id`.
    ShowWorkspace { id: u32 },
    /// Give the workspace a board of its own (a copy of the shared one), or go back to
    /// the shared one, dropping its own.
    OwnBoard { own: bool },
    /// Place plugin `plugin`'s widget `widget` on the board at `size` (`1x1`...).
    AddPlugin {
        plugin: String,
        widget: String,
        size: String,
    },
    /// When animated backgrounds move.
    Motion { motion: Motion },
}

/// A site on the page: a bookmark or a pinned tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingSite"))]
pub struct Site {
    pub title: String,
    pub url: String,
    /// A PNG `data:` URL of base64 characters only, or none.
    #[cfg_attr(test, ts(type = "string | null"))]
    pub favicon: Option<String>,
}

/// A tab of the workspace, most recently shown first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingTab"))]
pub struct RecentTab {
    pub id: u32,
    pub title: String,
    pub url: String,
    #[cfg_attr(test, ts(type = "string | null"))]
    pub favicon: Option<String>,
    pub asleep: bool,
}

/// A closed tab that can be reopened: its address only (the browser keeps no title).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingClosed"))]
pub struct ClosedTab {
    pub index: u32,
    pub url: String,
}

/// A workspace, as the workspaces widget lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingSpace"))]
pub struct Space {
    pub id: u32,
    pub name: String,
    /// `spaces::Icon` and `spaces::Color` by name.
    pub icon: String,
    pub color: String,
    pub tabs: u32,
    pub current: bool,
}

/// What the browser counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingStats"))]
pub struct Stats {
    pub blocked: u32,
    pub asleep: u32,
    pub tabs: u32,
}

/// A plugin's copy on the board: its HTML, written by the browser from the copy's
/// tree (`plugins::newtab::render`), or why it is not shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingPluginTile"))]
pub struct PluginTile {
    pub key: String,
    /// The plugin's name, which the tile always shows.
    pub plugin: String,
    pub title: String,
    #[cfg_attr(test, ts(type = "string | null"))]
    pub html: Option<String>,
    #[cfg_attr(test, ts(type = "string | null"))]
    pub why: Option<String>,
}

/// A plugin's widget that can be placed on the page, with the sizes it offers there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingOffer"))]
pub struct Offer {
    pub plugin: String,
    pub plugin_name: String,
    pub widget: String,
    pub title: String,
    pub sizes: Vec<String>,
}

/// The sizes one kind of widget can take: `[min w, min h, max w, max h]`.
pub type KindLimits = [u8; 4];

/// Everything the page shows, for the tab that asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingState"))]
pub struct PageState {
    /// A private tab or a container: the quiet page, without the user's things and
    /// without edit mode.
    pub quiet: bool,
    pub board: Board,
    /// The workspace shows a board of its own.
    pub own: bool,
    pub workspace: String,
    pub motion: Motion,
    pub light: bool,
    /// Start in edit mode (the user asked for it from the settings).
    pub edit: bool,
    /// The search engine's name, for the box's label.
    pub engine: String,
    pub favourites: Vec<Site>,
    pub pinned: Vec<Site>,
    pub recent: Vec<RecentTab>,
    pub closed: Vec<ClosedTab>,
    pub workspaces: Vec<Space>,
    pub notes: BTreeMap<u32, String>,
    pub todos: BTreeMap<u32, Vec<Todo>>,
    pub stats: Stats,
    pub plugins: Vec<PluginTile>,
    pub offers: Vec<Offer>,
    /// The plugin chosen to draw the new tab page and why its page is not shown.
    #[cfg_attr(test, ts(type = "string | null"))]
    pub notice: Option<String>,
    /// Each kind's size limits, so that the page's previews keep the browser's rules.
    pub limits: BTreeMap<Kind, KindLimits>,
}

/// Every kind's limits, for [`PageState::limits`].
pub fn limits() -> BTreeMap<Kind, KindLimits> {
    super::Kind::BUILT_IN
        .into_iter()
        .chain([Kind::Plugin])
        .map(|k| {
            let l = k.limits();
            (k, [l.min.0, l.min.1, l.max.0, l.max.1])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn the_document_is_small_and_has_no_inline_code_or_style() {
        let html = document(TOKEN);
        assert!(html.len() < 1200, "{} bytes", html.len());
        assert!(!html.contains("<style"));
        assert!(!html.contains("style="));
        assert!(!html.contains("<script>"));
        assert!(!POLICY.contains("unsafe"));
        assert!(html.contains(&format!("content=\"{POLICY}\"")));
        assert!(html.contains(TOKEN));
        // The theme's tokens come after the page's style, so that they win.
        assert!(html.find(STYLE_URL).unwrap() < html.find(LOOK_URL).unwrap());
    }

    #[test]
    fn the_favicon_is_linked_and_served_from_the_browsers_origin() {
        let html = document(TOKEN);
        assert!(html.contains(&format!("<link rel=\"icon\" href=\"{ICON_URL}\">")));
        assert_eq!(route(ICON_URL), Some(Route::Asset(Asset::Icon)));
        // An image the policy allows: the browser's own origin.
        assert!(ICON_URL.starts_with(&format!("{ORIGIN}/")));
        assert!(POLICY.contains(&format!("img-src data: {ORIGIN};")));
        assert_eq!(route(&format!("{ICON_URL}?t={TOKEN}")), None);
    }

    #[test]
    fn the_policy_allows_nothing_but_the_browsers_origin() {
        for directive in POLICY.split("; ") {
            let mut parts = directive.split_whitespace();
            let name = parts.next().unwrap();
            for source in parts {
                assert!(
                    source.starts_with(ORIGIN) || ["'none'", "data:", "about:"].contains(&source),
                    "{name} allows {source}"
                );
            }
        }
        assert!(POLICY.contains("form-action 'none'"));
    }

    #[test]
    fn tokens_are_32_lower_case_hex_digits() {
        assert!(token_valid(TOKEN));
        assert_eq!(token_of([0xab; 16]), "ab".repeat(16));
        assert!(token_valid(&token_of([7; 16])));
        for bad in [
            "",
            &TOKEN[1..],
            &format!("{TOKEN}0"),
            &TOKEN.to_uppercase(),
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcd\"e",
        ] {
            assert!(!token_valid(bad), "{bad}");
        }
    }

    #[test]
    fn routes_are_matched_exactly() {
        assert_eq!(
            route("https://new-tab.invalid/landing.js"),
            Some(Route::Asset(Asset::Script))
        );
        assert_eq!(route("https://new-tab.invalid/look.css"), Some(Route::Look));
        assert_eq!(
            route(&format!("https://new-tab.invalid/landing/state?t={TOKEN}")),
            Some(Route::Private {
                token: TOKEN.into(),
                call: Call::State
            })
        );
        let image = format!("{}.webp", "e".repeat(64));
        assert_eq!(
            route(&format!(
                "https://new-tab.invalid/landing/bg/{image}?t={TOKEN}"
            )),
            Some(Route::Private {
                token: TOKEN.into(),
                call: Call::Image(image)
            })
        );
        assert!(is_post(&Call::Change));
        assert!(!is_post(&Call::State));
    }

    #[test]
    fn hostile_addresses_route_nowhere() {
        let image = format!("{}.png", "e".repeat(64));
        for url in [
            "https://new-tab.invalid.example.org/landing.js".to_string(),
            "http://new-tab.invalid/landing.js".to_string(),
            "https://new-tab.invalid/landing.js?x=1".to_string(),
            "https://new-tab.invalid/landing.js#x".to_string(),
            "https://new-tab.invalid/Landing.js".to_string(),
            "https://new-tab.invalid/landing/state".to_string(),
            format!("https://new-tab.invalid/landing/state?t={TOKEN}&t={TOKEN}"),
            format!("https://new-tab.invalid/landing/state?x=1&t={TOKEN}"),
            format!(
                "https://new-tab.invalid/landing/state?t={}",
                TOKEN.to_uppercase()
            ),
            format!("https://new-tab.invalid/landing/../landing/state?t={TOKEN}"),
            format!("https://new-tab.invalid/landing/bg/../{image}?t={TOKEN}"),
            format!("https://new-tab.invalid/landing/bg/%2e%2e%2f{image}?t={TOKEN}"),
            format!("https://new-tab.invalid/landing/bg/x/{image}?t={TOKEN}"),
            format!("https://new-tab.invalid/landing/bg/passwd?t={TOKEN}"),
            format!("https://new-tab.invalid/landing/unknown?t={TOKEN}"),
            "https://new-tab.invalid".to_string(),
            "data:text/html,x".to_string(),
        ] {
            assert_eq!(route(&url), None, "{url}");
        }
    }

    #[test]
    fn calls_from_the_page_are_read_strictly() {
        assert_eq!(
            serde_json::from_str::<Action>(r#"{"do":"show_tab","id":4}"#).unwrap(),
            Action::ShowTab { id: 4 }
        );
        for bad in [
            r#"{"do":"show_tab","id":4,"url":"https://x"}"#,
            r#"{"do":"run","command":"close_all"}"#,
            r#"{"do":"motion","motion":"fast"}"#,
        ] {
            assert!(serde_json::from_str::<Action>(bad).is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<SearchRequest>(r#"{"text":"a","engine":"x"}"#).is_err());
        assert!(
            serde_json::from_str::<NotesChange>(r#"{"kind":"note","id":1,"text":"a","x":0}"#)
                .is_err()
        );
    }

    #[test]
    fn the_page_gets_every_kinds_limits() {
        let limits = limits();
        assert_eq!(limits.len(), Kind::BUILT_IN.len() + 1);
        assert_eq!(limits[&Kind::Search], [4, 1, 12, 1]);
    }
}
