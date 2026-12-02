//! The messages the benchmarks deliver, built as `ipc` values so they are real protocol
//! messages, and the host's checks of what guests send back.

use ipc::delivery::Delivery;
use ipc::request::GuestCall;
use serde_json::json;

fn delivery(value: serde_json::Value) -> Result<Vec<u8>, String> {
    let d: Delivery = serde_json::from_value(value).map_err(|e| format!("bad delivery: {e}"))?;
    serde_json::to_vec(&d).map_err(|e| e.to_string())
}

/// A `data` delivery of about 2 KiB: a status source's answer with 32 services.
pub fn data() -> Result<Vec<u8>, String> {
    let regions = ["eu-west-1", "us-east-2", "ap-south-1", "sa-east-1"];
    let items: Vec<_> = (0..32u32)
        .map(|i| {
            json!({"id": i, "name": format!("Service {i:02}"), "region": regions[i as usize % 4],
                   "ms": 40 + (i * 37) % 700, "up": 99.0 + f64::from(i % 10) / 10.0, "ok": i % 11 != 5})
        })
        .collect();
    delivery(json!({"d": "data", "source": "status", "status": 200, "body": {"items": items}}))
}

/// A click on row `row`'s button.
pub fn click(row: u32) -> Result<Vec<u8>, String> {
    delivery(
        json!({"d": "component_action", "widget": "status", "key": format!("sel-{row}"),
                    "value": "press", "gesture": "gesture_TOKEN-0123456789"}),
    )
}

/// An `events` batch of the protocol's sample events (one of every kind).
pub fn events(batch: u64) -> Result<Vec<u8>, String> {
    let events = ipc::events::samples::sample_events();
    let value = json!({"d": "events", "batch": batch, "events": events});
    delivery(value)
}

/// A `reply` to the agent's `net_fetch` and the model's answer as the attachment.
pub fn agent_reply(call: u32) -> Result<(Vec<u8>, Vec<u8>), String> {
    let msg = delivery(json!({"d": "reply", "call": call,
        "result": {"ok": {"res": "net_response", "status": 200, "headers": []}}}))?;
    let content = "I will open the cart and compare the totals. ".repeat(40);
    let body = json!({"message": {"role": "assistant", "content": content,
        "tool_calls": [{"name": "click", "arguments": {"ref": "e42"}}]}});
    Ok((msg, serde_json::to_vec(&body).map_err(|e| e.to_string())?))
}

/// What the host does with a guest message before forwarding it: decode the
/// `GuestCall` with the `ipc` decoder and validate it; for a widget tree, also what the
/// browser does next (parse into the component model and validate it).
pub fn check(json: &[u8]) -> Result<(), String> {
    let call: GuestCall =
        serde_json::from_slice(json).map_err(|e| format!("guest call does not decode: {e}"))?;
    call.request
        .validate()
        .map_err(|e| format!("guest call refused: {e:?}"))?;
    if let ipc::request::PluginRequest::WidgetRender { tree, .. } = &call.request {
        let value = serde_json::to_value(tree).map_err(|e| e.to_string())?;
        let node: plugins::components::Node =
            serde_json::from_value(value).map_err(|e| format!("tree does not decode: {e}"))?;
        plugins::components::validate(&node).map_err(|e| format!("tree refused: {e}"))?;
    }
    Ok(())
}

/// Number of nodes in a widget tree (for the record).
pub fn tree_nodes(json: &[u8]) -> usize {
    fn count(v: &serde_json::Value) -> usize {
        let own = usize::from(v.get("kind").is_some());
        let kids: usize = ["children", "items"]
            .iter()
            .filter_map(|k| v.get(*k).and_then(|c| c.as_array()))
            .flat_map(|a| a.iter())
            .map(count)
            .sum();
        own + kids
    }
    serde_json::from_slice::<serde_json::Value>(json)
        .ok()
        .and_then(|v| v.pointer("/request/tree").map(count))
        .unwrap_or(0)
}
