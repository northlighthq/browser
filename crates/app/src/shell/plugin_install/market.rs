//! Marketplaces on the UI thread (ADR 0039, `docs/plugins/marketplaces.md`): the
//! user's list with the official marketplace first, adding one by URL and key
//! fingerprint, showing a marketplace's plugins, and installing one of them through
//! the install card, which names the marketplace.
//!
//! Nothing is fetched unless the user adds, opens or installs from a marketplace, and
//! one fetch runs at a time. The index and its signature come from the marketplace's
//! base URL and follow no redirect; each package comes from the address derived from
//! the base URL, its id and its version, in the tree under the base URL or in the
//! GitHub releases of the same repository, as the signed index says (ADR 0076). Only
//! package downloads follow redirects, at most `package::index::MAX_REDIRECTS`, each
//! checked before it is requested (`marketplaces::package_redirect`). Everything goes
//! through `navigation::fetch`, which keeps nothing and sends no cookies or referrer.
//! Indexes and packages are checked on the plugin store's thread; an index that fails
//! any check is reported and not used, and a package must be exactly what the signed
//! index lists before the install card, the update decision and the pinned keys judge
//! it as they judge a package file.

use super::*;
use crate::navigation::fetch;
use package::index::{self, Accepted, INDEX_FILE, Index, MAX_INDEX, Pin, SIGNATURE_FILE};
use package::key::SIGNATURE_LEN;
use plugins::install::marketplaces::{self, List, Marketplace, OFFICIAL_URL};
use plugins::install::seal::sha256;

/// The marketplaces as the running browser knows them.
#[derive(Default)]
pub(super) struct Market {
    list: List,
    /// Indexes accepted this session, by base URL.
    indexes: BTreeMap<String, Index>,
    /// The marketplace whose plugins are shown.
    open: Option<String>,
    /// What is being fetched, for the page to say so.
    busy: Option<String>,
    /// Why the last marketplace action failed.
    error: Option<String>,
}

/// Where the install card says a package comes from.
#[derive(Debug, Clone)]
pub(super) struct Origin {
    pub official: bool,
    /// The name the marketplace's index states.
    pub name: String,
    /// The host of the URL the marketplace was added with.
    pub host: String,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The list read at start-up; a file that cannot be read or does not validate is
/// reported, and the list starts empty. What reading it changed is reported too.
pub(super) fn loaded(read: Result<List, String>) {
    match read {
        Ok(mut list) => {
            for note in std::mem::take(&mut list.notes) {
                notice(note);
            }
            with_plugins(|p| p.market.list = list);
        }
        Err(e) => notice(format!(
            "The list of marketplaces could not be read, so it is empty: {e}"
        )),
    }
}

fn save() {
    let list = with_plugins(|p| p.market.list.clone());
    let store = store();
    on_worker(Box::new(move || {
        if let Err(e) = store.write_marketplaces(&list) {
            to_ui(Box::new(move || {
                notice(format!("The list of marketplaces could not be saved: {e}"));
                push();
            }));
        }
    }));
}

/// What an index is checked against: the fingerprint the user gave when adding, or
/// the pinned key.
enum Trust {
    Fingerprint(String),
    Key(PublicKey),
}

type Reply<T> = Box<dyn FnOnce(Result<T, String>) + Send>;

/// Calls a reply at most once, from whichever path ends the work first.
#[derive(Clone)]
struct Once<T>(Arc<Mutex<Option<Reply<T>>>>);

impl<T> Once<T> {
    fn new(reply: Reply<T>) -> Self {
        Once(Arc::new(Mutex::new(Some(reply))))
    }

