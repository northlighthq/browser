//! Stand-in for the "widget" template with logic: a status widget that turns a data
//! source's response (a `data` delivery of about 2 KiB) into a 200-node component tree
//! (about 20 KiB of JSON) and re-renders on clicks (`component_action`). The same widget
//! is written in JavaScript in `js/widget.js`; both must produce the same tree.
//!
//! Also exports `bench_compute`, the compute benchmark shared with `js/bench.js`.

use serde::{Deserialize, Serialize};
use std::cell::RefCell;

nl::exports!(start, handle);

#[derive(Deserialize)]
struct Item {
    id: u32,
    name: String,
    region: String,
    ms: f64,
    up: f64,
    ok: bool,
}

#[derive(Deserialize)]
struct Body {
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(tag = "d", rename_all = "snake_case")]
enum Delivery {
    Data {
        body: Body,
    },
    ComponentAction {
        key: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Node {
    Stack {
        direction: &'static str,
        gap: &'static str,
        children: Vec<Node>,
    },
    Divider,
    Text {
        text: String,
        tone: &'static str,
        size: &'static str,
    },
    Badge {
        text: String,
        tone: &'static str,
    },
    Meter {
        label: String,
        value: f64,
        max: f64,
        tone: &'static str,
        tags: Vec<String>,
    },
    List {
        items: Vec<ListItem>,
    },
    Toggle {
        key: String,
        label: String,
        note: String,
        on: bool,
        enabled: bool,
    },
    Button {
        key: String,
        label: String,
        tone: &'static str,
    },
}

#[derive(Serialize)]
struct ListItem {
    key: String,
    children: Vec<Node>,
}

#[derive(Serialize)]
struct Render<'a> {
    req: &'static str,
    widget: &'static str,
    tree: &'a Node,
}

#[derive(Serialize)]
struct Call<'a> {
    call: u32,
    request: Render<'a>,
}

#[derive(Default)]
struct State {
    items: Vec<Item>,
    selected: Option<u32>,
    details: bool,
    clicks: u32,
    next_call: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn start(_start: &[u8]) -> i32 {
    0
}

fn handle(msg: &[u8], _data: &[u8]) -> i32 {
    let delivery: Delivery = match serde_json::from_slice(msg) {
        Ok(d) => d,
        Err(_) => return 1,
    };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        match delivery {
            Delivery::Data { body } => s.items = body.items,
            Delivery::ComponentAction { key } => {
                s.clicks += 1;
                if key == "details" {
                    s.details = !s.details;
                } else if let Some(n) = key.strip_prefix("sel-").and_then(|n| n.parse().ok()) {
                    s.selected = if s.selected == Some(n) { None } else { Some(n) };
                }
            }
            Delivery::Other => return 0,
        }
        let tree = render(&s);
        s.next_call += 1;
        let call = Call {
            call: s.next_call,
            request: Render {
                req: "widget_render",
                widget: "status",
                tree: &tree,
            },
        };
        match serde_json::to_vec(&call) {
            Ok(bytes) => nl::send(&bytes),
            Err(_) => 1,
        }
    })
}

fn tone(item: &Item) -> &'static str {
    if !item.ok {
        "danger"
    } else if item.ms > 500.0 {
        "warning"
    } else {
        "positive"
    }
}

