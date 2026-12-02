//! Stand-in for the "logic" template: a plugin without widgets that follows tab events
//! (`events` deliveries), keeps counts per event kind, acknowledges every batch and
//! sends a notice every 50 events.

use serde::Deserialize;
use std::cell::RefCell;
use std::collections::BTreeMap;

nl::exports!(start, handle);

#[derive(Deserialize)]
struct Event {
    kind: String,
}

#[derive(Deserialize)]
#[serde(tag = "d", rename_all = "snake_case")]
enum Delivery {
    Events {
        batch: u64,
        events: Vec<Event>,
    },
    #[serde(other)]
    Other,
}

#[derive(Default)]
struct State {
    counts: BTreeMap<String, u64>,
    total: u64,
    next_call: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn start(_start: &[u8]) -> i32 {
    0
}

fn handle(msg: &[u8], _data: &[u8]) -> i32 {
    let Ok(Delivery::Events { batch, events }) = serde_json::from_slice::<Delivery>(msg) else {
        return 0;
    };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let before = s.total / 50;
        for e in events {
            *s.counts.entry(e.kind).or_default() += 1;
            s.total += 1;
        }
        s.next_call += 1;
        let ack = serde_json::json!({"call": s.next_call, "request": {"req": "ack", "batch": batch}});
        let mut rc = nl::send(ack.to_string().as_bytes());
        if s.total / 50 != before {
            s.next_call += 1;
            let busiest = s.counts.iter().max_by_key(|(_, n)| **n).map(|(k, _)| k.clone()).unwrap_or_default();
            let text = format!("{} tab events so far; most frequent: {busiest}", s.total);
            let notify = serde_json::json!({"call": s.next_call, "request": {"req": "notify", "text": text}});
            rc |= nl::send(notify.to_string().as_bytes());
        }
        rc
    })
}
