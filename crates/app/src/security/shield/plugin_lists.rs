//! Plugins' filter lists and request rules (`shield.lists`, `page.rules`; ADR 0035), as
//! the IO thread applies them: the lists each plugin's user turned on, compiled into one
//! engine per plugin, and the rule files turned on, matched by `plugins::netrules`.
//!
//! The UI thread decides what applies (the plugin is granted the capability and the
//! user turned the list or rule file on) and hands it over with [`configure`]; lists
//! are compiled on a worker thread, and a compile that a newer configuration overtook
//! is dropped. Each plugin has an engine of its own, so one plugin's exception rule
//! never lifts another plugin's (or the shield's) block. A plugin's list is compiled
//! without any scriptlet permission, and the plugin crate refused scriptlets, style
//! injection and rewriting options before it got here (`plugins::blocking`).
//!
//! Plugins' lists apply whether the shield's own blocking is on or off (they have their
//! own switches), but follow the per-site exceptions: nothing of them applies on a site
//! where the user allowed ads, and their hiding rules not where hiding is turned off.
//!
//! Plugins' style sheets (`page.styles`) travel with the shield's document-start rules,
//! so that they get the same delivery and retry, but are no part of the shield: they
//! follow only their match patterns and the grant, and allowing ads on a site leaves
//! them on.

use super::{Engine, is_hiding_off, is_site_allowed, lists, same_site, site};
use plugins::blocking::StyleSheet;
use plugins::netrules::{self, PluginRules, ResourceType, Verdict};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// One compiled engine per plugin with a list that applies.
static ENGINES: RwLock<Option<Arc<Vec<Engine>>>> = RwLock::new(None);
static RULES: RwLock<Option<Arc<Vec<PluginRules>>>> = RwLock::new(None);
/// The style sheets of the plugins granted `page.styles`.
static STYLES: RwLock<Option<Arc<Vec<StyleSheet>>>> = RwLock::new(None);
/// Raised by every [`configure`]; a compile for an older one is dropped.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Applies `lists` (per plugin, the texts of its lists that are granted and turned on),
/// `rules` and `styles` from now on, in place of what applied before. Rules and
/// styles take effect at once (styles in documents that start from now on); lists
/// once compiled, on a thread of their own.
pub fn configure(lists: Vec<Vec<Arc<str>>>, rules: Vec<PluginRules>, styles: Vec<StyleSheet>) {
    match STYLES.write() {
        Ok(mut guard) => *guard = (!styles.is_empty()).then(|| Arc::new(styles)),
        Err(_) => eprintln!("error: the plugin styles lock is poisoned"),
    }
    match RULES.write() {
        Ok(mut guard) => *guard = (!rules.is_empty()).then(|| Arc::new(rules)),
        Err(_) => eprintln!("error: the plugin rules lock is poisoned"),
    }
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if lists.iter().all(Vec::is_empty) {
        install(generation, Vec::new());
        return;
    }
    let started = std::thread::Builder::new()
        .name("plugin-lists".to_string())
        .spawn(move || install(generation, compile(lists)));
    if let Err(e) = started {
        eprintln!("error: cannot start a thread to compile the plugins' filter lists: {e}");
    }
}

/// The plugins' style rules for a document at `url` (the top document when `main`),
/// one per line as the shield's rules; empty where none applies.
pub fn style_rules(url: &str, main: bool) -> Vec<String> {
    let styles = match STYLES.read() {
        Ok(guard) => guard.clone(),
        Err(_) => {
            eprintln!("error: the plugin styles lock is poisoned");
            None
        }
    };
    styles
        .iter()
        .flat_map(|sheets| sheets.iter())
        .filter(|sheet| sheet.applies_to(url, main))
        .flat_map(|sheet| sheet.rules.iter().cloned())
        .collect()
}

/// Compiles each plugin's lists into an engine of its own.
fn compile(lists: Vec<Vec<Arc<str>>>) -> Vec<Engine> {
    lists
        .into_iter()
        .filter(|texts| !texts.is_empty())
        .map(|texts| lists::compile(texts.iter().map(|t| t.to_string())))
        .collect()
}

