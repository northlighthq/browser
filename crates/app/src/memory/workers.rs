//! Service workers of discarded tabs.
//!
//! Chromium stops an idle service worker 30 s after its last event and restarts it on
//! demand (the next fetch, navigation or background sync event), so idle workers cost
//! nothing in steady state. A worker usually runs in the renderer of its page, though,
//! and a running worker keeps that renderer alive: when the governor discards a tab
//! whose worker is still running (a tab left less than 30 s ago, or a page that kept
//! fetching), the renderer and the discarded page's memory stay until the worker times
//! out. The governor then sees no memory freed and discards further tabs.
//!
//! The browser therefore follows worker versions through the DevTools `ServiceWorker`
//! domain and, when it discards a tab, stops the running workers of the tab's origin
//! unless another live tab shows that origin. Workers of the tabs in use are never
//! touched, so fetch interception there stays warm. The workers are stopped only once
//! the tab has closed: a closing page can send one more request (a `keepalive` fetch
//! in `pagehide`, for example), which restarts a worker stopped earlier.
//!
//! Workers are matched by origin only. Workers of the discarded tab's cross-origin
//! iframes are left to the idle timeout, and a worker of the same origin serving an
//! iframe in another tab is stopped too; it restarts on that iframe's next request.

use crate::memory::governor;
use serde::Deserialize;
use std::collections::HashMap;

/// Worker versions known to the browser, by DevTools version id.
#[derive(Debug, Default)]
pub struct Workers {
    versions: HashMap<String, Version>,
}

#[derive(Debug, PartialEq, Eq)]
struct Version {
    /// Origin of the worker script, which is also the origin of its scope.
    origin: String,
    running: bool,
}

/// Parameters of `ServiceWorker.workerVersionUpdated`, fields we use only.
#[derive(Deserialize)]
struct VersionsUpdated {
    versions: Vec<VersionUpdate>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionUpdate {
    version_id: String,
    #[serde(rename = "scriptURL")]
    script_url: String,
    /// `stopped`, `starting`, `running` or `stopping`.
    running_status: String,
    /// `new`, `installing`, `installed`, `activating`, `activated` or `redundant`.
    status: String,
}

impl Workers {
    /// Applies the parameters of a `ServiceWorker.workerVersionUpdated` event. Returns
    /// an error naming the problem if they cannot be parsed.
    pub fn update(&mut self, params: &[u8]) -> Result<(), String> {
        let event: VersionsUpdated = serde_json::from_slice(params)
            .map_err(|e| format!("cannot parse a service worker update: {e}"))?;
        for v in event.versions {
            let running = matches!(v.running_status.as_str(), "starting" | "running");
            // A replaced version that has stopped never runs again.
            if v.status == "redundant" && !running {
                self.versions.remove(&v.version_id);
                continue;
            }
            // Workers of non-http(s) scripts (extensions) are not tied to tabs.
            let Some(origin) = governor::origin(&v.script_url) else {
                continue;
            };
            self.versions.insert(
                v.version_id,
                Version {
                    origin: origin.to_ascii_lowercase(),
                    running,
                },
            );
        }
        Ok(())
    }

