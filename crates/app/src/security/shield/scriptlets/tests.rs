use super::*;
use crate::security::shield::lists::{FilterList, compile_catalog};
use std::cell::RefCell;

// Hand-written resources in uBlock Origin's module layout; no uBlock Origin code.
const MARK_MODULE: &str = r#"
import { registerScriptlet } from './base.js';
function markFn(key, value) {
    document.documentElement.setAttribute('data-' + key, value);
}
registerScriptlet(markFn, { name: 'mark.fn' });
function mark(key = '', value = '') {
    markFn(key, value);
}
registerScriptlet(mark, {
    name: 'mark.js',
    aliases: [ 'mk.js' ],
    dependencies: [ markFn ],
});
function trustedMark(key = '', value = '') {
    markFn(key, value + '!');
}
registerScriptlet(trustedMark, {
    name: 'trusted-mark.js',
    aliases: [ 'trusted-mk.js' ],
    requiresTrust: true,
    dependencies: [ markFn ],
});
"#;

const BASE_MODULE: &str = "export const registerScriptlet = (fn, details) => {};\n";

const MARK_PATH: &str = "src/js/resources/mark.js";
const BASE_PATH: &str = "src/js/resources/base.js";

fn release(commit_byte: char, files: &[(&str, &str)]) -> Release {
    Release {
        version: format!("9.{commit_byte}"),
        commit: commit_byte.to_string().repeat(40),
        files: files
            .iter()
            .map(|(path, text)| (path.to_string(), sha256(text.as_bytes())))
            .collect(),
    }
}

fn files() -> Vec<(&'static str, &'static str)> {
    vec![(BASE_PATH, BASE_MODULE), (MARK_PATH, MARK_MODULE)]
}

