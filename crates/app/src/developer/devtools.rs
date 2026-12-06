//! DevTools' connection to the page they inspect.
//!
//! DevTools' own frontend (`devtools://devtools/bundled/devtools_app.html`) is shown in
//! an ordinary browser view in the dock and speaks the DevTools protocol over a
//! WebSocket (its `ws=` parameter). The browser serves that WebSocket itself, for one
//! DevTools at a time, and passes the messages to the inspected page (see `Bridge` in
//! `shell/inspector/bridge.rs`). No remote debugging port is opened.
//!
//! The server listens on 127.0.0.1 only, on a random port, while its DevTools are open,
//! and accepts one connection at a time: on the path holding a random 128-bit token,
//! from the DevTools origin.
//!
//! The browser reaches a page through one DevTools session per page
//! (`send_dev_tools_message`), which it also uses for its own requests (snapshots,
//! freezing) and which lives as long as the page. DevTools get a session of their own
//! inside it (`Target.attachToTarget` with `flatten`), which the browser detaches when
//! they close, so that Chromium ends everything they turned on (breakpoints, the
//! element picker, enabled domains) and the next DevTools start afresh. The frontend
//! does not know: its messages get that session's id on the way in and lose it on the
//! way out.

use serde_json::Value;

/// The origin DevTools' frontend connects from.
pub const ORIGIN: &str = "devtools://devtools";

/// Ids of the browser's own requests in DevTools' session start here, above any id the
/// frontend uses, so that their answers are told apart.
pub const ID_OFFSET: i64 = 1 << 30;

/// The ids the frontend may use. Its messages go to the inspected page's browser, whose
/// observers also see the answers to the browser's own features' messages, which use
/// ids from the end of this range up (`shell::devtools_ids`); the frontend counts up
/// from 1, far below it.
pub const FRONTEND_IDS: std::ops::Range<i64> = 0..1 << 22;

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

/// Commands the frontend may not send: they reach beyond the inspected page (other
/// tabs, the browser's own interface page, which drives the browser, new targets or
/// browser contexts). DevTools for one page need none of them; frames and workers of
/// the page come through `Target.setAutoAttach`, which stays allowed.
pub const REFUSED_METHODS: &[&str] = &[
    "Target.attachToTarget",
    "Target.attachToBrowserTarget",
    "Target.activateTarget",
    "Target.closeTarget",
    "Target.createTarget",
    "Target.createBrowserContext",
    "Target.disposeBrowserContext",
    "Target.exposeDevToolsProtocol",
    "Target.sendMessageToTarget",
    "Target.setRemoteLocations",
    "Target.openDevTools",
];

/// Whether the frontend may send `method` (see `REFUSED_METHODS`; the `Browser`
/// domain acts on the whole browser).
pub fn method_allowed(method: &str) -> bool {
    !REFUSED_METHODS.contains(&method) && !method.starts_with("Browser.")
}

/// Why a message from the frontend was not sent, and the id to answer with an error,
/// if it had one.
#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub id: Option<i64>,
    pub reason: String,
}

impl Refusal {
    /// The error answer for the frontend, so that it does not wait for one.
    pub fn answer(&self) -> Option<String> {
        let id = self.id?;
        Some(
            serde_json::json!({ "id": id, "error": { "code": -32000, "message": self.reason } })
                .to_string(),
        )
    }
}

/// A command from the frontend, ready for the page.
#[derive(Debug, PartialEq)]
pub struct ToPage {
    /// The message, in DevTools' session unless it names one of its own.
    pub message: String,
    pub id: i64,
    pub method: String,
}

/// Prepares a message from the frontend for the page: a JSON object with an id in
/// [`FRONTEND_IDS`] and an allowed method name (`method_allowed`); anything else is
/// refused. A message without a session goes to DevTools' session `session`; one naming
/// a session (a frame or a worker DevTools attached to themselves) keeps it.
pub fn to_page(data: &[u8], session: &str) -> Result<ToPage, Refusal> {
    let refuse = |id, reason: &str| Refusal {
        id,
        reason: reason.to_string(),
    };
    let mut message: Value =
        serde_json::from_slice(data).map_err(|e| refuse(None, &format!("not JSON: {e}")))?;
    let id = message
        .get("id")
        .and_then(Value::as_i64)
        .filter(|id| FRONTEND_IDS.contains(id))
        .ok_or_else(|| refuse(None, "no id in range"))?;
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .ok_or_else(|| refuse(Some(id), "no method"))?
        .to_owned();
    if !method_allowed(&method) {
        return Err(refuse(
            Some(id),
            &format!("{method} is not allowed in the dock"),
        ));
    }
    match message.get("sessionId") {
        None => message["sessionId"] = Value::from(session),
        Some(Value::String(s)) if !s.is_empty() => {}
        Some(_) => return Err(refuse(Some(id), "a session id that is not a string")),
    }
    Ok(ToPage {
        message: message.to_string(),
        id,
        method,
    })
}

