//! The filter lists the browser knows, how a downloaded list is checked, and how lists
//! and the compiled engine are kept in the profile.
//!
//! Lists are a fixed catalog with fixed HTTPS addresses, like the search engines: a list
//! address read from a profile file could feed the engine rules from anywhere. A
//! download replaces the stored copy of a list only after it passed [`validate`], so a
//! failed or hostile download (an error page, a truncated file) leaves the previous
//! lists in use.

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// A filter list from the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum FilterList {
    EasyList,
    EasyPrivacy,
    UblockFilters,
    /// uBlock Origin's short-lived fixes, most of them scriptlets for sites that change
    /// often (video sites among them).
    UblockQuickFixes,
    EasyListGermany,
    ListeFr,
    EasyListSpanish,
    EasyListItalian,
    EasyListDutch,
    /// Threat lists (`docs/adr/0033-scam-prevention.md`): checked against top-level
    /// navigations only, in an engine of their own. Only `PhishingFilter` is on by
    /// default; see `terms`.
    PhishingFilter,
    UrlhausFilter,
    HageziThreats,
}

impl FilterList {
    /// Every list, in the order the settings show them.
    pub const ALL: [FilterList; 12] = [
        FilterList::EasyList,
        FilterList::EasyPrivacy,
        FilterList::UblockFilters,
        FilterList::UblockQuickFixes,
        FilterList::EasyListGermany,
        FilterList::ListeFr,
        FilterList::EasyListSpanish,
        FilterList::EasyListItalian,
        FilterList::EasyListDutch,
        FilterList::PhishingFilter,
        FilterList::UrlhausFilter,
        FilterList::HageziThreats,
    ];

    /// Lists enabled on a new profile: ads, trackers and phishing sites. The others are
    /// optional. A profile whose settings already name its lists keeps them.
    pub const DEFAULT: [FilterList; 3] = [
        FilterList::EasyList,
        FilterList::EasyPrivacy,
        FilterList::PhishingFilter,
    ];

