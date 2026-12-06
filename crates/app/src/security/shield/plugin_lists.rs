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
//!
//! None of a plugin's lists, rules or style sheets applies in a page whose top-level
//! site the user paused it on ("Pause on this site", `plugins::pause`); a navigation's
//! page is the one it goes to.

use super::{Engine, is_hiding_off, is_site_allowed, lists, same_site, site};
use plugins::blocking::StyleSheet;
use plugins::netrules::{self, PluginRules, ResourceType, Verdict};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Something, by the id of the plugin it belongs to.
type ByPlugin<T> = Vec<(String, T)>;
/// Plugin ids by site.
type PausedBySite = BTreeMap<String, BTreeSet<String>>;

/// One compiled engine per plugin with a list that applies, with the plugin's id.
static ENGINES: RwLock<Option<Arc<ByPlugin<Engine>>>> = RwLock::new(None);
static RULES: RwLock<Option<Arc<Vec<PluginRules>>>> = RwLock::new(None);
/// The style sheets of the plugins granted `page.styles`, with the plugin's id.
static STYLES: RwLock<Option<Arc<ByPlugin<StyleSheet>>>> = RwLock::new(None);
/// The plugins paused per site (`plugins::pause::Paused::by_site`).
static PAUSED: RwLock<Option<Arc<PausedBySite>>> = RwLock::new(None);
/// Raised by every [`configure`]; a compile for an older one is dropped.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Applies `lists` (per plugin id, the texts of its lists that are granted and turned
/// on), `rules`, `styles` (per plugin id) and `paused` (the plugins paused per site)
/// from now on, in place of what applied before. Rules, styles and pauses take effect
/// at once (styles in documents that start from now on); lists once compiled, on a
/// thread of their own.
pub fn configure(
    lists: Vec<(String, Vec<Arc<str>>)>,
    rules: Vec<PluginRules>,
    styles: Vec<(String, StyleSheet)>,
    paused: BTreeMap<String, BTreeSet<String>>,
) {
    match PAUSED.write() {
        Ok(mut guard) => *guard = (!paused.is_empty()).then(|| Arc::new(paused)),
        Err(_) => eprintln!("error: the paused plugins lock is poisoned"),
    }
    match STYLES.write() {
        Ok(mut guard) => *guard = (!styles.is_empty()).then(|| Arc::new(styles)),
        Err(_) => eprintln!("error: the plugin styles lock is poisoned"),
    }
    match RULES.write() {
        Ok(mut guard) => *guard = (!rules.is_empty()).then(|| Arc::new(rules)),
        Err(_) => eprintln!("error: the plugin rules lock is poisoned"),
    }
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if lists.iter().all(|(_, texts)| texts.is_empty()) {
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

/// The plugins' style rules for a document at `url` (the top document when `main`) of
/// a page at `top_url`, one per line as the shield's rules; empty where none applies.
pub fn style_rules(url: &str, top_url: &str, main: bool) -> Vec<String> {
    let styles = match STYLES.read() {
        Ok(guard) => guard.clone(),
        Err(_) => {
            eprintln!("error: the plugin styles lock is poisoned");
            None
        }
    };
    let paused = paused_at(top_url);
    styles
        .iter()
        .flat_map(|sheets| sheets.iter())
        .filter(|(plugin, sheet)| !paused.contains(plugin) && sheet.applies_to(url, main))
        .flat_map(|(_, sheet)| sheet.rules.iter().cloned())
        .collect()
}

/// The plugins whose style sheets apply to the top document at `top_url`, paused ones
/// left out, for the lock card.
pub fn styling(top_url: &str) -> BTreeSet<String> {
    let styles = STYLES.read().ok().and_then(|guard| guard.clone());
    let paused = paused_at(top_url);
    styles
        .iter()
        .flat_map(|sheets| sheets.iter())
        .filter(|(plugin, sheet)| !paused.contains(plugin) && sheet.applies_to(top_url, true))
        .map(|(plugin, _)| plugin.clone())
        .collect()
}

/// The plugins the user paused on the site of a page at `top_url`; empty almost
/// always, so nothing is copied then.
fn paused_at(top_url: &str) -> BTreeSet<String> {
    let Some(paused) = PAUSED.read().ok().and_then(|guard| guard.clone()) else {
        return BTreeSet::new();
    };
    site(top_url)
        .and_then(|s| paused.get(&s).cloned())
        .unwrap_or_default()
}

/// Compiles each plugin's lists into an engine of its own; plugins without a list
/// that applies get none.
fn compile(lists: Vec<(String, Vec<Arc<str>>)>) -> Vec<(String, Engine)> {
    lists
        .into_iter()
        .filter(|(_, texts)| !texts.is_empty())
        .map(|(plugin, texts)| {
            let engine = lists::compile(texts.iter().map(|t| t.to_string()));
            (plugin, engine)
        })
        .collect()
}

fn install(generation: u64, engines: Vec<(String, Engine)>) {
    if GENERATION.load(Ordering::SeqCst) != generation {
        return;
    }
    match ENGINES.write() {
        Ok(mut guard) => *guard = (!engines.is_empty()).then(|| Arc::new(engines)),
        Err(_) => eprintln!("error: the plugin lists lock is poisoned"),
    }
}

/// The plugins' engines that apply in one page: every plugin's but those paused on its
/// site.
pub(super) struct PluginEngines {
    all: Arc<Vec<(String, Engine)>>,
    paused: BTreeSet<String>,
}

impl PluginEngines {
    /// The engines with their plugin's id.
    pub(super) fn with_ids(&self) -> impl Iterator<Item = (&str, &Engine)> {
        self.all
            .iter()
            .filter(|(plugin, _)| !self.paused.contains(plugin))
            .map(|(plugin, engine)| (plugin.as_str(), engine))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Engine> {
        self.with_ids().map(|(_, engine)| engine)
    }
}

/// The plugins' engines for a page whose top-level document is at `top_url`; none on
/// a site where the user allowed ads, and none when every plugin with a list is paused
/// there.
pub(super) fn engines_for(top_url: &str) -> Option<PluginEngines> {
    if site(top_url).is_some_and(|s| is_site_allowed(&s)) {
        return None;
    }
    let all = ENGINES.read().ok()?.clone()?;
    let engines = PluginEngines {
        all,
        paused: paused_at(top_url),
    };
    let any = engines.with_ids().next().is_some();
    any.then_some(engines)
}

/// The engines for hiding elements in a page at `top_url`: as [`engines_for`], and
/// none where hiding is turned off for the site.
pub(super) fn cosmetic_engines_for(top_url: &str) -> Option<PluginEngines> {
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
/// user allowed ads, or when no rule file is on. The rules of plugins paused on the
/// request's page (`request.top_host`, the page a navigation goes to) are left out.
pub fn verdict(request: &netrules::Request, top_url: &str) -> Verdict {
    if site(top_url).is_some_and(|s| is_site_allowed(&s)) {
        return Verdict::default();
    }
    let Some(rules) = RULES.read().ok().and_then(|guard| guard.clone()) else {
        return Verdict::default();
    };
    let paused = PAUSED
        .read()
        .ok()
        .and_then(|guard| guard.clone())
        .and_then(|p| p.get(request.top_host).cloned())
        .unwrap_or_default();
    let same = |a: &str, b: &str| same_site(&format!("https://{a}/"), &format!("https://{b}/"));
    let applying = rules.iter().filter(|r| !paused.contains(&r.plugin));
    netrules::verdict(applying, request, &same)
}

#[cfg(test)]
mod tests {
    use super::*;

    use adblock::request::Request;

    fn engine(list: &str) -> Engine {
        compile(vec![("org.example.a".to_string(), vec![list.into()])])
            .remove(0)
            .1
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
    fn each_engine_keeps_its_plugins_id_when_another_plugin_has_no_list_on() {
        let compiled = compile(vec![
            ("org.example.none".to_string(), Vec::new()),
            ("org.example.b".to_string(), vec!["||b.example^".into()]),
        ]);
        let ids: Vec<&str> = compiled.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["org.example.b"]);
        let engines: Vec<Engine> = compiled.into_iter().map(|(_, e)| e).collect();
        assert!(blocked_by(&engines, "https://b.example/x.js"));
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
