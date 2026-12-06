// Size and decoding time of the scriptlet index with real lists and uBlock Origin's
// pinned resources. Not part of the test suite: it was placed temporarily in
// crates/app/src/security/shield/scriptlets/measure.rs (with `#[cfg(test)] mod measure;`
// in that directory's mod.rs) and run in a debug build with
//   MEASURE_DIR=<dir> cargo test -p app --lib shield:: -- --nocapture --test-threads=1
// where <dir> holds paths.txt (the pinned file paths, one per line), ubo/<path> (the
// files at the pinned commit) and lists/{filters,quick-fixes,easylist,easyprivacy}.txt.
use super::*;
use crate::security::shield::lists::{self, FilterList};
use std::time::Instant;

#[test]
fn measure_index() {
    let dir = std::path::PathBuf::from(std::env::var("MEASURE_DIR").expect("MEASURE_DIR"));
    let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
    let pinned = pinned_release().unwrap();
    let texts: Vec<(String, String)> = read("paths.txt")
        .lines()
        .map(|p| (p.to_string(), read(&format!("ubo/{p}"))))
        .collect();
    for (path, text) in &texts {
        check_file(&pinned, path, text.as_bytes()).unwrap();
    }
    let loaded = resources_of(&pinned, &texts).unwrap();
    let lists = [
        (FilterList::UblockFilters, read("lists/filters.txt")),
        (FilterList::UblockQuickFixes, read("lists/quick-fixes.txt")),
        (FilterList::EasyList, read("lists/easylist.txt")),
        (FilterList::EasyPrivacy, read("lists/easyprivacy.txt")),
    ];
    let borrowed: Vec<(FilterList, &str)> = lists.iter().map(|(l, t)| (*l, t.as_str())).collect();
    let started = Instant::now();
    let index = index::build(&borrowed, &loaded.resources).unwrap();
    let built = started.elapsed();
    println!(
        "resources loaded {}; index: {} rules, {} resources, {} bytes raw, {} bytes compressed; built in {:?}",
        loaded.resources.len(),
        index.rules,
        index.resources,
        miniz_oxide::inflate::decompress_to_vec_zlib(&index.bytes).unwrap().len(),
        index.bytes.len(),
        built
    );
    // The full engine of the same lists, as the browser builds it, for comparison.
    let mut full = lists::compile_catalog(lists.iter().cloned());
    full.use_resource_storage(loaded.storage().unwrap());
    for url in [
        "https://www.youtube.com/watch?v=x",
        "https://m.youtube.com/",
        "https://www.twitch.tv/",
        "https://example.org/",
    ] {
        let started = Instant::now();
        let engine = index::decode(&index.bytes).unwrap();
        let script = index::script(&engine, url);
        let took = started.elapsed();
        let expected = wrap(&full.url_cosmetic_resources(url).injected_script);
        assert_eq!(script.len(), expected.len(), "{url}");
        println!("{url}: decode and match {took:?}, script {} bytes", script.len());
    }
}
