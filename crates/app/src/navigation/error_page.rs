//! The browser's own pages: the error page for failed navigations, the page of a tab
//! whose renderer ended, and the new tab page.
//!
//! Alloy-style browsers show a blank page on network errors, so the browser renders
//! its own. The failed URL and error text come from the network and must be escaped.
//! Both pages follow the browser's theme (its resolved look). The error page runs no script; the
//! new tab page runs only its clock, allowed by hash in its Content-Security-Policy.

use crate::navigation::history;
use crate::navigation::search::Template;
use theme::{Colour, Look, Variant};

/// Builds the HTML for a failed navigation.
pub fn render(failed_url: &str, error_text: &str, error_code: i32, look: &Look) -> String {
    let url = escape(failed_url);
    let text = escape(error_text);
    let style = page_style(look);
    let retry = if retryable(failed_url) {
        format!("<a class=\"retry\" href=\"{url}\">Try again</a>")
    } else {
        String::new()
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
         <title>Page not available</title><style>{style}\
         main{{max-width:440px;padding:32px;border-radius:16px;background:var(--card);\
         box-shadow:inset 0 0 0 1px var(--line)}}\
         h1{{margin:0 0 12px;font-size:20px;font-weight:600}}\
         code{{display:block;margin:0 0 16px;color:var(--text-3);font-size:12.5px;word-break:break-all}}\
         p{{margin:0;color:var(--text-2)}}\
         .retry{{display:inline-block;margin-top:20px;padding:8px 14px;border-radius:8px;\
         background:var(--fill);color:var(--text);text-decoration:none}}\
         .retry:hover{{background:var(--fill-hover)}}\
         </style></head><body><main><h1>This page is not available</h1>\
         <code>{url}</code><p>{text} ({error_code})</p>{retry}</main></body></html>"
    )
}

/// Builds the page shown in place of `url` after the process that drew it ended: it
/// crashed, or the system stopped it, for example to free memory. Chromium in Alloy style
/// would keep the dead page's last frame on screen, which looks alive and takes no input.
pub fn crashed(url: &str, look: &Look) -> String {
    let escaped = escape(url);
    let style = page_style(look);
    let reload = if retryable(url) {
        format!("<a class=\"retry\" href=\"{escaped}\">Reload</a>")
    } else {
        String::new()
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
         <title>Page crashed</title><style>{style}\
         main{{max-width:440px;padding:32px;border-radius:16px;background:var(--card);\
         box-shadow:inset 0 0 0 1px var(--line)}}\
         h1{{margin:0 0 12px;font-size:20px;font-weight:600}}\
         code{{display:block;margin:0 0 16px;color:var(--text-3);font-size:12.5px;word-break:break-all}}\
         p{{margin:0;color:var(--text-2)}}\
         .retry{{display:inline-block;margin-top:20px;padding:8px 14px;border-radius:8px;\
         background:var(--fill);color:var(--text);text-decoration:none}}\
         .retry:hover{{background:var(--fill-hover)}}\
         </style></head><body><main><h1>This page stopped working</h1>\
         <code>{escaped}</code><p>The process that showed it ended: it crashed, or the \
         system stopped it, for example to free memory. What was typed into the page is \
         lost.</p>{reload}</main></body></html>"
    )
}

/// Address prefixes the browser's own pages may load again (their retry link, Reload):
/// web and file addresses only, since anything else could be a scheme the address bar
/// refuses on purpose.
const RETRY_PREFIXES: &[&str] = &["http://", "https://", "file://"];

fn retryable(url: &str) -> bool {
    RETRY_PREFIXES.iter().any(|p| url.starts_with(p))
}

/// The address Reload loads in a tab whose main frame shows `shown` while the tab's
/// address is `address`. The browser's own pages (error pages) are `data:` URLs loaded in
/// place of the address; reloading one would only show it again, so Reload loads the
/// address instead, when it is one the page could retry. `None` means an ordinary
/// reload of what is shown.
pub fn retry_address<'a>(shown: &str, address: &'a str) -> Option<&'a str> {
    (shown.starts_with("data:") && retryable(address)).then_some(address)
}

