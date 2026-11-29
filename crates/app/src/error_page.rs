//! Page shown in a tab when a navigation fails.
//!
//! Alloy-style browsers show a blank page on network errors, so the browser renders
//! its own. The failed URL and error text come from the network and must be escaped.

/// Builds the HTML for a failed navigation.
pub fn render(failed_url: &str, error_text: &str, error_code: i32) -> String {
    let url = escape(failed_url);
    let text = escape(error_text);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\
         <title>Page not available</title><style>\
         body{{margin:0;padding:15vh 10vw;background:#1b1c1f;color:#e6e6e6;font:15px/1.5 system-ui,sans-serif}}\
         h1{{font-size:22px;font-weight:600}}code{{color:#9a9ca1;word-break:break-all}}\
         </style></head><body><h1>This page is not available</h1>\
         <p><code>{url}</code></p><p>{text} ({error_code})</p></body></html>"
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
        );
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("bad &quot;thing&quot; &amp; &#39;more&#39;"));
    }

    #[test]
    fn includes_error_code() {
        assert!(render("https://x.test", "ERR_NAME_NOT_RESOLVED", -105).contains("(-105)"));
    }

    #[test]
    fn page_forbids_scripts() {
        let html = render("https://x.test", "e", -1);
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("script-src"));
    }
}
