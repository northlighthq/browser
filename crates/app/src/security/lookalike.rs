//! Addresses that imitate a site the user uses (`docs/adr/0033-scam-prevention.md`):
//! `paypa1.com` for `paypal.com`, Cyrillic `раураl.com`, `paypall.com`.
//!
//! Sites are compared by registrable domain (see `sites`), only with the sites the user
//! is known to use: bookmarks, sites with saved passwords, and sites with several pages
//! in this session's history. A known site never warns about itself, and two known sites
//! never warn about each other: the user uses both. Without a known site, only names
//! that mix Latin with Cyrillic, Greek or Armenian letters, or are written entirely in
//! letters that imitate Latin ones under a Latin top-level domain, warn.
//!
//! Names are compared in their Unicode form (decoded from punycode) through a skeleton:
//! letters drawn like Latin ones (`confusables`) and the digits 0 and 1 read as the
//! letters they resemble. The edit-distance rule compares ASCII names of 5 characters or
//! more under the same public suffix.

use super::confusables;

/// Why the user is known to use a site; earlier variants are named first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    SavedPassword,
    Bookmark,
    Visited,
}

/// A site the user uses: its registrable domain, ASCII, lower case, and an address it is
/// known by (the bookmark, the saved login's origin, the first of its pages in the history).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub site: String,
    pub why: Why,
    pub url: String,
}

/// A script whose letters imitate Latin ones, or Latin itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Script {
    Latin,
    Cyrillic,
    Greek,
    Armenian,
}

/// How a name differs from a known site's by one character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// This character where the known name has that one.
    Substituted { theirs: char, ours: char },
    /// One character more.
    Inserted(char),
    /// One character less.
    Deleted(char),
    /// Two neighbours of the known name in the other order (as the known name has them).
    Swapped(char, char),
}

/// Why an address imitates another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Imitation {
    /// Drawn like a known site's name; the characters that differ (this name's, the
    /// known name's).
    LooksLike {
        known: String,
        why: Why,
        swaps: Vec<(char, char)>,
    },
    /// One character away from a known site's name.
    OneEdit { known: String, why: Why, edit: Edit },
    /// A name that mixes Latin letters with letters of these scripts.
    MixedScripts(Vec<Script>),
    /// A name written in these letters that imitate Latin ones; how it reads.
    WholeScript { script: Script, reads_as: String },
}

/// Shortest name compared by edits: shorter names are one edit from too many others.
const MIN_EDIT_NAME: usize = 5;

/// Pages of one site in this session's history that make it known.
pub const VISITED_PAGES: usize = 3;

/// The sites the user is known to use, each once with its strongest reason: the sites of
/// saved logins' origins, of bookmarks, and those with at least [`VISITED_PAGES`] pages
/// among `visited` (addresses of this session's history, each page once).
pub fn known_sites<'a>(
    saved: impl IntoIterator<Item = &'a str>,
    bookmarked: impl IntoIterator<Item = &'a str>,
    visited: impl IntoIterator<Item = &'a str>,
) -> Vec<Known> {
    let mut known: Vec<Known> = Vec::new();
    let mut add =
        |site: String, why: Why, url: &str| match known.iter_mut().find(|k| k.site == site) {
            Some(k) if why < k.why => {
                k.why = why;
                k.url = url.to_string();
            }
            Some(_) => {}
            None => known.push(Known {
                site,
                why,
                url: url.to_string(),
            }),
        };
    for url in saved {
        if let Some(site) = super::sites::site_of(url) {
            add(site, Why::SavedPassword, url);
        }
    }
    for url in bookmarked {
        if let Some(site) = super::sites::site_of(url) {
            add(site, Why::Bookmark, url);
        }
    }
    let mut pages: Vec<(String, usize, &str)> = Vec::new();
    for url in visited {
        let Some(site) = super::sites::site_of(url) else {
            continue;
        };
        match pages.iter_mut().find(|(s, _, _)| *s == site) {
            Some((_, n, _)) => *n += 1,
            None => pages.push((site, 1, url)),
        }
    }
    for (site, n, url) in pages {
        if n >= VISITED_PAGES {
            add(site, Why::Visited, url);
        }
    }
    known.sort_by(|a, b| a.why.cmp(&b.why).then_with(|| a.site.cmp(&b.site)));
    known
}

