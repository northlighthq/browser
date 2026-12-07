//! What data imported from another browser (read by the `import` crate) becomes here:
//! bookmarks merged into ours, logins for the vault, cookies for CEF, the tabs to open
//! and the settings that have an equivalent, with a count of what was left out and why.
//!
//! Pure and tested; `shell::import` does the I/O and the CEF work. The rules: nothing
//! the user already has is replaced (a saved bookmark, login or setting the user chose
//! stays), only what passes the same checks as data the user enters here is kept, and
//! nothing that would weaken a protection is mapped (the source's flags, its security
//! and privacy settings, are never read).

use crate::navigation::bookmarks::{self, Bookmark, Folder, MAX_BOOKMARKS};
use crate::navigation::omnibox::SearchEngine;
use crate::navigation::search::Template;
use crate::passwords::keys::{ImportedLogin, Secret};
use crate::passwords::logins::origin::Origin;
use crate::workspace::container_state::SavedCookie;
use std::path::PathBuf;

/// Most tabs one import opens. Imported tabs are not loaded until shown, but each is a
/// row in the sidebar; a session with more is cut, and the rest is counted.
pub const MAX_IMPORTED_TABS: usize = 500;

/// What merging bookmarks did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BookmarkCounts {
    pub added: usize,
    /// Already bookmarked here.
    pub present: usize,
    /// Not a web address, or one longer than bookmarks allow.
    pub refused: usize,
    /// Left out because the bookmarks reached `MAX_BOOKMARKS`.
    pub full: usize,
}

/// Appends the bookmarks `read` from another browser at the end of the top level of the
/// user's own (in `folders`), in their order, keeping each address once. The other
/// browser's folders are not kept.
pub fn merge_bookmarks(
    existing: &mut Vec<Bookmark>,
    folders: &mut [Folder],
    read: &[import::Bookmark],
) -> BookmarkCounts {
    let mut counts = BookmarkCounts::default();
    for bookmark in read {
        if bookmarks::refusal(&bookmark.url).is_some() {
            counts.refused += 1;
        } else if bookmarks::contains(existing, &bookmark.url) {
            counts.present += 1;
        } else if existing.len() >= MAX_BOOKMARKS {
            counts.full += 1;
        } else {
            let order = bookmarks::tree::key_for_new(existing, folders, None, true);
            existing.push(Bookmark {
                url: bookmark.url.clone(),
                title: bookmarks::clean_title(&bookmark.title),
                // Kept once the site is visited (`bookmarks::set_favicon`).
                favicon: None,
                order,
                ..Bookmark::default()
            });
            counts.added += 1;
        }
    }
    counts
}

/// What another browser's default search engine maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineChoice {
    /// One of the built-in engines (same search host, or the same name).
    Builtin(SearchEngine),
    /// An engine to add as a custom one: its name and search URL template.
    Custom { name: String, template: String },
    /// Nothing usable: no `https` template and no built-in engine of that name.
    Unmapped { name: String },
}

/// The engine the source's default search engine `name` with search URL `template`
/// (`%s` for the query, empty when the source stores none usable) maps to.
pub fn engine_for(name: &str, template: &str) -> EngineChoice {
    let host = template_host(template);
    let wanted = name.trim().to_lowercase();
    let builtin = SearchEngine::ALL.into_iter().find(|e| {
        let same_host = host.is_some() && host == template_host(e.template());
        let own = e.name().to_lowercase();
        // "Brave" is how Brave names Brave Search.
        let same_name = !wanted.is_empty()
            && (own == wanted || own.strip_suffix(" search") == Some(wanted.as_str()));
        same_host || same_name
    });
    if let Some(engine) = builtin {
        return EngineChoice::Builtin(engine);
    }
    if Template::parse(template).is_ok() {
        let name: String = name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(crate::navigation::search::MAX_NAME_CHARS)
            .collect();
        let name = name.trim().to_string();
        if !name.is_empty() {
            return EngineChoice::Custom {
                name,
                template: template.to_string(),
            };
        }
    }
    EngineChoice::Unmapped {
        name: name.chars().filter(|c| !c.is_control()).take(64).collect(),
    }
}