    fn send(&self, result: Result<T, String>) {
        let reply = self.0.lock().ok().and_then(|mut r| r.take());
        if let Some(reply) = reply {
            reply(result);
        }
    }
}

/// Fetches `url` (under a base URL), at most `limit` bytes; `reply` runs on the UI
/// thread, in a task of its own.
fn get(url: String, accept: &'static str, limit: usize, reply: Reply<Vec<u8>>) {
    let once = Once::new(reply);
    let later = once.clone();
    let started = fetch::get(
        &url,
        accept,
        limit,
        Box::new(move |outcome| {
            to_ui(Box::new(move || later.send(outcome)));
        }),
    );
    if let Err(e) = started {
        once.send(Err(e));
    }
}

/// Downloads the package at `url`, at most `limit` bytes, following redirects:
/// each one is checked (`marketplaces::package_redirect`, which counts `hops`) before
/// where it leads is requested, so none is followed unchecked. `reply` runs on the UI
/// thread, in a task of its own. Errors name only the scheme, host and port of the
/// address that failed: a redirected address may carry a signed query.
fn get_package(url: String, limit: usize, hops: usize, reply: Reply<Vec<u8>>) {
    let once = Once::new(reply);
    let later = once.clone();
    let from = url.clone();
    let started = fetch::get_stopping_at_redirects(
        &url,
        "application/octet-stream",
        limit,
        Box::new(move |answer| {
            to_ui(Box::new(move || {
                let shown = index::origin_of(&from).to_string();
                match answer {
                    Ok(fetch::Answer::Body(body)) => later.send(Ok(body)),
                    Ok(fetch::Answer::Redirect { location, .. }) => {
                        match marketplaces::package_redirect(&from, location.as_deref(), hops) {
                            Ok(next) => get_package(
                                next,
                                limit,
                                hops + 1,
                                Box::new(move |result| later.send(result)),
                            ),
                            Err(e) => later.send(Err(e)),
                        }
                    }
                    Err(e) => later.send(Err(format!("{shown}: {e}"))),
                }
            }));
        }),
    );
    if let Err(e) = started {
        once.send(Err(format!("{}: {e}", index::origin_of(&url))));
    }
}

/// Fetches and checks the index at the base URL `base`; `reply` runs on the UI thread
/// with the index and what to remember of it.
fn fetch_index(
    base: String,
    trust: Trust,
    last: Option<Accepted>,
    reply: Reply<(Index, Accepted)>,
) {
    let index_url = format!("{base}{INDEX_FILE}");
    get(
        index_url,
        "application/json",
        MAX_INDEX,
        Box::new(move |fetched| {
            let bytes = match fetched {
                Ok(bytes) => bytes,
                Err(e) => return reply(Err(format!("cannot fetch {INDEX_FILE}: {e}"))),
            };
            get(
                format!("{base}{SIGNATURE_FILE}"),
                "application/octet-stream",
                SIGNATURE_LEN,
                Box::new(move |fetched| {
                    let signature = match fetched {
                        Ok(signature) => signature,
                        Err(e) => {
                            return reply(Err(format!("cannot fetch {SIGNATURE_FILE}: {e}")));
                        }
                    };
                    let now = now_secs();
                    on_worker(Box::new(move || {
                        let checked =
                            check_index(&base, &bytes, &signature, &trust, last.as_ref(), now);
                        to_ui(Box::new(move || reply(checked)));
                    }));
                }),
            );
        }),
    );
}

fn check_index(
    base: &str,
    bytes: &[u8],
    signature: &[u8],
    trust: &Trust,
    last: Option<&Accepted>,
    now: i64,
) -> Result<(Index, Accepted), String> {
    let pin = match trust {
        Trust::Fingerprint(text) => Pin::Fingerprint(text),
        Trust::Key(key) => Pin::Key(key),
    };
    let index = index::open(bytes, signature, pin).map_err(|e| e.to_string())?;
    let digest = sha256(bytes);
    index::check_fresh(&index, &digest, last, now).map_err(|e| e.to_string())?;
    marketplaces::check_locations(&index, base)?;
    let accepted = Accepted {
        serial: index.serial,
        sha256: digest,
    };
    Ok((index, accepted))
}

/// Marks the start of a fetch; refused while another runs.
fn begin(what: String) -> Result<(), String> {
    with_plugins(|p| {
        if let Some(busy) = &p.market.busy {
            return Err(format!("Wait until this finishes: {busy}"));
        }
        p.market.busy = Some(what);
        p.market.error = None;
        Ok(())
    })
}

/// Ends a fetch, with why it failed if it did.
fn end(error: Option<String>) {
    with_plugins(|p| {
        p.market.busy = None;
        p.market.error = error;
    });
    push();
}

/// Adds the marketplace at `input` once its index verifies with the key `fingerprint`
/// names, and shows its plugins.
pub(super) fn add(input: &str, fingerprint: &str) -> Result<(), String> {
    let url = index::base_url(input).map_err(|e| e.to_string())?;
    if fingerprint.trim().is_empty() {
        return Err(
            "Enter the marketplace's key fingerprint too; its maintainers publish it with the address"
                .to_string(),
        );
    }
    if url == OFFICIAL_URL {
        return Err("The official marketplace is always listed".to_string());
    }
    if with_plugins(|p| p.market.list.get(&url).is_some()) {
        return Err(format!("{url} is listed already"));
    }
    let host = index::base_host(&url).to_string();
    begin(format!("checking the marketplace at {host}"))?;
    let base = url.clone();
    fetch_index(
        url,
        Trust::Fingerprint(fingerprint.to_string()),
        None,
        Box::new(move |checked| {
            let error = match checked {
                Ok((index, last)) => with_plugins(|p| {
                    let added = p.market.list.add(Marketplace {
                        url: base.clone(),
                        key: index.key,
                        name: index.name.clone(),
                        last,
                    });
                    added.map(|()| {
                        p.market.indexes.insert(base.clone(), index);
                        p.market.open = Some(base.clone());
                    })
                })
                .map(|()| save())
                .err(),
                Err(e) => Some(format!("The marketplace at {host} was not added: {e}")),
            };
            end(error);
        }),
    );
    Ok(())
}

/// Removes a marketplace the user added.
pub(super) fn remove(url: &str) -> Result<(), String> {
    let removed = with_plugins(|p| {
        let removed = p.market.list.remove(url);
        if removed {
            p.market.indexes.remove(url);
            if p.market.open.as_deref() == Some(url) {
                p.market.open = None;
            }
        }
        removed
    });
    if !removed {
        return Err(format!("{url} is not a marketplace you added"));
    }
    save();
    Ok(())
}

/// Shows the plugins of the marketplace at `url`, fetching its index unless it was
/// accepted this session (or when `refresh`).
pub(super) fn open(url: &str, refresh: bool) -> Result<(), String> {
    let (pinned, last, cached) = with_plugins(|p| {
        (
            p.market.list.pinned(url),
            p.market.list.last(url),
            p.market.indexes.contains_key(url),
        )
    });
    let Some(pinned) = pinned else {
        return Err(if url == OFFICIAL_URL {
            "The official marketplace is not available in this version of the browser yet"
                .to_string()
        } else {
            format!("{url} is not a marketplace you added")
        });
    };
    if cached && !refresh {
        with_plugins(|p| {
            p.market.open = Some(url.to_string());
            p.market.error = None;
        });
        return Ok(());
    }
    let host = index::base_host(url).to_string();
    begin(format!("fetching the list of {host}"))?;
    let base = url.to_string();
    fetch_index(
        base.clone(),
        Trust::Key(pinned),
        last,
        Box::new(move |checked| {
            let error = with_plugins(|p| match checked {
                Ok((index, last)) => {
                    p.market.list.accepted(&base, &index.name, last);
                    p.market.indexes.insert(base.clone(), index);
                    p.market.open = Some(base.clone());
                    None
                }
                Err(e) => {
                    // An index that fails is not used, nor one accepted earlier.
                    p.market.indexes.remove(&base);
                    if p.market.open.as_deref() == Some(base.as_str()) {
                        p.market.open = None;
                    }
                    Some(format!("The list of {host} was refused: {e}"))
                }
            });
            if error.is_none() {
                save();
            }
            end(error);
        }),
    );
    Ok(())
}

/// Closes the marketplace shown.
pub(super) fn close() -> Result<(), String> {
    with_plugins(|p| {
        p.market.open = None;
        p.market.error = None;
    });
    Ok(())
}

/// Downloads the package the marketplace at `url` lists for `plugin`, checks it is
/// exactly that package, and shows its install card.
pub(super) fn install(url: &str, plugin: &str) -> Result<(), String> {
    let (entry, name, expires, address) = with_plugins(|p| {
        let index = p
            .market
            .indexes
            .get(url)
            .ok_or("Open the marketplace first")?;
        let entry = index
            .entry(plugin)
            .ok_or_else(|| format!("{} does not list {plugin}", index.name))?;
        let address = index.package_url(url, entry).map_err(|e| e.to_string())?;
        Ok::<_, String>((entry.clone(), index.name.clone(), index.expires, address))
    })?;
    if expires <= now_secs() {
        return Err(format!(
            "The list of {name} has expired; open the marketplace again"
        ));
    }
    let origin = Origin {
        official: url == OFFICIAL_URL,
        name,
        host: index::base_host(url).to_string(),
    };
    begin(format!("downloading {} {}", entry.name, entry.version))?;
    let known = known();
    let size = usize::try_from(entry.size).map_err(|_| "the package is too large")?;
    get_package(
        address,
        size,
        0,
        Box::new(move |fetched| {
            let bytes = match fetched {
                Ok(bytes) => bytes,
                Err(e) => {
                    return end(Some(format!("{} could not be downloaded: {e}", entry.name)));
                }
            };
            on_worker(Box::new(move || {
                let found = marketplaces::check_download(&entry, &bytes).and_then(|()| {
                    let candidate = installed::candidate_of(
                        bytes,
                        Kind::Update,
                        &|key| also_signs(&known, key),
                        &|id| known.1.get(id).cloned(),
                    )?;
                    marketplaces::check_package(
                        &entry,
                        &candidate.manifest.id,
                        &candidate.manifest.version,
                        &candidate.key,
                    )?;
                    Ok(candidate)
                });
                to_ui(Box::new(move || match found {
                    Ok(candidate) => {
                        show_card(candidate, Kind::Update, Some(origin));
                        end(None);
                    }
                    Err(e) => end(Some(format!("{} cannot be installed: {e}", entry.name))),
                }));
            }));
        }),
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// What the page shows
// ---------------------------------------------------------------------------

/// The Plugins category's marketplaces.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiMarketplaces {
    list: Vec<UiMarketplace>,
    /// The marketplace whose plugins are shown.
    open: Option<UiMarketplaceView>,
    /// What is being fetched.
    busy: Option<String>,
    /// Why the last marketplace action failed.
    error: Option<String>,
}

/// A marketplace in the list.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiMarketplace {
    url: String,
    /// The name its index states; for the official one before its first fetch, a
    /// fixed name.
    name: String,
    /// The host of its URL.
    host: String,
    official: bool,
    /// Whether it can be opened: the official one needs a key in this build.
    available: bool,
    /// The pinned key's short fingerprint.
    fingerprint: Option<String>,
}

/// The plugins of the marketplace shown.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiMarketplaceView {
    url: String,
    name: String,
    host: String,
    official: bool,
    /// When its index expires, `YYYY-MM-DD`.
    expires: String,
    plugins: Vec<UiListedPlugin>,
}