/// Whether the registrable domain `site` (ASCII) imitates one of `known` or is written to
/// look Latin when it is not. `None` for a known site, an address of digits only (an IP
/// address) and anything not worth a warning.
pub fn imitation(site: &str, known: &[Known]) -> Option<Imitation> {
    let site = site.trim_end_matches('.').to_ascii_lowercase();
    if site.is_empty()
        || !site.chars().any(|c| c.is_ascii_alphabetic())
        || site.parse::<std::net::IpAddr>().is_ok()
    {
        return None;
    }
    if known.iter().any(|k| k.site == site) {
        return None;
    }
    let unicode = unicode_of(&site);
    let skeleton = skeleton(&unicode);
    for k in known {
        let theirs = unicode_of(&k.site);
        if skeleton == self::skeleton(&theirs) {
            let swaps = unicode
                .chars()
                .zip(theirs.chars())
                .filter(|(a, b)| a != b)
                .collect();
            return Some(Imitation::LooksLike {
                known: k.site.clone(),
                why: k.why,
                swaps,
            });
        }
    }
    let (name, suffix) = site.split_once('.').unwrap_or((&site, ""));
    if !name.starts_with("xn--") && name.chars().count() >= MIN_EDIT_NAME {
        for k in known {
            let (known_name, known_suffix) = k.site.split_once('.').unwrap_or((&k.site, ""));
            if known_suffix != suffix || known_name.chars().count() < MIN_EDIT_NAME {
                continue;
            }
            if let Some(edit) = one_edit(name, known_name) {
                return Some(Imitation::OneEdit {
                    known: k.site.clone(),
                    why: k.why,
                    edit,
                });
            }
        }
    }
    let (name, suffix) = unicode.split_once('.').unwrap_or((&unicode, ""));
    let scripts = scripts_of(name);
    if scripts.contains(&Script::Latin) && scripts.len() > 1 {
        return Some(Imitation::MixedScripts(scripts));
    }
    let imitates = name
        .chars()
        .all(|c| c.is_ascii_digit() || c == '-' || confusables::latin(c).is_some())
        && name.chars().any(|c| confusables::latin(c).is_some());
    if let ([script], true) = (scripts.as_slice(), imitates && suffix.is_ascii()) {
        return Some(Imitation::WholeScript {
            script: *script,
            reads_as: skeleton,
        });
    }
    None
}

/// The site among `candidates` (registrable domains, ASCII) that `site` most likely
/// mistypes: the first one a single character away (one more, one less, one other, or
/// two neighbours swapped), for the error page's "Did you mean". Names shorter than
/// [`MIN_EDIT_NAME`] are one edit from too many others and get none.
pub fn mistyped<'a>(site: &str, candidates: &'a [String]) -> Option<&'a str> {
    let site = site.trim_end_matches('.').to_ascii_lowercase();
    if site.chars().count() < MIN_EDIT_NAME || candidates.contains(&site) {
        return None;
    }
    candidates
        .iter()
        .filter(|c| c.chars().count() >= MIN_EDIT_NAME)
        .find(|c| one_edit(&site, c).is_some())
        .map(String::as_str)
}

