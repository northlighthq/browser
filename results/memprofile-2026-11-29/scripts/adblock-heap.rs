use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        let now = LIVE.fetch_add(l.size(), Relaxed) + l.size();
        PEAK.fetch_max(now, Relaxed);
        COUNT.fetch_add(1, Relaxed);
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        LIVE.fetch_sub(l.size(), Relaxed);
        COUNT.fetch_sub(1, Relaxed);
    }
}
#[global_allocator]
static A: Counting = Counting;

fn mb(b: usize) -> String {
    format!("{:.1} MB", b as f64 / 1048576.0)
}
fn rss() -> String {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    s.lines()
        .filter(|l| l.starts_with("RssAnon"))
        .collect::<Vec<_>>()
        .join(" ")
}
fn report(what: &str) {
    println!(
        "{what:40} live {:>10} peak {:>10} allocs {:>9}  {}",
        mb(LIVE.load(Relaxed)),
        mb(PEAK.load(Relaxed)),
        COUNT.load(Relaxed),
        rss()
    );
}

fn check(engine: &Engine) {
    let r = Request::new("https://ads.example.com/a.js", "https://site.test/", "script", "GET").unwrap();
    for _ in 0..1000 {
        std::hint::black_box(engine.check_network_request(&r));
    }
}

fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let mode = std::env::args().nth(2).unwrap_or_else(|| "compile".into());
    report("start");
    if mode == "compile" {
        let lists: Vec<String> = ["easylist.txt", "easyprivacy.txt"]
            .iter()
            .map(|f| std::fs::read_to_string(format!("{dir}/{f}")).unwrap())
            .collect();
        report("lists read");
        let mut filters = FilterSet::new(false);
        for l in lists {
            filters.add_filter_list(l, ParseOptions::default());
        }
        report("filter set built (lists dropped)");
        let engine = Engine::new_with_filter_set(filters);
        report("engine compiled");
        let bytes = engine.serialize();
        println!("serialized size {}", mb(bytes.len()));
        std::fs::write(format!("{dir}/engine.dat"), &bytes).unwrap();
        drop(bytes);
        report("after serialize+drop");
        PEAK.store(LIVE.load(Relaxed), Relaxed);
        check(&engine);
        report("after 1000 checks");
        std::hint::black_box(&engine);
    } else {
        let bytes = std::fs::read(format!("{dir}/engine.dat")).unwrap();
        report("engine.dat read");
        let mut engine = Engine::default();
        engine.deserialize(&bytes).unwrap();
        report("deserialized (bytes still held)");
        drop(bytes);
        report("bytes dropped");
        check(&engine);
        report("after 1000 checks");
        std::hint::black_box(&engine);
    }
}
