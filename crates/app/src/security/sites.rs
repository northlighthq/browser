//! The site an address belongs to: its registrable domain under the public suffix list
//! (`login.bbva.es` and `www.bbva.es` are both `bbva.es`). Scam warnings name sites,
//! not hosts or origins, so that the parts of one site never warn about each other.
//!
//! The public suffix list is the one the `adblock` crate embeds, which the shield
//! already uses to tell first-party from third-party requests.

/// The registrable domain of a web address (`http`, `https`), lower case and in its
/// ASCII (punycode) form. `None` for other schemes and for addresses without a host. An
/// IP address is its own site.
pub fn site_of(url: &str) -> Option<String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let parsed = adblock::url_parser::parse_url(url)?;
    let domain = parsed.domain();
    let site = if domain.is_empty() {
        parsed.hostname()
    } else {
        domain
    };
    let site = site.trim_end_matches('.').to_ascii_lowercase();
    (!site.is_empty()).then_some(site)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_of_one_registrable_domain_are_one_site() {
        assert_eq!(
            site_of("https://login.bbva.es/x?y").as_deref(),
            Some("bbva.es")
        );
        assert_eq!(site_of("https://www.bbva.es/").as_deref(), Some("bbva.es"));
        assert_eq!(
            site_of("https://bbva-seguro.com/").as_deref(),
            Some("bbva-seguro.com")
        );
        assert_eq!(
            site_of("https://news.bbc.co.uk/").as_deref(),
            Some("bbc.co.uk")
        );
    }

    #[test]
    fn odd_casing_and_a_trailing_dot_name_the_same_site() {
        assert_eq!(
            site_of("https://LOGIN.BbVa.ES./").as_deref(),
            Some("bbva.es")
        );
    }

    #[test]
    fn unicode_hosts_are_named_in_punycode() {
        assert_eq!(
            site_of("https://www.bücher.de/").as_deref(),
            Some("xn--bcher-kva.de")
        );
        assert_eq!(
            site_of("https://xn--bcher-kva.de/").as_deref(),
            Some("xn--bcher-kva.de")
        );
    }

    #[test]
    fn loopback_names_under_localhost_are_separate_sites() {
        // The end-to-end fixtures rely on this to stand in for two sites.
        assert_eq!(
            site_of("http://bank.localhost:8080/").as_deref(),
            Some("bank.localhost")
        );
        assert_ne!(
            site_of("http://bank.localhost/"),
            site_of("http://bamk.localhost/")
        );
        assert_eq!(
            site_of("http://127.0.0.1:9000/").as_deref(),
            Some("127.0.0.1")
        );
    }

    #[test]
    fn only_web_addresses_have_a_site() {
        for url in [
            "file:///etc/passwd",
            "data:text/html,x",
            "about:blank",
            "javascript:1",
            "",
        ] {
            assert_eq!(site_of(url), None, "{url}");
        }
    }

    #[test]
    fn very_long_hosts_do_not_break_the_parser() {
        let host = format!("https://{}.example.com/", "a".repeat(10_000));
        let _ = site_of(&host);
    }
}
