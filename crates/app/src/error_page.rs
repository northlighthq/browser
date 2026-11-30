//! The browser's own pages: the error page for failed navigations and the new tab page.
//!
//! Alloy-style browsers show a blank page on network errors, so the browser renders
//! its own. The failed URL and error text come from the network and must be escaped.
//! Both pages follow the browser's theme (`light`) and run no script.

use crate::history::{self, Visit};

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

/// Page shown in a new tab: a search box that submits to the search engine and the
/// sites visited recently in this session. It runs no script; the form is plain HTML
/// and the sites are links. Only web addresses are linked, whatever `sites` holds.
pub fn new_tab(engine: &str, search_url: &str, sites: &[&Visit], light: bool) -> String {
    // `search_url` ends with the query parameter (`...?q=`): the form needs the base URL
    // and the parameter name separately.
    let (action, param) = search_url
        .trim_end_matches('=')
        .rsplit_once('?')
        .unwrap_or((search_url, "q"));
    let origin = action.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
    let (action, param, origin, engine) = (
        escape(action),
        escape(param),
        escape(&origin),
        escape(engine),
    );
    let style = page_style(light);
    let icon = SEARCH_ICON;
    let tiles: String = sites
        .iter()
        .filter(|v| v.url.starts_with("http://") || v.url.starts_with("https://"))
        .map(|v| {
            let host = history::host_of(&v.url);
            let letter: String = host.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let label = if v.title.is_empty() { host } else { v.title.as_str() };
            format!(
                "<a class=\"site\" href=\"{url}\" title=\"{title}\"><span class=\"mark\">{letter}</span>                 <span class=\"name\">{label}</span><span class=\"host\">{host}</span></a>",
                url = escape(&v.url),
                title = escape(&v.title),
                letter = escape(&letter),
                label = escape(label),
                host = escape(host),
            )
        })
        .collect();
    let recent = if tiles.is_empty() {
        "<p class=\"empty\">Sites you visit show up here. This session's history stays in memory          and is gone when the browser closes.</p>"
            .to_string()
    } else {
        format!("<h2>Recent in this session</h2><nav class=\"sites\">{tiles}</nav>")
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; form-action {origin}\">\
         <title>New tab</title><style>{style}\
         body{{position:relative;overflow:hidden}}\
         .aurora{{position:fixed;inset:-20%;z-index:-1;filter:blur(70px);opacity:var(--aurora);pointer-events:none}}\
         .aurora i{{position:absolute;width:46vmax;height:46vmax;border-radius:50%}}\
         .aurora i:nth-child(1){{top:4%;left:12%;background:#1f6f6b;animation:drift 26s ease-in-out infinite alternate}}\
         .aurora i:nth-child(2){{top:30%;right:8%;background:#3b3f8f;animation:drift 32s ease-in-out infinite alternate-reverse}}\
         .aurora i:nth-child(3){{bottom:0;left:38%;width:34vmax;height:34vmax;background:#2c5d86;animation:drift 38s ease-in-out infinite alternate}}\
         @keyframes drift{{to{{transform:translate(6vmax,-4vmax) scale(1.12)}}}}\
         @media (prefers-reduced-motion:reduce){{.aurora i{{animation:none}}}}\
         main{{box-sizing:border-box;width:min(680px,100%);padding:24px}}\
         form{{position:relative;margin:0 0 36px}}\
         form svg{{position:absolute;z-index:1;top:17px;left:18px;width:18px;height:18px;fill:var(--text-3);pointer-events:none}}\
         input{{box-sizing:border-box;width:100%;height:52px;padding:0 120px 0 48px;border:0;border-radius:12px;outline:none;\
         background:var(--glass);box-shadow:inset 0 0 0 1px var(--line),inset 0 1px 0 var(--sheen),0 10px 30px rgba(0,0,0,.2);\
         backdrop-filter:blur(24px) saturate(1.5);color:var(--text);font:inherit;font-size:15px;transition:box-shadow .16s}}\
         input::placeholder{{color:var(--text-4)}}\
         input:focus{{box-shadow:inset 0 0 0 1px var(--focus),inset 0 1px 0 var(--sheen),0 10px 30px rgba(0,0,0,.2)}}\
         .engine{{position:absolute;top:14px;right:14px;padding:2px 8px;border-radius:6px;background:var(--fill);\
         color:var(--text-3);font-size:12px;pointer-events:none}}\
         h2{{margin:0 0 10px;color:var(--text-3);font-size:12px;font-weight:600}}\
         .sites{{display:grid;grid-template-columns:repeat(auto-fill,minmax(180px,1fr));gap:8px}}\
         .site{{display:grid;grid-template-columns:32px minmax(0,1fr);column-gap:10px;align-items:center;\
         padding:10px;border-radius:9px;background:var(--glass);box-shadow:inset 0 0 0 1px var(--line);\
         backdrop-filter:blur(24px);color:var(--text);text-decoration:none;transition:background-color .12s,transform .12s}}\
         .site:hover{{background:var(--fill-hover)}}\
         .site:active{{transform:scale(.98)}}\
         .mark{{grid-row:span 2;display:flex;align-items:center;justify-content:center;width:32px;height:32px;\
         border-radius:8px;background:var(--fill);color:var(--text-2);font-weight:600}}\
         .name,.host{{overflow:hidden;white-space:nowrap;text-overflow:ellipsis}}\
         .name{{font-size:13px}}.host{{color:var(--text-4);font-size:11.5px}}\
         .empty{{margin:0;color:var(--text-4);text-align:center}}\
         </style></head><body><div class=\"aurora\" aria-hidden=\"true\"><i></i><i></i><i></i></div>\
         <main><form action=\"{action}\" method=\"get\" role=\"search\">{icon}\
         <input name=\"{param}\" type=\"search\" placeholder=\"Search the web or type a question\" aria-label=\"Search with {engine}\" autocomplete=\"off\">\
         <span class=\"engine\">{engine}</span></form>{recent}</main></body></html>"
    )
}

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
         --sheen:rgba(255,255,255,.7);--aurora:.28"
    } else {
        "color-scheme:dark;--ground:#1c1c1e;--card:#232326;--line:rgba(255,255,255,.07);\
         --text:rgba(255,255,255,.92);--text-2:rgba(255,255,255,.72);--text-3:rgba(255,255,255,.55);\
         --text-4:rgba(255,255,255,.38);--fill:rgba(255,255,255,.1);--fill-hover:rgba(255,255,255,.16);\
         --focus:rgba(255,255,255,.3);--glass:rgba(40,40,46,.55);\
         --sheen:rgba(255,255,255,.06);--aurora:.45"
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

    #[test]
    fn new_tab_form_submits_to_the_search_engine_only() {
        let html = new_tab("DuckDuckGo", "https://duckduckgo.com/?q=", &[], false);
        assert!(html.contains("action=\"https://duckduckgo.com/\""));
        assert!(html.contains("name=\"q\""));
        assert!(html.contains("form-action https://duckduckgo.com"));
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("<script"));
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
        let refs: Vec<&Visit> = sites.iter().collect();
        let html = new_tab("DuckDuckGo", "https://duckduckgo.com/?q=", &refs, false);
        assert!(!html.contains("<script>") && !html.contains("<b>"));
        assert!(html.contains("href=\"https://a.test/&quot;&gt;&lt;script&gt;\""));
        assert!(!html.contains("javascript:"));
        // Without a title the host names the site.
        assert!(html.contains("<span class=\"name\">b.test</span>"));
        assert!(html.contains("aria-label=\"Search with DuckDuckGo\""));
        assert!(html.contains("<span class=\"engine\">DuckDuckGo</span>"));
    }

    #[test]
    fn new_tab_without_history_says_where_sites_will_appear() {
        let html = new_tab("DuckDuckGo", "https://duckduckgo.com/?q=", &[], false);
        assert!(html.contains("class=\"empty\""));
        assert!(!html.contains("class=\"site\""));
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
                new_tab("DuckDuckGo", "https://duckduckgo.com/?q=", &[], light).contains(scheme)
            );
        }
    }
}