/// The warning about `site` (ASCII), naming what it imitates and how.
pub fn warning_text(site: &str, imitation: &Imitation) -> String {
    let shown = shown(site);
    match imitation {
        Imitation::LooksLike { known, why, swaps } => {
            let swaps: Vec<String> = swaps
                .iter()
                .take(3)
                .map(|(theirs, ours)| format!("{} in place of {ours}", described(*theirs)))
                .collect();
            format!(
                "{shown} is not {known}: it uses look-alike characters ({}) to imitate {known}, {}.",
                swaps.join(", "),
                reason(*why)
            )
        }
        Imitation::OneEdit { known, why, edit } => {
            let edit = match edit {
                Edit::Substituted { theirs, ours } => format!("{theirs} in place of {ours}"),
                Edit::Inserted(c) => format!("an extra {c}"),
                Edit::Deleted(c) => format!("{c} left out"),
                Edit::Swapped(a, b) => format!("{a} and {b} swapped"),
            };
            format!(
                "{shown} is not {known}: its name differs by one character ({edit}) from {known}, {}.",
                reason(*why)
            )
        }
        Imitation::MixedScripts(scripts) => {
            let names: Vec<&str> = scripts.iter().map(|s| script_name(*s)).collect();
            format!(
                "{shown} mixes {} letters, which look alike: a way to imitate another site's address.",
                names.join(" and ")
            )
        }
        Imitation::WholeScript { script, reads_as } => format!(
            "{shown} is written in {} letters that look like Latin ones: it reads as {reads_as}, but is another address.",
            script_name(*script)
        ),
    }
}

/// The site as the user would see it: its Unicode form, and the ASCII one beside it when
/// they differ.
pub fn shown(site: &str) -> String {
    let unicode = unicode_of(site);
    if unicode == site {
        site.to_string()
    } else {
        format!("{unicode} ({site})")
    }
}

fn reason(why: Why) -> &'static str {
    match why {
        Why::SavedPassword => "a site you saved a password for",
        Why::Bookmark => "a site you bookmarked",
        Why::Visited => "a site you visited in this session",
    }
}

fn script_name(script: Script) -> &'static str {
    match script {
        Script::Latin => "Latin",
        Script::Cyrillic => "Cyrillic",
        Script::Greek => "Greek",
        Script::Armenian => "Armenian",
    }
}

/// A character for the warning: non-Latin letters with their script's name.
fn described(c: char) -> String {
    match script_of(c) {
        Some(script) if script != Script::Latin => format!("{} {c}", script_name(script)),
        _ => c.to_string(),
    }
}

/// The Unicode form of an ASCII host; labels that do not decode stay as written.
fn unicode_of(site: &str) -> String {
    let (unicode, _errors) = idna::domain_to_unicode(site);
    unicode
}

/// How a name reads: look-alike letters and the digits 0 and 1 as the Latin letters they
/// imitate.
fn skeleton(name: &str) -> String {
    name.chars()
        .map(|c| {
            let mut lower = c.to_lowercase();
            let c = match (lower.next(), lower.next()) {
                (Some(l), None) => l,
                _ => c,
            };
            match c {
                '0' => 'o',
                '1' => 'l',
                c => confusables::latin(c).unwrap_or(c),
            }
        })
        .collect()
}

fn script_of(c: char) -> Option<Script> {
    match c {
        'a'..='z' | 'A'..='Z' | '\u{00c0}'..='\u{024f}' => Some(Script::Latin),
        '\u{0400}'..='\u{052f}' => Some(Script::Cyrillic),
        '\u{0370}'..='\u{03ff}' => Some(Script::Greek),
        '\u{0530}'..='\u{058f}' => Some(Script::Armenian),
        _ => None,
    }
}

/// The scripts of a name's letters, in [`Script`] order, each once.
fn scripts_of(name: &str) -> Vec<Script> {
    let mut scripts: Vec<Script> = name.chars().filter_map(script_of).collect();
    scripts.sort();
    scripts.dedup();
    scripts
}

