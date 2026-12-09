//! Firefox's last session: `sessionstore.jsonlz4` (written when Firefox closes) or
//! `sessionstore-backups/recovery.jsonlz4` (written while it runs), whichever is newer;
//! JSON in the `mozlz4` format. Each window lists its tabs, each tab its history
//! (`entries`) and which entry is shown (`index`, counted from 1).
//!
//! When Firefox starts without restoring the previous session, it keeps that session
//! in `lastSessionState` (offered by "Restore previous session") and the open windows
//! hold only what was opened since, often a single new tab: the previous session's
//! windows are read too, before the open ones.

use super::mozlz4;
use crate::{Error, Read, Tab, Window, db, web_url};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Most tabs read from one session.
pub const MAX_TABS: usize = 5_000;

/// The newer of the profile's session files.
pub fn latest_file(profile: &Path) -> Option<PathBuf> {
    [
        profile.join("sessionstore.jsonlz4"),
        profile
            .join("sessionstore-backups")
            .join("recovery.jsonlz4"),
    ]
    .into_iter()
    .filter_map(|p| {
        let modified = std::fs::metadata(&p).ok()?.modified().ok()?;
        Some((modified, p))
    })
    .max_by_key(|(modified, _)| *modified)
    .map(|(_, p)| p)
}

/// Reads the session file at `path`.
pub fn read_file(path: &Path) -> Result<Read<Window>, Error> {
    let bytes = db::read_file(path, "the session file")?;
    parse(&mozlz4::decompress(&bytes)?)
}

/// The windows and tabs of a decompressed session.
pub fn parse(json: &[u8]) -> Result<Read<Window>, Error> {
    let session: Value = serde_json::from_slice(json)
        .map_err(|e| Error(format!("the session file is not valid JSON: {e}")))?;
    let windows = session
        .get("windows")
        .and_then(Value::as_array)
        .ok_or_else(|| Error("the session file lists no windows".into()))?;
    let previous = session
        .get("lastSessionState")
        .and_then(|last| last.get("windows"))
        .and_then(Value::as_array);
    let mut read = Read::default();
    let mut count = 0;
    for window in previous.into_iter().flatten().chain(windows) {
        let mut out = Window::default();
        for tab in window
            .get("tabs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            count += 1;
            if count > MAX_TABS {
                return Err(Error(format!("the session has more than {MAX_TABS} tabs")));
            }
            let entries = tab.get("entries").and_then(Value::as_array);
            let Some(entries) = entries.filter(|e| !e.is_empty()) else {
                read.skip("tabs without a page");
                continue;
            };
            let index = tab
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|i| usize::try_from(i).ok())
                .unwrap_or(entries.len())
                .clamp(1, entries.len());
            let Some(entry) = entries.get(index - 1) else {
                read.skip("tabs without a page");
                continue;
            };
            let url = entry.get("url").and_then(Value::as_str).unwrap_or_default();
            if !web_url(url) {
                read.skip("tabs that did not show a web page");
                continue;
            }
            let title = entry
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default();
            out.tabs.push(Tab {
                url: url.to_string(),
                title: title.to_string(),
            });
        }
        if !out.tabs.is_empty() {
            read.items.push(out);
        }
    }
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firefox::mozlz4::tests::literal;

    pub(crate) const SAMPLE: &str = r#"{"version":["sessionrestore",1],
        "windows":[
          {"tabs":[
            {"entries":[{"url":"https://a.test/","title":"A"},{"url":"https://a2.test/","title":"A2"}],"index":1},
            {"entries":[{"url":"about:newtab","title":"New Tab"}],"index":1},
            {"entries":[{"url":"https://b.test/?q=1","title":"B"}],"index":7,"pinned":true},
            {"entries":[],"index":1}
          ],"selected":1},
          {"tabs":[{"entries":[{"url":"https://c.test/"}]}]}],
        "_closedWindows":[{"tabs":[{"entries":[{"url":"https://closed.test/"}],"index":1}]}]}"#;

    #[test]
    fn windows_and_their_shown_pages_are_read() {
        let read = parse(SAMPLE.as_bytes()).unwrap();
        let got: Vec<Vec<(&str, &str)>> = read
            .items
            .iter()
            .map(|w| {
                w.tabs
                    .iter()
                    .map(|t| (t.url.as_str(), t.title.as_str()))
                    .collect()
            })
            .collect();
        assert_eq!(
            got,
            [
                vec![("https://a.test/", "A"), ("https://b.test/?q=1", "B")],
                vec![("https://c.test/", "")],
            ]
        );
        assert_eq!(
            read.skipped.get("tabs that did not show a web page"),
            Some(&1)
        );
        assert_eq!(read.skipped.get("tabs without a page"), Some(&1));
    }

    #[test]
    fn a_previous_session_firefox_did_not_restore_is_read_before_the_open_windows() {
        let json = r#"{"windows":[{"tabs":[{"entries":[{"url":"https://new.test/"}],"index":1}]}],
            "lastSessionState":{"windows":[
              {"tabs":[{"entries":[{"url":"https://old1.test/"}],"index":1},
                       {"entries":[{"url":"https://old2.test/"}],"index":1}]},
              {"tabs":[{"entries":[{"url":"https://old3.test/"}],"index":1}]}]}}"#;
        let read = parse(json.as_bytes()).unwrap();
        let got: Vec<Vec<&str>> = read
            .items
            .iter()
            .map(|w| w.tabs.iter().map(|t| t.url.as_str()).collect())
            .collect();
        assert_eq!(
            got,
            [
                vec!["https://old1.test/", "https://old2.test/"],
                vec!["https://old3.test/"],
                vec!["https://new.test/"],
            ]
        );
    }

    #[test]
    fn tabs_of_the_previous_session_count_towards_the_limit() {
        let tab = r#"{"entries":[{"url":"https://a.test/"}],"index":1}"#;
        let half = vec![tab; MAX_TABS / 2 + 1].join(",");
        let json = format!(
            r#"{{"windows":[{{"tabs":[{half}]}}],"lastSessionState":{{"windows":[{{"tabs":[{half}]}}]}}}}"#
        );
        assert!(parse(json.as_bytes()).is_err());
    }

    #[test]
    fn a_compressed_file_is_read_and_bad_ones_fail() {
        let dir = crate::db::tests::temp_dir("ffsession");
        std::fs::write(dir.join("sessionstore.jsonlz4"), literal(SAMPLE.as_bytes())).unwrap();
        let path = latest_file(&dir).unwrap();
        assert_eq!(read_file(&path).unwrap().items.len(), 2);
        std::fs::write(&path, literal(b"{\"windows\": 3}")).unwrap();
        assert!(read_file(&path).is_err());
        std::fs::write(&path, b"plain json is not accepted").unwrap();
        assert!(read_file(&path).is_err());
        assert!(parse(b"[]").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
