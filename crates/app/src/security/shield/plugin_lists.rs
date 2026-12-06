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
//! ([`Reach::Private`]). A protected container's tabs exist only for the plugins
//! granted `containers.protected` that the user allowed that container (ADR 0065,
//! [`Reach::Protected`]). A tab's reach is fixed when it is made, and who is admitted
//! there is looked up with each request and document, so a grant, a revocation or a
//! container switch reaches open tabs from the next request and the next document.

use super::{Engine, is_hiding_off, is_site_allowed, lists, same_site, site};
use plugins::blocking::StyleSheet;
use plugins::netrules::{self, PluginRules, ResourceType, Verdict};
use plugins::scope::ContainerId;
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
/// The plugins whose lists, rules and style sheets apply in private tabs and in each
/// protected container's tabs; `None`: no plugin's applies in any of them.
static ADMITTED: RwLock<Option<Arc<Admitted>>> = RwLock::new(None);
/// Raised by every [`configure`]; a compile for an older one is dropped.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Which plugins' lists, rules and style sheets may apply in a browser's pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// None: a pop-up, whose opener's session is not known where its handlers are made.
    Off,
    /// Every plugin's: a tab that is neither private nor a protected container's.
    All,
    /// Only those of the plugins granted `tabs.private`: a private tab.
    Private,
    /// Only those of the plugins allowed protected container `id`
    /// (`containers.protected`): a tab of that container.
    Protected(ContainerId),
}

impl Reach {
    /// What applies in a tab that lives in `scope` for plugins
    /// (`Containers::plugin_scope`).
    pub fn of_tab(scope: plugins::scope::Scope) -> Reach {
        use plugins::scope::Scope;
        match scope {
            Scope::Open => Reach::All,
            Scope::Private => Reach::Private,
            Scope::Protected(id) => Reach::Protected(id),
        }
    }
}

/// The plugins that may apply where not every plugin may.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Admitted {
    /// The plugins granted `tabs.private`.
    pub private: BTreeSet<String>,
    /// By protected container, the plugins granted `containers.protected` that the
    /// user allowed it.
    pub protected: BTreeMap<ContainerId, BTreeSet<String>>,
}

impl Admitted {
    /// The plugins admitted in a browser reached as `reach`; `None` where every plugin
    /// is (`All`) or none is (`Off`).
    fn of(&self, reach: Reach) -> Option<&BTreeSet<String>> {
        match reach {
            Reach::Off | Reach::All => None,
            Reach::Private => Some(&self.private),
            Reach::Protected(id) => self.protected.get(&id),
        }
    }

    fn is_empty(&self) -> bool {
        self.private.is_empty() && self.protected.values().all(BTreeSet::is_empty)
    }
}