/// Where a message from the page goes.
#[derive(Debug, PartialEq)]
pub enum FromPage {
    /// To the frontend, as these bytes: DevTools' session's messages without its id,
    /// those of the sessions DevTools attached themselves as they came.
    Frontend(Vec<u8>),
    /// To the browser: messages of the browser's own session, and answers to its own
    /// requests in DevTools' session; `id` is the answer's, if it is one.
    Browser(Option<i64>, Value),
}

/// Sorts a message from the page (see `FromPage`); `session` is DevTools' session.
pub fn from_page(data: &[u8], session: &str) -> Result<FromPage, String> {
    let mut message: Value = serde_json::from_slice(data).map_err(|e| format!("not JSON: {e}"))?;
    let id = match message.get("id") {
        None => None,
        Some(id) => Some(id.as_i64().ok_or("an id that is not an integer")?),
    };
    let from = match message.get("sessionId") {
        None => return Ok(FromPage::Browser(id, message)),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err("a session id that is not a string".into()),
    };
    if from != session {
        return Ok(FromPage::Frontend(data.to_vec()));
    }
    if id.is_some_and(|id| id >= ID_OFFSET) {
        return Ok(FromPage::Browser(id, message));
    }
    if let Some(fields) = message.as_object_mut() {
        fields.remove("sessionId");
    }
    Ok(FromPage::Frontend(message.to_string().into_bytes()))
}

