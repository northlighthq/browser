//! Network-level ad and tracker blocking with Brave's adblock engine.
//!
//! Filter lists are downloaded on a background thread, compiled once and cached in the
//! profile as a serialized engine, so later starts load in milliseconds. The cache is
//! refreshed when it is older than a day. Requests are checked on CEF's IO thread.
//! Without an engine (first start offline, download failure) nothing is blocked and a
//! warning says why.

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

/// Filter lists: ads (EasyList) and trackers (EasyPrivacy).
const LISTS: &[&str] = &[
    "https://easylist.to/easylist/easylist.txt",
    "https://easylist.to/easylist/easyprivacy.txt",
];
const CACHE_FILE: &str = "engine.dat";
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

static ENGINE: RwLock<Option<Arc<Engine>>> = RwLock::new(None);
/// Whether blocking is on (a setting); the engine stays loaded while it is off.
static ENABLED: AtomicBool = AtomicBool::new(true);

/// Turns blocking on or off; it applies to the next request.
pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Loads the cached engine and refreshes it from the network if needed, in the
/// background. `cache_dir` holds the serialized engine.
pub fn start(cache_dir: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("filter-lists".to_string())
        .spawn(move || {
            let cache = cache_dir.join(CACHE_FILE);
            let cached = load_cached(&cache);
            let fresh = cached.as_ref().is_some_and(|(_, age)| *age < MAX_AGE);
            if let Some((engine, _)) = cached {
                install(engine);
            }
            if fresh {
                return;
            }
            match download_and_compile() {
                Ok(engine) => {
                    if let Err(e) = save(&cache_dir, &cache, &engine) {
                        eprintln!("warning: cannot cache the filter lists: {e}");
                    }
                    install(engine);
                    // Compiling the lists leaves megabytes of freed memory in the heap.
                    crate::heap::trim();
                }
                Err(e) if is_installed() => {
                    eprintln!(
                        "warning: cannot refresh the filter lists, using the cached ones: {e}"
                    );
                }
                Err(e) => eprintln!("warning: ad blocking is disabled: {e}"),
            }
        });
    if let Err(e) = spawned {
        eprintln!("warning: ad blocking is disabled: cannot start its thread: {e}");
    }
}

/// Whether a subresource request should be blocked. `request_type` is one of the
/// adblock request types (see [`request_type`]); `source_url` is the document that
/// makes the request.
pub fn should_block(url: &str, source_url: &str, request_type: &str, method: &str) -> bool {
    if !ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    let engine = match ENGINE.read() {
        Ok(guard) => guard.clone(),
        Err(_) => return false,
    };
    let Some(engine) = engine else {
        return false;
    };
    match Request::new(url, source_url, request_type, method) {
        Ok(request) => engine.check_network_request(&request).should_block(),
        // URLs without a host (data:, blob:) are never blocked.
        Err(_) => false,
    }
}

/// Maps a CEF resource type to an adblock request type. `None` for navigations of the
/// top-level document, which are never blocked.
pub fn request_type(kind: cef::ResourceType) -> Option<&'static str> {
    use cef::ResourceType as R;
    Some(match kind {
        k if k == R::MAIN_FRAME || k == R::NAVIGATION_PRELOAD_MAIN_FRAME => return None,
        k if k == R::SUB_FRAME || k == R::NAVIGATION_PRELOAD_SUB_FRAME => "subdocument",
        k if k == R::STYLESHEET => "stylesheet",
        k if k == R::SCRIPT => "script",
        k if k == R::IMAGE || k == R::FAVICON => "image",
        k if k == R::FONT_RESOURCE => "font",
        k if k == R::OBJECT || k == R::PLUGIN_RESOURCE => "object",
        k if k == R::MEDIA => "media",
        k if k == R::XHR => "xmlhttprequest",
        k if k == R::PING || k == R::CSP_REPORT => "ping",
        _ => "other",
    })
}

fn install(engine: Engine) {
    match ENGINE.write() {
        Ok(mut guard) => *guard = Some(Arc::new(engine)),
        Err(_) => eprintln!("error: the filter engine lock is poisoned"),
    }
}