    /// Where the list is downloaded from. Always HTTPS.
    pub fn url(self) -> &'static str {
        match self {
            FilterList::EasyList => "https://easylist.to/easylist/easylist.txt",
            FilterList::EasyPrivacy => "https://easylist.to/easylist/easyprivacy.txt",
            FilterList::UblockFilters => {
                "https://ublockorigin.github.io/uAssets/filters/filters.txt"
            }
            FilterList::UblockQuickFixes => {
                "https://ublockorigin.github.io/uAssets/filters/quick-fixes.txt"
            }
            FilterList::EasyListGermany => {
                "https://easylist.to/easylistgermany/easylistgermany.txt"
            }
            FilterList::ListeFr => "https://easylist-downloads.adblockplus.org/liste_fr.txt",
            FilterList::EasyListSpanish => {
                "https://easylist-downloads.adblockplus.org/easylistspanish.txt"
            }
            FilterList::EasyListItalian => {
                "https://easylist-downloads.adblockplus.org/easylistitaly.txt"
            }
            FilterList::EasyListDutch => {
                "https://easylist-downloads.adblockplus.org/easylistdutch.txt"
            }
            FilterList::PhishingFilter => {
                "https://malware-filter.gitlab.io/malware-filter/phishing-filter.txt"
            }
            FilterList::UrlhausFilter => {
                "https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-online.txt"
            }
            FilterList::HageziThreats => {
                "https://cdn.jsdelivr.net/gh/hagezi/dns-blocklists@latest/adblock/tif.medium.txt"
            }
        }
    }

    /// Whether the list may use scriptlets that only uBlock Origin's own lists may use
    /// (`trusted-` ones, which can set cookies or rewrite responses), as uBlock Origin
    /// allows them only from its own lists. See `scriptlets::modules::TRUSTED`.
    pub fn is_trusted(self) -> bool {
        matches!(
            self,
            FilterList::UblockFilters | FilterList::UblockQuickFixes
        )
    }

    /// The lists that scriptlets mostly come from, turned on with them: EasyList has
    /// none, and most of the rules for video sites are in uBlock Origin's lists.
    pub const SCRIPTLET_LISTS: [FilterList; 2] =
        [FilterList::UblockFilters, FilterList::UblockQuickFixes];

    /// Whether this is a threat list: matched against the addresses tabs navigate to,
    /// never against a page's requests, and shown as the browser's own page.
    pub fn is_threat(self) -> bool {
        matches!(
            self,
            FilterList::PhishingFilter | FilterList::UrlhausFilter | FilterList::HageziThreats
        )
    }

    /// What a threat list says about the sites on it, for the browser's page.
    pub fn threat(self) -> Option<&'static str> {
        match self {
            FilterList::PhishingFilter => Some("as a phishing site"),
            FilterList::UrlhausFilter => Some("as a site that spreads malware"),
            FilterList::HageziThreats => Some("as a malicious site"),
            _ => None,
        }
    }

    /// What the browser's page says about `host` when this threat list names it; the
    /// list's copy was downloaded at `updated` (seconds since 1970). `None` for a list
    /// that is not a threat list.
    pub fn threat_text(self, host: &str, updated: i64) -> Option<String> {
        let date = crate::security::certificate::format_utc(updated)?;
        Some(format!(
            "{host} is on the {}, updated {date}, {}.",
            self.name(),
            self.threat()?
        ))
    }

    /// A threat list's source and terms, as the settings show them beside its switch:
    /// its licence and attribution, and why it is on or off by default.
    pub fn terms(self) -> Option<&'static str> {
        match self {
            FilterList::PhishingFilter => Some(
                "CC BY-SA 4.0, by curben (malware-filter), from OpenPhish, IPThreat and \
                 PhishTank. On by default: this free, open-source browser is a \
                 non-commercial use of OpenPhish's data",
            ),
            FilterList::UrlhausFilter => Some(
                "By curben (malware-filter), from abuse.ch URLhaus. Off by default: \
                 abuse.ch's terms may require a paid subscription for commercial use",
            ),
            FilterList::HageziThreats => Some(
                "GPL-3.0, by HaGeZi. Off by default: the terms of its upstream feeds are \
                 not stated",
            ),
            _ => None,
        }
    }

    /// Name shown in the settings.
    pub fn name(self) -> &'static str {
        match self {
            FilterList::EasyList => "EasyList (ads)",
            FilterList::EasyPrivacy => "EasyPrivacy (trackers)",
            FilterList::UblockFilters => "uBlock filters",
            FilterList::UblockQuickFixes => "uBlock filters – Quick fixes",
            FilterList::EasyListGermany => "EasyList Germany",
            FilterList::ListeFr => "Liste FR",
            FilterList::EasyListSpanish => "EasyList Spanish",
            FilterList::EasyListItalian => "EasyList Italy",
            FilterList::EasyListDutch => "EasyList Dutch",
            FilterList::PhishingFilter => "Phishing URL Blocklist (malware-filter)",
            FilterList::UrlhausFilter => "Malicious URL Blocklist (malware-filter)",
            FilterList::HageziThreats => "HaGeZi Threat Intelligence Feeds",
        }
    }

    /// File name of the stored copy, inside the lists directory.
    pub fn file_name(self) -> &'static str {
        match self {
            FilterList::EasyList => "easylist.txt",
            FilterList::EasyPrivacy => "easyprivacy.txt",
            FilterList::UblockFilters => "ublock-filters.txt",
            FilterList::UblockQuickFixes => "ublock-quick-fixes.txt",
            FilterList::EasyListGermany => "easylist-germany.txt",
            FilterList::ListeFr => "liste-fr.txt",
            FilterList::EasyListSpanish => "easylist-spanish.txt",
            FilterList::EasyListItalian => "easylist-italian.txt",
            FilterList::EasyListDutch => "easylist-dutch.txt",
            FilterList::PhishingFilter => "phishing-filter.txt",
            FilterList::UrlhausFilter => "urlhaus-filter.txt",
            FilterList::HageziThreats => "hagezi-tif.txt",
        }
    }
}