fn install(generation: u64, engines: Vec<Engine>) {
    if GENERATION.load(Ordering::SeqCst) != generation {
        return;
    }
    match ENGINES.write() {
        Ok(mut guard) => *guard = (!engines.is_empty()).then(|| Arc::new(engines)),
        Err(_) => eprintln!("error: the plugin lists lock is poisoned"),
    }
}

/// The plugins' engines for a page whose top-level document is at `top_url`; none on
/// a site where the user allowed ads.
pub(super) fn engines_for(top_url: &str) -> Option<Arc<Vec<Engine>>> {
    if site(top_url).is_some_and(|s| is_site_allowed(&s)) {
        return None;
    }
    ENGINES.read().ok()?.clone()
}

/// The engines for hiding elements in a page at `top_url`: as [`engines_for`], and
/// none where hiding is turned off for the site.
pub(super) fn cosmetic_engines_for(top_url: &str) -> Option<Arc<Vec<Engine>>> {
    if site(top_url).is_some_and(|s| is_hiding_off(&s)) {
        return None;
    }
    engines_for(top_url)
}

/// The resource type of Chrome's rules for an adblock request type (see
/// [`super::request_type`]), `None` being a top-level navigation.
pub fn rule_type(kind: Option<&str>) -> ResourceType {
    match kind {
        None => ResourceType::MainFrame,
        Some("subdocument") => ResourceType::SubFrame,
        Some("stylesheet") => ResourceType::Stylesheet,
        Some("script") => ResourceType::Script,
        Some("image") => ResourceType::Image,
        Some("font") => ResourceType::Font,
        Some("object") => ResourceType::Object,
        Some("media") => ResourceType::Media,
        Some("xmlhttprequest") => ResourceType::Xmlhttprequest,
        Some("ping") => ResourceType::Ping,
        Some(_) => ResourceType::Other,
    }
}

/// What the plugins' request rules make of `request`; nothing on a site where the
/// user allowed ads, or when no rule file is on.
pub fn verdict(request: &netrules::Request, top_url: &str) -> Verdict {
    if site(top_url).is_some_and(|s| is_site_allowed(&s)) {
        return Verdict::default();
    }
    let Some(rules) = RULES.read().ok().and_then(|guard| guard.clone()) else {
        return Verdict::default();
    };
    let same = |a: &str, b: &str| same_site(&format!("https://{a}/"), &format!("https://{b}/"));
    netrules::verdict(&rules, request, &same)
}

#[cfg(test)]
mod tests {
    use super::*;

    use adblock::request::Request;

    fn engine(list: &str) -> Engine {
        compile(vec![vec![list.into()]]).remove(0)
    }

    fn blocked_by(engines: &[Engine], url: &str) -> bool {
        let request = Request::new(url, "https://news.example/", "script", "GET").unwrap();
        engines
            .iter()
            .any(|e| e.check_network_request(&request).should_block())
    }

    #[test]
    fn one_plugins_exception_does_not_lift_anothers_block() {
        let a = engine("||ads.example^");
        let b = engine("@@||ads.example^");
        assert!(blocked_by(&[a, b], "https://ads.example/x.js"));
        let own = engine("||ads.example^\n@@||ads.example/ok.js");
        assert!(!blocked_by(&[own], "https://ads.example/ok.js"));
    }

    #[test]
    fn every_adblock_request_type_has_its_rule_type() {
        for kind in super::super::REQUEST_KINDS {
            let rule = rule_type(Some(kind));
            assert_eq!(rule == ResourceType::Other, kind == "other", "{kind}");
            assert_ne!(rule, ResourceType::MainFrame, "{kind}");
        }
        assert_eq!(rule_type(None), ResourceType::MainFrame);
    }

    #[test]
    fn a_plugins_list_runs_no_scriptlet_even_if_one_got_through() {
        // The plugin crate refuses scriptlet rules; the engine is compiled without any
        // permission or resource all the same.
        let e = engine("news.example##+js(set-constant, x, 1)");
        let resources = e.url_cosmetic_resources("https://news.example/");
        assert!(resources.injected_script.is_empty());
    }
}
