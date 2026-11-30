//! The browser's own pages: the error page for failed navigations and the new tab page.
//!
//! Alloy-style browsers show a blank page on network errors, so the browser renders
//! its own. The failed URL and error text come from the network and must be escaped.
//! Both pages follow the browser's theme (`light`) and run no script.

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

/// Page shown in a new tab: a search box that submits to the search engine. It runs no
/// script; the form is plain HTML, so it exists only when the engine's template can be
/// expressed as a form (`Template::form`). Otherwise the page points to the address bar.
pub fn new_tab(template: Template<'_>, light: bool) -> String {
    let origin = escape(template.origin());
    let style = page_style(light);
    let body = match template.form() {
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
                "<form action=\"{}\" method=\"get\" role=\"search\">{hidden}\
                 <input name=\"{}\" type=\"search\" placeholder=\"Search the web\" aria-label=\"Search the web\" autocomplete=\"off\">\
                 </form>",
                escape(form.action),
                escape(form.param)
            )
        }
        None => "<p>Type in the address bar to search</p>".to_string(),
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; form-action {origin}\">\
         <title>New tab</title><style>{style}\
         form{{width:min(560px,80vw)}}\
         p{{color:var(--text-3)}}\
         input{{box-sizing:border-box;width:100%;height:48px;padding:0 18px;border:0;border-radius:14px;outline:none;\
         background:var(--card);box-shadow:inset 0 0 0 1px var(--line),0 8px 24px rgba(0,0,0,.18);\
         color:var(--text);font:inherit;font-size:15px;transition:box-shadow .16s}}\
         input::placeholder{{color:var(--text-4)}}\
         input:focus{{box-shadow:inset 0 0 0 1px var(--focus),0 8px 24px rgba(0,0,0,.18)}}\
         </style></head><body>{body}</body></html>"
    )
}

/// Layout and colours shared by the browser's own pages; they match the browser UI's
/// palette in `ui/src/styles.css`.
fn page_style(light: bool) -> String {
    let palette = if light {
        "color-scheme:light;--ground:#f2f0ec;--card:#fff;--line:rgba(0,0,0,.08);\
         --text:rgba(0,0,0,.88);--text-2:rgba(0,0,0,.66);--text-3:rgba(0,0,0,.5);\
         --text-4:rgba(0,0,0,.38);--fill:rgba(0,0,0,.06);--fill-hover:rgba(0,0,0,.1);\
         --focus:rgba(0,0,0,.3)"
    } else {
        "color-scheme:dark;--ground:#1c1c1e;--card:#232326;--line:rgba(255,255,255,.07);\
         --text:rgba(255,255,255,.92);--text-2:rgba(255,255,255,.72);--text-3:rgba(255,255,255,.55);\
         --text-4:rgba(255,255,255,.38);--fill:rgba(255,255,255,.1);--fill-hover:rgba(255,255,255,.16);\
         --focus:rgba(255,255,255,.3)"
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

    fn template(text: &str) -> Template<'_> {
        Template::parse(text).unwrap()
    }

    #[test]
    fn new_tab_form_submits_to_the_search_engine_only() {
        let html = new_tab(template("https://duckduckgo.com/?q=%s"), false);
        assert!(html.contains("action=\"https://duckduckgo.com/\""));
        assert!(html.contains("name=\"q\""));
        assert!(html.contains("form-action https://duckduckgo.com"));
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("type=\"hidden\""));
    }

    #[test]
    fn new_tab_form_keeps_fixed_parameters() {
        let html = new_tab(template("https://s.example:8443/find?lang=en&q=%s"), false);
        assert!(html.contains("action=\"https://s.example:8443/find\""));
        assert!(html.contains("<input type=\"hidden\" name=\"lang\" value=\"en\">"));
        assert!(html.contains("name=\"q\" type=\"search\""));
        assert!(html.contains("form-action https://s.example:8443\""));
    }

    #[test]
    fn new_tab_without_a_form_when_the_template_cannot_be_one() {
        let html = new_tab(template("https://wiki.example/wiki/%s"), false);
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
            assert!(new_tab(template("https://duckduckgo.com/?q=%s"), light).contains(scheme));
        }
    }
}