/// Largest list accepted, in bytes. The largest list in the catalog (EasyList) is about
/// 2 MiB; a body this large is not a filter list.
pub const MAX_LIST_BYTES: u64 = 16 * 1024 * 1024;

/// Fewest rules a list must have. The smallest list in the catalog has about two
/// thousand; fewer means a truncated or wrong file, which would silently turn blocking off.
pub const MIN_RULES: usize = 100;

/// A list older than this is downloaded again.
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Serialized engine and the record of what it was built from.
const ENGINE_FILE: &str = "engine.dat";
const MANIFEST_FILE: &str = "engine.json";

/// Version of what this module writes next to the engine. Raise it when the way the
/// engine is built changes (for example a parse option or an adblock crate feature), so
/// that engines built the old way are rebuilt from the stored lists.
const ENGINE_FORMAT: u32 = 3;

/// Checks a downloaded list before it replaces the stored one. Returns why it was refused.
pub fn validate(text: &str) -> Result<(), String> {
    if text.len() as u64 > MAX_LIST_BYTES {
        return Err(format!(
            "it is {} bytes, more than the {MAX_LIST_BYTES} accepted",
            text.len()
        ));
    }
    let first = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    // Adblock Plus lists start with a version header, uBlock Origin lists with comments.
    if !(first.starts_with("[Adblock Plus") || first.starts_with('!')) {
        let shown: String = first.chars().take(40).collect();
        return Err(format!(
            "it does not look like a filter list (starts with {shown:?})"
        ));
    }
    let rules = rule_count(text);
    if rules < MIN_RULES {
        return Err(format!(
            "it has {rules} rules, fewer than the {MIN_RULES} expected"
        ));
    }
    Ok(())
}

/// Lines that are rules: neither empty nor comments nor the version header.
fn rule_count(text: &str) -> usize {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('!') && !l.starts_with('['))
        .count()
}

/// Whether a list stored `age` ago (`None`: never) must be downloaded again.
pub fn needs_download(age: Option<Duration>) -> bool {
    age.is_none_or(|age| age >= MAX_AGE)
}

/// Compiles lists into an engine, none of them trusted (see [`compile_catalog`]).
pub fn compile(lists: impl IntoIterator<Item = String>) -> Engine {
    let mut filters = FilterSet::new(false);
    for list in lists {
        filters.add_filter_list(list, ParseOptions::default());
    }
    Engine::new_with_filter_set(filters)
}

/// Compiles catalog lists into an engine. Rules the engine cannot parse are skipped by
/// the engine itself; cosmetic selectors are checked with a CSS parser (the crate's
/// `css-validation` feature), so a selector that would end its rule early is dropped.
/// Only the rules of [`FilterList::is_trusted`] lists carry the permission that trusted
/// scriptlets need; the engine refuses such a scriptlet from any other list.
pub fn compile_catalog(lists: impl IntoIterator<Item = (FilterList, String)>) -> Engine {
    let mut filters = FilterSet::new(false);
    for (list, text) in lists {
        let permissions = if list.is_trusted() {
            super::scriptlets::modules::TRUSTED
        } else {
            adblock::resources::PermissionMask::default()
        };
        filters.add_filter_list(
            text,
            ParseOptions {
                permissions,
                ..ParseOptions::default()
            },
        );
    }
    Engine::new_with_filter_set(filters)
}

/// The stored copy of `list` and when it was written, if there is one.
pub fn read_list(dir: &Path, list: FilterList) -> Result<Option<(String, SystemTime)>, String> {
    let path = dir.join(list.file_name());
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    // The profile is writable by other programs: check the stored copy like a download.
    validate(&text).map_err(|e| format!("ignoring {}: {e}", path.display()))?;
    let written = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .map_err(|e| format!("cannot read the age of {}: {e}", path.display()))?;
    Ok(Some((text, written)))
}

/// Replaces the stored copy of `list` atomically (temporary file, then rename).
pub fn write_list(dir: &Path, list: FilterList, text: &str) -> Result<(), String> {
    write_atomically(dir, list.file_name(), text.as_bytes())
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    /// The lists the engine was compiled from, sorted.
    lists: Vec<FilterList>,
}