fn source(pinned: Release) -> Source {
    Source {
        base: "https://resources.test/repo".to_string(),
        https_only: true,
        pinned,
        manifest: None,
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("scriptlets-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Serves `files` under `base/<commit>/`, recording each URL asked for.
fn server<'a>(
    base: &'a str,
    commit: &'a str,
    files: Vec<(&'a str, String)>,
    asked: &'a RefCell<Vec<String>>,
) -> impl Fn(&str) -> Result<Vec<u8>, String> + 'a {
    move |url: &str| {
        asked.borrow_mut().push(url.to_string());
        files
            .iter()
            .find(|(path, _)| url == format!("{base}/{commit}/{path}"))
            .map(|(_, text)| text.clone().into_bytes())
            .ok_or_else(|| format!("cannot download {url}: 404"))
    }
}

fn owned(files: &[(&'static str, &'static str)]) -> Vec<(&'static str, String)> {
    files.iter().map(|(p, t)| (*p, t.to_string())).collect()
}

#[test]
fn the_pinned_release_lists_every_file_once_with_a_hash() {
    let pinned = pinned_release().unwrap();
    assert_eq!(pinned.version, PINNED_VERSION);
    package::resources::check_commit(&pinned.commit).unwrap();
    let mut paths: Vec<&str> = pinned.files.iter().map(|(p, _)| p.as_str()).collect();
    for path in &paths {
        package::resources::check_path(path).unwrap();
    }
    paths.sort_unstable();
    paths.dedup();
    assert_eq!(paths.len(), pinned.files.len());
    // The module that registers most scriptlets, and the base module, are there.
    assert!(paths.contains(&"src/js/resources/scriptlets.js"));
    assert!(paths.contains(&"src/js/resources/base.js"));
    // Downloads are by commit from uBlock Origin's repository, over HTTPS.
    let standard = Source::standard().unwrap();
    assert!(standard.https_only);
    assert_eq!(
        standard.base,
        "https://raw.githubusercontent.com/gorhill/uBlock"
    );
    // No key is configured in the repository: the updater is off and says why.
    assert!(MANIFEST_KEY.is_none() && standard.manifest.is_none());
    let status = Scriptlets::with_source(temp_dir("pinned"), true, standard).status(false);
    assert!(
        status
            .updates_off
            .unwrap()
            .contains("no project signing key")
    );
}

#[test]
fn files_are_accepted_only_with_their_reviewed_hash() {
    let r = release('a', &files());
    check_file(&r, MARK_PATH, MARK_MODULE.as_bytes()).unwrap();
    let tampered = MARK_MODULE.replace("data-", "data-x-");
    let error = check_file(&r, MARK_PATH, tampered.as_bytes()).unwrap_err();
    assert!(
        error.contains("does not match the reviewed uBlock Origin 9.a"),
        "{error}"
    );
    assert!(
        error.contains(&hex(&sha256(tampered.as_bytes()))),
        "{error}"
    );
    assert!(check_file(&r, "src/js/resources/other.js", b"").is_err());
}

#[test]
fn a_download_with_one_wrong_file_stores_nothing_and_keeps_the_previous_set() {
    let dir = temp_dir("wrong-hash");
    let r = release('a', &files());
    let src = source(r.clone());
    let asked = RefCell::new(Vec::new());
    // First a good download.
    let good = server(&src.base, &r.commit, owned(&files()), &asked);
    let loaded = download(&dir, &src, &r, &good).unwrap();
    assert_eq!(loaded.version, "9.a");
    assert_eq!(
        asked.borrow().as_slice(),
        [
            format!("https://resources.test/repo/{}/{BASE_PATH}", r.commit),
            format!("https://resources.test/repo/{}/{MARK_PATH}", r.commit),
        ]
    );
    // Then a host serving one changed file: refused, the stored set stays.
    let tampered = vec![
        (BASE_PATH, BASE_MODULE.to_string()),
        (
            MARK_PATH,
            MARK_MODULE.replace("value + '!'", "value + document.cookie"),
        ),
    ];
    let bad = server(&src.base, &r.commit, tampered, &asked);
    let error = download(&dir, &src, &r, &bad).err().unwrap();
    assert!(
        error.starts_with("refusing src/js/resources/mark.js does not match"),
        "{error}"
    );
    let stored = read_stored(&dir, &[&r]).unwrap().unwrap();
    assert_eq!(stored.commit, r.commit);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stored_files_are_checked_again_when_read() {
    let dir = temp_dir("stored");
    let r = release('a', &files());
    let src = source(r.clone());
    let asked = RefCell::new(Vec::new());
    download(
        &dir,
        &src,
        &r,
        &server(&src.base, &r.commit, owned(&files()), &asked),
    )
    .unwrap();
    assert!(read_stored(&dir, &[&r]).unwrap().is_some());
    // Another program changes a stored file: the whole set is refused.
    std::fs::write(
        dir.join(FILES_DIR).join(MARK_PATH),
        "function mark() { steal(); }",
    )
    .unwrap();
    let error = read_stored(&dir, &[&r]).err().unwrap();
    assert!(
        error.contains("refusing the stored src/js/resources/mark.js"),
        "{error}"
    );
    // Files of a release that is not (or no longer) reviewed are refused too.
    let other = release('b', &files());
    let error = read_stored(&dir, &[&other]).err().unwrap();
    assert!(error.contains("is not a reviewed version"), "{error}");
    // Nothing stored is not an error.
    remove_stored(&dir).unwrap();
    assert!(read_stored(&dir, &[&r]).unwrap().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nothing_is_fetched_while_the_feature_is_off() {
    let dir = temp_dir("off");
    let r = release('a', &files());
    let mut feature = Scriptlets::with_source(dir.clone(), false, source(r.clone()));
    let asked = RefCell::new(Vec::new());
    let fetch = server(
        "https://resources.test/repo",
        &r.commit,
        owned(&files()),
        &asked,
    );
    assert!(!feature.due(SystemTime::now(), true));
    assert!(!feature.refresh(&fetch, SystemTime::now(), true));
    assert!(!feature.load_stored(SystemTime::now()));
    assert!(asked.borrow().is_empty());
    assert_eq!(feature.status(true), ScriptletStatus::default());
    // Turned on, it downloads once, then not again until the wanted release changes.
    assert!(!feature.set_enabled(true, SystemTime::now()));
    assert!(feature.due(SystemTime::now(), false));
    assert!(feature.refresh(&fetch, SystemTime::now(), false));
    assert_eq!(asked.borrow().len(), 2);
    assert!(!feature.due(SystemTime::now(), false));
    let status = feature.status(false);
    assert_eq!(status.version.as_deref(), Some("9.a"));
    assert_eq!(status.error, None);
    // Turned off, the code is forgotten and the stored files removed.
    assert!(feature.set_enabled(false, SystemTime::now()));
    assert!(feature.loaded().is_none());
    assert!(!dir.join(FILES_DIR).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_download_is_shown_and_leaves_scriptlets_off() {
    let dir = temp_dir("refused");
    let r = release('a', &files());
    let mut feature = Scriptlets::with_source(dir.clone(), true, source(r.clone()));
    let asked = RefCell::new(Vec::new());
    let tampered = vec![
        (BASE_PATH, BASE_MODULE.to_string()),
        (MARK_PATH, format!("{MARK_MODULE}\n// changed")),
    ];
    let fetch = server("https://resources.test/repo", &r.commit, tampered, &asked);
    assert!(!feature.refresh(&fetch, SystemTime::now(), false));
    assert!(feature.loaded().is_none());
    let status = feature.status(false);
    assert_eq!(status.version, None);
    assert!(
        status
            .error
            .unwrap()
            .contains("does not match the reviewed")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_test_source_replaces_the_pinned_release() {
    let sha = hex(&sha256(MARK_MODULE.as_bytes()));
    let source = Source::test(&format!("http://127.0.0.1:9/res|{MARK_PATH}={sha}")).unwrap();
    assert_eq!(source.base, "http://127.0.0.1:9/res");
    assert!(!source.https_only && source.manifest.is_none());
    assert_eq!(source.pinned.files[0].0, MARK_PATH);
    for bad in [
        "",
        "http://127.0.0.1:9/res",
        &format!("file:///tmp|{MARK_PATH}={sha}"),
        &format!("http://127.0.0.1:9|../x.js={sha}"),
        &format!("http://127.0.0.1:9|{MARK_PATH}=00"),
    ] {
        assert!(Source::test(bad).is_err(), "{bad}");
    }
}

/// An engine of `lists` with the hand-written resources, every list granted trust as
/// if downloaded in this run.
fn engine(lists: &[(FilterList, &str)]) -> adblock::Engine {
    let mut engine = compile_catalog(
        lists
            .iter()
            .map(|(list, rules)| (*list, padded(rules)))
            .collect::<Vec<_>>(),
        &FilterList::ALL,
    );
    use_test_code(&mut engine);
    engine
}

/// Gives `engine` the hand-written resources.
fn use_test_code(engine: &mut adblock::Engine) {
    let r = release('a', &files());
    let texts: Vec<(String, String)> = files()
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
    let loaded = resources_of(&r, &texts).unwrap();
    engine.use_resource_storage(loaded.storage().unwrap());
}

fn padded(rules: &str) -> String {
    format!("! Title: test\n{rules}\n")
}

fn script(engine: &adblock::Engine, url: &str) -> String {
    engine.url_cosmetic_resources(url).injected_script
}

#[test]
fn trusted_scriptlets_run_only_from_ublock_origins_own_lists() {
    let rules = "site.test##+js(trusted-mark, a, b)\nsite.test##+js(trusted-mk, c, d)";
    for list in FilterList::ALL.into_iter().filter(|l| !l.is_threat()) {
        let e = engine(&[(list, rules)]);
        let s = script(&e, "https://site.test/");
        if list.is_trusted() {
            assert!(s.contains(r#"trustedMark("a", "b")"#), "{list:?}: {s}");
            assert!(s.contains(r#"trustedMark("c", "d")"#), "{list:?}: {s}");
        } else {
            assert_eq!(s, "", "{list:?}");
        }
    }
    // An untrusted list's ordinary scriptlets still run.
    let e = engine(&[(FilterList::EasyList, "site.test##+js(mark, a, b)")]);
    assert!(script(&e, "https://site.test/").contains(r#"mark("a", "b")"#));
    assert_eq!(
        FilterList::SCRIPTLET_LISTS.map(FilterList::is_trusted),
        [true, true]
    );
}

#[test]
fn a_stored_ublock_list_runs_no_trusted_scriptlet_until_it_is_downloaded_again() {
    use crate::security::shield::{Lists, lists};
    let dir = temp_dir("trust");
    let list = FilterList::UblockQuickFixes;
    let rules: String = (0..lists::MIN_RULES)
        .map(|i| format!("||ads{i}.test^\n"))
        .collect();
    // A copy another program added a trusted rule to, as the browser finds it at start.
    let text = format!("! Title: quick fixes\nsite.test##+js(trusted-mark, a, b)\n{rules}");
    lists::write_list(&dir, list, &text).unwrap();
    let now = std::time::SystemTime::now();
    let mut stored = Lists::new(dir.clone(), vec![list]);
    stored.scriptlets.enabled = true;
    let engine_of = |stored: &mut Lists| {
        let (mut engine, _, granted) = stored.load_with_texts().unwrap();
        use_test_code(&mut engine);
        (script(&engine, "https://site.test/"), granted)
    };

    // Started without network: the copy compiles, without the permission.
    assert!(
        stored.due(now, false),
        "a copy not downloaded in this run is due"
    );
    assert!(!stored.refresh(&|url| Err(format!("offline: {url}")), now, false));
    assert_eq!(engine_of(&mut stored), (String::new(), vec![]));

    // Positive control: the same text downloaded in this run runs its trusted rule.
    assert!(stored.refresh(&|_| Ok(text.clone()), now, false));
    assert!(!stored.due(now, false));
    let (script_now, granted) = engine_of(&mut stored);
    assert!(
        script_now.contains(r#"trustedMark("a", "b")"#),
        "{script_now}"
    );
    assert_eq!(granted, vec![list]);

    // Changed on disk after that download: no permission again.
    std::fs::write(
        dir.join(list.file_name()),
        text.replace("trusted-mark, a, b", "trusted-mark, c, d"),
    )
    .unwrap();
    assert_eq!(engine_of(&mut stored), (String::new(), vec![]));

    // With scriptlets off, a fresh copy is not downloaded for the permission's sake.
    let mut off = Lists::new(dir.clone(), vec![list]);
    off.load_with_texts().unwrap();
    assert!(!off.due(std::time::SystemTime::now(), false));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn scriptlets_are_selected_per_site() {
    let e = engine(&[(
        FilterList::UblockFilters,
        "site.test##+js(mark, a, 1)\n\
         video.*##+js(mark, b, 2)\n\
         ~keep.site.test,site.test##+js(mark, c, 3)\n\
         allowed.site.test#@#+js(mark, a, 1)\n\
         off.site.test#@#+js()",
    )]);
    let site = script(&e, "https://site.test/watch?v=1");
    assert!(site.contains(r#"mark("a", "1")"#) && site.contains(r#"mark("c", "3")"#));
    // Subdomains inherit; a negated subdomain does not get that rule.
    let sub = script(&e, "https://www.site.test/");
    assert!(sub.contains(r#"mark("a", "1")"#));
    let keep = script(&e, "https://keep.site.test/");
    assert!(keep.contains(r#"mark("a", "1")"#) && !keep.contains(r#"mark("c", "3")"#));
    // An exception removes one rule; an empty one removes them all.
    assert!(!script(&e, "https://allowed.site.test/").contains(r#"mark("a", "1")"#));
    assert_eq!(script(&e, "https://off.site.test/"), "");
    // Entities match any public suffix.
    assert!(script(&e, "https://www.video.example/").contains(r#"mark("b", "2")"#));
    // Other sites get nothing: no dependency text, no invocation.
    for url in [
        "https://other.test/",
        "https://site.test.evil.example/",
        "https://notsite.test/",
    ] {
        assert_eq!(script(&e, url), "", "{url}");
    }
    // The helper is sent once, with the scriptlet.
    assert_eq!(site.matches("function markFn(").count(), 1);
}

/// The arguments of the `mark(...)` call in `script`, parsed as a JSON array.
fn arguments(script: &str) -> Vec<String> {
    let start = script.find("\nmark(").expect("an invocation") + "\nmark(".len();
    let end = script[start..]
        .find(")\n} catch")
        .expect("the end of the call")
        + start;
    serde_json::from_str(&format!("[{}]", &script[start..end])).expect("JSON string arguments")
}

#[test]
fn hostile_arguments_stay_strings() {
    // Each is passed through the engine's templating; the call must hold exactly two
    // strings, the first one this text, whatever quotes, line separators or script
    // syntax it contains.
    let hostile = [
        r#"a", alert(1), ""#,
        "a'); alert(1); ('",
        "`${alert(1)}`",
        "</script><script>alert(1)</script>",
        "*/ alert(1) /*",
        "line\u{2028}separator\u{2029}x",
        "tab\tand\u{1}control",
        r"back\slash\\es",
    ];
    let mut quoted_checked = Vec::new();
    for arg in hostile {
        // In rule syntax an argument with commas is quoted; each is quoted with a quote
        // character it does not contain.
        let quote = ['\'', '"', '`']
            .into_iter()
            .find(|q| !arg.contains(*q))
            .unwrap();
        let mut rules = vec![format!("site.test##+js(mark, {quote}{arg}{quote}, x)")];
        // Unquoted, without the commas and backslashes that rule syntax gives meaning.
        if !arg.contains('\\') {
            rules.push(format!("site.test##+js(mark, {}, x)", arg.replace(',', "")));
        }
        for rule in rules {
            let e = engine(&[(FilterList::EasyList, &rule)]);
            let s = script(&e, "https://site.test/");
            if s.is_empty() {
                // The engine did not accept the rule; nothing runs, which is safe.
                continue;
            }
            let args = arguments(&s);
            assert_eq!(args.len(), 2, "{rule}: {s}");
            assert_eq!(args[1], "x", "{rule}: {s}");
            // Backslashes are the rule syntax's escapes; other text arrives unchanged.
            if rule.contains(quote) {
                quoted_checked.push(arg);
                if !arg.contains('\\') {
                    assert_eq!(args[0], arg, "{rule}: {s}");
                }
            }
        }
    }
    // The engine accepts every quoted form, so none of the checks above was skipped.
    assert_eq!(quoted_checked, hostile);
    // A line break inside a rule ends the rule; it can never reach the script.
    let e = engine(&[(
        FilterList::EasyList,
        "site.test##+js(mark, a\n), alert(1), (b)",
    )]);
    assert!(!script(&e, "https://site.test/").contains("alert(1)"));
}

#[test]
fn the_engine_refuses_a_resource_set_with_a_name_twice() {
    let r = release('a', &files());
    let texts: Vec<(String, String)> = files()
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
    let mut loaded = resources_of(&r, &texts).unwrap();
    let mut copy = loaded.resources[0].clone();
    copy.aliases.clear();
    loaded.resources.push(copy);
    assert!(
        loaded
            .storage()
            .err()
            .unwrap()
            .contains("refuses the resource")
    );
}

mod manifest {
    use super::*;
    use package::key::SigningKey;

    fn signed(m: &Manifest, key: &SigningKey) -> (Vec<u8>, Vec<u8>) {
        let bytes = m.to_json();
        let signature = package::resources::sign(&bytes, key).to_vec();
        (bytes, signature)
    }

    fn manifest(key: &SigningKey, serial: u64, releases: Vec<Release>) -> Manifest {
        Manifest {
            key: key.public_key(),
            serial,
            generated: 1_800_000_000,
            expires: 1_800_000_000 + 90 * 86_400,
            releases,
        }
    }

    const URL: &str = "https://project.test/scriptlets.json";

    fn fetcher<'a>(
        manifest: &'a RefCell<(Vec<u8>, Vec<u8>)>,
        files: &'a RefCell<Vec<(String, String)>>,
        asked: &'a RefCell<Vec<String>>,
    ) -> impl Fn(&str) -> Result<Vec<u8>, String> + 'a {
        move |url: &str| {
            asked.borrow_mut().push(url.to_string());
            if url == URL {
                return Ok(manifest.borrow().0.clone());
            }
            if url == format!("{URL}.sig") {
                return Ok(manifest.borrow().1.clone());
            }
            files
                .borrow()
                .iter()
                .find(|(u, _)| u == url)
                .map(|(_, t)| t.clone().into_bytes())
                .ok_or_else(|| format!("cannot download {url}: 404"))
        }
    }

    #[test]
    fn a_signed_manifest_moves_to_a_newer_reviewed_release() {
        let dir = temp_dir("manifest");
        let key = SigningKey::from_seed(&[3; 32]);
        let pinned = release('a', &files());
        let newer_mark = MARK_MODULE.replace("value + '!'", "value + '?'");
        let newer_files = [(BASE_PATH, BASE_MODULE), (MARK_PATH, newer_mark.as_str())];
        let newer = release('b', &newer_files);
        let mut src = source(pinned.clone());
        src.manifest = Some((key.public_key(), URL.to_string()));
        let m = manifest(&key, 2, vec![newer.clone(), pinned.clone()]);
        let served = RefCell::new(signed(&m, &key));
        let files = RefCell::new(
            newer_files
                .iter()
                .map(|(p, t)| (format!("{}/{}/{p}", src.base, newer.commit), t.to_string()))
                .collect(),
        );
        let asked = RefCell::new(Vec::new());
        let fetch = fetcher(&served, &files, &asked);
        let mut feature = Scriptlets::with_source(dir.clone(), true, src.clone());
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_100);
        assert!(feature.refresh(&fetch, now, false));
        assert_eq!(feature.status(false).version.as_deref(), Some("9.b"));
        assert_eq!(feature.status(false).updates_off, None);
        assert_eq!(asked.borrow()[..2], [URL.to_string(), format!("{URL}.sig")]);
        // A later start reads the stored manifest and files without the network.
        let mut again = Scriptlets::with_source(dir.clone(), true, src.clone());
        assert!(again.load_stored(now));
        assert_eq!(again.loaded().unwrap().commit, newer.commit);

        // An older manifest (rollback) is refused; the newer release stays.
        let old = manifest(&key, 1, vec![pinned.clone()]);
        *served.borrow_mut() = signed(&old, &key);
        assert!(!again.refresh(&fetch, now, true));
        let status = again.status(false);
        assert_eq!(status.version.as_deref(), Some("9.b"));
        assert!(status.error.unwrap().contains("older than serial 2"));

        // A manifest signed by another key is refused.
        let other = SigningKey::from_seed(&[4; 32]);
        let forged = manifest(&other, 3, vec![pinned.clone()]);
        *served.borrow_mut() = signed(&forged, &other);
        assert!(!again.refresh(&fetch, now, true));
        assert!(
            again
                .status(false)
                .error
                .unwrap()
                .contains("does not verify")
        );

        // A tampered stored manifest is ignored at the next start; only the pinned
        // release is accepted then, so the newer files are refused too.
        std::fs::write(dir.join(MANIFEST_FILE), b"{}").unwrap();
        let mut tampered = Scriptlets::with_source(dir.clone(), true, src);
        tampered.load_stored(now);
        assert!(tampered.loaded().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Files of release `r` as `fetcher` serves them.
    fn served_files(src: &Source, r: &Release, files: &[(&str, &str)]) -> Vec<(String, String)> {
        files
            .iter()
            .map(|(p, t)| (format!("{}/{}/{p}", src.base, r.commit), t.to_string()))
            .collect()
    }

    #[test]
    fn an_expired_manifest_authorizes_nothing_beyond_the_pinned_release() {
        let dir = temp_dir("manifest-expired");
        let key = SigningKey::from_seed(&[6; 32]);
        let pinned = release('a', &files());
        let newer_mark = MARK_MODULE.replace("value + '!'", "value + '?'");
        let newer_files = [(BASE_PATH, BASE_MODULE), (MARK_PATH, newer_mark.as_str())];
        let newer = release('b', &newer_files);
        let mut src = source(pinned.clone());
        src.manifest = Some((key.public_key(), URL.to_string()));
        let m = manifest(&key, 2, vec![newer.clone(), pinned.clone()]);
        let served = RefCell::new(signed(&m, &key));
        // Only the newer release's files can be downloaded.
        let files = RefCell::new(served_files(&src, &newer, &newer_files));
        let asked = RefCell::new(Vec::new());
        let fetch = fetcher(&served, &files, &asked);
        let mut feature = Scriptlets::with_source(dir.clone(), true, src.clone());
        let fetched_at = UNIX_EPOCH + Duration::from_secs(1_800_000_100);
        assert!(feature.refresh(&fetch, fetched_at, false));
        assert_eq!(feature.loaded().unwrap().commit, newer.commit);
        let expired_at = UNIX_EPOCH + Duration::from_secs(m.expires as u64);

        // A start after the expiry refuses the stored files of the newer release.
        let mut later = Scriptlets::with_source(dir.clone(), true, src.clone());
        later.load_stored(expired_at);
        assert!(later.loaded().is_none());
        let error = later.status(false).error.unwrap();
        assert!(error.contains("expired"), "{error}");
        assert!(error.contains("uBlock Origin 9.a"), "{error}");

        // The running browser, whose host serves only the expired manifest (a freeze):
        // the newer release is unloaded and only the pinned one is wanted.
        assert!(feature.due(expired_at, false));
        assert!(feature.refresh(&fetch, expired_at, false));
        assert!(feature.loaded().is_none());
        let pinned_url = format!("{}/{}/{BASE_PATH}", src.base, pinned.commit);
        assert!(asked.borrow().contains(&pinned_url));
        assert!(feature.status(false).error.unwrap().contains("expired"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_release_a_newer_manifest_drops_is_unloaded_even_if_its_replacement_fails() {
        let dir = temp_dir("manifest-dropped");
        let key = SigningKey::from_seed(&[7; 32]);
        let pinned = release('a', &files());
        let dropped_mark = MARK_MODULE.replace("value + '!'", "value + '?'");
        let dropped_files = [(BASE_PATH, BASE_MODULE), (MARK_PATH, dropped_mark.as_str())];
        let dropped = release('b', &dropped_files);
        let replacement_mark = MARK_MODULE.replace("value + '!'", "value + '#'");
        let replacement = release(
            'c',
            &[
                (BASE_PATH, BASE_MODULE),
                (MARK_PATH, replacement_mark.as_str()),
            ],
        );
        let mut src = source(pinned.clone());
        src.manifest = Some((key.public_key(), URL.to_string()));
        let first = manifest(&key, 1, vec![dropped.clone(), pinned.clone()]);
        let served = RefCell::new(signed(&first, &key));
        let files = RefCell::new(served_files(&src, &dropped, &dropped_files));
        let asked = RefCell::new(Vec::new());
        let fetch = fetcher(&served, &files, &asked);
        let mut feature = Scriptlets::with_source(dir.clone(), true, src);
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_100);
        assert!(feature.refresh(&fetch, now, false));
        assert_eq!(feature.loaded().unwrap().commit, dropped.commit);

        // A newer manifest no longer lists it; its replacement cannot be downloaded.
        let second = manifest(&key, 2, vec![replacement.clone(), pinned.clone()]);
        *served.borrow_mut() = signed(&second, &key);
        assert!(feature.refresh(&fetch, now, true));
        assert!(feature.loaded().is_none());
        let error = feature.status(false).error.unwrap();
        assert!(error.contains(&replacement.commit), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clock_before_1970_is_an_error_not_time_zero() {
        let dir = temp_dir("manifest-clock");
        let key = SigningKey::from_seed(&[8; 32]);
        let pinned = release('a', &files());
        let newer_mark = MARK_MODULE.replace("value + '!'", "value + '?'");
        let newer_files = [(BASE_PATH, BASE_MODULE), (MARK_PATH, newer_mark.as_str())];
        let newer = release('b', &newer_files);
        let mut src = source(pinned.clone());
        src.manifest = Some((key.public_key(), URL.to_string()));
        let m = manifest(&key, 1, vec![newer.clone(), pinned.clone()]);
        let served = RefCell::new(signed(&m, &key));
        let mut both = served_files(&src, &pinned, &files());
        both.extend(served_files(&src, &newer, &newer_files));
        let files = RefCell::new(both);
        let asked = RefCell::new(Vec::new());
        let fetch = fetcher(&served, &files, &asked);
        let mut feature = Scriptlets::with_source(dir.clone(), true, src);
        let before_1970 = UNIX_EPOCH - Duration::from_secs(1);
        assert!(feature.refresh(&fetch, before_1970, false));
        // The manifest is not accepted on a clock that cannot tell its expiry: only the
        // pinned release is.
        assert_eq!(feature.loaded().unwrap().commit, pinned.commit);
        let error = feature.status(false).error.unwrap();
        assert!(error.contains("before 1970"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_manifest_is_fetched_at_most_daily_unless_asked() {
        let dir = temp_dir("manifest-daily");
        let key = SigningKey::from_seed(&[5; 32]);
        let pinned = release('a', &files());
        let mut src = source(pinned.clone());
        src.manifest = Some((key.public_key(), URL.to_string()));
        let served = RefCell::new(signed(&manifest(&key, 1, vec![pinned.clone()]), &key));
        let files = RefCell::new(
            files()
                .iter()
                .map(|(p, t)| (format!("{}/{}/{p}", src.base, pinned.commit), t.to_string()))
                .collect(),
        );
        let asked = RefCell::new(Vec::new());
        let fetch = fetcher(&served, &files, &asked);
        let mut feature = Scriptlets::with_source(dir.clone(), true, src);
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_100);
        assert!(feature.refresh(&fetch, now, false));
        let count = asked.borrow().len();
        assert!(!feature.due(now + Duration::from_secs(3600), false));
        assert!(feature.due(now + MANIFEST_MAX_AGE, false));
        assert!(feature.due(now, true));
        assert!(!feature.refresh(&fetch, now + Duration::from_secs(60), false));
        assert_eq!(asked.borrow().len(), count);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
