//! Cosmetic filtering: hiding page elements that filter rules select (`##` rules).
//!
//! The engine lives in the browser process; renderers ask for the rules of a frame when
//! its script context is created and get back CSS rule texts, which they add to the
//! document as a constructed stylesheet (see
//! `docs/adr/0011-cosmetic-filtering-and-filter-list-updates.md`). The rule texts come from
//! downloaded lists, so they are untrusted: each must be one complete rule, and the
//! renderer inserts them one at a time with `insertRule`, which refuses anything else.
//!
//! Generic rules keyed by a class or id (most of EasyList's) are only fetched for the
//! classes and ids a frame has when it finishes loading, as Brave does; elements added
//! later are matched only by site-specific and other generic rules.

use adblock::Engine;
use adblock::cosmetic_filter_cache::{ProceduralOrActionFilter, UrlSpecificResources};

/// Renderer to browser: the rules for a frame. Arguments: the frame's URL, and whether
/// the frame's scriptlets are wanted too (the browser had not sent them before the
/// document started; see `inject`).
pub const MSG_REQUEST: &str = "shield.cosmetic";
/// Renderer to browser: generic rules for classes and ids. Arguments: the frame's URL,
/// a list of classes, a list of ids, whether the rules of [`MSG_REQUEST`] are wanted
/// too (the frame did not get them at document start), and whether its scriptlets are
/// (they did not run, and no answer said there are none).
pub const MSG_CLASSES: &str = "shield.classes";
/// Browser to renderer: rules to add. Arguments: the URL they were computed for, whether
/// the rules of [`MSG_REQUEST`] are included, those rule texts, the class and id rule
/// texts (rule texts are separated by newlines), whether filtering is active there, and,
/// when they were asked for, the frame's scriptlets (a script, empty for none).
pub const MSG_RULES: &str = "shield.rules";
/// Browser to renderer, before a document starts: the scriptlets for a URL in this
/// browser. Arguments: the URL, and the script to run in the next documents of its site
/// (empty: none).
pub const MSG_SCRIPTLETS: &str = "shield.scriptlets";
/// Browser to renderer: the scriptlet gate changed (see `shield::scriptlet_gate`).
/// Argument: the new gate; a scriptlet index of an older gate is no longer used.
pub const MSG_GATE: &str = "shield.gate";

/// Most classes and most ids taken from one frame; a page with more gets the generic
/// rules of the first ones found.
pub const MAX_TOKENS: usize = 4096;
/// Longest class or id considered; no filter rule names a longer one.
pub const MAX_TOKEN_LEN: usize = 256;
/// Longest URL accepted in a renderer message.
pub const MAX_URL_LEN: usize = 8192;

/// Declaration block of a hiding rule.
const HIDE: &str = "display:none !important";

/// Evaluated in the page's main world to add rules; called with the rule texts joined by
/// newlines. A rule the CSS parser refuses (a selector Chromium does not support) is
/// skipped: one bad list entry must not cost the others.
pub const INJECT_SCRIPT: &str = r#"(function (rules) {
  const sheet = new CSSStyleSheet();
  for (const rule of rules.split("\n")) {
    try { sheet.insertRule(rule, sheet.cssRules.length); } catch (e) {}
  }
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
})"#;

/// Evaluated in the page's main world when a frame has loaded; returns its distinct
/// classes and ids as two arrays of strings. Bounded so a huge page costs little.
pub const COLLECT_SCRIPT: &str = r#"(function () {
  const classes = new Set(), ids = new Set();
  let seen = 0;
  for (const e of document.querySelectorAll("[class],[id]")) {
    if (++seen > 20000) break;
    for (const c of e.classList) if (classes.size < 4096) classes.add(c);
    if (e.id && ids.size < 4096) ids.add(e.id);
  }
  return [Array.from(classes), Array.from(ids)];
})()"#;

