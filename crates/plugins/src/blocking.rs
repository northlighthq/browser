//! A plugin's filter lists and request rule files (`shield.lists`, `page.rules`,
//! `page.redirect`; ADR 0035), read from its package or directory and checked when the
//! plugin is loaded, before the browser compiles or matches anything of them.
//!
//! Both are hostile input. A rule file is checked by [`crate::netrules`]. A filter list
//! is Adblock syntax, which the browser's shield compiles with Brave's `adblock` crate;
//! the shield's own lists come from sources the user chose and may use the whole
//! syntax, but a plugin's list may use only what blocks requests and hides elements:
//! network rules with the request-type, party and domain options, element hiding rules
//! with plain CSS selectors, and their exceptions. Everything that runs code in pages
//! (scriptlets, `trusted-*` or not), injects style, rewrites responses, headers or
//! addresses, or lifts the browser's protections (`$csp`, `$permissions`, `$header`,
//! `$removeparam`, `$redirect`, `$replace`) is refused, and the list with it: the line
//! and the reason are named, so the author can fix the list rather than have parts of
//! it dropped without notice.

use crate::netrules::{self, Allowance, RuleSet};
use crate::scripts::{self, ScriptSet};
use crate::styles;
use package::manifest::{Capability, Manifest, Site, Sites};
use package::pattern::MatchPattern;
use std::sync::Arc;

/// Largest filter list, in bytes (the package's file limit is larger).
pub const MAX_LIST_BYTES: usize = 4 * 1024 * 1024;
/// Most lines in one filter list.
pub const MAX_LIST_LINES: usize = 100_000;
/// Longest line of a filter list, in bytes.
pub const MAX_LINE: usize = 4096;

/// Network rule options a plugin's list may use, without their `~` negation: request
/// types, first or third party, the documents a rule applies on, and the options that
/// only order or disable the list's own rules.
const OPTIONS: &[&str] = &[
    // Request types (and their short spellings).
    "script",
    "image",
    "stylesheet",
    "css",
    "object",
    "xmlhttprequest",
    "xhr",
    "subdocument",
    "frame",
    "ping",
    "media",
    "font",
    "websocket",
    "other",
    "document",
    "doc",
    "all",
    // Party.
    "third-party",
    "3p",
    "first-party",
    "1p",
    // The pages a rule applies on (`domain=a.example|~b.example`).
    "domain",
    "from",
    // Matching and the list's own order.
    "match-case",
    "important",
    "badfilter",
    // Exceptions that turn the list's own hiding rules off on a page.
    "elemhide",
    "ehide",
    "generichide",
    "ghide",
    "specifichide",
    "shide",
    "genericblock",
];

/// Options that take a value after `=`.
const VALUED_OPTIONS: &[&str] = &["domain", "from"];

/// Rule markers of the syntaxes a plugin's list may not use: procedural and action
/// rules (`#?#`), CSS injection (`#$#`), JavaScript (`#%#`), HTML filtering (`$$`), and
/// their exceptions.
const REFUSED_MARKERS: &[&str] = &["#?#", "#$#", "#%#", "#@?#", "#@$#", "#@%#", "$$", "$@$"];

/// Pieces of an element hiding selector that are not plain CSS selectors: uBlock
/// Origin's and Adblock Plus's procedural operators and actions, which run code or
/// change pages rather than hide elements, and braces, which would inject style.
const REFUSED_SELECTOR_PARTS: &[&str] = &[
    ":style(",
    ":remove(",
    ":remove-attr(",
    ":remove-class(",
    ":-abp-",
    ":has-text(",
    ":matches-css",
    ":matches-attr(",
    ":matches-media(",
    ":matches-path(",
    ":matches-prop(",
    ":min-text-length(",
    ":others(",
    ":upward(",
    ":watch-attr(",
    ":xpath(",
    "{",
    "}",
];

/// A filter list a plugin offers, checked; off until the user turns it on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterList {
    pub id: String,
    pub title: String,
    /// The list's text, every line checked.
    pub text: Arc<str>,
}

/// A request rule file a plugin offers, parsed.
#[derive(Debug, Clone)]
pub struct RuleFile {
    pub id: String,
    pub title: String,
    /// On before the user switches it, as the manifest says.
    pub enabled: bool,
    pub rules: Arc<RuleSet>,
}

/// What a content script entry with style sheets adds to the pages it applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSheet {
    pub matches: Vec<MatchPattern>,
    pub exclude_matches: Vec<MatchPattern>,
    /// Whether frames inside the page get it too, not only the top document.
    pub all_frames: bool,
    /// The rules of its `.css` files, in order, each on one line (`styles`).
    pub rules: Arc<[String]>,
}

impl StyleSheet {
    /// Whether it applies to a document at `url`, the top document when `main`.
    pub fn applies_to(&self, url: &str, main: bool) -> bool {
        (main || self.all_frames)
            && self.matches.iter().any(|p| p.matches(url))
            && !self.exclude_matches.iter().any(|p| p.matches(url))
    }
}

