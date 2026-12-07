//! The browser's own pages: the error page for failed navigations, the page of a tab
//! whose renderer ended, and a plugin's new tab page (ADR 0032). The browser's own new
//! tab page is the widget grid of `landing` (ADR 0071).
//!
//! Alloy-style browsers show a blank page on network errors, so the browser renders
//! its own. The failed URL and error text come from the network and must be escaped.
//! The pages follow the browser's theme (its resolved look) and run no script.

use theme::{Colour, Look, Variant};

/// The site a failed address names, as the error page shows it: the host (with its port)
/// of a web address, "this file" for a file, otherwise the address itself. Not escaped.
fn site_of(url: &str) -> &str {
    if url.starts_with("file://") {
        return "this file";
    }
    let Some((_, rest)) = url.split_once("://") else {
        return url;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // User and password before an `@` are not the site.
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if host.is_empty() { url } else { host }
}

/// What a failed navigation means, in words: a heading naming the site (`{site}`) and
/// what the user can do. Codes are Chromium's (`net/base/net_error_list.h`); any other
/// gets a plain heading, and the page still shows Chromium's own name for the error.
fn explain(error_code: i32) -> (&'static str, &'static str) {
    match error_code {
        // NAME_NOT_RESOLVED, NAME_RESOLUTION_FAILED
        -105 | -137 => (
            "Cannot find {site}",
            "The address may be mistyped, or the site may no longer exist.",
        ),
        // INTERNET_DISCONNECTED
        -106 => (
            "You are offline",
            "Check the network connection, then try again.",
        ),
        // NETWORK_CHANGED
        -21 => (
            "The network changed",
            "The connection was cut while the network changed. Try again.",
        ),
        // CONNECTION_REFUSED
        -102 => (
            "{site} refused to connect",
            "Nothing answers at this address. The site may be down, or the port may be wrong.",
        ),
        // TIMED_OUT, CONNECTION_TIMED_OUT
        -7 | -118 => (
            "{site} took too long to answer",
            "The site may be busy or down, or the network slow.",
        ),
        // CONNECTION_CLOSED, CONNECTION_RESET, EMPTY_RESPONSE
        -100 | -101 | -324 => (
            "{site} closed the connection",
            "The site stopped answering before it sent the page.",
        ),
        // CONNECTION_FAILED, ADDRESS_UNREACHABLE
        -104 | -109 => (
            "Cannot reach {site}",
            "The network has no way to this address.",
        ),
        // UNSAFE_PORT
        -312 => (
            "The browser does not open {site}",
            "Its port belongs to other services, such as mail, so browsers refuse it.",
        ),
        // FILE_NOT_FOUND
        -6 => (
            "Cannot find {site}",
            "It may have been moved, renamed or deleted.",
        ),
        // TOO_MANY_REDIRECTS
        -310 => (
            "{site} sends the browser in circles",
            "It keeps redirecting to another address. Clearing its cookies may help.",
        ),
        _ => (
            "{site} did not load",
            "Something went wrong on the way to the page.",
        ),
    }
}

/// The symbol the error page shows for what went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Symbol {
    /// The address leads nowhere: no such name or file.
    NotFound,
    /// No network, or it changed.
    Offline,
    /// The site was too slow.
    Slow,
    /// Anything else.
    Broken,
    /// The page's process ended (`crashed`).
    Crashed,
    /// The browser stopped the address (`stopped`).
    Stopped,
}

/// Whether the error says the address leads nowhere (no such host), the only failure
/// for which "Did you mean" is worth asking.
pub fn is_not_found(error_code: i32) -> bool {
    matches!(error_code, -105 | -137)
}

fn symbol(error_code: i32) -> Symbol {
    match error_code {
        -105 | -137 | -6 => Symbol::NotFound,
        -106 | -21 => Symbol::Offline,
        -7 | -118 => Symbol::Slow,
        _ => Symbol::Broken,
    }
}

