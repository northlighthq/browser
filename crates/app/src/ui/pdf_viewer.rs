//! Chromium's PDF viewer as the browser finds it: the built-in extension's page, shown in
//! a frame of its own inside the tab whose document is a PDF (an out-of-process frame,
//! a DevTools target of type `iframe`). The browser reaches that frame through the
//! tab's DevTools session to give it the theme's appearance (`shell::pdf_viewer`,
//! ADR 0042); this module holds the parts that are pure: which URL is the viewer and
//! which target is a tab's viewer.

use serde_json::Value;

/// The origin of Chromium's PDF viewer extension (`extensions/common/constants.h`,
/// `extension_misc::kPdfExtensionId`), with the slash that ends it, so that a longer
/// host that merely starts with the same letters is not taken for it.
pub const VIEWER_ORIGIN: &str = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/";

/// Whether `url` is a page of the PDF viewer.
pub fn is_viewer(url: &str) -> bool {
    url.starts_with(VIEWER_ORIGIN)
}

/// The target id of the PDF viewer that shows the document of the page target `page`,
/// from the answer to `Target.getTargets`: a target of type `iframe` whose parent frame
/// is the page's main frame (a page target's id is its main frame's) and whose URL is
/// the viewer's. A viewer embedded deeper in the page, or another tab's, is not it.
pub fn viewer_target<'a>(targets: &'a Value, page: &str) -> Option<&'a str> {
    targets["targetInfos"].as_array()?.iter().find(|t| {
        t["type"] == "iframe"
            && t["parentFrameId"].as_str() == Some(page)
            && t["url"].as_str().is_some_and(is_viewer)
    })?["targetId"]
        .as_str()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PAGE: &str = "6212B946D45CE52F1A00CD246CB6A452";

    fn target(kind: &str, id: &str, parent: Option<&str>, url: &str) -> Value {
        let mut t = json!({ "targetId": id, "type": kind, "url": url });
        if let Some(parent) = parent {
            t["parentFrameId"] = json!(parent);
        }
        t
    }

    #[test]
    fn the_viewer_is_the_extension_origin_and_nothing_that_starts_like_it() {
        assert!(is_viewer(
            "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html"
        ));
        for other in [
            "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjaiX/index.html",
            "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai",
            "CHROME-EXTENSION://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html",
            "https://mhjfbmdgcfjbbpaeojofohoefgiehjai/",
            "http://127.0.0.1:8765/doc.pdf",
            "",
        ] {
            assert!(!is_viewer(other), "{other}");
        }
    }

    #[test]
    fn finds_the_viewer_of_this_tab_only() {
        let viewer = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html";
        let targets = json!({ "targetInfos": [
            target("page", PAGE, None, "http://127.0.0.1:8765/doc.pdf"),
            // Another tab's viewer comes first.
            target("iframe", "OTHER", Some("ANOTHER-PAGE"), viewer),
            // The plugin's frame inside the viewer has the PDF's address.
            target("iframe", "PLUGIN", Some("VIEWER"), "http://127.0.0.1:8765/doc.pdf"),
            // A frame of the page from elsewhere is not the viewer.
            target("iframe", "AD", Some(PAGE), "https://ads.example/"),
            target("iframe", "VIEWER", Some(PAGE), viewer),
        ]});
        assert_eq!(viewer_target(&targets, PAGE), Some("VIEWER"));
        assert_eq!(viewer_target(&targets, "NO-SUCH-PAGE"), None);
    }

    #[test]
    fn a_page_or_worker_with_the_viewers_address_is_not_the_frame() {
        let viewer = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html";
        for kind in ["page", "service_worker", "worker", "other"] {
            let targets = json!({ "targetInfos": [target(kind, "X", Some(PAGE), viewer)] });
            assert_eq!(viewer_target(&targets, PAGE), None, "{kind}");
        }
    }

    #[test]
    fn answers_that_are_not_target_lists_find_nothing() {
        for answer in [
            json!({}),
            json!({ "targetInfos": {} }),
            json!({ "targetInfos": [1, "x", null] }),
            json!({ "targetInfos": [{ "type": "iframe", "parentFrameId": PAGE,
                "url": "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/", "targetId": 7 }] }),
        ] {
            assert_eq!(viewer_target(&answer, PAGE), None, "{answer}");
        }
    }
}