/// What a plugin's package declares for pages, checked: filter lists, request rule
/// files with the sites they apply on, and content scripts' style sheets.
#[derive(Debug, Clone, Default)]
pub struct Blocking {
    pub lists: Vec<FilterList>,
    pub rules: Vec<RuleFile>,
    pub styles: Vec<StyleSheet>,
    /// Content scripts' scripts, run where `page.scripts` is granted (`scripts`).
    pub scripts: Vec<ScriptSet>,
    /// Where its rules apply (`scopes["page.rules"]`): `None` on every site; otherwise
    /// hosts, `true` for every host under the one named (`*.`).
    pub rules_sites: Option<Vec<(String, bool)>>,
    /// Where its rules may redirect to another site from (`scopes["page.redirect"]`).
    pub redirect_sites: Vec<(String, bool)>,
}

impl Blocking {
    pub fn is_empty(&self) -> bool {
        self.lists.is_empty()
            && self.rules.is_empty()
            && self.styles.is_empty()
            && self.scripts.is_empty()
    }
}

/// Sites of a manifest scope as [`netrules::PluginRules`] takes them.
fn site_pairs(sites: &Sites) -> Option<Vec<(String, bool)>> {
    match sites {
        Sites::All => None,
        Sites::Listed(listed) => Some(
            listed
                .iter()
                .map(|site| match site {
                    Site::Host(host) => (host.clone(), false),
                    Site::Under(host) => (host.clone(), true),
                })
                .collect(),
        ),
    }
}