/// Line drawings in the text colour, one per [`Symbol`].
fn symbol_svg(symbol: Symbol) -> &'static str {
    match symbol {
        Symbol::NotFound => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"10.5\" cy=\"10.5\" r=\"6.5\"/>\
             <path d=\"m15.5 15.5 5 5M8.6 8.7a2 2 0 1 1 2.6 2.4c-.5.2-.7.6-.7 1.1M10.5 14h.01\"/></svg>"
        }
        Symbol::Offline => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M2.5 8.8a14 14 0 0 1 4.7-3M10.6 5a14 14 0 0 1 10.9 3.8\
             M5.6 12.2a9.5 9.5 0 0 1 3.7-2.3M15 10.1a9.5 9.5 0 0 1 3.4 2.1M8.8 15.6a4.5 4.5 0 0 1 6.4 0M12 19.5h.01M3 3l18 18\"/></svg>"
        }
        Symbol::Slow => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"12\" cy=\"12\" r=\"8.5\"/><path d=\"M12 7.5V12l3 2\"/></svg>"
        }
        Symbol::Broken => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M12 3.8 2.8 19.5h18.4L12 3.8zM12 10v4M12 17h.01\"/></svg>"
        }
        Symbol::Crashed => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M6.5 3.5h7l4 4v13h-11z\
             M13.5 3.5v4h4M9 11.5l1.5 1.5L9 14.5M15 11.5l-1.5 1.5 1.5 1.5M9.5 18c1.4-1 3.6-1 5 0\"/></svg>"
        }
        Symbol::Stopped => {
            "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M12 3 4.5 6v5.5c0 4.5 3.2 8.2 7.5 9.5\
             4.3-1.3 7.5-5 7.5-9.5V6L12 3zM9.5 9.5l5 5M14.5 9.5l-5 5\"/></svg>"
        }
    }
}