/// Applies `lists` (per plugin id, the texts of its lists that are granted and turned
/// on), `rules`, `styles` (per plugin id), `paused` (the plugins paused per site) and
/// `admitted` (the plugins that may apply in private tabs and in each protected
/// container's tabs) from now on, in place of what applied before. Rules, styles,
/// pauses and `admitted` take effect at once (styles in documents that start from now
/// on); lists once compiled, on a thread of their own.
pub fn configure(
    lists: Vec<(String, Vec<Arc<str>>)>,
    rules: Vec<PluginRules>,
    styles: Vec<(String, StyleSheet)>,
    paused: BTreeMap<String, BTreeSet<String>>,
    admitted: Admitted,
) {
    match ADMITTED.write() {
        Ok(mut guard) => *guard = (!admitted.is_empty()).then(|| Arc::new(admitted)),
        Err(_) => eprintln!("error: the admitted plugins lock is poisoned"),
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
    /// In a private tab or a protected container's, the plugins admitted there, and
    /// the reach that says which of them may apply.
    only: Option<(Arc<Admitted>, Reach)>,
}

impl Applying {
    /// For a page whose plugins paused on its site are `paused`, in a browser reached
    /// as `reach`, with `admitted` the plugins that may apply where not every plugin
    /// may; `None` when no plugin's applies there at all.
    fn new(
        paused: BTreeSet<String>,
        reach: Reach,
        admitted: Option<Arc<Admitted>>,
    ) -> Option<Applying> {
        let only = match reach {
            Reach::Off => return None,
            Reach::All => None,
            // No plugin admitted (or a poisoned lock): none applies.
            Reach::Private | Reach::Protected(_) => {
                let admitted = admitted?;
                if admitted.of(reach).is_none_or(BTreeSet::is_empty) {
                    return None;
                }
                Some((admitted, reach))
            }
        };
        Some(Applying { paused, only })
    }

    fn admits(&self, plugin: &str) -> bool {
        !self.paused.contains(plugin)
            && self.only.as_ref().is_none_or(|(admitted, reach)| {
                admitted.of(*reach).is_some_and(|o| o.contains(plugin))
            })
    }
}

/// What applies in a page at `top_url` in a browser reached as `reach`.
fn applying_at(top_url: &str, reach: Reach) -> Option<Applying> {
    if reach == Reach::Off {
        return None;
    }
    Applying::new(paused_at(top_url), reach, admitted())
}

/// The plugins admitted in private tabs and protected containers' tabs; `None` when
/// there is none.
fn admitted() -> Option<Arc<Admitted>> {
    match ADMITTED.read() {
        Ok(guard) => guard.clone(),
        Err(_) => {
            eprintln!("error: the admitted plugins lock is poisoned");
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
/// site and, in a private tab or a protected container's, those of plugins not
/// admitted there.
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
    let Some(applying) = Applying::new(paused, reach, admitted()) else {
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

    /// `org.example.private` granted `tabs.private`, `org.example.three` allowed
    /// protected container 3, `org.example.both` both and container 4 too.
    fn admitted() -> Option<Arc<Admitted>> {
        Some(Arc::new(Admitted {
            private: ids(&["org.example.private", "org.example.both"]),
            protected: [
                (3, ids(&["org.example.three", "org.example.both"])),
                (4, ids(&["org.example.both"])),
                (5, BTreeSet::new()),
            ]
            .into(),
        }))
    }

    #[test]
    fn a_tab_reaches_what_its_scope_says_and_a_protected_container_keeps_its_id() {
        use plugins::scope::Scope;
        assert_eq!(Reach::of_tab(Scope::Open), Reach::All);
        assert_eq!(Reach::of_tab(Scope::Private), Reach::Private);
        assert_eq!(Reach::of_tab(Scope::Protected(3)), Reach::Protected(3));
    }

    #[test]
    fn a_protected_containers_tab_gets_only_what_plugins_allowed_that_container_bring() {
        let none = BTreeSet::new;
        let three = Applying::new(none(), Reach::Protected(3), admitted()).unwrap();
        assert!(three.admits("org.example.three"));
        assert!(three.admits("org.example.both"));
        // Granted tabs.private only, or another container only: not here.
        assert!(!three.admits("org.example.private"));
        assert!(!three.admits("org.example.other"));
        let four = Applying::new(none(), Reach::Protected(4), admitted()).unwrap();
        assert!(four.admits("org.example.both"));
        assert!(!four.admits("org.example.three"));

        // A container nobody is allowed, one the browser does not know, or nobody
        // admitted anywhere: nothing applies.
        for id in [5, 99] {
            assert!(Applying::new(none(), Reach::Protected(id), admitted()).is_none());
        }
        assert!(Applying::new(none(), Reach::Protected(3), None).is_none());

        // Paused on the site: out, allowed or not.
        let paused =
            Applying::new(ids(&["org.example.three"]), Reach::Protected(3), admitted()).unwrap();
        assert!(!paused.admits("org.example.three"));
        assert!(paused.admits("org.example.both"));
    }

    #[test]
    fn a_private_tab_gets_only_what_plugins_granted_tabs_private_bring() {
        let none = BTreeSet::new;
        let ordinary = Applying::new(none(), Reach::All, admitted()).unwrap();
        assert!(ordinary.admits("org.example.private"));
        assert!(ordinary.admits("org.example.other"));

        let private = Applying::new(none(), Reach::Private, admitted()).unwrap();
        assert!(private.admits("org.example.private"));
        assert!(private.admits("org.example.both"));
        // Allowed a protected container only: not in private tabs.
        assert!(!private.admits("org.example.three"));
        assert!(!private.admits("org.example.other"));

        // Paused on the site: out, granted or not.
        let paused =
            Applying::new(ids(&["org.example.private"]), Reach::Private, admitted()).unwrap();
        assert!(!paused.admits("org.example.private"));

        // No plugin granted it: nothing applies in a private tab.
        let only_containers = Some(Arc::new(Admitted {
            private: BTreeSet::new(),
            protected: [(3, ids(&["org.example.three"]))].into(),
        }));
        assert!(Applying::new(none(), Reach::Private, only_containers).is_none());
        assert!(Applying::new(none(), Reach::Private, None).is_none());
        // A pop-up: nothing applies.
        assert!(Applying::new(none(), Reach::Off, admitted()).is_none());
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
