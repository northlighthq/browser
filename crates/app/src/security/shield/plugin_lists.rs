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
//!
//! Private tabs do not exist for plugins unless they were granted `tabs.private` (ADR
//! 0062): in a private tab only those plugins' lists, rules and style sheets apply
//! ([`Reach::Private`]), and a revoked grant takes them out of the next request and
//! the next document.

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
/// The plugins granted `tabs.private`, whose lists, rules and style sheets apply in
/// private tabs too; `None`: no plugin's does.
static PRIVATE: RwLock<Option<Arc<BTreeSet<String>>>> = RwLock::new(None);
/// Raised by every [`configure`]; a compile for an older one is dropped.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Which plugins' lists, rules and style sheets may apply in a browser's pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// None: a pop-up, whose opener's session is not known where its handlers are made,
    /// or a protected container's tab, which exists for no plugin (ADR 0065).
    Off,
    /// Every plugin's: a tab that is not private.
    All,
    /// Only those of the plugins granted `tabs.private`: a private tab.
    Private,
}

impl Reach {
    /// What applies in a tab that lives in `scope` for plugins
    /// (`Containers::plugin_scope`).
    pub fn of_tab(scope: plugins::scope::Scope) -> Reach {
        use plugins::scope::Scope;
        match scope {
            Scope::Open => Reach::All,
            Scope::Private => Reach::Private,
            Scope::Protected(_) => Reach::Off,
        }
    }
}