/// `failed_url` with its mistyped site `typed` (a registrable domain, as in its host)
/// replaced by `meant`, keeping the path: what "Did you mean" links to.
fn corrected(failed_url: &str, typed: &str, meant: &str) -> String {
    let Some((scheme, rest)) = failed_url.split_once("://") else {
        return format!("https://{meant}/");
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(end);
    let lower = host.to_ascii_lowercase();
    let typed = typed.trim_end_matches('.').to_ascii_lowercase();
    match lower.rfind(&typed) {
        Some(at) => format!(
            "{scheme}://{}{meant}{}{tail}",
            &host[..at],
            &host[at + typed.len()..]
        ),
        None => format!("{scheme}://{meant}/"),
    }
}

/// Builds the HTML for a failed navigation over the new tab page's photo: a symbol, what
/// happened in words (`explain`), "Did you mean" when `meant` names the site the address
/// most likely mistypes (with the site typed: `(typed, meant)`), Try again, and
/// Chromium's name and code for the error folded under Details.
pub fn render(
    failed_url: &str,
    error_text: &str,
    error_code: i32,
    look: &Look,
    meant: Option<(&str, &str)>,
) -> String {
    let url = escape(failed_url);
    let text = escape(error_text);
    let site = escape(site_of(failed_url));
    let (heading, advice) = explain(error_code);
    let heading = heading.replace("{site}", &site);
    let icon = symbol_svg(symbol(error_code));
    let suggestion = match meant {
        Some((typed, meant)) if retryable(failed_url) => format!(
            "<p class=\"meant\">Did you mean <a href=\"{}\">{}</a>?</p>",
            escape(&corrected(failed_url, typed, meant)),
            escape(meant)
        ),
        _ => String::new(),
    };
    let retry = if retryable(failed_url) {
        format!("<a class=\"retry\" href=\"{url}\">Try again</a>")
    } else {
        String::new()
    };
    card_page(
        "Page not available",
        look,
        ".meant{margin-top:16px;color:var(--text)}\
         .meant a{color:inherit;font-weight:600;text-underline-offset:3px}\
         details{margin-top:22px;color:var(--text-4);font-size:12px}\
         summary{cursor:pointer;list-style:none}summary::-webkit-details-marker{display:none}\
         summary:hover{color:var(--text-3)}\
         .detail{margin-top:8px;color:var(--text-4);font:12px/1.5 ui-monospace,monospace;word-break:break-all}",
        &format!(
            "<span class=\"symbol\">{icon}</span><h1>{heading}</h1>\
             <p>{advice}</p>{suggestion}{retry}<details><summary>Details</summary>\
             <p class=\"detail\">{url}<br>{text} ({error_code})</p></details>"
        ),
    )
}

/// The frame of the browser's own pages in place of an address: the new tab page's
/// photo, blurred, behind a glass card holding `body`. `title` is the page's title and
/// must be escaped; `css` styles what `body` adds. No script runs and nothing loads but
/// the photo.
fn card_page(title: &str, look: &Look, css: &str, body: &str) -> String {
    let style = page_style(look);
    // The photo stays dark under a dark look and is lifted under a light one, so the
    // card's text keeps its contrast with the glass over it.
    let photo_filter = match look.variant {
        Variant::Dark => "blur(32px) brightness(.5) saturate(1.1)",
        Variant::Light => "blur(32px) brightness(1.15) saturate(.85)",
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src {PHOTO_URL}\">\
         <title>{title}</title><style>{style}\
         body::before{{content:\"\";position:fixed;inset:-64px;z-index:-1;\
         background:var(--ground) url(\"{PHOTO_URL}\") center/cover;filter:{photo_filter}}}\
         main{{width:min(460px,calc(100% - 48px));box-sizing:border-box;padding:36px 36px 28px;\
         border-radius:22px;background:var(--glass);backdrop-filter:blur(24px) saturate(1.2);\
         box-shadow:inset 0 1px 0 var(--sheen),0 24px 60px rgba(0,0,0,.28);text-align:center}}\
         .symbol{{display:grid;place-items:center;width:52px;height:52px;margin:0 auto 18px;\
         border-radius:16px;background:var(--fill);color:var(--text-2)}}\
         .symbol svg{{width:26px;height:26px;fill:none;stroke:currentColor;stroke-width:1.7;\
         stroke-linecap:round;stroke-linejoin:round}}\
         h1{{margin:0 0 8px;font-size:24px;font-weight:650;letter-spacing:-.015em;line-height:1.25;overflow-wrap:anywhere}}\
         p{{margin:0;color:var(--text-2)}}\
         .retry{{display:inline-block;margin-top:24px;padding:8px 18px;border-radius:10px;\
         background:var(--fill);color:var(--text);text-decoration:none;transition:background-color .15s}}\
         .retry:hover{{background:var(--fill-hover)}}\
         {css}</style></head><body><main>{body}</main></body></html>"
    )
}

/// Builds the page shown in place of `url` after the process that drew it ended: it
/// crashed, or the system stopped it, for example to free memory. Chromium in Alloy style
/// would keep the dead page's last frame on screen, which looks alive and takes no input.
pub fn crashed(url: &str, look: &Look) -> String {
    let escaped = escape(url);
    let reload = if retryable(url) {
        format!("<a class=\"retry\" href=\"{escaped}\">Reload</a>")
    } else {
        String::new()
    };
    let icon = symbol_svg(Symbol::Crashed);
    card_page(
        "Page crashed",
        look,
        ".address{margin-top:18px;color:var(--text-4);font:12px/1.5 ui-monospace,monospace;word-break:break-all}",
        &format!(
            "<span class=\"symbol\">{icon}</span><h1>This page stopped working</h1>\
             <p>The process that showed it ended: it crashed, or the system stopped it, \
             for example to free memory. What was typed into the page is lost.</p>\
             {reload}<p class=\"address\">{escaped}</p>"
        ),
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
    let icon = symbol_svg(Symbol::Stopped);
    card_page(
        &heading,
        look,
        "p+p{margin-top:8px}\
         code{display:block;margin-top:24px;color:var(--text-4);font:12px/1.5 ui-monospace,monospace;word-break:break-all}",
        &format!(
            "<span class=\"symbol\">{icon}</span><h1>{heading}</h1>\
             <p>{text}</p><p>The sidebar offers to go back or to continue.</p><code>{url}</code>"
        ),
    )
}

/// Where the new tab page asks for search suggestions, with the input as `q`. Answered
/// by the browser itself, for its own pages only (`shell/handlers/request.rs`).
pub const SUGGEST_URL: &str = "https://new-tab.invalid/suggest?q=";

/// The input of a suggestion request to [`SUGGEST_URL`]: `q` percent-decoded as UTF-8,
/// or `None` for any other address or an input that does not decode.
pub fn suggest_query(url: &str) -> Option<String> {
    let raw = url.strip_prefix(SUGGEST_URL)?;
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.bytes();
    while let Some(b) = rest.next() {
        match b {
            b'%' => {
                let hex = [rest.next()?, rest.next()?];
                let hex = std::str::from_utf8(&hex).ok()?;
                bytes.push(u8::from_str_radix(hex, 16).ok()?);
            }
            // Never written by `encodeURIComponent`; a request with them is not the page's.
            b'&' | b'#' => return None,
            _ => bytes.push(b),
        }
    }
    String::from_utf8(bytes).ok()
}

/// Address of the new tab page's background photo (`assets/new-tab-cabin.jpg`, CC0).
/// The `.invalid` top-level domain never resolves (RFC 2606): the browser answers this
/// address itself, for its own pages only (`shell/handlers/request.rs`), so each new tab
/// refers to one copy of the photo instead of carrying it in its `data:` URL.
pub const PHOTO_URL: &str = "https://new-tab.invalid/cabin.jpg";

/// The look of the nodes `plugins::newtab::render` writes (classes `pw-*`): tones from
/// the theme's look, everything else in the page's own text colour.
pub fn plugin_style(look: &Look) -> String {
    let colour = |c: Colour| look.colour(c).to_string();
    format!(
        ":root{{--tone-accent:{};--tone-positive:{};--tone-warning:{};--tone-danger:{}}}\
         .pw-stack{{display:flex;flex-direction:column;min-width:0}}\
         .pw-row{{flex-direction:row;flex-wrap:wrap;align-items:center}}\
         .pw-gap-none{{gap:0}}.pw-gap-small{{gap:4px}}.pw-gap-medium{{gap:8px}}.pw-gap-large{{gap:16px}}\
         .pw-spacer{{display:block}}.pw-spacer.pw-gap-small{{height:4px}}.pw-spacer.pw-gap-medium{{height:8px}}\
         .pw-spacer.pw-gap-large{{height:16px}}\
         .pw-grid{{display:grid;gap:8px}}\
         .pw-columns-1{{grid-template-columns:minmax(0,1fr)}}.pw-columns-2{{grid-template-columns:repeat(2,minmax(0,1fr))}}\
         .pw-columns-3{{grid-template-columns:repeat(3,minmax(0,1fr))}}.pw-columns-4{{grid-template-columns:repeat(4,minmax(0,1fr))}}\
         .pw-divider{{width:100%;height:1px;margin:4px 0;border:0;background:currentColor;opacity:.16}}\
         .pw-text{{margin:0;overflow-wrap:anywhere}}.pw-size-small{{font-size:12px;opacity:.78}}\
         .pw-tone-accent{{color:var(--tone-accent)}}.pw-tone-positive{{color:var(--tone-positive)}}\
         .pw-tone-warning{{color:var(--tone-warning)}}.pw-tone-danger{{color:var(--tone-danger)}}\
         .pw-badge{{align-self:flex-start;padding:1px 8px;border-radius:9px;background:color-mix(in srgb,currentColor 18%,transparent);\
         font-size:11px;font-weight:600}}\
         .pw-icon{{display:inline-block;width:8px;height:8px;border-radius:50%;background:currentColor}}\
         .pw-image{{display:block;width:32px;height:32px;border-radius:6px;background:color-mix(in srgb,currentColor 18%,transparent)}}\
         .pw-meter{{display:flex;flex-direction:column;gap:4px;width:100%}}.pw-label{{font-size:12px}}\
         .pw-tag{{font-size:11px;opacity:.7}}\
         .pw-bar{{appearance:none;width:100%;height:6px;border:0;border-radius:3px;overflow:hidden;\
         background:color-mix(in srgb,currentColor 22%,transparent)}}\
         .pw-bar::-webkit-progress-bar{{background:transparent}}\
         .pw-bar::-webkit-progress-value{{border-radius:3px;background:currentColor}}\
         .pw-spark{{display:block;width:100%;height:32px}}\
         .pw-spark polyline{{fill:none;stroke:currentColor;stroke-width:1.5;vector-effect:non-scaling-stroke}}\
         .pw-link{{display:inline-flex;align-items:baseline;gap:6px;border-radius:4px;color:inherit;text-decoration:none}}\
         .pw-link:hover{{text-decoration:underline}}\
         .pw-link:focus-visible{{outline:2px solid currentColor;outline-offset:2px}}\
         .pw-host{{font-size:11px;opacity:.6}}\
         .pw-list{{display:flex;flex-direction:column;gap:4px;margin:0;padding:0;list-style:none}}",
        colour(Colour::Accent),
        colour(Colour::Good),
        colour(Colour::Warn),
        colour(Colour::Bad),
    )
}

/// The new tab page drawn by the plugin `plugin` (its name), which the user chose to
/// replace the browser's (ADR 0032): `body` is HTML the browser wrote from the plugin's
/// tree (`plugins::newtab::render`). It runs no script, loads nothing and submits
/// nothing; its links are ordinary navigations. A line at the bottom names the plugin.
pub fn plugin_new_tab(plugin: &str, body: &str, look: &Look) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
         <title>New tab</title><style>{style}\
         body{{display:block}}\
         main{{box-sizing:border-box;width:min(960px,100%);margin:0 auto;padding:56px 32px 72px;\
         animation:rise .4s cubic-bezier(.16,1,.3,1)}}\
         @keyframes rise{{from{{opacity:0;transform:translateY(6px)}}}}\
         .credit{{position:fixed;right:16px;bottom:12px;margin:0;color:var(--text-3);font-size:11px}}\
         {plugin_style}</style></head><body><main class=\"plugin-page\">{body}</main>\
         <p class=\"credit\">New tab page from {plugin}</p></body></html>",
        style = page_style(look),
        plugin_style = plugin_style(look),
        plugin = escape(plugin),
    )
}