/// The stored engine, if it was compiled from exactly `lists` in the current format.
/// A missing, stale or corrupt engine yields `None` (the caller compiles the lists
/// again); only a corrupt one is worth a warning, which is returned as the error.
pub fn load_engine(dir: &Path, lists: &[FilterList]) -> Result<Option<Engine>, String> {
    let manifest = match std::fs::read_to_string(dir.join(MANIFEST_FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "cannot read {}: {e}",
                dir.join(MANIFEST_FILE).display()
            ));
        }
    };
    let expected = Manifest {
        format: ENGINE_FORMAT,
        lists: sorted(lists),
    };
    if serde_json::from_str::<Manifest>(&manifest).ok().as_ref() != Some(&expected) {
        return Ok(None);
    }
    let path = dir.join(ENGINE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let mut engine = Engine::default();
    engine.deserialize(&bytes).map_err(|e| {
        format!(
            "ignoring the corrupt filter engine {}: {e:?}",
            path.display()
        )
    })?;
    Ok(Some(engine))
}

/// Stores the engine and the lists it was compiled from. The manifest is removed first
/// and written last, so an interrupted save never pairs an engine with the wrong lists.
pub fn save_engine(dir: &Path, lists: &[FilterList], engine: &Engine) -> Result<(), String> {
    let manifest = dir.join(MANIFEST_FILE);
    match std::fs::remove_file(&manifest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot remove {}: {e}", manifest.display())),
    }
    write_atomically(dir, ENGINE_FILE, &engine.serialize())?;
    let record = Manifest {
        format: ENGINE_FORMAT,
        lists: sorted(lists),
    };
    let json =
        serde_json::to_vec(&record).map_err(|e| format!("cannot encode the manifest: {e}"))?;
    write_atomically(dir, MANIFEST_FILE, &json)
}

fn sorted(lists: &[FilterList]) -> Vec<FilterList> {
    let mut lists = lists.to_vec();
    lists.sort();
    lists.dedup();
    lists
}

