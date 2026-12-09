//! The filter lists the browser knows, how a downloaded list is checked, and how lists
//! are kept in the profile.
//!
//! Lists are a fixed catalog with fixed HTTPS addresses, like the search engines: a list
//! address read from a profile file could feed the engine rules from anywhere. A
//! download replaces the stored copy of a list only after it passed [`validate`], so a
//! failed or hostile download (an error page, a truncated file) leaves the previous
//! lists in use.
//!
//! The profile is writable by other programs of the user, so nothing read from it is
//! trusted more than its text allows (ADR 0083): the engine is compiled from the stored
//! copies at every start, never loaded from a serialized engine (whose decoder does not
//! check what it reads), and a stored copy's rules may use trusted scriptlets only when
//! the same text was downloaded over HTTPS in this run.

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
    /// allows them only from its own lists. See `scriptlets::modules::TRUSTED`. A copy
    /// of such a list gets the permission only if it was downloaded in this run (see
    /// [`compile_catalog`]).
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

/// What earlier versions kept beside the lists: a serialized engine, the record of the
/// lists it was built from, and their temporary files. They are removed and never read:
/// the engine's decoder trusts its input, and the profile is not trusted (ADR 0083).
const LEFTOVER_ENGINE_FILES: [&str; 4] = [
    "engine.dat",
    "engine.json",
    "engine.dat.tmp",
    "engine.json.tmp",
];

/// Where the end-to-end test serves the lists (`--test-filter-lists`), if set.
static TEST_SOURCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Downloads lists from `base` (`<base>/<file name>`, plain http allowed) instead of
/// their catalog addresses: the end-to-end test's switch `--test-filter-lists`, refused
/// on the real profile (`guard::DANGEROUS_SWITCHES`). Fails for anything but an http or
/// https address, or when already set.
pub fn use_test_source(base: &str) -> Result<(), String> {
    TEST_SOURCE
        .set(test_source(base)?)
        .map_err(|_| "the filter list source is already set".to_string())
}

/// The base address `--test-filter-lists` names, without a trailing slash; only http
/// and https addresses with a host are accepted.
fn test_source(base: &str) -> Result<String, String> {
    let host = base
        .strip_prefix("http://")
        .or_else(|| base.strip_prefix("https://"))
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default();
    if host.is_empty() || base.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "--test-filter-lists needs an http or https address, not {base:?}"
        ));
    }
    Ok(base.trim_end_matches('/').to_string())
}

/// Where `list` is downloaded from: its catalog address, or the end-to-end test's
/// source.
pub fn source_of(list: FilterList) -> String {
    match TEST_SOURCE.get() {
        Some(base) => format!("{base}/{}", list.file_name()),
        None => list.url().to_string(),
    }
}

/// Whether downloads accept HTTPS only: always, except from the end-to-end test's
/// source.
pub fn https_only() -> bool {
    TEST_SOURCE.get().is_none()
}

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
/// Only the rules of [`FilterList::is_trusted`] lists that are also in `granted` (the
/// lists whose text was downloaded in this run) carry the permission that trusted
/// scriptlets need; the engine refuses such a scriptlet from any other list.
pub fn compile_catalog(
    lists: impl IntoIterator<Item = (FilterList, String)>,
    granted: &[FilterList],
) -> Engine {
    let mut filters = FilterSet::new(false);
    for (list, text) in lists {
        let permissions = if list.is_trusted() && granted.contains(&list) {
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

/// Removes what earlier versions cached beside the lists (`LEFTOVER_ENGINE_FILES`).
/// Returns what could not be removed.
pub fn remove_engine_cache(dir: &Path) -> Result<(), String> {
    let mut failures = Vec::new();
    for name in LEFTOVER_ENGINE_FILES {
        let path = dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => failures.push(format!("cannot remove {}: {e}", path.display())),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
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
    fn the_test_source_is_an_http_address_and_lists_keep_their_file_names() {
        assert_eq!(
            test_source("http://127.0.0.1:9/filter-lists/").as_deref(),
            Ok("http://127.0.0.1:9/filter-lists")
        );
        for bad in [
            "",
            "127.0.0.1:9/lists",
            "file:///tmp/lists",
            "ftp://127.0.0.1/lists",
            "http://",
            "http:///lists",
            "HTTP://127.0.0.1:9",
            "http://127.0.0.1:9/a b",
        ] {
            assert!(test_source(bad).is_err(), "{bad}");
        }
        // Without a test source (unit tests never set one) lists come from the catalog.
        for list in FilterList::ALL {
            assert_eq!(source_of(list), list.url());
        }
        assert!(https_only());
    }

    #[test]
    fn a_planted_engine_cache_is_removed_and_never_read() {
        let dir = temp_dir("engine");
        std::fs::create_dir_all(&dir).unwrap();
        for name in LEFTOVER_ENGINE_FILES {
            std::fs::write(dir.join(name), b"forged engine").unwrap();
        }
        write_list(&dir, FilterList::EasyList, &list(MIN_RULES)).unwrap();
        remove_engine_cache(&dir).unwrap();
        for name in LEFTOVER_ENGINE_FILES {
            assert!(!dir.join(name).exists(), "{name}");
        }
        assert!(dir.join(FilterList::EasyList.file_name()).exists());
        // Nothing left is not an error.
        remove_engine_cache(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