/// The filter lists and rule files `manifest` declares, read with
/// `read_file(path, limit)` from a plugin directory or a package and checked. Fails
/// with the file's path and what is wrong with it.
pub fn blocking_of(
    manifest: &Manifest,
    mut read_file: impl FnMut(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<Blocking, (String, String)> {
    let mut blocking = Blocking {
        rules_sites: manifest.rules_sites.as_ref().and_then(site_pairs),
        redirect_sites: manifest
            .redirect_sites
            .as_ref()
            .and_then(site_pairs)
            .unwrap_or_default(),
        ..Blocking::default()
    };
    for list in &manifest.contributes.filter_lists {
        let path = list.file.as_str();
        let fail = |e: String| (path.to_string(), e);
        let bytes = read_file(path, MAX_LIST_BYTES).map_err(fail)?;
        let text = check_list(&bytes).map_err(fail)?;
        blocking.lists.push(FilterList {
            id: list.id.clone(),
            title: list.title.clone(),
            text: text.into(),
        });
    }
    let listed = manifest.required.iter().chain(&manifest.optional);
    let allowance = Allowance {
        redirect: listed
            .clone()
            .any(|c| matches!(c, Capability::Named(n) if n == "page.redirect")),
        net_hosts: listed
            .filter_map(|c| match c {
                Capability::Net(host) => Some(host.clone()),
                Capability::Named(_) => None,
            })
            .collect(),
    };
    for file in &manifest.contributes.rule_resources {
        let path = file.file.as_str();
        let fail = |e: String| (path.to_string(), e);
        let bytes = read_file(path, netrules::MAX_FILE).map_err(fail)?;
        let rules = netrules::parse(&bytes, &allowance).map_err(|e| fail(e.to_string()))?;
        blocking.rules.push(RuleFile {
            id: file.id.clone(),
            title: file.title.clone(),
            enabled: file.enabled,
            rules: Arc::new(rules),
        });
    }
    for script in &manifest.contributes.content_scripts {
        if !script.js.is_empty() {
            let mut sources = Vec::new();
            for file in &script.js {
                let path = file.as_str();
                let fail = |e: String| (path.to_string(), e);
                let bytes = read_file(path, scripts::MAX_SCRIPT_BYTES).map_err(fail)?;
                sources.push(Arc::from(scripts::check_script(&bytes).map_err(fail)?));
            }
            blocking.scripts.push(ScriptSet {
                matches: script.matches.clone(),
                exclude_matches: script.exclude_matches.clone(),
                all_frames: script.all_frames,
                run_at: script.run_at,
                world: script.world,
                sources: sources.into(),
            });
        }
        if script.css.is_empty() {
            continue;
        }
        let mut rules = Vec::new();
        for file in &script.css {
            let path = file.as_str();
            let fail = |e: String| (path.to_string(), e);
            let bytes = read_file(path, styles::MAX_SHEET_BYTES).map_err(fail)?;
            rules.extend(styles::check_sheet(&bytes).map_err(fail)?);
        }
        blocking.styles.push(StyleSheet {
            matches: script.matches.clone(),
            exclude_matches: script.exclude_matches.clone(),
            all_frames: script.all_frames,
            rules: rules.into(),
        });
    }
    Ok(blocking)
}

/// Checks a plugin's filter list and returns its text. Fails with the first line that
/// is refused (counted from 1) and why.
pub fn check_list(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_LIST_BYTES {
        return Err(format!("is larger than {MAX_LIST_BYTES} bytes"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "is not UTF-8".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut count = 0;
    for (i, line) in text.lines().enumerate() {
        count += 1;
        if count > MAX_LIST_LINES {
            return Err(format!("has more than {MAX_LIST_LINES} lines"));
        }
        check_line(line).map_err(|e| format!("line {}: {e}", i + 1))?;
    }
    Ok(text.to_string())
}

/// Checks one line of a plugin's filter list.
fn check_line(line: &str) -> Result<(), String> {
    if line.len() > MAX_LINE {
        return Err(format!("is longer than {MAX_LINE} bytes"));
    }
    if let Some(c) = line.chars().find(|c| c.is_control() && *c != '\t') {
        return Err(format!("holds the control character U+{:04X}", c as u32));
    }
    let line = line.trim();
    // Empty lines, comments and the list's header (`[Adblock Plus 2.0]`).
    if line.is_empty() || line.starts_with('!') || line.starts_with('[') {
        return Ok(());
    }
    if let Some(marker) = REFUSED_MARKERS.iter().find(|m| line.contains(*m)) {
        return Err(format!(
            "uses {marker}: plugin lists may only block requests and hide elements with \
             plain selectors"
        ));
    }
    for marker in ["#@#", "##"] {
        if let Some(at) = line.find(marker) {
            return check_selector(&line[at + marker.len()..]);
        }
    }
    check_network(line)
}

/// Checks the selector of an element hiding rule (or its exception).
fn check_selector(selector: &str) -> Result<(), String> {
    if selector.trim().is_empty() {
        return Err("has an empty selector".to_string());
    }
    if selector.starts_with("+js(") {
        return Err("runs a scriptlet, which plugin lists may not".to_string());
    }
    if selector.starts_with('^') {
        return Err("filters HTML, which plugin lists may not".to_string());
    }
    let lower = selector.to_ascii_lowercase();
    if let Some(part) = REFUSED_SELECTOR_PARTS.iter().find(|p| lower.contains(*p)) {
        return Err(format!(
            "uses {part} in its selector: plugin lists may only hide elements with plain \
             CSS selectors"
        ));
    }
    Ok(())
}

/// Checks a network rule: a hosts-file line, or a pattern with allowed options.
fn check_network(line: &str) -> Result<(), String> {
    if line.contains(char::is_whitespace) {
        // Hosts-file lists block a host: `0.0.0.0 ads.example`.
        let mut parts = line.split_whitespace();
        let (Some(address), Some(host), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err("has spaces outside a hosts-file line".to_string());
        };
        if !matches!(address, "0.0.0.0" | "127.0.0.1" | "::" | "::1") {
            return Err(format!(
                "maps {address:?} in a hosts-file line; only 0.0.0.0, 127.0.0.1, :: and ::1 \
                 block a host"
            ));
        }
        if !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
        {
            return Err(format!("has {host:?}, which is not a host name"));
        }
        return Ok(());
    }
    let rule = line.strip_prefix("@@").unwrap_or(line);
    let options = match regex_end(rule) {
        // `/regex/$options`: the options start after the closing slash.
        Some(end) => rule[end..].strip_prefix('$'),
        None => rule.rfind('$').map(|at| &rule[at + 1..]),
    };
    let Some(options) = options else {
        return Ok(());
    };
    for option in options.split(',') {
        let (name, value) = match option.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (option, None),
        };
        // Options are matched as written: the engine knows them in lowercase only.
        let bare = name.strip_prefix('~').unwrap_or(name);
        if !OPTIONS.contains(&bare) {
            return Err(format!(
                "uses the option ${name}, which plugin lists may not use"
            ));
        }
        match value {
            Some(_) if !VALUED_OPTIONS.contains(&bare) => {
                return Err(format!("gives the option ${name} a value it does not take"));
            }
            Some(value) => {
                let domains = value.split('|').map(|d| d.strip_prefix('~').unwrap_or(d));
                for domain in domains {
                    if domain.is_empty()
                        || !domain.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'*')
                        })
                    {
                        return Err(format!(
                            "names {domain:?} in ${name}, which is not a domain"
                        ));
                    }
                }
            }
            None if VALUED_OPTIONS.contains(&bare) => {
                return Err(format!("uses the option ${name} without its domains"));
            }
            None => {}
        }
    }
    Ok(())
}

/// Where a regular-expression pattern (`/.../`) ends, just after its closing slash,
/// when `rule` is one.
fn regex_end(rule: &str) -> Option<usize> {
    let body = rule.strip_prefix('/')?;
    // The last slash that is followed by the options or the end of the rule.
    let end = match body.rfind("/$") {
        Some(at) => at,
        None if body.ends_with('/') && body.len() > 1 => body.len() - 1,
        None => return None,
    };
    Some(end + 2)
}

#[cfg(test)]
mod tests;