/// The host of an `https` search template without a leading `www.`, lowercased.
fn template_host(template: &str) -> Option<String> {
    let rest = template.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#', ':']).unwrap_or(rest.len());
    let host = rest[..end].to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    (!host.is_empty()).then_some(host)
}

/// The download folder `text` names, if it can be one: an absolute path without control
/// characters. Whether it exists is checked where files are touched.
pub fn download_dir(text: &str) -> Option<PathBuf> {
    let path = PathBuf::from(text);
    (path.is_absolute() && !text.chars().any(char::is_control)).then_some(path)
}

/// The logins `read` that can be saved here (an `https` origin, or `http` on loopback),
/// and how many could not.
pub fn logins(read: Vec<import::Login>) -> (Vec<ImportedLogin>, usize) {
    let mut out = Vec::new();
    let mut refused = 0;
    for login in read {
        match Origin::from_url(&login.url) {
            Ok(origin) => out.push(ImportedLogin {
                origin,
                username: login.username.as_str().to_string(),
                password: Secret::new(login.password.as_str().to_string()),
            }),
            Err(_) => refused += 1,
        }
    }
    (out, refused)
}

/// Seconds between 1601-01-01 (CEF's base time) and the Unix epoch.
const BASE_TIME_OFFSET_SECS: i64 = 11_644_473_600;

/// A Unix time in seconds as a CEF base time (microseconds since 1601-01-01).
fn base_time(unix_secs: i64) -> i64 {
    unix_secs
        .saturating_add(BASE_TIME_OFFSET_SECS)
        .saturating_mul(1_000_000)
}

/// `cookie` as CEF sets it (`shell::passwords::cef_cookie`), or `None` when it cannot
/// be one: an empty name or domain, a path not starting with `/`, or control characters.
pub fn saved_cookie(cookie: &import::Cookie) -> Option<SavedCookie> {
    let clean = |t: &str| !t.chars().any(char::is_control);
    let host = cookie.domain.trim_start_matches('.');
    if cookie.name.is_empty()
        || host.is_empty()
        || !cookie.path.starts_with('/')
        || !clean(&cookie.name)
        || !clean(&cookie.domain)
        || !clean(&cookie.path)
        || !clean(cookie.value.as_str())
    {
        return None;
    }
    Some(SavedCookie {
        name: cookie.name.clone(),
        value: cookie.value.clone(),
        domain: cookie.domain.clone(),
        path: cookie.path.clone(),
        secure: cookie.secure,
        http_only: cookie.http_only,
        same_site: match cookie.same_site {
            import::SameSite::Unspecified => 0,
            import::SameSite::None => 1,
            import::SameSite::Lax => 2,
            import::SameSite::Strict => 3,
        },
        // Medium, CEF's default.
        priority: 1,
        creation: base_time(cookie.created),
        last_access: base_time(cookie.created),
        expires: cookie.expires.map(base_time),
    })
}

/// A tab to open: its address, its title, and the source window it came from (a group
/// is made per window when there were several).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabToOpen {
    pub url: String,
    pub title: String,
    pub window: Option<usize>,
}

/// The tabs of `windows` to open, in order, up to `MAX_IMPORTED_TABS`, and how many
/// were left out. Windows without tabs are dropped; a window is named only when more
/// than one has tabs, so a single window's tabs are not put in a group.
pub fn tabs_to_open(windows: &[import::Window]) -> (Vec<TabToOpen>, usize) {
    let filled: Vec<&import::Window> = windows.iter().filter(|w| !w.tabs.is_empty()).collect();
    let grouped = filled.len() > 1;
    let mut out = Vec::new();
    let mut left_out = 0;
    for (index, window) in filled.iter().enumerate() {
        for tab in &window.tabs {
            if out.len() >= MAX_IMPORTED_TABS {
                left_out += 1;
                continue;
            }
            out.push(TabToOpen {
                url: tab.url.clone(),
                title: tab
                    .title
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(300)
                    .collect(),
                window: grouped.then_some(index),
            });
        }
    }
    (out, left_out)
}