fn is_installed() -> bool {
    ENGINE.read().is_ok_and(|guard| guard.is_some())
}

/// The cached engine and its age, if a valid cache exists.
fn load_cached(cache: &Path) -> Option<(Engine, Duration)> {
    let bytes = std::fs::read(cache).ok()?;
    let age = std::fs::metadata(cache)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .unwrap_or(MAX_AGE);
    let mut engine = Engine::default();
    match engine.deserialize(&bytes) {
        Ok(()) => Some((engine, age)),
        Err(e) => {
            eprintln!(
                "warning: ignoring a corrupt filter cache at {}: {e:?}",
                cache.display()
            );
            None
        }
    }
}

fn download_and_compile() -> Result<Engine, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(DOWNLOAD_TIMEOUT))
        .build()
        .into();
    let mut lists = Vec::with_capacity(LISTS.len());
    for url in LISTS {
        let text = agent
            .get(*url)
            .call()
            .map_err(|e| format!("cannot download {url}: {e}"))?
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("cannot read {url}: {e}"))?;
        lists.push(text);
    }
    Ok(compile(lists))
}

fn compile(lists: Vec<String>) -> Engine {
    let mut filters = FilterSet::new(false);
    for list in lists {
        filters.add_filter_list(list, ParseOptions::default());
    }
    Engine::new_with_filter_set(filters)
}

/// Writes the serialized engine atomically (temporary file, then rename).
fn save(dir: &Path, cache: &Path, engine: &Engine) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = cache.with_extension("tmp");
    std::fs::write(&tmp, engine.serialize())?;
    std::fs::rename(tmp, cache)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        compile(vec![
            "||ads.example.com^\n||tracker.example.net^$third-party\n@@||ads.example.com/allowed.js\n".to_string(),
        ])
    }

    fn blocks(e: &Engine, url: &str, source: &str, kind: &str) -> bool {
        e.check_network_request(&Request::new(url, source, kind, "GET").unwrap())
            .should_block()
    }

    #[test]
    fn blocks_listed_hosts_and_honours_exceptions() {
        let e = engine();
        assert!(blocks(
            &e,
            "https://ads.example.com/a.js",
            "https://site.test/",
            "script"
        ));
        assert!(!blocks(
            &e,
            "https://ads.example.com/allowed.js",
            "https://site.test/",
            "script"
        ));
        assert!(!blocks(
            &e,
            "https://cdn.example.org/a.js",
            "https://site.test/",
            "script"
        ));
    }

    #[test]
    fn third_party_rules_need_a_third_party_request() {
        let e = engine();
        assert!(blocks(
            &e,
            "https://tracker.example.net/p.gif",
            "https://site.test/",
            "image"
        ));
        assert!(!blocks(
            &e,
            "https://tracker.example.net/p.gif",
            "https://tracker.example.net/",
            "image"
        ));
    }

    #[test]
    fn serialized_engine_round_trips() {
        let dir = std::env::temp_dir().join(format!("shield-test-{}", std::process::id()));
        let cache = dir.join(CACHE_FILE);
        save(&dir, &cache, &engine()).unwrap();
        let (restored, age) = load_cached(&cache).unwrap();
        assert!(age < MAX_AGE);
        assert!(blocks(
            &restored,
            "https://ads.example.com/a.js",
            "https://site.test/",
            "script"
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_cache_is_ignored() {
        let dir = std::env::temp_dir().join(format!("shield-corrupt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join(CACHE_FILE);
        std::fs::write(&cache, b"not an engine").unwrap();
        assert!(load_cached(&cache).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn maps_resource_types() {
        use cef::ResourceType as R;
        assert_eq!(request_type(R::MAIN_FRAME), None);
        assert_eq!(request_type(R::SUB_FRAME), Some("subdocument"));
        assert_eq!(request_type(R::SCRIPT), Some("script"));
        assert_eq!(request_type(R::XHR), Some("xmlhttprequest"));
        assert_eq!(request_type(R::FAVICON), Some("image"));
        assert_eq!(request_type(R::WORKER), Some("other"));
    }
}