/// Layout and colours shared by the browser's own pages; they match the browser UI's
/// palette in `ui/src/styles/tokens.css`.
/// The pages' palette from the theme's `look`: its ground and text; the fainter text levels as the text at 60 % and 41 %, which keeps the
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
        ":root{{{polarity};--ground:{};--text:{};--text-2:{};\
         --text-3:color-mix(in srgb,var(--text) 60%,transparent);\
         --text-4:color-mix(in srgb,var(--text) 41%,transparent)}}\
         body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
         background:var(--ground);color:var(--text);font:14px/1.5 system-ui,sans-serif}}",
        colour(Colour::Ground),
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
        let html = render("https://x.test", "e", -1, &ember, None);
        // Ember's light ground and text, as the theme file gives them.
        assert!(
            html.contains("--ground:#f4ede4;--text:#24170ce6;"),
            "{html}"
        );
        // The built-in look keeps the pages' own palette: ground #1c1c1e, text at 0.92.
        let html = render("https://x.test", "e", -1, &dark(), None);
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
            None,
        );
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("bad &quot;thing&quot; &amp; &#39;more&#39;"));
    }

    #[test]
    fn the_heading_names_the_site_by_its_host() {
        let html = render(
            "https://user:pw@shop.test:8443/a?b#c",
            "ERR_NAME_NOT_RESOLVED",
            -105,
            &dark(),
            None,
        );
        assert!(html.contains("<h1>Cannot find shop.test:8443</h1>"));
        assert!(html.contains("mistyped"));
    }

    #[test]
    fn every_explained_code_has_its_own_words_and_others_a_plain_heading() {
        for code in [
            -105, -137, -106, -21, -102, -7, -118, -100, -101, -324, -104, -109, -310, -312, -6,
        ] {
            assert_ne!(explain(code), explain(-1), "code {code}");
        }
        let html = render("https://x.test", "ERR_SOMETHING", -999, &dark(), None);
        assert!(html.contains("<h1>x.test did not load</h1>"));
    }

    #[test]
    fn a_file_or_odd_address_is_named_without_a_host() {
        assert_eq!(site_of("file:///home/a/b.html"), "this file");
        assert_eq!(site_of("about:nothing"), "about:nothing");
        assert_eq!(site_of("https:///path"), "https:///path");
    }

    #[test]
    fn the_site_in_the_heading_is_escaped() {
        let html = render("https://<b>x/", "e", -105, &dark(), None);
        assert!(html.contains("Cannot find &lt;b&gt;x"));
        assert!(!html.contains("<b>x"));
    }

    #[test]
    fn a_mistyped_address_links_the_meant_site_keeping_its_path() {
        let html = render(
            "https://www.gogle.com/search?q=1",
            "ERR_NAME_NOT_RESOLVED",
            -105,
            &dark(),
            Some(("gogle.com", "google.com")),
        );
        assert!(html.contains(
            "Did you mean <a href=\"https://www.google.com/search?q=1\">google.com</a>?"
        ));
        assert_eq!(
            corrected("http://GOGLE.com", "gogle.com", "google.com"),
            "http://google.com"
        );
        // Escaped like everything else, and only for addresses the page could retry.
        let html = render(
            "https://a.test",
            "e",
            -105,
            &dark(),
            Some(("a.test", "<b>")),
        );
        assert!(html.contains("&lt;b&gt;") && !html.contains("<b>"));
        let html = render("chrome://x", "e", -105, &dark(), Some(("x", "y.test")));
        assert!(!html.contains("Did you mean"));
    }

    #[test]
    fn each_kind_of_failure_has_its_symbol_and_details_stay_folded() {
        assert_eq!(symbol(-105), Symbol::NotFound);
        assert_eq!(symbol(-106), Symbol::Offline);
        assert_eq!(symbol(-118), Symbol::Slow);
        assert_eq!(symbol(-999), Symbol::Broken);
        let html = render("https://x.test", "ERR_X", -1, &dark(), None);
        assert!(html.contains("<details><summary>Details</summary>"));
        assert!(html.contains("img-src https://new-tab.invalid/cabin.jpg"));
    }

    #[test]
    fn includes_error_code() {
        assert!(
            render(
                "https://x.test",
                "ERR_NAME_NOT_RESOLVED",
                -105,
                &dark(),
                None
            )
            .contains("(-105)")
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

    /// The custom properties `html` uses (`var(--x)`) that it never declares
    /// (`--x:`): each falls back to nothing, so a card loses its background or edge.
    fn undeclared_properties(html: &str) -> Vec<String> {
        let mut missing: Vec<String> = html
            .split("var(--")
            .skip(1)
            .filter_map(|rest| rest.split([')', ',']).next())
            .filter(|name| !html.contains(&format!("--{name}:")))
            .map(str::to_string)
            .collect();
        missing.dedup();
        missing
    }

    #[test]
    fn the_browsers_pages_declare_every_property_they_use() {
        for look in [dark(), variant(true)] {
            let pages = [
                ("error", render("https://x.test", "e", -105, &look, None)),
                ("crash", crashed("https://x.test", &look)),
                ("stopped", stopped("https://x.test", "h", "t", &look)),
            ];
            for (name, html) in pages {
                assert_eq!(undeclared_properties(&html), Vec::<String>::new(), "{name}");
            }
        }
    }

    #[test]
    fn page_forbids_scripts() {
        let html = render("https://x.test", "e", -1, &dark(), None);
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("script-src"));
    }

    #[test]
    fn retry_link_only_for_web_and_file_addresses() {
        for url in ["https://x.test/a", "http://x.test", "file:///tmp/a.html"] {
            assert!(
                render(url, "e", -1, &dark(), None).contains("class=\"retry\""),
                "{url}"
            );
        }
        for url in [
            "javascript:alert(1)",
            "data:text/html,x",
            "chrome://settings",
        ] {
            assert!(
                !render(url, "e", -1, &dark(), None).contains("class=\"retry\""),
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
        let html = render("https://x.test/\"><script>", "e", -1, &dark(), None);
        assert!(html.contains("href=\"https://x.test/&quot;&gt;&lt;script&gt;\""));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn suggestion_requests_decode_their_input_as_utf8() {
        assert_eq!(
            suggest_query(&format!("{SUGGEST_URL}caf%C3%A9%20bar")).as_deref(),
            Some("café bar")
        );
        assert_eq!(suggest_query(SUGGEST_URL).as_deref(), Some(""));
        for bad in [
            format!("{SUGGEST_URL}%"),
            format!("{SUGGEST_URL}%4"),
            format!("{SUGGEST_URL}%zz"),
            format!("{SUGGEST_URL}%C3"),
            format!("{SUGGEST_URL}a&q=b"),
            format!("{SUGGEST_URL}a#b"),
            "https://new-tab.invalid/suggest?x=a".to_string(),
            "https://evil.test/suggest?q=a".to_string(),
            PHOTO_URL.to_string(),
        ] {
            assert_eq!(suggest_query(&bad), None, "{bad}");
        }
    }

    #[test]
    fn pages_follow_the_theme() {
        for light in [false, true] {
            let scheme = if light {
                "color-scheme:light"
            } else {
                "color-scheme:dark"
            };
            assert!(render("https://x.test", "e", -1, &variant(light), None).contains(scheme));
            assert!(plugin_new_tab("Feeds", "", &variant(light)).contains(scheme));
        }
    }

    #[test]
    fn a_plugins_new_tab_page_runs_no_script_and_names_the_plugin() {
        let html = plugin_new_tab(
            "<b>Feeds</b>",
            "<p class=\"pw-text pw-tone-neutral pw-size-body\">Hi</p>",
            &dark(),
        );
        assert!(html.contains("content=\"default-src 'none'; style-src 'unsafe-inline'\""));
        assert!(!html.contains("<script") && !html.contains("script-src"));
        assert!(html.contains("New tab page from &lt;b&gt;Feeds&lt;/b&gt;"));
        assert!(html.contains("<main class=\"plugin-page\"><p class=\"pw-text"));
    }

    #[test]
    fn pages_with_plugins_declare_every_property_they_use() {
        for look in [dark(), variant(true)] {
            let page = plugin_new_tab("Feeds", "", &look);
            assert_eq!(undeclared_properties(&page), Vec::<String>::new());
        }
    }
}