fn write_atomically(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(name);
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use adblock::request::Request;

    /// A list with `n` distinct network rules under a valid header.
    fn list(n: usize) -> String {
        let mut text = String::from("[Adblock Plus 2.0]\n! Title: test\n");
        for i in 0..n {
            text.push_str(&format!("||ads{i}.example.com^\n"));
        }
        text
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("shield-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn every_list_downloads_over_https_into_its_own_file() {
        let mut files = std::collections::HashSet::new();
        for list in FilterList::ALL {
            assert!(list.url().starts_with("https://"), "{list:?}");
            assert!(files.insert(list.file_name()), "{list:?} shares a file");
            assert!(!list.file_name().contains('/'));
        }
        assert!(
            FilterList::DEFAULT
                .iter()
                .all(|l| FilterList::ALL.contains(l))
        );
    }

    #[test]
    fn a_threat_page_names_the_host_the_list_its_date_and_what_it_says() {
        assert_eq!(
            FilterList::PhishingFilter
                .threat_text("bad.example", 1_764_676_800)
                .as_deref(),
            Some(
                "bad.example is on the Phishing URL Blocklist (malware-filter), updated \
                 2025-12-02 12:00 UTC, as a phishing site."
            )
        );
        assert_eq!(FilterList::EasyList.threat_text("bad.example", 0), None);
    }

    #[test]
    fn only_the_phishing_list_is_on_by_default_and_each_threat_list_says_why() {
        for list in FilterList::ALL {
            assert_eq!(list.terms().is_some(), list.is_threat(), "{list:?}");
            assert_eq!(list.threat().is_some(), list.is_threat(), "{list:?}");
            if list.is_threat() {
                let on = FilterList::DEFAULT.contains(&list);
                assert_eq!(on, list == FilterList::PhishingFilter, "{list:?}");
                let why = if on {
                    "On by default: "
                } else {
                    "Off by default: "
                };
                assert!(list.terms().unwrap().contains(why), "{list:?}");
            }
        }
        // Its licence asks for attribution, which the switch shows on or off.
        assert!(
            FilterList::PhishingFilter
                .terms()
                .unwrap()
                .starts_with("CC BY-SA 4.0, by curben (malware-filter), from OpenPhish")
        );
    }

    #[test]
    fn accepts_lists_with_either_header() {
        assert_eq!(validate(&list(MIN_RULES)), Ok(()));
        let ublock = list(MIN_RULES).replacen("[Adblock Plus 2.0]\n", "", 1);
        assert_eq!(validate(&ublock), Ok(()));
        // A byte order mark and blank lines before the header are fine.
        assert_eq!(
            validate(&format!("\u{feff}\n\n{}", list(MIN_RULES))),
            Ok(())
        );
    }

    #[test]
    fn refuses_pages_that_are_not_filter_lists() {
        // A captive portal or an error page answering with HTML.
        let mut html = String::from("<!doctype html><title>Sign in</title>\n");
        html.push_str(&"||ads.example.com^\n".repeat(200));
        assert!(validate(&html).is_err());
        assert!(validate("").is_err());
        assert!(validate("\n\n").is_err());
    }

    #[test]
    fn refuses_truncated_lists() {
        // Comments and the header are not rules: 99 rules are one too few.
        let short = list(MIN_RULES - 1) + &"! comment\n".repeat(500);
        assert!(validate(&short).unwrap_err().contains("99 rules"));
    }

    #[test]
    fn refuses_oversized_lists() {
        let mut big = list(MIN_RULES);
        big.push_str(&"!".repeat(MAX_LIST_BYTES as usize));
        assert!(validate(&big).unwrap_err().contains("bytes"));
    }

    #[test]
    fn lists_are_downloaded_when_missing_or_a_day_old() {
        assert!(needs_download(None));
        assert!(!needs_download(Some(Duration::from_secs(0))));
        assert!(!needs_download(Some(MAX_AGE - Duration::from_secs(1))));
        assert!(needs_download(Some(MAX_AGE)));
    }

    #[test]
    fn stored_lists_round_trip_and_hostile_ones_are_refused() {
        let dir = temp_dir("lists");
        assert_eq!(read_list(&dir, FilterList::EasyList), Ok(None));
        write_list(&dir, FilterList::EasyList, &list(MIN_RULES)).unwrap();
        let (text, _) = read_list(&dir, FilterList::EasyList).unwrap().unwrap();
        assert_eq!(text, list(MIN_RULES));
        // Another program replaced the stored copy with something else.
        std::fs::write(dir.join(FilterList::EasyList.file_name()), "<html>").unwrap();
        assert!(read_list(&dir, FilterList::EasyList).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stored_engine_is_used_only_for_the_lists_it_was_built_from() {
        let dir = temp_dir("engine");
        let both = [FilterList::EasyPrivacy, FilterList::EasyList];
        assert!(load_engine(&dir, &both).unwrap().is_none());
        save_engine(&dir, &both, &compile([list(MIN_RULES)])).unwrap();

        // Order does not matter; a different set does.
        let engine = load_engine(&dir, &[FilterList::EasyList, FilterList::EasyPrivacy])
            .unwrap()
            .unwrap();
        let request = Request::new(
            "https://ads7.example.com/a.js",
            "https://site.test/",
            "script",
            "GET",
        )
        .unwrap();
        assert!(engine.check_network_request(&request).should_block());
        assert!(
            load_engine(&dir, &[FilterList::EasyList])
                .unwrap()
                .is_none()
        );

        // An engine written by an older format is rebuilt.
        std::fs::write(
            dir.join(MANIFEST_FILE),
            r#"{"format":1,"lists":["easy_list","easy_privacy"]}"#,
        )
        .unwrap();
        assert!(load_engine(&dir, &both).unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn corrupt_stored_engine_is_reported_and_not_used() {
        let dir = temp_dir("corrupt");
        let lists = [FilterList::EasyList];
        save_engine(&dir, &lists, &compile([list(MIN_RULES)])).unwrap();
        std::fs::write(dir.join(ENGINE_FILE), b"not an engine").unwrap();
        assert!(load_engine(&dir, &lists).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
