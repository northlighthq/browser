//! The browser's own pages: the error page for failed navigations and the new tab page.
//!
//! Alloy-style browsers show a blank page on network errors, so the browser renders
//! its own. The failed URL and error text come from the network and must be escaped.
//! Both pages follow the browser's theme (`light`) and run no script.

use crate::history;
use crate::search::Template;

/// Builds the HTML for a failed navigation.
pub fn render(failed_url: &str, error_text: &str, error_code: i32, light: bool) -> String {
    let url = escape(failed_url);
    let text = escape(error_text);
    let style = page_style(light);
    // Only web and file addresses get a retry link; anything else could be a scheme
    // the address bar refuses on purpose.
    let retry = if ["http://", "https://", "file://"]
        .iter()
        .any(|s| failed_url.starts_with(s))
    {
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

/// A site as the new tab page links it: a pinned tab or a recent site.
pub struct Pinned<'a> {
    pub title: &'a str,
    pub url: &'a str,
    /// A PNG `data:` URL; anything else is left out and the site's initial shows.
    pub favicon: Option<&'a str>,
}

/// Prefix of the favicons the browser re-encodes (`favicon` in shell.rs).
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

/// Prefix of the background photo `shell.rs` hands to `new_tab`.
const PHOTO_PREFIX: &str = "data:image/jpeg;base64,";

/// Whether `photo` is a JPEG `data:` URL made only of base64 characters.
fn safe_photo(photo: &str) -> bool {
    photo.strip_prefix(PHOTO_PREFIX).is_some_and(|data| {
        !data.is_empty()
            && data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    })
}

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

/// Page shown in a new tab: the browser's mark, a search box that submits to the search
/// engine (`engine` names it), the bookmarks, the pinned tabs and the sites visited recently (`recent`,
/// named by their host; only web addresses are linked), over `photo` (a JPEG `data:` URL; without one the page keeps
/// its plain colour). It runs no script; the form is plain HTML, so it exists only when
/// the engine's template can be expressed as a form (`Template::form`). Otherwise the
/// page points to the address bar.
pub fn new_tab(
    template: Template<'_>,
    engine: &str,
    bookmarks: &[Pinned<'_>],
    pinned: &[Pinned<'_>],
    recent: &[Pinned<'_>],
    photo: Option<&str>,
    light: bool,
) -> String {
    let origin = escape(template.origin());
    let engine = escape(engine);
    let style = page_style(light);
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
    let (backdrop, credit) = match photo.filter(|p| safe_photo(p)) {
        Some(src) => (
            format!("<img class=\"photo\" alt=\"\" src=\"{src}\">"),
            "<p class=\"credit\">Lago di Braies. Photo: Luca Bravo, CC0</p>",
        ),
        None => (String::new(), ""),
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action {origin}\">\
         <title>New tab</title><style>{style}\
         body{{position:relative;overflow:hidden;align-items:flex-start;background:#1b2330}}\
         .photo{{position:fixed;inset:0;z-index:-2;width:100%;height:100%;object-fit:cover}}\
         body::before{{content:\"\";position:fixed;inset:0;z-index:-1;\
         background:linear-gradient(180deg,rgba(0,0,0,.5) 0%,rgba(0,0,0,.18) 45%,rgba(0,0,0,.5) 100%)}}\
         main{{box-sizing:border-box;width:min(640px,100%);padding:16vh 24px 24px}}\
         .brand{{display:flex;align-items:center;justify-content:center;gap:14px;margin:0 0 30px;\
         color:#fff;font-size:44px;font-weight:600;letter-spacing:-.01em;text-shadow:0 1px 10px rgba(0,0,0,.3)}}\
         .brand svg{{width:56px;height:56px}}\
         form{{position:relative;margin:0 0 34px}}\
         form svg{{position:absolute;z-index:1;top:15px;left:16px;width:18px;height:18px;fill:#5f6670;pointer-events:none}}\
         input{{box-sizing:border-box;width:100%;height:48px;padding:0 116px 0 44px;border:0;border-radius:10px;outline:none;\
         background:#fff;box-shadow:0 8px 28px rgba(0,0,0,.28);color:#1c1f24;font:inherit;font-size:15px}}\
         input::placeholder{{color:#80868f}}\
         input:focus{{box-shadow:0 0 0 3px rgba(255,255,255,.45),0 8px 28px rgba(0,0,0,.28)}}\
         .engine{{position:absolute;top:13px;right:12px;padding:2px 8px;border-radius:6px;background:#eef0f3;\
         color:#5f6670;font-size:12px;pointer-events:none}}\
         .hint{{margin:0 0 34px;color:#fff;text-align:center}}\
         h2{{margin:0 0 12px;color:rgba(255,255,255,.85);font-size:12px;font-weight:600;text-align:center;\
         text-shadow:0 1px 6px rgba(0,0,0,.4)}}\
         .tiles{{display:flex;flex-wrap:wrap;justify-content:center;gap:6px;margin:0 0 26px}}\
         .tile{{display:flex;flex-direction:column;align-items:center;gap:7px;width:84px;padding:8px 0;border-radius:10px;\
         color:#fff;text-decoration:none;font-size:11.5px;text-shadow:0 1px 6px rgba(0,0,0,.55);transition:background-color .12s}}\
         .tile:hover{{background:rgba(255,255,255,.14)}}\
         .tile-icon{{display:flex;align-items:center;justify-content:center;width:44px;height:44px;border-radius:12px;\
         background:rgba(255,255,255,.92);box-shadow:0 4px 14px rgba(0,0,0,.25);color:#3a414b;font-size:17px;\
         font-weight:600;text-shadow:none}}\
         .tile-icon img{{width:22px;height:22px}}\
         .tile-name{{max-width:76px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}}\
         .empty{{margin:0;color:rgba(255,255,255,.85);text-align:center;text-shadow:0 1px 6px rgba(0,0,0,.5)}}\
         .credit{{position:fixed;right:14px;bottom:10px;margin:0;color:rgba(255,255,255,.6);font-size:11px}}\
         </style></head><body>{backdrop}\
         <main><div class=\"brand\">{LOGO}<span>Browser</span></div>{search}{marks}{pins}{recent}</main>{credit}</body></html>"
    )
}

/// The browser's provisional mark: a point of light leaving a curved trail, white on a
/// blue square.
const LOGO: &str = "<svg viewBox=\"0 0 48 48\" aria-hidden=\"true\"><defs>\
<linearGradient id=\"logo-fill\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\
<stop offset=\"0\" stop-color=\"#4c8dff\"/><stop offset=\"1\" stop-color=\"#2f55d4\"/></linearGradient></defs>\
<rect width=\"48\" height=\"48\" rx=\"13\" fill=\"url(#logo-fill)\"/>\
<path d=\"M11 33 C17 20 26 14 35 13\" fill=\"none\" stroke=\"#fff\" stroke-width=\"3.2\" stroke-linecap=\"round\" opacity=\".55\"/>\
<circle cx=\"35\" cy=\"13\" r=\"5\" fill=\"#fff\"/></svg>";

/// Magnifying glass from Phosphor Icons (regular weight; MIT License, Copyright (c) 2023
/// Phosphor Icons), the same icon the browser UI uses.
const SEARCH_ICON: &str = "<svg viewBox=\"0 0 256 256\" aria-hidden=\"true\"><path d=\"M229.66,218.34l-50.07-50.06a88.11,88.11,0,1,0-11.31,11.31l50.06,50.07a8,8,0,0,0,11.32-11.32ZM40,112a72,72,0,1,1,72,72A72.08,72.08,0,0,1,40,112Z\"/></svg>";

/// Layout and colours shared by the browser's own pages; they match the browser UI's
/// palette in `ui/src/styles.css`.
fn page_style(light: bool) -> String {
    let palette = if light {
        "color-scheme:light;--ground:#f2f0ec;--card:#fff;--line:rgba(0,0,0,.08);\
         --text:rgba(0,0,0,.88);--text-2:rgba(0,0,0,.66);--text-3:rgba(0,0,0,.5);\
         --text-4:rgba(0,0,0,.38);--fill:rgba(0,0,0,.06);--fill-hover:rgba(0,0,0,.1);\
         --focus:rgba(0,0,0,.3);--glass:rgba(255,255,255,.62);\
         --sheen:rgba(255,255,255,.7)"
    } else {
        "color-scheme:dark;--ground:#1c1c1e;--card:#232326;--line:rgba(255,255,255,.07);\
         --text:rgba(255,255,255,.92);--text-2:rgba(255,255,255,.72);--text-3:rgba(255,255,255,.55);\
         --text-4:rgba(255,255,255,.38);--fill:rgba(255,255,255,.1);--fill-hover:rgba(255,255,255,.16);\
         --focus:rgba(255,255,255,.3);--glass:rgba(40,40,46,.55);\
         --sheen:rgba(255,255,255,.06)"
    };
    format!(
        ":root{{{palette}}}\
         body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
         background:var(--ground);color:var(--text);font:14px/1.5 system-ui,sans-serif}}"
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
    use crate::history::Visit;

    #[test]
    fn escapes_markup_in_url_and_text() {
        let html = render(
            "https://x.test/<script>alert(1)</script>",
            "bad \"thing\" & 'more'",
            -105,
            false,
        );
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("bad &quot;thing&quot; &amp; &#39;more&#39;"));
    }

    #[test]
    fn includes_error_code() {
        assert!(render("https://x.test", "ERR_NAME_NOT_RESOLVED", -105, false).contains("(-105)"));
    }

    #[test]
    fn page_forbids_scripts() {
        let html = render("https://x.test", "e", -1, false);
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("script-src"));
    }

    #[test]
    fn retry_link_only_for_web_and_file_addresses() {
        for url in ["https://x.test/a", "http://x.test", "file:///tmp/a.html"] {
            assert!(
                render(url, "e", -1, false).contains("class=\"retry\""),
                "{url}"
            );
        }
        for url in [
            "javascript:alert(1)",
            "data:text/html,x",
            "chrome://settings",
        ] {
            assert!(
                !render(url, "e", -1, false).contains("class=\"retry\""),
                "{url}"
            );
        }
    }

    #[test]
    fn retry_link_escapes_the_address() {
        let html = render("https://x.test/\"><script>", "e", -1, false);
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
            None,
            false,
        );
        assert!(!html.contains("<script>") && !html.contains("<b>"));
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
            None,
            false,
        );
        assert!(html.contains("<img alt=\"\" src=\"data:image/png;base64,iVBORw0KGgo=\">"));
        assert_eq!(html.matches("<img").count(), 1);
        assert!(!html.contains("<script>") && !html.contains("svg+xml"));
        assert!(!html.contains("javascript:"));
        // A tab without a usable favicon shows its site's initial.
        assert!(html.contains("<span class=\"tile-icon\">X</span>"));
        assert!(html.contains("img-src data:"));
    }

    #[test]
    fn new_tab_shows_only_a_jpeg_data_photo() {
        let page = |photo| {
            new_tab(
                template("https://duckduckgo.com/?q=%s"),
                "DuckDuckGo",
                &[],
                &[],
                &[],
                photo,
                false,
            )
        };
        assert!(page(Some("data:image/jpeg;base64,/9j/4AAQ")).contains("class=\"photo\""));
        for hostile in [
            "https://x.test/a.jpg",
            "data:image/jpeg;base64,AA\"><script>",
            "data:image/svg+xml,<svg>",
        ] {
            let html = page(Some(hostile));
            assert!(!html.contains("class=\"photo\""), "{hostile}");
            assert!(
                !html.contains("<script>") && !html.contains("x.test"),
                "{hostile}"
            );
        }
        assert!(!page(None).contains("class=\"photo\""));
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
            None,
            false,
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
            None,
            false,
        );
        assert!(!none.contains("aria-label=\"Bookmarks\""));
    }

    #[test]
    fn new_tab_without_pinned_tabs_has_no_pinned_row() {
        let html = new_tab(
            template("https://duckduckgo.com/?q=%s"),
            "DuckDuckGo",
            &[],
            &[],
            &[],
            None,
            false,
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
            None,
            false,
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
            None,
            false,
        );
        assert!(html.contains("action=\"https://duckduckgo.com/\""));
        assert!(html.contains("name=\"q\""));
        assert!(html.contains("form-action https://duckduckgo.com"));
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("<script"));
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
            None,
            false,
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
            None,
            false,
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
            assert!(render("https://x.test", "e", -1, light).contains(scheme));
            assert!(
                new_tab(
                    template("https://duckduckgo.com/?q=%s"),
                    "DuckDuckGo",
                    &[],
                    &[],
                    &[],
                    None,
                    light
                )
                .contains(scheme)
            );
        }
    }
}
