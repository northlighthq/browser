//! Smart folders, which list bookmarks by tag or site (ADR 0068). A site rule compares
//! hosts, never text of the address, so that `https://evil.test/?example.org` is not
//! a page of `example.org`.

use super::{Bookmark, Rule};

/// The host of web address `url`, lowercased, without user information or port.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if host.starts_with('[') {
        host.split_once(']')
            .map_or(host, |(h, _)| h)
            .trim_start_matches('[')
    } else {
        host.split(':').next().unwrap_or(host)
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Whether `bookmark` belongs in a smart folder with `rule`: it carries the rule's tag
/// (if it names one) and its host is the rule's site or ends in `.` and the site (if
/// it names one). A rule naming neither matches nothing.
pub fn matches(rule: &Rule, bookmark: &Bookmark) -> bool {
    if rule.tag.is_none() && rule.site.is_none() {
        return false;
    }
    let tag = rule.tag.as_ref().is_none_or(|t| bookmark.tags.contains(t));
    let site = rule.site.as_ref().is_none_or(|site| {
        host_of(&bookmark.url).is_some_and(|host| {
            host == *site
                || host
                    .strip_suffix(site.as_str())
                    .is_some_and(|h| h.ends_with('.'))
        })
    });
    tag && site
}

/// What a smart folder with `rule` shows, by title.
pub fn members<'a>(rule: &Rule, bookmarks: &'a [Bookmark]) -> Vec<&'a Bookmark> {
    let mut found: Vec<&Bookmark> = bookmarks.iter().filter(|b| matches(rule, b)).collect();
    found.sort_by_cached_key(|b| (b.title.to_lowercase(), b.url.clone()));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(url: &str, tags: &[&str]) -> Bookmark {
        Bookmark {
            url: url.to_string(),
            title: url.to_string(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Bookmark::default()
        }
    }

    fn rule(tag: Option<&str>, site: Option<&str>) -> Rule {
        Rule {
            tag: tag.map(str::to_string),
            site: site.map(str::to_string),
        }
    }

    #[test]
    fn a_site_rule_matches_the_site_and_its_subdomains_only() {
        let r = rule(None, Some("example.org"));
        assert!(matches(&r, &mark("https://example.org/", &[])));
        assert!(matches(&r, &mark("https://docs.example.org/a", &[])));
        assert!(matches(&r, &mark("http://user@EXAMPLE.org:8080/", &[])));
        assert!(!matches(&r, &mark("https://badexample.org/", &[])));
        assert!(!matches(&r, &mark("https://example.org.evil.test/", &[])));
        assert!(!matches(&r, &mark("https://evil.test/?example.org", &[])));
        assert!(!matches(&r, &mark("https://example.org@evil.test/", &[])));
    }

    #[test]
    fn a_tag_rule_matches_bookmarks_with_the_tag_and_both_must_hold_together() {
        assert!(matches(
            &rule(Some("rust"), None),
            &mark("https://a.test/", &["rust"])
        ));
        assert!(!matches(
            &rule(Some("rust"), None),
            &mark("https://a.test/", &["rusty"])
        ));
        let both = rule(Some("docs"), Some("a.test"));
        assert!(matches(&both, &mark("https://a.test/", &["docs"])));
        assert!(!matches(&both, &mark("https://b.test/", &["docs"])));
        assert!(!matches(&both, &mark("https://a.test/", &[])));
    }

    #[test]
    fn an_empty_rule_matches_nothing() {
        assert!(!matches(
            &rule(None, None),
            &mark("https://a.test/", &["x"])
        ));
    }

    #[test]
    fn members_are_sorted_by_title() {
        let list = [
            mark("https://b.test/", &["t"]),
            mark("https://a.test/", &["t"]),
            mark("https://c.test/", &[]),
        ];
        let found: Vec<&str> = members(&rule(Some("t"), None), &list)
            .iter()
            .map(|b| b.url.as_str())
            .collect();
        assert_eq!(found, ["https://a.test/", "https://b.test/"]);
    }

    #[test]
    fn hosts_are_read_without_user_port_or_brackets() {
        assert_eq!(
            host_of("https://u:p@Host.test:8443/x").as_deref(),
            Some("host.test")
        );
        assert_eq!(host_of("http://[::1]:80/").as_deref(), Some("::1"));
        assert_eq!(host_of("https:///x"), None);
        assert_eq!(host_of("nothing"), None);
    }
}
