//! Stand-in for the "agent" template: an agent loop over a model server. Each `reply`
//! to its `net_fetch` carries the model's JSON answer as the attachment; the plugin
//! parses it, appends it to its conversation (kept to the last 40 turns) and sends the
//! next `net_fetch` with the conversation as the request body. The automation requests
//! themselves are not defined in `ipc` yet, so they are not part of this stand-in.

use serde::{Deserialize, Serialize};
use std::cell::RefCell;

nl::exports!(start, handle);

#[derive(Deserialize)]
#[serde(tag = "d", rename_all = "snake_case")]
enum Delivery {
    Reply {
        call: u32,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Serialize, Clone)]
struct Turn {
    role: String,
    content: String,
    #[serde(default)]
    tool_calls: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Answer {
    message: Turn,
}

#[derive(Default)]
struct State {
    turns: Vec<Turn>,
    next_call: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn start(_start: &[u8]) -> i32 {
    0
}

fn handle(msg: &[u8], data: &[u8]) -> i32 {
    let Ok(Delivery::Reply { call: _ }) = serde_json::from_slice::<Delivery>(msg) else {
        return 0;
    };
    let Ok(answer) = serde_json::from_slice::<Answer>(data) else {
        return 1;
    };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.turns.push(answer.message);
        s.turns.push(Turn {
            role: "tool".into(),
            content: "page snapshot: 12 links, 3 buttons, 1 form".into(),
            tool_calls: vec![],
        });
        if s.turns.len() > 40 {
            let cut = s.turns.len() - 40;
            s.turns.drain(..cut);
        }
        let body = serde_json::json!({"model": "fixture", "messages": s.turns}).to_string();
        s.next_call += 1;
        let req = serde_json::json!({"call": s.next_call, "request": {"req": "net_fetch",
            "url": "https://model.example/v1/chat", "method": "POST",
            "headers": [["content-type", "application/json"]]}});
        nl::send_with(req.to_string().as_bytes(), body.as_bytes())
    })
}