/// Applies `lists` (per plugin id, the texts of its lists that are granted and turned
/// on), `rules`, `styles` (per plugin id), `paused` (the plugins paused per site) and
/// `private` (the plugins granted `tabs.private`) from now on, in place of what applied
/// before. Rules, styles, pauses and `private` take effect at once (styles in documents
/// that start from now on); lists once compiled, on a thread of their own.
pub fn configure(
    lists: Vec<(String, Vec<Arc<str>>)>,
    rules: Vec<PluginRules>,
    styles: Vec<(String, StyleSheet)>,
    paused: BTreeMap<String, BTreeSet<String>>,
    private: BTreeSet<String>,
) {
    match PRIVATE.write() {
        Ok(mut guard) => *guard = (!private.is_empty()).then(|| Arc::new(private)),
        Err(_) => eprintln!("error: the private-tab plugins lock is poisoned"),
    }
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
/// a page at `top_url` in a browser reached as `reach`, one per line as the shield's
/// rules; empty where none applies.
pub fn style_rules(url: &str, top_url: &str, main: bool, reach: Reach) -> Vec<String> {
    let Some(applying) = applying_at(top_url, reach) else {
        return Vec::new();
    };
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
        .filter(|(plugin, sheet)| applying.admits(plugin) && sheet.applies_to(url, main))
        .flat_map(|(_, sheet)| sheet.rules.iter().cloned())
        .collect()
}

/// The plugins whose style sheets apply to the top document at `top_url` in a browser
/// reached as `reach`, paused ones left out, for the lock card.
pub fn styling(top_url: &str, reach: Reach) -> BTreeSet<String> {
    let Some(applying) = applying_at(top_url, reach) else {
        return BTreeSet::new();
    };
    let styles = STYLES.read().ok().and_then(|guard| guard.clone());
    styles
        .iter()
        .flat_map(|sheets| sheets.iter())
        .filter(|(plugin, sheet)| applying.admits(plugin) && sheet.applies_to(top_url, true))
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

/// The plugins whose lists, rules and style sheets may apply in one page.
struct Applying {
    /// Left out: paused on the page's site.
    paused: BTreeSet<String>,
    /// In a private tab, the only plugins that may apply (those granted `tabs.private`).
    only: Option<Arc<BTreeSet<String>>>,
}

impl Applying {
    /// For a page whose plugins paused on its site are `paused`, in a browser reached
    /// as `reach`, with `holders` the plugins granted `tabs.private`; `None` when no
    /// plugin's applies there at all.
    fn new(
        paused: BTreeSet<String>,
        reach: Reach,
        holders: Option<Arc<BTreeSet<String>>>,
    ) -> Option<Applying> {
        let only = match reach {
            Reach::Off => return None,
            Reach::All => None,
            // No holder (or a poisoned lock): no plugin applies.
            Reach::Private => Some(holders?),
        };
        Some(Applying { paused, only })
    }

    fn admits(&self, plugin: &str) -> bool {
        !self.paused.contains(plugin) && self.only.as_ref().is_none_or(|o| o.contains(plugin))
    }
}

/// What applies in a page at `top_url` in a browser reached as `reach`.
fn applying_at(top_url: &str, reach: Reach) -> Option<Applying> {
    if reach == Reach::Off {
        return None;
    }
    Applying::new(paused_at(top_url), reach, holders())
}

/// The plugins granted `tabs.private`; `None` when there is none.
fn holders() -> Option<Arc<BTreeSet<String>>> {
    match PRIVATE.read() {
        Ok(guard) => guard.clone(),
        Err(_) => {
            eprintln!("error: the private-tab plugins lock is poisoned");
            None
        }
    }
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
/// site and, in a private tab, those of plugins not granted `tabs.private`.
pub(super) struct PluginEngines {
    all: Arc<Vec<(String, Engine)>>,
    applying: Applying,
}

impl PluginEngines {
    /// The engines with their plugin's id.
    pub(super) fn with_ids(&self) -> impl Iterator<Item = (&str, &Engine)> {
        self.all
            .iter()
            .filter(|(plugin, _)| self.applying.admits(plugin))
            .map(|(plugin, engine)| (plugin.as_str(), engine))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Engine> {
        self.with_ids().map(|(_, engine)| engine)
    }
}

/// The plugins' engines for a page whose top-level document is at `top_url` in a
/// browser reached as `reach`; none on a site where the user allowed ads, and none
/// when no plugin with a list applies there.
pub(super) fn engines_for(top_url: &str, reach: Reach) -> Option<PluginEngines> {
    if site(top_url).is_some_and(|s| is_site_allowed(&s)) {
        return None;
    }
    let applying = applying_at(top_url, reach)?;
    let all = ENGINES.read().ok()?.clone()?;
    let engines = PluginEngines { all, applying };
    let any = engines.with_ids().next().is_some();
    any.then_some(engines)
}

/// The engines for hiding elements in a page at `top_url`: as [`engines_for`], and
/// none where hiding is turned off for the site.
pub(super) fn cosmetic_engines_for(top_url: &str, reach: Reach) -> Option<PluginEngines> {
    if site(top_url).is_some_and(|s| is_hiding_off(&s)) {
        return None;
    }
    engines_for(top_url, reach)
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

/// What the plugins' request rules make of `request` in a browser reached as `reach`;
/// nothing on a site where the user allowed ads, or when no rule file applies. The
/// rules of plugins paused on the request's page (`request.top_host`, the page a
/// navigation goes to) are left out.
pub fn verdict(request: &netrules::Request, top_url: &str, reach: Reach) -> Verdict {
    if reach == Reach::Off || site(top_url).is_some_and(|s| is_site_allowed(&s)) {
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
    let Some(applying) = Applying::new(paused, reach, holders()) else {
        return Verdict::default();
    };
    let same = |a: &str, b: &str| same_site(&format!("https://{a}/"), &format!("https://{b}/"));
    let rules = rules.iter().filter(|r| applying.admits(&r.plugin));
    netrules::verdict(rules, request, &same)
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

    fn ids(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn no_plugin_applies_in_a_protected_containers_tab_whoever_holds_tabs_private() {
        use plugins::scope::Scope;
        let holders = Some(Arc::new(ids(&["org.example.held"])));
        let reach = Reach::of_tab(Scope::Protected(3));
        assert!(Applying::new(BTreeSet::new(), reach, holders).is_none());
        assert_eq!(Reach::of_tab(Scope::Open), Reach::All);
        assert_eq!(Reach::of_tab(Scope::Private), Reach::Private);
    }

    #[test]
    fn a_private_tab_gets_only_what_plugins_granted_tabs_private_bring() {
        let holders = Some(Arc::new(ids(&["org.example.held"])));
        let none = BTreeSet::new;
        let ordinary = Applying::new(none(), Reach::All, holders.clone()).unwrap();
        assert!(ordinary.admits("org.example.held"));
        assert!(ordinary.admits("org.example.other"));

        let private = Applying::new(none(), Reach::Private, holders.clone()).unwrap();
        assert!(private.admits("org.example.held"));
        assert!(!private.admits("org.example.other"));

        // Paused on the site: out, granted or not.
        let paused = Applying::new(ids(&["org.example.held"]), Reach::Private, holders).unwrap();
        assert!(!paused.admits("org.example.held"));

        // No plugin granted it: nothing applies in a private tab.
        assert!(Applying::new(none(), Reach::Private, None).is_none());
        // A pop-up: nothing applies.
        let all = Some(Arc::new(ids(&["org.example.held"])));
        assert!(Applying::new(none(), Reach::Off, all).is_none());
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
