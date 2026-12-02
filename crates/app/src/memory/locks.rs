//! Asking a page whether freezing it could stall another tab of its site.
//!
//! A frozen page keeps holding its Web Locks and its IndexedDB connections, and a tab of
//! the same origin that waits for them waits until the frozen page is woken. So a tab
//! whose origin is open in other tabs is frozen only when its page, asked just before,
//! holds no Web Lock, waits for none and has no IndexedDB database
//! (`governor::decide`). Both lists cover the page's whole storage key, so a lock held
//! by any tab of the site keeps all of them awake; that errs towards not freezing.
//!
//! The question runs in an isolated world of the page's main frame, which the page's
//! own scripts can neither see nor change, and the answer carries two counts only:
//! never lock or database names, which can describe what the user does on the site.
//! It takes three DevTools messages: `Page.getFrameTree` for the main frame's id,
//! `Page.createIsolatedWorld` (which returns the same world for the same name, so
//! asking again creates no new context) and `Runtime.evaluate` in it.
//!
//! Every DevTools answer is hostile input as far as this module is concerned: anything
//! not shaped as expected reads as "no answer", which the governor treats as busy.

use serde_json::{Value, json};

/// Name of the isolated world the question runs in.
pub const WORLD_NAME: &str = "tab-governor";

/// Counts the Web Locks the page's storage key holds or waits for, and its IndexedDB
/// databases. `navigator.locks` exists only in secure contexts; a page without it can
/// hold no lock.
const EXPRESSION: &str = "(async () => {
  const locks = navigator.locks ? await navigator.locks.query() : { held: [], pending: [] };
  const databases = await indexedDB.databases();
  return [locks.held.length + locks.pending.length, databases.length];
})()";

/// The main frame's id in a `Page.getFrameTree` result.
pub fn main_frame_id(result: &Value) -> Option<&str> {
    result["frameTree"]["frame"]["id"]
        .as_str()
        .filter(|id| !id.is_empty())
}

/// Parameters of `Page.createIsolatedWorld` for frame `frame_id`, without universal
/// access: the world gets the page's origin and nothing more.
pub fn isolated_world_params(frame_id: &str) -> String {
    json!({ "frameId": frame_id, "worldName": WORLD_NAME, "grantUniveralAccess": false })
        .to_string()
}

/// The execution context id in a `Page.createIsolatedWorld` result.
pub fn context_id(result: &Value) -> Option<i64> {
    result["executionContextId"].as_i64()
}

/// Parameters of the `Runtime.evaluate` that asks the question in context `context`.
/// `silent` keeps an exception out of the page's console.
pub fn question_params(context: i64) -> String {
    json!({
        "expression": EXPRESSION,
        "contextId": context,
        "awaitPromise": true,
        "returnByValue": true,
        "silent": true,
    })
    .to_string()
}

/// Whether the page holds no lock and no database, from a `Runtime.evaluate` result of
/// the question; `None` for an exception or any other shape.
pub fn holds_nothing(result: &Value) -> Option<bool> {
    if result.get("exceptionDetails").is_some() {
        return None;
    }
    let counts = result["result"]["value"].as_array()?;
    let [locks, databases] = counts.as_slice() else {
        return None;
    };
    Some(locks.as_u64()? == 0 && databases.as_u64()? == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(value: Value) -> Value {
        json!({ "result": { "type": "object", "value": value } })
    }

    #[test]
    fn a_page_without_locks_or_databases_holds_nothing() {
        assert_eq!(holds_nothing(&answer(json!([0, 0]))), Some(true));
    }

    #[test]
    fn a_lock_or_a_database_counts() {
        assert_eq!(holds_nothing(&answer(json!([1, 0]))), Some(false));
        assert_eq!(holds_nothing(&answer(json!([0, 3]))), Some(false));
        assert_eq!(holds_nothing(&answer(json!([2, 2]))), Some(false));
    }

    #[test]
    fn anything_else_is_no_answer() {
        let exception = json!({
            "result": { "type": "object", "value": [0, 0] },
            "exceptionDetails": { "text": "Uncaught" },
        });
        for result in [
            exception,
            answer(json!([0])),
            answer(json!([0, 0, 0])),
            answer(json!([-1, 0])),
            answer(json!([0.5, 0])),
            answer(json!(["0", 0])),
            answer(json!(null)),
            answer(json!({ "0": 0, "1": 0 })),
            json!({ "result": { "type": "undefined" } }),
            json!({}),
            json!(null),
        ] {
            assert_eq!(holds_nothing(&result), None, "{result}");
        }
    }

    #[test]
    fn main_frame_id_needs_a_nonempty_string() {
        let tree = |id: Value| json!({ "frameTree": { "frame": { "id": id }, "childFrames": [] } });
        assert_eq!(main_frame_id(&tree(json!("A1B2"))), Some("A1B2"));
        assert_eq!(main_frame_id(&tree(json!(""))), None);
        assert_eq!(main_frame_id(&tree(json!(7))), None);
        assert_eq!(main_frame_id(&json!({ "frameTree": {} })), None);
    }

    #[test]
    fn context_id_needs_an_integer() {
        assert_eq!(context_id(&json!({ "executionContextId": 12 })), Some(12));
        assert_eq!(context_id(&json!({ "executionContextId": "12" })), None);
        assert_eq!(context_id(&json!({ "executionContextId": 1.5 })), None);
        assert_eq!(context_id(&json!({})), None);
    }

    #[test]
    fn a_hostile_frame_id_stays_one_string() {
        let id = r#"x", "grantUniveralAccess": true, "y": ""#;
        let params: Value = serde_json::from_str(&isolated_world_params(id)).unwrap();
        assert_eq!(params["frameId"], id);
        assert_eq!(params["grantUniveralAccess"], false);
        assert_eq!(params["worldName"], WORLD_NAME);
    }

    #[test]
    fn the_question_runs_in_the_given_context_and_waits_for_its_promise() {
        let params: Value = serde_json::from_str(&question_params(42)).unwrap();
        assert_eq!(params["contextId"], 42);
        assert_eq!(params["awaitPromise"], true);
        assert_eq!(params["returnByValue"], true);
        assert_eq!(params["expression"], EXPRESSION);
    }
}