/// `n` and the noun, singular or plural: "1 bookmark", "3 bookmarks".
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A sentence about what was left out, by reason, or `None` when nothing was.
pub fn left_out(reasons: &[(usize, &str)]) -> Option<String> {
    let parts: Vec<String> = reasons
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, why)| format!("{n} {why}"))
        .collect();
    (!parts.is_empty()).then(|| format!("Left out: {}.", parts.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault::Zeroizing;

    fn bookmark(url: &str, title: &str) -> import::Bookmark {
        import::Bookmark {
            url: url.into(),
            title: title.into(),
            folders: vec!["Bar".into()],
        }
    }

    #[test]
    fn imported_bookmarks_follow_the_users_own_once_each() {
        let mut existing = vec![Bookmark {
            url: "https://kept.test/".into(),
            title: "Mine".into(),
            order: "i".into(),
            ..Bookmark::default()
        }];
        let counts = merge_bookmarks(
            &mut existing,
            &mut [],
            &[
                bookmark("https://kept.test/", "Theirs"),
                bookmark("https://new.test/", "New\u{7}"),
                bookmark("javascript:alert(1)", "x"),
                bookmark("https://new.test/", "Again"),
                bookmark("https://other.test/", "Other"),
            ],
        );
        assert_eq!(
            counts,
            BookmarkCounts {
                added: 2,
                present: 2,
                refused: 1,
                full: 0
            }
        );
        let urls: Vec<&str> = existing.iter().map(|b| b.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://kept.test/",
                "https://new.test/",
                "https://other.test/"
            ]
        );
        assert_eq!(existing[0].title, "Mine", "the user's own title stays");
        assert_eq!(existing[1].title, "New", "titles are cleaned");
    }

    #[test]
    fn bookmarks_stop_at_the_limit() {
        let mut existing: Vec<Bookmark> = (0..MAX_BOOKMARKS - 1)
            .map(|i| Bookmark {
                url: format!("https://{i}.test/"),
                ..Bookmark::default()
            })
            .collect();
        let counts = merge_bookmarks(
            &mut existing,
            &mut [],
            &[
                bookmark("https://a.test/", ""),
                bookmark("https://b.test/", ""),
            ],
        );
        assert_eq!((counts.added, counts.full), (1, 1));
        assert_eq!(existing.len(), MAX_BOOKMARKS);
    }

    #[test]
    fn search_engines_map_to_built_in_ones_by_host_or_name() {
        for engine in SearchEngine::ALL {
            assert_eq!(
                engine_for("Whatever", engine.template()),
                EngineChoice::Builtin(engine),
                "{engine:?} by host"
            );
            assert_eq!(
                engine_for(engine.name(), ""),
                EngineChoice::Builtin(engine),
                "{engine:?} by name"
            );
        }
        assert_eq!(
            engine_for("Brave", ""),
            EngineChoice::Builtin(SearchEngine::Brave)
        );
        assert_eq!(
            engine_for("google", "https://google.com/search?q=%s&client=x"),
            EngineChoice::Builtin(SearchEngine::Google)
        );
    }

    #[test]
    fn other_search_engines_become_custom_ones_only_with_a_usable_template() {
        assert_eq!(
            engine_for("Mine", "https://s.test/find?q=%s"),
            EngineChoice::Custom {
                name: "Mine".into(),
                template: "https://s.test/find?q=%s".into()
            }
        );
        for template in [
            "",
            "http://s.test/?q=%s",
            "https://s.test/",
            "ftp://s.test/%s",
        ] {
            assert_eq!(
                engine_for("Mine", template),
                EngineChoice::Unmapped {
                    name: "Mine".into()
                },
                "{template}"
            );
        }
        assert_eq!(
            engine_for("  ", "https://s.test/find?q=%s"),
            EngineChoice::Unmapped { name: "  ".into() },
            "a custom engine needs a name"
        );
    }

    #[test]
    fn download_folders_must_be_absolute() {
        assert_eq!(
            download_dir("/home/u/Downloads"),
            Some("/home/u/Downloads".into())
        );
        assert_eq!(download_dir("Downloads"), None);
        assert_eq!(download_dir(""), None);
        assert_eq!(download_dir("/home/u/\nx"), None);
    }

    fn login(url: &str) -> import::Login {
        import::Login {
            url: url.into(),
            username: Zeroizing::new("me".into()),
            password: Zeroizing::new("pw".into()),
        }
    }

    #[test]
    fn logins_need_an_origin_where_they_could_be_filled() {
        let (kept, refused) = logins(vec![
            login("https://a.test/login?next=1"),
            login("http://a.test/"),
            login("http://127.0.0.1:8080/"),
            login("android://hash@com.app/"),
            login("https://user:pw@a.test/"),
        ]);
        assert_eq!(refused, 3);
        let origins: Vec<String> = kept.iter().map(|l| l.origin.to_string()).collect();
        assert_eq!(origins, ["https://a.test", "http://127.0.0.1:8080"]);
        assert_eq!(kept[0].username, "me");
        assert_eq!(kept[0].password.0.as_str(), "pw");
    }

    fn cookie(domain: &str, name: &str, path: &str) -> import::Cookie {
        import::Cookie {
            domain: domain.into(),
            name: name.into(),
            value: Zeroizing::new("v".into()),
            path: path.into(),
            secure: true,
            http_only: true,
            same_site: import::SameSite::Lax,
            expires: Some(1_700_000_000),
            created: 1_600_000_000,
        }
    }

    #[test]
    fn cookies_keep_their_attributes_in_cef_time() {
        let saved = saved_cookie(&cookie(".a.test", "sid", "/")).unwrap();
        assert_eq!(saved.domain, ".a.test");
        assert_eq!(saved.same_site, 2);
        assert!(saved.secure && saved.http_only);
        // 2020-09-13T12:26:40Z in microseconds since 1601-01-01.
        assert_eq!(saved.creation, 13_244_473_600_000_000);
        assert_eq!(saved.expires, Some(13_344_473_600_000_000));
        let mut session = cookie("a.test", "s", "/p");
        session.expires = None;
        assert_eq!(saved_cookie(&session).unwrap().expires, None);
    }

    #[test]
    fn malformed_cookies_are_left_out() {
        for bad in [
            cookie("", "n", "/"),
            cookie(".", "n", "/"),
            cookie("a.test", "", "/"),
            cookie("a.test", "n", "p"),
            cookie("a.test", "n\r", "/"),
            cookie("a.test\n", "n", "/"),
        ] {
            assert!(saved_cookie(&bad).is_none(), "{} {}", bad.domain, bad.name);
        }
        let mut value = cookie("a.test", "n", "/");
        value.value = Zeroizing::new("a\u{0}b".into());
        assert!(saved_cookie(&value).is_none());
    }

    fn window(urls: &[&str]) -> import::Window {
        import::Window {
            tabs: urls
                .iter()
                .map(|u| import::Tab {
                    url: (*u).into(),
                    title: format!("T{u}"),
                })
                .collect(),
        }
    }

    #[test]
    fn one_window_opens_without_groups_and_several_with_one_each() {
        let (tabs, left) = tabs_to_open(&[window(&[]), window(&["https://a.test/"])]);
        assert_eq!(left, 0);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].window, None);
        let (tabs, _) = tabs_to_open(&[
            window(&["https://a.test/", "https://b.test/"]),
            window(&[]),
            window(&["https://c.test/"]),
        ]);
        let placed: Vec<(&str, Option<usize>)> =
            tabs.iter().map(|t| (t.url.as_str(), t.window)).collect();
        assert_eq!(
            placed,
            [
                ("https://a.test/", Some(0)),
                ("https://b.test/", Some(0)),
                ("https://c.test/", Some(1))
            ]
        );
    }

    #[test]
    fn tabs_past_the_limit_are_counted() {
        let urls: Vec<String> = (0..MAX_IMPORTED_TABS + 3)
            .map(|i| format!("https://{i}.test/"))
            .collect();
        let refs: Vec<&str> = urls.iter().map(String::as_str).collect();
        let (tabs, left) = tabs_to_open(&[window(&refs)]);
        assert_eq!((tabs.len(), left), (MAX_IMPORTED_TABS, 3));
    }

    #[test]
    fn summaries_name_counts_and_reasons() {
        assert_eq!(count(1, "tab", "tabs"), "1 tab");
        assert_eq!(count(0, "tab", "tabs"), "0 tabs");
        assert_eq!(left_out(&[(0, "already saved")]), None);
        assert_eq!(
            left_out(&[(2, "already saved"), (0, "x"), (1, "not https")]).as_deref(),
            Some("Left out: 2 already saved; 1 not https.")
        );
    }
}
