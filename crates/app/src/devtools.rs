//! DevTools' connection to the page they inspect.
//!
//! DevTools' own frontend (`devtools://devtools/bundled/devtools_app.html`) is shown in
//! an ordinary browser view in the dock and speaks the DevTools protocol over a
//! WebSocket (its `ws=` parameter). The browser serves that WebSocket itself, for one
//! DevTools at a time, and passes the messages to the inspected page's DevTools session
//! (`send_dev_tools_message`) and back (see `Bridge` in `shell.rs`). No remote debugging
//! port is opened.
//!
//! The server listens on 127.0.0.1 only, on a random port, while its DevTools are open,
//! and accepts one connection at a time: on the path holding a random 128-bit token,
//! from the DevTools origin. The page's session is shared with the browser's own
//! requests (snapshots, freezing), so the frontend's message ids are moved into a range
//! of their own on the way in, and back on the way out.

use serde_json::Value;

/// The origin DevTools' frontend connects from.
pub const ORIGIN: &str = "devtools://devtools";

/// The frontend's message ids are moved up by this much on their way to the page, so
/// that they never meet the ids of the browser's own requests in the same session,
/// which CEF counts from 1 (`execute_dev_tools_method`).
pub const ID_OFFSET: i64 = 1 << 30;

/// The frontend's URL for a bridge listening on `port` with `token` in its path.
pub fn frontend_url(port: u16, token: &str) -> String {
    format!("{ORIGIN}/bundled/devtools_app.html?ws=127.0.0.1:{port}/{token}")
}

/// Whether a WebSocket request to the bridge may connect: to exactly `/{token}`, from
/// DevTools' origin. Another path (a query or a fragment included), another origin (a
/// web page's) or none (a program's) is refused.
pub fn request_allowed(url: &str, origin: &str, token: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("ws://"))
    else {
        return false;
    };
    let path = rest.find('/').map_or("", |at| &rest[at..]);
    !token.is_empty() && path.strip_prefix('/') == Some(token) && origin == ORIGIN
}

/// A command from the frontend, ready for the page's session.
#[derive(Debug, PartialEq)]
pub struct ToPage {
    /// The message with its id moved into the frontend's range.
    pub message: String,
    /// That id.
    pub id: i64,
    pub method: String,
}

/// Prepares a message from the frontend for the page: a JSON object with an id in
/// `0..ID_OFFSET` and a method name; anything else is refused.
pub fn to_page(data: &[u8]) -> Result<ToPage, String> {
    let mut message: Value = serde_json::from_slice(data).map_err(|e| format!("not JSON: {e}"))?;
    let id = message
        .get("id")
        .and_then(Value::as_i64)
        .filter(|id| (0..ID_OFFSET).contains(id))
        .ok_or("no id in range")?;
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .ok_or("no method")?
        .to_owned();
    let id = id + ID_OFFSET;
    message["id"] = Value::from(id);
    Ok(ToPage {
        message: message.to_string(),
        id,
        method,
    })
}

/// Where a message from the page's session goes.
#[derive(Debug, PartialEq)]
pub enum FromPage {
    /// To the frontend, as these bytes: events as they came, answers to the frontend's
    /// commands with their own ids again.
    Frontend(Vec<u8>),
    /// An answer to the browser's own request with this id; the frontend never sees it.
    Browser(i64, Value),
}

/// Sorts a message from the page's session (see `FromPage`).
pub fn from_page(data: &[u8]) -> Result<FromPage, String> {
    let mut message: Value = serde_json::from_slice(data).map_err(|e| format!("not JSON: {e}"))?;
    match message.get("id").map(Value::as_i64) {
        None => Ok(FromPage::Frontend(data.to_vec())),
        Some(Some(id)) if id >= ID_OFFSET => {
            message["id"] = Value::from(id - ID_OFFSET);
            Ok(FromPage::Frontend(message.to_string().into_bytes()))
        }
        Some(Some(id)) => Ok(FromPage::Browser(id, message)),
        Some(None) => Err("an id that is not an integer".into()),
    }
}