/// The browser's own page in place of an address it stopped: the address and why. What
/// to do (go back, continue) is offered in the sidebar, never as a link here, so the
/// page has nothing a script or a stray click could follow.
pub fn stopped(blocked_url: &str, heading: &str, text: &str, look: &Look) -> String {
    let url = escape(blocked_url);
    let heading = escape(heading);
    let text = escape(text);
    let style = page_style(look);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
         <title>{heading}</title><style>{style}\
         main{{max-width:480px;padding:32px;border-radius:16px;background:var(--card);\
         box-shadow:inset 0 0 0 1px var(--line)}}\
         h1{{margin:0 0 12px;font-size:20px;font-weight:600}}\
         code{{display:block;margin:0 0 16px;color:var(--text-3);font-size:12.5px;word-break:break-all}}\
         p{{margin:0 0 12px;color:var(--text-2)}}\
         </style></head><body><main><h1>{heading}</h1>\
         <code>{url}</code><p>{text}</p><p>The sidebar offers to go back or to continue.</p></main></body></html>"
    )
}

/// A site as the new tab page links it: a pinned tab or a recent site.
pub struct Pinned<'a> {
    pub title: &'a str,
    pub url: &'a str,
    /// A PNG `data:` URL; anything else is left out and the site's initial shows.
    pub favicon: Option<&'a str>,
}

/// Prefix of the favicons the browser re-encodes (`FaviconCallback` in `shell/handlers/display.rs`).
const FAVICON_PREFIX: &str = "data:image/png;base64,";

/// Whether `favicon` is a PNG `data:` URL made only of base64 characters, so it cannot
/// end the attribute it is written into or name anything but an inline image.
fn safe_favicon(favicon: &str) -> bool {
    favicon.strip_prefix(FAVICON_PREFIX).is_some_and(|data| {
        !data.is_empty()
            && data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    })
}

/// The first letter of `host`, upper case, for a site without a favicon.
fn initial(host: &str) -> String {
    host.chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// What the new tab page reports about the session, all counted by the browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NewTabStats {
    /// Ads and trackers blocked on the pages open now.
    pub blocked: u32,
    /// Tabs frozen or discarded (asleep), and all tabs.
    pub asleep: usize,
    pub tabs: usize,
}

/// The new tab page's only script: it shows the local time and date and updates them.
/// The page's Content-Security-Policy allows it by its hash (`CLOCK_HASH`) and nothing
/// else; it reads and sends nothing.
const CLOCK_SCRIPT: &str = "const t=document.getElementById('clock'),d=document.getElementById('date');function f(){const n=new Date();t.textContent=n.toLocaleTimeString([],{hour:'2-digit',minute:'2-digit'});d.textContent=n.toLocaleDateString([],{weekday:'long',day:'numeric',month:'long'})}f();setInterval(f,10000);";
/// Base64 SHA-256 of `CLOCK_SCRIPT` (checked by a test).
const CLOCK_HASH: &str = "2bmbrjaZFMxk2XIAhYrfBeJRwt1YM3YW1zH9Z+DE028=";

/// Address of the new tab page's background photo (`assets/new-tab-braies.jpg`, CC0).
/// The `.invalid` top-level domain never resolves (RFC 2606): the browser answers this
/// address itself, for its own pages only (`shell/handlers/request.rs`), so each new tab
/// refers to one copy of the photo instead of carrying it in its `data:` URL.
pub const PHOTO_URL: &str = "https://new-tab.invalid/photo.jpg";

/// One site as an icon with its name below: pinned tabs and recent sites alike.
fn tile(url: &str, label: &str, title: &str, favicon: Option<&str>) -> String {
    let host = history::host_of(url);
    let icon = match favicon.filter(|f| safe_favicon(f)) {
        Some(src) => format!("<img alt=\"\" src=\"{src}\">"),
        None => escape(&initial(host)),
    };
    format!(
        "<a class=\"tile\" href=\"{url}\" title=\"{title}\"><span class=\"tile-icon\">{icon}</span>\
         <span class=\"tile-name\">{label}</span></a>",
        url = escape(url),
        title = escape(title),
        label = escape(label),
    )
}