fn render(s: &State) -> Node {
    let up = s.items.iter().filter(|i| i.ok).count();
    let rows = s
        .items
        .iter()
        .map(|i| {
            let selected = s.selected == Some(i.id);
            let detail = if s.details {
                format!("{} ms, uptime {} %, region {}, checked by the status source every five minutes", i.ms, i.up, i.region)
            } else {
                format!("{} ms, uptime {} %, measured from three probes over the last five minutes", i.ms, i.up)
            };
            ListItem {
                key: format!("svc-{}", i.id),
                children: vec![Node::Stack {
                    direction: "row",
                    gap: "small",
                    children: vec![
                        Node::Text { text: format!("{} in {}, monitored service", i.name, i.region), tone: if selected { "accent" } else { "neutral" }, size: "body" },
                        Node::Text { text: detail, tone: "neutral", size: "small" },
                        Node::Badge { text: (if i.ok { "up" } else { "down" }).to_string(), tone: tone(i) },
                        Node::Meter { label: "Latency".to_string(), value: i.ms.min(1000.0), max: 1000.0, tone: tone(i), tags: vec![i.region.clone(), format!("tier-{}", i.id % 3 + 1)] },
                        Node::Button { key: format!("sel-{}", i.id), label: (if selected { "Selected" } else { "Select" }).to_string(), tone: if selected { "accent" } else { "neutral" } },
                    ],
                }],
            }
        })
        .collect();
    Node::Stack {
        direction: "column",
        gap: "medium",
        children: vec![
            Node::Stack {
                direction: "row",
                gap: "small",
                children: vec![
                    Node::Text {
                        text: "Service status".to_string(),
                        tone: "neutral",
                        size: "body",
                    },
                    Node::Badge {
                        text: format!("{up} up"),
                        tone: if up == s.items.len() {
                            "positive"
                        } else {
                            "warning"
                        },
                    },
                    Node::Toggle {
                        key: "details".to_string(),
                        label: "Details".to_string(),
                        note: "Show the full check".to_string(),
                        on: s.details,
                        enabled: true,
                    },
                ],
            },
            Node::Divider,
            Node::List { items: rows },
            Node::Text {
                text: format!("{} services, {} clicks", s.items.len(), s.clicks),
                tone: "neutral",
                size: "small",
            },
        ],
    }
}

/// The compute benchmark shared with `js/bench.js`: a sieve, a sort, JSON round trips
/// and string hashing, sized by `n`. Returns a checksum so the work cannot be skipped.
#[unsafe(no_mangle)]
pub extern "C" fn bench_compute(n: u32) -> u32 {
    let n = n as usize;
    // Sieve of Eratosthenes up to n.
    let mut sieve = vec![true; n + 1];
    let mut primes = 0u32;
    for i in 2..=n {
        if sieve[i] {
            primes += 1;
            if i > n / i {
                continue; // i * i would pass n (and overflow a 32-bit usize)
            }
            let mut j = i * i;
            while j <= n {
                sieve[j] = false;
                j += i;
            }
        }
    }
    // Sort n/8 pseudo-random numbers (32-bit LCG).
    let mut x: u32 = 12345;
    let mut v: Vec<u32> = (0..n / 8)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            x >> 8
        })
        .collect();
    v.sort_unstable();
    let mut sum = primes;
    for i in (0..v.len()).step_by(1000) {
        sum = sum.wrapping_add(v[i]);
    }
    // JSON: n/200 objects, serialized and parsed back.
    #[derive(Serialize, Deserialize)]
    struct Obj {
        id: u32,
        name: String,
        tags: Vec<String>,
        v: f64,
    }
    let objs: Vec<Obj> = (0..n / 200)
        .map(|i| Obj {
            id: i as u32,
            name: format!("item-{i}"),
            tags: vec!["a".into(), "bb".into(), "ccc".into()],
            v: i as f64 * 1.5,
        })
        .collect();
    let text = serde_json::to_string(&objs).unwrap_or_default();
    let back: Vec<Obj> = serde_json::from_str(&text).unwrap_or_default();
    for o in &back {
        sum = sum.wrapping_add(o.id);
    }
    // Strings: n/100 pieces concatenated, then FNV-1a over the bytes.
    let mut s = String::new();
    for i in 0..n / 100 {
        s.push_str("piece-");
        s.push_str(&i.to_string());
    }
    let mut h: u32 = 2_166_136_261;
    for b in s.bytes() {
        h = (h ^ b as u32).wrapping_mul(16_777_619);
    }
    sum.wrapping_add(h)
}