    /// Version ids of the workers to stop when a tab showing `url` is discarded, given
    /// the URLs of the other live tabs: the running workers of its origin, or none if a
    /// live tab shows that origin (the worker serves that tab) or the URL has no
    /// http(s) origin.
    pub fn to_stop_on_discard(&self, url: &str, live_urls: &[&str]) -> Vec<String> {
        let Some(origin) = governor::origin(url).map(str::to_ascii_lowercase) else {
            return Vec::new();
        };
        let still_open = live_urls
            .iter()
            .any(|u| governor::origin(u).is_some_and(|o| o.eq_ignore_ascii_case(&origin)));
        if still_open {
            return Vec::new();
        }
        let mut ids: Vec<String> = self
            .versions
            .iter()
            .filter(|(_, v)| v.running && v.origin == origin)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(versions: &[(&str, &str, &str, &str)]) -> Vec<u8> {
        let versions: Vec<serde_json::Value> = versions
            .iter()
            .map(|(id, script, running, status)| {
                serde_json::json!({
                    "versionId": id,
                    "registrationId": "0",
                    "scriptURL": script,
                    "runningStatus": running,
                    "status": status,
                    "controlledClients": [],
                })
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({ "versions": versions })).unwrap()
    }

    fn apply(w: &mut Workers, versions: &[(&str, &str, &str, &str)]) {
        w.update(&event(versions)).unwrap();
    }

    #[test]
    fn stops_running_workers_of_a_discarded_origin() {
        let mut w = Workers::default();
        apply(
            &mut w,
            &[
                ("1", "https://a.test/sw.js", "running", "activated"),
                ("2", "https://a.test/other/sw.js", "starting", "activated"),
                ("3", "https://a.test/old.js", "stopped", "activated"),
                ("4", "https://b.test/sw.js", "running", "activated"),
            ],
        );
        assert_eq!(
            w.to_stop_on_discard("https://a.test/page?q=1", &["https://b.test/x"]),
            vec!["1", "2"]
        );
        assert_eq!(w.to_stop_on_discard("https://b.test/", &[]), vec!["4"]);
    }

    #[test]
    fn keeps_workers_of_an_origin_still_open_in_another_tab() {
        let mut w = Workers::default();
        apply(
            &mut w,
            &[("1", "https://a.test/sw.js", "running", "activated")],
        );
        assert!(
            w.to_stop_on_discard("https://a.test/", &["about:blank", "https://A.test/other"])
                .is_empty()
        );
    }

    #[test]
    fn origins_must_match_exactly() {
        let mut w = Workers::default();
        apply(
            &mut w,
            &[
                ("1", "https://sub.a.test/sw.js", "running", "activated"),
                ("2", "http://a.test/sw.js", "running", "activated"),
                ("3", "https://a.test:8443/sw.js", "running", "activated"),
                ("4", "HTTPS://A.TEST/sw.js", "running", "activated"),
            ],
        );
        assert_eq!(w.to_stop_on_discard("https://a.test/", &[]), vec!["4"]);
    }

    #[test]
    fn later_updates_replace_earlier_ones() {
        let mut w = Workers::default();
        apply(
            &mut w,
            &[("1", "https://a.test/sw.js", "running", "activated")],
        );
        apply(
            &mut w,
            &[("1", "https://a.test/sw.js", "stopping", "activated")],
        );
        assert!(w.to_stop_on_discard("https://a.test/", &[]).is_empty());
        apply(
            &mut w,
            &[("1", "https://a.test/sw.js", "starting", "activated")],
        );
        assert_eq!(w.to_stop_on_discard("https://a.test/", &[]), vec!["1"]);
    }

    #[test]
    fn stopped_redundant_versions_are_forgotten() {
        let mut w = Workers::default();
        apply(
            &mut w,
            &[("1", "https://a.test/sw.js", "running", "activated")],
        );
        apply(
            &mut w,
            &[("1", "https://a.test/sw.js", "stopped", "redundant")],
        );
        assert!(w.versions.is_empty());
        // Still running while redundant: it can be stopped.
        apply(
            &mut w,
            &[("2", "https://a.test/sw.js", "running", "redundant")],
        );
        assert_eq!(w.to_stop_on_discard("https://a.test/", &[]), vec!["2"]);
    }

    #[test]
    fn non_web_workers_and_pages_are_ignored() {
        let mut w = Workers::default();
        apply(
            &mut w,
            &[(
                "1",
                "chrome-extension://abc/background.js",
                "running",
                "activated",
            )],
        );
        assert!(w.versions.is_empty());
        assert!(w.to_stop_on_discard("about:blank", &[]).is_empty());
        assert!(w.to_stop_on_discard("data:text/html,x", &[]).is_empty());
    }

    #[test]
    fn rejects_malformed_updates() {
        let mut w = Workers::default();
        assert!(w.update(b"not json").is_err());
        assert!(w.update(br#"{"versions":[{"versionId":"1"}]}"#).is_err());
        assert!(w.update(br#"{}"#).is_err());
        assert!(w.versions.is_empty());
    }
}