/// A plugin a marketplace lists.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiListedPlugin {
    id: String,
    name: String,
    description: String,
    publisher: String,
    version: String,
    /// The publisher key's short fingerprint.
    fingerprint: String,
    /// The installed version, when it is installed.
    installed: Option<String>,
    /// The listed version is newer than the installed one.
    newer: bool,
}

/// The install card's source line.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiCardSource {
    official: bool,
    name: String,
    host: String,
}

impl From<&Origin> for UiCardSource {
    fn from(origin: &Origin) -> Self {
        UiCardSource {
            official: origin.official,
            name: origin.name.clone(),
            host: origin.host.clone(),
        }
    }
}

/// The official marketplace's name before its index states one.
const OFFICIAL_NAME: &str = "Official marketplace";

/// What the page shows of the marketplaces, from `p`.
pub(super) fn ui(p: &Plugins) -> UiMarketplaces {
    let market = &p.market;
    let official_key = marketplaces::official_key();
    let mut list = vec![UiMarketplace {
        url: OFFICIAL_URL.to_string(),
        name: market
            .indexes
            .get(OFFICIAL_URL)
            .map_or_else(|| OFFICIAL_NAME.to_string(), |i| i.name.clone()),
        host: index::base_host(OFFICIAL_URL).to_string(),
        official: true,
        available: official_key.is_some(),
        fingerprint: official_key.map(|k| k.fingerprint().to_string()),
    }];
    list.extend(market.list.added.iter().map(|m| UiMarketplace {
        url: m.url.clone(),
        name: m.name.clone(),
        host: index::base_host(&m.url).to_string(),
        official: false,
        available: true,
        fingerprint: Some(m.key.fingerprint().to_string()),
    }));
    let open = market.open.as_ref().and_then(|url| {
        let index = market.indexes.get(url)?;
        Some(UiMarketplaceView {
            url: url.clone(),
            name: index.name.clone(),
            host: index::base_host(url).to_string(),
            official: url == OFFICIAL_URL,
            expires: index::format_time(index.expires)[..10].to_string(),
            plugins: index
                .plugins
                .iter()
                .map(|e| {
                    let installed = p.list.get(&e.id).map(|i| i.record.version.clone());
                    let newer = installed
                        .as_deref()
                        .and_then(|v| package::version::Version::parse(v).ok())
                        .is_some_and(|v| e.version > v);
                    UiListedPlugin {
                        id: e.id.clone(),
                        name: e.name.clone(),
                        description: e.description.clone(),
                        publisher: e.publisher.clone(),
                        version: e.version.to_string(),
                        fingerprint: e.key.fingerprint().to_string(),
                        installed,
                        newer,
                    }
                })
                .collect(),
        })
    });
    UiMarketplaces {
        list,
        open,
        busy: market.busy.clone(),
        error: market.error.clone(),
    }
}