/// Page shown in a new tab: the time and date, a search box that submits to the search
/// engine (`engine` names it), the bookmarks, the pinned tabs and the sites visited
/// recently (`recent`, named by their host; only web addresses are linked) and what the
/// browser counted (`stats`), over the photo at [`PHOTO_URL`] (the page's plain colour
/// shows until it loads). Its only script is the clock (`CLOCK_SCRIPT`); the form is
/// plain HTML, so it exists only when the engine's template can be expressed as a form
/// (`Template::form`). Otherwise the page points to the address bar.
pub fn new_tab(
    template: Template<'_>,
    engine: &str,
    bookmarks: &[Pinned<'_>],
    pinned: &[Pinned<'_>],
    recent: &[Pinned<'_>],
    stats: NewTabStats,
    look: &Look,
) -> String {
    let origin = escape(template.origin());
    let engine = escape(engine);
    let style = page_style(look);
    let search = match template.form() {
        Some(form) => {
            let hidden: String = form
                .hidden
                .iter()
                .map(|(name, value)| {
                    format!(
                        "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
                        escape(name),
                        escape(value)
                    )
                })
                .collect();
            format!(
                "<form action=\"{}\" method=\"get\" role=\"search\">{SEARCH_ICON}{hidden}\
                 <input name=\"{}\" type=\"search\" placeholder=\"Search the web\" aria-label=\"Search with {engine}\" autocomplete=\"off\">\
                 <span class=\"engine\">{engine}</span></form>",
                escape(form.action),
                escape(form.param)
            )
        }
        None => "<p class=\"hint\">Type in the address bar to search</p>".to_string(),
    };
    let pins: String = pinned
        .iter()
        .filter(|p| is_web(p.url))
        .map(|p| {
            let label = if p.title.is_empty() {
                history::host_of(p.url)
            } else {
                p.title
            };
            tile(p.url, label, label, p.favicon)
        })
        .collect();
    let marks: String = bookmarks
        .iter()
        .filter(|b| is_web(b.url))
        .map(|b| {
            let host = history::host_of(b.url);
            let label = if b.title.is_empty() { host } else { b.title };
            tile(b.url, label, label, b.favicon)
        })
        .collect();
    let marks = if marks.is_empty() {
        String::new()
    } else {
        format!("<h2>Bookmarks</h2><nav class=\"tiles\" aria-label=\"Bookmarks\">{marks}</nav>")
    };
    let pins = if pins.is_empty() {
        String::new()
    } else {
        format!("<h2>Pinned</h2><nav class=\"tiles\" aria-label=\"Pinned tabs\">{pins}</nav>")
    };
    let recent: String = recent
        .iter()
        .filter(|v| is_web(v.url))
        .map(|v| {
            let host = history::host_of(v.url);
            let title = if v.title.is_empty() { host } else { v.title };
            tile(v.url, host, title, v.favicon)
        })
        .collect();
    let recent = if recent.is_empty() {
        "<p class=\"empty\">Sites you visit show up here. This session's history stays in \
         memory and is gone when the browser closes.</p>"
            .to_string()
    } else {
        format!(
            "<h2>Recent in this session</h2><nav class=\"tiles\" aria-label=\"Recent sites\">{recent}</nav>"
        )
    };
    let asleep = if stats.tabs == 1 { "tab" } else { "tabs" };
    let blocked = if stats.blocked == 1 {
        "ad or tracker"
    } else {
        "ads and trackers"
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'sha256-{CLOCK_HASH}'; img-src data: {PHOTO_URL}; form-action {origin}\">\
         <title>New tab</title><style>{style}\
         body{{position:relative;overflow:hidden;align-items:flex-start;background:#1b2330}}\
         .photo{{position:fixed;inset:0;z-index:-2;width:100%;height:100%;object-fit:cover}}\
         body::before{{content:\"\";position:fixed;inset:0;z-index:-1;\
         background:radial-gradient(ellipse at 50% 40%,rgba(0,0,0,.05),rgba(0,0,0,.45) 75%),\
         linear-gradient(180deg,rgba(0,0,0,.35),rgba(0,0,0,0) 30%,rgba(0,0,0,.35))}}\
         .time{{position:fixed;top:28px;left:36px;color:#fff;text-shadow:0 2px 16px rgba(0,0,0,.35)}}\
         #clock{{display:block;font-size:64px;font-weight:300;letter-spacing:-.02em;line-height:1}}\
         #date{{display:block;margin-top:8px;font-size:15px;opacity:.85}}\
         main{{box-sizing:border-box;width:min(760px,100%);padding:22vh 24px 120px}}\
         form{{position:relative;margin:0 0 30px}}\
         form svg{{position:absolute;z-index:1;top:17px;left:18px;width:18px;height:18px;fill:#5f6670;pointer-events:none}}\
         input{{box-sizing:border-box;width:100%;height:54px;padding:0 120px 0 48px;border:0;border-radius:14px;outline:none;\
         background:#fff;box-shadow:0 10px 32px rgba(0,0,0,.3);color:#1c1f24;font:inherit;font-size:16px}}\
         input::placeholder{{color:#5f6670}}\
         input:focus{{box-shadow:0 0 0 3px rgba(255,255,255,.5),0 10px 32px rgba(0,0,0,.3)}}\
         .engine{{position:absolute;top:15px;right:14px;padding:3px 9px;border-radius:7px;background:#eef0f3;\
         color:#5f6670;font-size:12px;pointer-events:none}}\
         .hint{{margin:0 0 30px;color:#fff;text-align:center}}\
         h2{{margin:0 0 10px;color:rgba(255,255,255,.8);font-size:11.5px;font-weight:600;letter-spacing:.04em;\
         text-align:center;text-transform:uppercase;text-shadow:0 1px 6px rgba(0,0,0,.4)}}\
         .tiles{{display:flex;flex-wrap:wrap;justify-content:center;gap:8px;margin:0 0 22px}}\
         .tile{{display:flex;flex-direction:column;align-items:center;gap:8px;width:88px;padding:10px 0;border-radius:14px;\
         color:#fff;text-decoration:none;font-size:12px;text-shadow:0 1px 6px rgba(0,0,0,.55);transition:background-color .15s,transform .15s}}\
         .tile:hover{{background:rgba(255,255,255,.16);transform:translateY(-2px)}}\
         .tile-icon{{display:flex;align-items:center;justify-content:center;width:52px;height:52px;border-radius:14px;\
         background:rgba(255,255,255,.18);box-shadow:inset 0 0 0 1px rgba(255,255,255,.22),0 6px 18px rgba(0,0,0,.25);\
         backdrop-filter:blur(18px);color:#fff;font-size:19px;font-weight:600}}\
         .tile-icon img{{width:26px;height:26px;border-radius:5px}}\
         .tile-name{{max-width:80px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}}\
         .empty{{margin:0;color:rgba(255,255,255,.85);text-align:center;text-shadow:0 1px 6px rgba(0,0,0,.5)}}\
         .stats{{position:fixed;left:28px;bottom:22px;display:flex;gap:22px;padding:14px 18px;border-radius:16px;\
         background:rgba(20,22,28,.45);box-shadow:inset 0 0 0 1px rgba(255,255,255,.14);backdrop-filter:blur(20px);color:#fff}}\
         .stat strong{{display:block;font-size:26px;font-weight:600;line-height:1.1}}\
         .stat span{{font-size:11.5px;opacity:.75}}\
         .credit{{position:fixed;right:16px;bottom:12px;margin:0;color:rgba(255,255,255,.65);font-size:11px}}\
         </style></head><body><img class=\"photo\" alt=\"\" src=\"{PHOTO_URL}\">\
         <div class=\"time\" aria-live=\"off\"><span id=\"clock\"></span><span id=\"date\"></span></div>\
         <main>{search}{marks}{pins}{recent}</main>\
         <div class=\"stats\"><div class=\"stat\"><strong>{blocked_count}</strong><span>{blocked} blocked on open tabs</span></div>\
         <div class=\"stat\"><strong>{asleep_count}/{tab_count}</strong><span>{asleep} asleep</span></div></div>\
         <p class=\"credit\">Lago di Braies. Photo: Luca Bravo, CC0</p>\
         <script>{CLOCK_SCRIPT}</script></body></html>",
        blocked_count = stats.blocked,
        asleep_count = stats.asleep,
        tab_count = stats.tabs,
    )
}

/// Magnifying glass from Phosphor Icons (regular weight; MIT License, Copyright (c) 2023
/// Phosphor Icons), the same icon the browser UI uses.
const SEARCH_ICON: &str = "<svg viewBox=\"0 0 256 256\" aria-hidden=\"true\"><path d=\"M229.66,218.34l-50.07-50.06a88.11,88.11,0,1,0-11.31,11.31l50.06,50.07a8,8,0,0,0,11.32-11.32ZM40,112a72,72,0,1,1,72,72A72.08,72.08,0,0,1,40,112Z\"/></svg>";

/// Layout and colours shared by the browser's own pages; they match the browser UI's
/// palette in `ui/src/styles/tokens.css`.
/// The pages' palette from the theme's `look`: its ground, surface (the cards), hairline
/// and text; the fainter text levels as the text at 60 % and 41 %, which keeps the
/// pages' own steps (0.55 and 0.38 of white over the dark ground). The fills, the
/// glass and the sheen are overlays of the variant's polarity, as in the interface.
/// Every value is written from a typed colour.
fn page_style(look: &Look) -> String {
    let colour = |c: Colour| look.colour(c).to_string();
    let polarity = match look.variant {
        Variant::Light => {
            "color-scheme:light;--fill:rgba(0,0,0,.06);--fill-hover:rgba(0,0,0,.1);\
             --focus:rgba(0,0,0,.3);--glass:rgba(255,255,255,.62);--sheen:rgba(255,255,255,.7)"
        }
        Variant::Dark => {
            "color-scheme:dark;--fill:rgba(255,255,255,.1);--fill-hover:rgba(255,255,255,.16);\
             --focus:rgba(255,255,255,.3);--glass:rgba(40,40,46,.55);--sheen:rgba(255,255,255,.06)"
        }
    };
    format!(
        ":root{{{polarity};--ground:{};--card:{};--line:{};--text:{};--text-2:{};\
         --text-3:color-mix(in srgb,var(--text) 60%,transparent);\
         --text-4:color-mix(in srgb,var(--text) 41%,transparent)}}\
         body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
         background:var(--ground);color:var(--text);font:14px/1.5 system-ui,sans-serif}}",
        colour(Colour::Ground),
        colour(Colour::Surface),
        colour(Colour::Hairline),
        colour(Colour::Text),
        colour(Colour::Text2),
    )
}

/// Escapes text for use in HTML element content and attribute values.
fn escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation::history::Visit;
    use theme::builtin::default_look;

    fn dark() -> Look {
        default_look(Variant::Dark)
    }

    fn variant(light: bool) -> Look {
        default_look(if light { Variant::Light } else { Variant::Dark })
    }

    #[test]
    fn pages_take_the_looks_colours() {
        let (themes, _) = crate::ui::theme::installed();
        let ember = crate::ui::theme::find(&themes, "builtin.ember")
            .unwrap()
            .look(Variant::Light);
        let html = render("https://x.test", "e", -1, &ember);
        // Ember's light ground and surface, as the theme file gives them.
        assert!(html.contains("--ground:#f4ede4;--card:#fffbf6;"), "{html}");
        // The built-in look keeps the pages' own palette: ground #1c1c1e, text at 0.92.
        let html = render("https://x.test", "e", -1, &dark());
        assert!(html.contains("--ground:#1c1c1e;"));
        assert!(html.contains("--text:#ffffffeb;"));
    }

    #[test]
    fn escapes_markup_in_url_and_text() {
        let html = render(
            "https://x.test/<script>alert(1)</script>",
            "bad \"thing\" & 'more'",
            -105,
            &dark(),
        );
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("bad &quot;thing&quot; &amp; &#39;more&#39;"));
    }

    #[test]
    fn includes_error_code() {
        assert!(
            render("https://x.test", "ERR_NAME_NOT_RESOLVED", -105, &dark()).contains("(-105)")
        );
    }

    #[test]
    fn a_stopped_page_escapes_everything_and_has_no_link_or_script() {
        let html = stopped(
            "https://x.test/<b>?a=\"1\"",
            "<i>Heading</i>",
            "a & b",
            &dark(),
        );
        assert!(html.contains("<code>https://x.test/&lt;b&gt;?a=&quot;1&quot;</code>"));
        assert!(html.contains("<h1>&lt;i&gt;Heading&lt;/i&gt;</h1>"));
        assert!(html.contains("<p>a &amp; b</p>"));
        assert!(!html.contains("<a ") && !html.contains("href"));
        assert!(html.contains("default-src 'none'") && !html.contains("script-src"));
    }

    #[test]
    fn page_forbids_scripts() {
        let html = render("https://x.test", "e", -1, &dark());
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("script-src"));
    }

    #[test]
    fn retry_link_only_for_web_and_file_addresses() {
        for url in ["https://x.test/a", "http://x.test", "file:///tmp/a.html"] {
            assert!(
                render(url, "e", -1, &dark()).contains("class=\"retry\""),
                "{url}"
            );
        }
        for url in [
            "javascript:alert(1)",
            "data:text/html,x",
            "chrome://settings",
        ] {
            assert!(
                !render(url, "e", -1, &dark()).contains("class=\"retry\""),
                "{url}"
            );
        }
    }

    #[test]
    fn crash_page_escapes_the_address_runs_no_script_and_reloads_web_addresses_only() {
        let html = crashed("https://x.test/\"><script>alert(1)</script>", &dark());
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("href=\"https://x.test/&quot;&gt;&lt;script&gt;"));
        assert!(html.contains("<title>Page crashed</title>"));
        for url in ["http://x.test", "file:///tmp/a.html"] {
            assert!(crashed(url, &dark()).contains("class=\"retry\""), "{url}");
        }
        for url in ["javascript:alert(1)", "data:text/html,x", "about:blank", ""] {
            assert!(!crashed(url, &dark()).contains("class=\"retry\""), "{url}");
        }
    }

    #[test]
    fn reload_retries_the_address_behind_the_browsers_own_page() {
        let shown = "data:text/html;charset=utf-8;base64,PCFkb2N0eXBl";
        for address in ["https://x.test/a?b", "http://x.test", "file:///tmp/a.html"] {
            assert_eq!(retry_address(shown, address), Some(address), "{address}");
        }
    }

    #[test]
    fn reload_reloads_a_page_that_is_not_the_browsers_own() {
        // The page itself is shown: an ordinary reload.
        assert_eq!(retry_address("https://x.test/a", "https://x.test/a"), None);
        // A redirect or a change of address by the page: still the page shown.
        assert_eq!(retry_address("https://y.test/", "https://x.test/"), None);
        // The new tab page is a `data:` URL in place of `about:blank`.
        assert_eq!(retry_address("data:text/html,x", "about:blank"), None);
        // Never a scheme the address bar refuses.
        for address in [
            "javascript:alert(1)",
            "data:text/html,x",
            "chrome://settings",
            "",
        ] {
            assert_eq!(
                retry_address("data:text/html,x", address),
                None,
                "{address}"
            );
        }
    }

    #[test]
    fn retry_link_escapes_the_address() {
        let html = render("https://x.test/\"><script>", "e", -1, &dark());
        assert!(html.contains("href=\"https://x.test/&quot;&gt;&lt;script&gt;\""));
        assert!(!html.contains("<script>"));
    }

    fn template(text: &str) -> Template<'_> {
        Template::parse(text).unwrap()
    }

    fn visit(url: &str, title: &str) -> Visit {
        Visit {
            url: url.to_string(),
            title: title.to_string(),
        }
    }

    #[test]
    fn new_tab_links_recent_web_sites_with_escaped_text() {
        let sites = [
            visit("https://a.test/\"><script>", "<b>A</b>"),
            visit("javascript:alert(1)", "evil"),
            visit("https://www.b.test/", ""),
        ];
        let refs: Vec<Pinned> = sites
            .iter()
            .map(|v| Pinned {
                title: &v.title,
                url: &v.url,
                favicon: None,
            })
            .collect();
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &refs,
            NewTabStats::default(),
            &dark(),
        );
        assert!(html.matches("<script").count() == 1 && !html.contains("<b>"));
        assert!(html.contains("href=\"https://a.test/&quot;&gt;&lt;script&gt;\""));
        assert!(!html.contains("javascript:"));
        // Recent sites are named by their host.
        assert!(html.contains("<span class=\"tile-name\">b.test</span>"));
        assert!(html.contains("<span class=\"engine\">DuckDuckGo</span>"));
    }

    #[test]
    fn new_tab_links_pinned_web_tabs_with_safe_favicons_only() {
        let pinned = [
            Pinned {
                title: "Mail",
                url: "https://mail.test/",
                favicon: Some("data:image/png;base64,iVBORw0KGgo="),
            },
            Pinned {
                title: "Hostile icon",
                url: "https://x.test/",
                favicon: Some("data:image/png;base64,AAAA\"><script>"),
            },
            Pinned {
                title: "Other scheme",
                url: "https://y.test/",
                favicon: Some("data:image/svg+xml,<svg>"),
            },
            Pinned {
                title: "Script",
                url: "javascript:alert(1)",
                favicon: None,
            },
        ];
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &pinned,
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(html.contains("<img alt=\"\" src=\"data:image/png;base64,iVBORw0KGgo=\">"));
        // One favicon; the other image is the background photo.
        assert_eq!(html.matches("<img alt=").count(), 1);
        assert!(html.matches("<script").count() == 1 && !html.contains("svg+xml"));
        assert!(!html.contains("javascript:"));
        // A tab without a usable favicon shows its site's initial.
        assert!(html.contains("<span class=\"tile-icon\">X</span>"));
        assert!(html.contains("img-src data:"));
    }

    #[test]
    fn new_tab_loads_its_photo_from_the_browser_address_only() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(html.contains(&format!(
            "<img class=\"photo\" alt=\"\" src=\"{PHOTO_URL}\">"
        )));
        // Images: inline favicons and that one address, nothing else on the web.
        assert!(html.contains(&format!("img-src data: {PHOTO_URL};")));
        assert!(PHOTO_URL.starts_with("https://") && PHOTO_URL.contains(".invalid/"));
    }

    #[test]
    fn new_tab_lists_bookmarks_before_the_pinned_tabs() {
        let marks = [Pinned {
            title: "Docs",
            url: "https://docs.test/",
            favicon: None,
        }];
        let pins = [Pinned {
            title: "Mail",
            url: "https://mail.test/",
            favicon: None,
        }];
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &marks,
            &pins,
            &[],
            NewTabStats::default(),
            &dark(),
        );
        let (b, p) = (
            html.find("aria-label=\"Bookmarks\"").unwrap(),
            html.find("aria-label=\"Pinned tabs\"").unwrap(),
        );
        assert!(b < p);
        let none = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(!none.contains("aria-label=\"Bookmarks\""));
    }

    #[test]
    fn the_clock_script_is_the_only_one_allowed() {
        let digest = ring::digest::digest(&ring::digest::SHA256, CLOCK_SCRIPT.as_bytes());
        assert_eq!(base64(digest.as_ref()), CLOCK_HASH);
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(html.contains(&format!("script-src 'sha256-{CLOCK_HASH}'")));
        assert_eq!(html.matches("<script>").count(), 1);
    }

    #[test]
    fn new_tab_reports_blocked_requests_and_sleeping_tabs() {
        let stats = NewTabStats {
            blocked: 42,
            asleep: 3,
            tabs: 9,
        };
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            stats,
            &dark(),
        );
        assert!(
            html.contains("<strong>42</strong><span>ads and trackers blocked on open tabs</span>")
        );
        assert!(html.contains("<strong>3/9</strong><span>tabs asleep</span>"));
    }

    /// Standard base64 with padding, for checking `CLOCK_HASH`.
    fn base64(bytes: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(char::from(A[(n >> (18 - 6 * i) & 63) as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn new_tab_without_pinned_tabs_has_no_pinned_row() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(!html.contains("aria-label=\"Pinned tabs\""));
    }

    #[test]
    fn new_tab_without_history_says_where_sites_will_appear() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(html.contains("class=\"empty\""));
        assert!(!html.contains("aria-label=\"Recent sites\""));
    }

    #[test]
    fn new_tab_form_submits_to_the_search_engine_only() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(html.contains("action=\"https://duckduckgo.com/\""));
        assert!(html.contains("name=\"q\""));
        assert!(html.contains("form-action https://duckduckgo.com"));
        assert!(html.contains("default-src 'none'"));
        assert!(html.matches("<script").count() == 1);
        assert!(!html.contains("type=\"hidden\""));
    }

    #[test]
    fn new_tab_form_keeps_fixed_parameters() {
        let html = new_tab(
            template("https://s.example:8443/find?lang=en&q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(html.contains("action=\"https://s.example:8443/find\""));
        assert!(html.contains("<input type=\"hidden\" name=\"lang\" value=\"en\">"));
        assert!(html.contains("name=\"q\" type=\"search\""));
        assert!(html.contains("form-action https://s.example:8443\""));
    }

    #[test]
    fn new_tab_without_a_form_when_the_template_cannot_be_one() {
        let html = new_tab(
            template("https://wiki.example/wiki/%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            NewTabStats::default(),
            &dark(),
        );
        assert!(!html.contains("<form"));
        assert!(html.contains("address bar"));
        assert!(html.contains("form-action https://wiki.example\""));
    }

    #[test]
    fn pages_follow_the_theme() {
        for light in [false, true] {
            let scheme = if light {
                "color-scheme:light"
            } else {
                "color-scheme:dark"
            };
            assert!(render("https://x.test", "e", -1, &variant(light)).contains(scheme));
            assert!(
                new_tab(
                    template("https://duckduckgo.com/?q=%s"),
                    "DuckDuckGo",
                    &[],
                    &[],
                    &[],
                    NewTabStats::default(),
                    &variant(light)
                )
                .contains(scheme)
            );
        }
    }
}