/// The single edit that turns `known` into `name`, if they are exactly one apart
/// (substitution, insertion, deletion or a swap of neighbours).
fn one_edit(name: &str, known: &str) -> Option<Edit> {
    let a: Vec<char> = name.chars().collect();
    let b: Vec<char> = known.chars().collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a_mid, b_mid) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    match (a_mid, b_mid) {
        ([theirs], [ours]) => Some(Edit::Substituted {
            theirs: *theirs,
            ours: *ours,
        }),
        ([extra], []) => Some(Edit::Inserted(*extra)),
        ([], [missing]) => Some(Edit::Deleted(*missing)),
        ([x, y], [p, q]) if x == q && y == p => Some(Edit::Swapped(*p, *q)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(site: &str, why: Why) -> Known {
        Known {
            site: site.to_string(),
            why,
            url: format!("https://{site}/"),
        }
    }

    fn ascii(unicode: &str) -> String {
        idna::domain_to_ascii(unicode).unwrap()
    }

    #[test]
    fn a_mistyped_site_suggests_the_known_one_a_character_away() {
        let candidates = ["google.com".to_string(), "github.com".to_string()];
        assert_eq!(mistyped("gogle.com", &candidates), Some("google.com"));
        assert_eq!(mistyped("google.con", &candidates), Some("google.com"));
        assert_eq!(mistyped("githbu.com", &candidates), Some("github.com"));
        assert_eq!(mistyped("GITHB.COM.", &candidates), Some("github.com"));
        // The site itself, something unlike any, and short names get none.
        assert_eq!(mistyped("google.com", &candidates), None);
        assert_eq!(mistyped("asdsadadsdas.com", &candidates), None);
        assert_eq!(mistyped("x.io", &["xy.io".to_string()]), None);
    }

    #[test]
    fn digits_that_imitate_letters_are_named() {
        let k = [known("paypal.com", Why::SavedPassword)];
        let found = imitation("paypa1.com", &k).unwrap();
        assert_eq!(
            found,
            Imitation::LooksLike {
                known: "paypal.com".into(),
                why: Why::SavedPassword,
                swaps: vec![('1', 'l')]
            }
        );
        assert_eq!(
            warning_text("paypa1.com", &found),
            "paypa1.com is not paypal.com: it uses look-alike characters (1 in place of l) to \
             imitate paypal.com, a site you saved a password for."
        );
        assert!(matches!(
            imitation("g00gle.com", &[known("google.com", Why::Bookmark)]),
            Some(Imitation::LooksLike { .. })
        ));
    }

    #[test]
    fn cyrillic_and_greek_lookalikes_of_a_known_site_are_named_by_script() {
        let k = [known("paypal.com", Why::Bookmark)];
        let site = ascii("раураl.com");
        let found = imitation(&site, &k).unwrap();
        assert_eq!(
            found,
            Imitation::LooksLike {
                known: "paypal.com".into(),
                why: Why::Bookmark,
                swaps: vec![('р', 'p'), ('а', 'a'), ('у', 'y'), ('р', 'p'), ('а', 'a')]
            }
        );
        assert_eq!(
            warning_text(&site, &found),
            format!(
                "раураl.com ({site}) is not paypal.com: it uses look-alike characters (Cyrillic р \
                 in place of p, Cyrillic а in place of a, Cyrillic у in place of y) to imitate \
                 paypal.com, a site you bookmarked."
            )
        );
        let greek = ascii("gοοgle.com");
        assert!(matches!(
            imitation(&greek, &[known("google.com", Why::Visited)]),
            Some(Imitation::LooksLike { .. })
        ));
    }

    #[test]
    fn odd_casing_and_a_trailing_dot_are_the_same_address() {
        let k = [known("paypal.com", Why::SavedPassword)];
        assert!(imitation("PayPa1.COM.", &k).is_some());
        assert_eq!(imitation("PAYPAL.com", &k), None);
    }

    #[test]
    fn one_edit_from_a_known_name_under_the_same_suffix_warns() {
        let k = [known("paypal.com", Why::Visited)];
        let edit = |site: &str| match imitation(site, &k) {
            Some(Imitation::OneEdit { edit, .. }) => Some(edit),
            other => panic!("{site}: {other:?}"),
        };
        assert_eq!(edit("paypall.com"), Some(Edit::Inserted('l')));
        assert_eq!(edit("paypl.com"), Some(Edit::Deleted('a')));
        assert_eq!(edit("pyapal.com"), Some(Edit::Swapped('a', 'y')));
        assert_eq!(
            edit("paypai.com"),
            Some(Edit::Substituted {
                theirs: 'i',
                ours: 'l'
            })
        );
        assert_eq!(
            warning_text("paypall.com", &imitation("paypall.com", &k).unwrap()),
            "paypall.com is not paypal.com: its name differs by one character (an extra l) from \
             paypal.com, a site you visited in this session."
        );
    }

    #[test]
    fn other_suffixes_short_names_and_two_edits_do_not_warn() {
        let k = [
            known("paypal.com", Why::SavedPassword),
            known("bbva.es", Why::SavedPassword),
        ];
        for site in [
            "paypall.net",
            "bbvs.es",
            "bbva.com",
            "paypalll.com",
            "example.org",
            "aypal.com.mx",
        ] {
            assert_eq!(imitation(site, &k), None, "{site}");
        }
    }

    #[test]
    fn known_sites_never_warn_about_themselves_or_each_other() {
        let k = [
            known("paypal.com", Why::SavedPassword),
            known("paypa1.com", Why::Bookmark),
        ];
        assert_eq!(imitation("paypal.com", &k), None);
        assert_eq!(imitation("paypa1.com", &k), None);
    }

    #[test]
    fn names_mixing_scripts_warn_without_a_known_site() {
        let site = ascii("pаypal.org");
        let found = imitation(&site, &[]).unwrap();
        assert_eq!(
            found,
            Imitation::MixedScripts(vec![Script::Latin, Script::Cyrillic])
        );
        assert_eq!(
            warning_text(&site, &found),
            format!(
                "pаypal.org ({site}) mixes Latin and Cyrillic letters, which look alike: a way to imitate another site's address."
            )
        );
    }

    #[test]
    fn names_written_in_lookalike_letters_under_a_latin_suffix_warn() {
        let site = ascii("аррӏе.com");
        assert_eq!(
            imitation(&site, &[]),
            Some(Imitation::WholeScript {
                script: Script::Cyrillic,
                reads_as: "apple.com".into()
            })
        );
    }

    #[test]
    fn real_names_in_other_scripts_and_accented_latin_do_not_warn() {
        for unicode in [
            "яндекс.рф",
            "пример.com",
            "bücher.de",
            "ελλάδα.gr",
            "例え.jp",
            "соса.рф",
        ] {
            assert_eq!(imitation(&ascii(unicode), &[]), None, "{unicode}");
        }
    }

    #[test]
    fn addresses_without_letters_are_not_judged() {
        let k = [known("l27.com", Why::Bookmark)];
        for site in ["127.0.0.1", "[::1]", "", "...", "123.com"] {
            assert_eq!(imitation(site, &k), None, "{site}");
        }
    }

    #[test]
    fn hostile_names_do_not_break_the_checks() {
        let k = [known("paypal.com", Why::SavedPassword)];
        let long = format!("{}.com", "a".repeat(10_000));
        assert_eq!(imitation(&long, &k), None);
        for site in [
            "xn--.com",
            "xn--zzzzzzz-.com",
            "xn--80ak6aa92e",
            "-.-",
            "a..b",
            ".com",
        ] {
            let _ = imitation(site, &k);
        }
    }

    #[test]
    fn known_sites_have_their_strongest_reason_and_visits_need_three_pages() {
        let sites = known_sites(
            ["https://login.bank.test/x"],
            [
                "https://www.bank.test/",
                "https://news.test/a",
                "file:///etc/passwd",
            ],
            [
                "https://shop.test/1",
                "https://shop.test/2",
                "https://www.shop.test/3",
                "https://blog.test/1",
                "https://blog.test/2",
                "https://news.test/b",
                "https://news.test/c",
                "https://news.test/d",
            ],
        );
        let sites: Vec<(&str, Why, &str)> = sites
            .iter()
            .map(|k| (k.site.as_str(), k.why, k.url.as_str()))
            .collect();
        assert_eq!(
            sites,
            [
                ("bank.test", Why::SavedPassword, "https://login.bank.test/x"),
                ("news.test", Why::Bookmark, "https://news.test/a"),
                ("shop.test", Why::Visited, "https://shop.test/1"),
            ]
        );
    }
}