/// The browser's own request `method` with `params` in DevTools' session, id `id`.
pub fn in_session(session: &str, id: i64, method: &str, params: Value) -> String {
    serde_json::json!({ "id": id, "sessionId": session, "method": method, "params": params })
        .to_string()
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
    const SESSION: &str = "D1A2";

    fn json(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).unwrap()
    }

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
    fn frontend_commands_go_to_devtools_own_session() {
        let out = to_page(br#"{"id":7,"method":"DOM.enable","params":{}}"#, SESSION).unwrap();
        assert_eq!((out.id, out.method.as_str()), (7, "DOM.enable"));
        let sent = json(out.message.as_bytes());
        assert_eq!(sent["sessionId"], SESSION);
        assert_eq!(sent["id"], 7);
        assert_eq!(sent["params"], serde_json::json!({}));
        // A session DevTools attached themselves (a frame, a worker) is kept.
        let out = to_page(
            br#"{"id":8,"method":"Runtime.enable","sessionId":"W9"}"#,
            SESSION,
        )
        .unwrap();
        assert_eq!(json(out.message.as_bytes())["sessionId"], "W9");
        // The frontend's last id is below the browser's own features' first.
        let out = to_page(br#"{"id":4194303,"method":"DOM.enable"}"#, SESSION).unwrap();
        assert_eq!(out.id, 4_194_303);
    }

    #[test]
    fn malformed_frontend_messages_are_refused() {
        for bad in [
            &b"not json"[..],
            br#"[]"#,
            br#"{"method":"DOM.enable"}"#,
            br#"{"id":-1,"method":"DOM.enable"}"#,
            br#"{"id":1073741824,"method":"DOM.enable"}"#,
            // The first id of the browser's own features' messages (`devtools_ids`).
            br#"{"id":4194304,"method":"DOM.enable"}"#,
            br#"{"id":"7","method":"DOM.enable"}"#,
            br#"{"id":7.5,"method":"DOM.enable"}"#,
            br#"{"id":7}"#,
            br#"{"id":7,"method":3}"#,
            br#"{"id":7,"method":"DOM.enable","sessionId":3}"#,
            br#"{"id":7,"method":"DOM.enable","sessionId":""}"#,
            br#"{"id":7,"method":"DOM.enable","sessionId":null}"#,
        ] {
            assert!(
                to_page(bad, SESSION).is_err(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn commands_beyond_the_inspected_page_are_refused_with_an_answer() {
        for method in REFUSED_METHODS
            .iter()
            .copied()
            .chain(["Browser.close", "Browser.getVersion"])
        {
            let message = format!(r#"{{"id":5,"method":"{method}","params":{{}}}}"#);
            let refusal = to_page(message.as_bytes(), SESSION).unwrap_err();
            assert_eq!(refusal.id, Some(5), "{method}");
            let answer = json(refusal.answer().unwrap().as_bytes());
            assert_eq!(answer["id"], 5);
            assert!(
                answer["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains(method)
            );
        }
        // What DevTools for one page use stays allowed.
        for method in [
            "Target.setAutoAttach",
            "Target.setDiscoverTargets",
            "Runtime.evaluate",
            "Page.reload",
        ] {
            assert!(method_allowed(method), "{method}");
        }
        // A message without a usable id gets no answer.
        assert_eq!(to_page(b"{", SESSION).unwrap_err().answer(), None);
    }

    #[test]
    fn devtools_session_reaches_the_frontend_without_its_id() {
        let answer = format!(r#"{{"id":3,"sessionId":"{SESSION}","result":{{}}}}"#);
        let FromPage::Frontend(out) = from_page(answer.as_bytes(), SESSION).unwrap() else {
            panic!("not for the frontend");
        };
        let out = json(&out);
        assert_eq!(out["id"], 3);
        assert!(out.get("sessionId").is_none(), "{out}");
        let event =
            format!(r#"{{"method":"DOM.documentUpdated","params":{{}},"sessionId":"{SESSION}"}}"#);
        let FromPage::Frontend(out) = from_page(event.as_bytes(), SESSION).unwrap() else {
            panic!("not for the frontend");
        };
        assert_eq!(
            json(&out),
            serde_json::json!({"method":"DOM.documentUpdated","params":{}})
        );
        // Sessions DevTools attached themselves pass unchanged.
        let worker = br#"{"method":"Runtime.consoleAPICalled","sessionId":"W9"}"#;
        assert_eq!(
            from_page(worker, SESSION).unwrap(),
            FromPage::Frontend(worker.to_vec())
        );
    }

    #[test]
    fn the_browsers_own_messages_never_reach_the_frontend() {
        // Its own session: answers (snapshots, freezing) and events.
        assert!(matches!(
            from_page(br#"{"id":12,"result":{"data":"png"}}"#, SESSION).unwrap(),
            FromPage::Browser(Some(12), _)
        ));
        assert!(matches!(
            from_page(
                br#"{"method":"Target.attachedToTarget","params":{}}"#,
                SESSION
            )
            .unwrap(),
            FromPage::Browser(None, _)
        ));
        // Its requests in DevTools' session.
        let own = format!(
            r#"{{"id":{},"sessionId":"{SESSION}","result":{{}}}}"#,
            ID_OFFSET + 1
        );
        assert!(matches!(
            from_page(own.as_bytes(), SESSION).unwrap(),
            FromPage::Browser(Some(id), _) if id == ID_OFFSET + 1
        ));
        assert!(from_page(br#"{"id":"x"}"#, SESSION).is_err());
        assert!(from_page(br#"{"id":1,"sessionId":7}"#, SESSION).is_err());
        assert!(from_page(b"{", SESSION).is_err());
    }

    #[test]
    fn the_browsers_requests_and_events_are_well_formed() {
        assert_eq!(
            frontend_url(20001, TOKEN),
            format!("devtools://devtools/bundled/devtools_app.html?ws=127.0.0.1:20001/{TOKEN}")
        );
        let request = json(
            in_session(
                SESSION,
                ID_OFFSET,
                "DOM.getNodeForLocation",
                serde_json::json!({"x": 1, "y": 2}),
            )
            .as_bytes(),
        );
        assert_eq!(request["sessionId"], SESSION);
        assert_eq!(request["id"], ID_OFFSET);
        assert_eq!(request["params"]["y"], 2);
        let event = json(inspect_event(42).as_bytes());
        assert_eq!(event["method"], "Overlay.inspectNodeRequested");
        assert_eq!(event["params"]["backendNodeId"], 42);
    }
}