/// Whether a renderer should ask for the rules of a frame at `url`: only web pages.
pub fn applies_to(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Rule texts for a frame at `url`: site-specific rules, generic rules that are not keyed
/// by a class or id, and plain-CSS style rules, minus the site's exceptions. Sorted, so the
/// same input always gives the same stylesheet.
pub fn url_rules(engine: &Engine, url: &str) -> Vec<String> {
    rules_from(&engine.url_cosmetic_resources(url))
}

fn rules_from(resources: &UrlSpecificResources) -> Vec<String> {
    let mut rules: Vec<String> = resources
        .hide_selectors
        .iter()
        .filter_map(|selector| rule(selector, HIDE))
        .collect();
    // Procedural filters (`:has-text()`, `:upward()`, `:remove()`) need a script in the
    // page and are not applied; those that are plain CSS are.
    for json in &resources.procedural_actions {
        let Ok(filter) = serde_json::from_str::<ProceduralOrActionFilter>(json) else {
            continue;
        };
        if let Some((selector, style)) = filter.as_css()
            && is_safe_style(&style)
        {
            rules.extend(rule(&selector, &style));
        }
    }
    rules.sort();
    rules.dedup();
    rules
}

/// Rule texts of generic class and id rules for the given classes and ids of a frame at
/// `url`; none when the site has a `$generichide` exception.
pub fn class_id_rules(
    engine: &Engine,
    url: &str,
    classes: &[String],
    ids: &[String],
) -> Vec<String> {
    let resources = engine.url_cosmetic_resources(url);
    if resources.generichide {
        return Vec::new();
    }
    let mut rules: Vec<String> = engine
        .hidden_class_id_selectors(classes, ids, &resources.exceptions)
        .iter()
        .filter_map(|selector| rule(selector, HIDE))
        .collect();
    rules.sort();
    rules.dedup();
    rules
}

/// One rule text, or `None` if the selector could end the rule early, start another one
/// or break the newline-separated message. Lists are validated by the engine's CSS
/// parser when compiled; this check does not rely on it.
fn rule(selector: &str, declarations: &str) -> Option<String> {
    let selector = selector.trim();
    let unsafe_selector = selector.is_empty()
        || selector.starts_with('@')
        || selector.contains(['{', '}', ';', '\n', '\r', '\0', '\\'])
        || selector.contains("/*");
    // `;` and `\` are legal in quoted attribute values, but rules that need them are rare
    // and dropping them is safe: the element just stays visible.
    (!unsafe_selector).then(|| format!("{selector}{{{declarations}}}"))
}

/// Whether a `:style()` declaration block is safe to apply: one block, no comments, no
/// escapes, and nothing that loads a resource (which would tell a server what is hidden
/// where). The same restrictions as the engine's own check, applied again here.
fn is_safe_style(style: &str) -> bool {
    let lower = style.to_ascii_lowercase();
    !style.is_empty()
        && !style.contains(['{', '}', '\n', '\r', '\0', '\\', '@'])
        && !lower.contains("/*")
        && !lower.contains("url(")
        && !lower.contains("image-set(")
        && !lower.contains("image(")
}

/// Classes or ids from a renderer, bounded and without empty entries.
pub fn tokens(values: impl IntoIterator<Item = String>) -> Vec<String> {
    values
        .into_iter()
        .filter(|t| !t.is_empty() && t.len() <= MAX_TOKEN_LEN)
        .take(MAX_TOKENS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::shield::lists::compile;

    const LIST: &str = "\
! Generic, keyed by class or id: only through class_id_rules.
##.ad-banner
###sponsor
##.promo > .slot
! Generic, not keyed by class or id: always applied.
##div[data-ad-slot]
! Site-specific.
site.test##.site-only
other.test##.other-only
! Exceptions: a site that shows its own banner, and one that is generichide.
site.test#@#.ad-banner
@@||nogeneric.test^$generichide
! Style action, and one that would load a resource.
site.test##.sticky:style(position: static !important)
site.test##.bg:style(background: url(https://tracker.test/x.png))
! Procedural: needs a script, not applied.
site.test##.post:has-text(Sponsored)
";

    fn engine() -> Engine {
        compile([LIST.to_string()])
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn site_rules_include_generic_non_class_rules_and_plain_css_styles() {
        assert_eq!(
            url_rules(&engine(), "https://www.site.test/page"),
            strings(&[
                ".site-only{display:none !important}",
                ".sticky{position: static !important}",
                "div[data-ad-slot]{display:none !important}",
            ])
        );
    }

    #[test]
    fn other_sites_get_only_their_own_and_generic_rules() {
        assert_eq!(
            url_rules(&engine(), "https://other.test/"),
            strings(&[
                ".other-only{display:none !important}",
                "div[data-ad-slot]{display:none !important}",
            ])
        );
        // A host given as an address, as the end-to-end test pages are served.
        assert_eq!(
            url_rules(&engine(), "http://127.0.0.1:8080/x.html"),
            strings(&["div[data-ad-slot]{display:none !important}"])
        );
    }

    #[test]
    fn generichide_keeps_only_site_rules() {
        assert!(url_rules(&engine(), "https://nogeneric.test/").is_empty());
        let classes = strings(&["ad-banner", "promo"]);
        assert!(class_id_rules(&engine(), "https://nogeneric.test/", &classes, &[]).is_empty());
    }

    #[test]
    fn class_and_id_rules_follow_the_page_and_its_exceptions() {
        let classes = strings(&["ad-banner", "promo", "content"]);
        let ids = strings(&["sponsor", "main"]);
        assert_eq!(
            class_id_rules(&engine(), "https://news.test/", &classes, &ids),
            strings(&[
                "#sponsor{display:none !important}",
                ".ad-banner{display:none !important}",
                ".promo > .slot{display:none !important}",
            ])
        );
        // site.test excepts .ad-banner with #@#.
        assert_eq!(
            class_id_rules(&engine(), "https://site.test/", &classes, &ids),
            strings(&[
                "#sponsor{display:none !important}",
                ".promo > .slot{display:none !important}",
            ])
        );
        assert!(
            class_id_rules(&engine(), "https://news.test/", &strings(&["content"]), &[]).is_empty()
        );
    }

    #[test]
    fn selectors_that_could_escape_their_rule_are_dropped() {
        for hostile in [
            "a{}body",
            "a}body{display:block",
            "a/*",
            "@import url(x)",
            "a\nb",
            "a;b",
            "a\\7b",
            "",
            "  ",
        ] {
            assert_eq!(rule(hostile, HIDE), None, "{hostile:?}");
        }
        assert_eq!(
            rule(" .ad ", HIDE),
            Some(".ad{display:none !important}".to_string())
        );
    }

    #[test]
    fn hostile_rules_in_a_list_never_reach_the_stylesheet() {
        let e = compile(["##a{}body\n##.ok\nsite.test##b}html{\n".to_string()]);
        assert!(url_rules(&e, "https://site.test/").is_empty());
        assert_eq!(
            class_id_rules(&e, "https://site.test/", &strings(&["ok"]), &[]),
            strings(&[".ok{display:none !important}"])
        );
    }

    #[test]
    fn styles_that_load_resources_or_escape_are_refused() {
        assert!(is_safe_style("position: static !important"));
        for hostile in [
            "background: url(https://t.test/x)",
            "background: URL(x)",
            "background-image: image-set('x' 1x)",
            "color: red} body {display: none",
            "color: red /* x",
            "content: '\\'",
            "",
        ] {
            assert!(!is_safe_style(hostile), "{hostile:?}");
        }
    }

    #[test]
    fn only_web_pages_ask_for_rules() {
        assert!(applies_to("https://a.test/"));
        assert!(applies_to("HTTP://a.test/"));
        for url in [
            "about:blank",
            "data:text/html,x",
            "file:///etc/passwd",
            "chrome://gpu",
            "",
            "http",
        ] {
            assert!(!applies_to(url), "{url}");
        }
    }

    #[test]
    fn renderer_tokens_are_bounded() {
        let many = (0..MAX_TOKENS + 10).map(|i| format!("c{i}"));
        assert_eq!(tokens(many).len(), MAX_TOKENS);
        let odd = vec![
            String::new(),
            "x".repeat(MAX_TOKEN_LEN + 1),
            "ok".to_string(),
        ];
        assert_eq!(tokens(odd), strings(&["ok"]));
    }
}