/// The event that makes the frontend show the element `node` (a backend node id), as
/// when the user picks it in the page.
pub fn inspect_event(node: i64) -> String {
    serde_json::json!({
        "method": "Overlay.inspectNodeRequested",
        "params": { "backendNodeId": node },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn only_the_token_path_from_the_devtools_origin_connects() {
        let url = format!("http://127.0.0.1:20001/{TOKEN}");
        assert!(request_allowed(&url, ORIGIN, TOKEN));
        assert!(request_allowed(
            &format!("ws://127.0.0.1:20001/{TOKEN}"),
            ORIGIN,
            TOKEN
        ));
        for origin in [
            "",
            "null",
            "https://example.org",
            "devtools://devtools/",
            "DEVTOOLS://DEVTOOLS",
            "devtools://devtools.example.org",
            "chrome://inspect",
        ] {
            assert!(!request_allowed(&url, origin, TOKEN), "origin {origin:?}");
        }
        for path in [
            "".to_string(),
            "/".to_string(),
            format!("/{TOKEN}/"),
            format!("/{TOKEN}?x=1"),
            format!("/{TOKEN}#x"),
            format!("//{TOKEN}"),
            format!("/{}", &TOKEN[..31]),
            format!("/{}", TOKEN.to_uppercase()),
            format!("/devtools/page/{TOKEN}"),
        ] {
            let url = format!("http://127.0.0.1:20001{path}");
            assert!(!request_allowed(&url, ORIGIN, TOKEN), "path {path:?}");
        }
        assert!(!request_allowed(&format!("file:///{TOKEN}"), ORIGIN, TOKEN));
        // An empty token never opens the bare root.
        assert!(!request_allowed("http://127.0.0.1:20001/", ORIGIN, ""));
    }

    #[test]
    fn frontend_commands_move_into_their_own_id_range() {
        let out = to_page(br#"{"id":7,"method":"DOM.enable","params":{}}"#).unwrap();
        assert_eq!(out.id, ID_OFFSET + 7);
        assert_eq!(out.method, "DOM.enable");
        let back: Value = serde_json::from_str(&out.message).unwrap();
        assert_eq!(back["id"], ID_OFFSET + 7);
        assert_eq!(back["params"], serde_json::json!({}));
        // Child sessions keep their session id.
        let out = to_page(br#"{"id":0,"method":"Runtime.enable","sessionId":"S1"}"#).unwrap();
        let back: Value = serde_json::from_str(&out.message).unwrap();
        assert_eq!(
            (back["id"].as_i64(), back["sessionId"].as_str()),
            (Some(ID_OFFSET), Some("S1"))
        );
    }

    #[test]
    fn malformed_frontend_messages_are_refused() {
        for bad in [
            &b"not json"[..],
            br#"[]"#,
            br#"{"method":"DOM.enable"}"#,
            br#"{"id":-1,"method":"DOM.enable"}"#,
            br#"{"id":1073741824,"method":"DOM.enable"}"#,
            br#"{"id":"7","method":"DOM.enable"}"#,
            br#"{"id":7.5,"method":"DOM.enable"}"#,
            br#"{"id":7}"#,
            br#"{"id":7,"method":3}"#,
        ] {
            assert!(to_page(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn page_answers_go_back_with_the_frontends_ids_and_the_browsers_stay() {
        let answer = format!(r#"{{"id":{},"result":{{}}}}"#, ID_OFFSET + 3);
        let FromPage::Frontend(out) = from_page(answer.as_bytes()).unwrap() else {
            panic!("not for the frontend");
        };
        let out: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(out["id"], 3);
        // The browser's own requests (snapshots, freezing) never reach the frontend.
        assert!(matches!(
            from_page(br#"{"id":12,"result":{"data":"png"}}"#).unwrap(),
            FromPage::Browser(12, _)
        ));
        // Events pass unchanged.
        let event = br#"{"method":"DOM.documentUpdated","params":{}}"#;
        assert_eq!(
            from_page(event).unwrap(),
            FromPage::Frontend(event.to_vec())
        );
        assert!(from_page(br#"{"id":"x"}"#).is_err());
        assert!(from_page(b"{").is_err());
    }

    #[test]
    fn the_frontend_url_points_at_the_bridge() {
        assert_eq!(
            frontend_url(20001, TOKEN),
            format!("devtools://devtools/bundled/devtools_app.html?ws=127.0.0.1:20001/{TOKEN}")
        );
        let event: Value = serde_json::from_str(&inspect_event(42)).unwrap();
        assert_eq!(event["method"], "Overlay.inspectNodeRequested");
        assert_eq!(event["params"]["backendNodeId"], 42);
    }
}
