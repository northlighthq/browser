# shield-compile-2026-12-09

Cost of compiling the filter lists into the ad-blocking engine at start, against the
cost of loading a serialized engine, which the browser did before (the `engine.dat`
cache). It decides whether the cache can go
(`docs/adr/0083-filter-lists-trusted-only-as-downloaded.md`). Not a browser memory run,
so `tools/bench/memory.mjs` and its `run.json` do not apply; `runs.jsonl` holds one JSON
object per build profile and list set, with every timing in milliseconds.

## How it was measured

- A standalone program (source below) that depends on `adblock` 0.13.6 with the
  workspace's features (`embedded-domain-resolver`, `full-regex-handling`,
  `css-validation`) and the workspace's `Cargo.lock`, and compiles the lists the way
  `security::shield::lists::compile_catalog` does: one `FilterSet::new(false)`, each
  list added with `ParseOptions` whose permission is the trusted-scriptlet bit for
  uBlock Origin's lists, then `Engine::new_with_filter_set`. The browser's module is
  private to its crate, so it cannot be called from an example.
- Commands (the program in its own directory with the workspace's `Cargo.lock` and
  `rust-toolchain.toml` copied beside it; the lists in another directory):
  `cargo build --release && target/release/shield-bench <lists> 20` and
  `cargo build && target/debug/shield-bench <lists> 10`. The debug build sets
  `[profile.dev.package.adblock]` as the workspace does (opt-level 3, no debug or
  overflow assertions); `adblock`'s dependencies stay unoptimized, as in the browser's
  debug build.
- Per set: one warm-up compile, not counted, whose engine is serialized; then per run
  one compile (timed, `Instant`, dropped) and one `Engine::deserialize` of that
  serialized engine (timed). p50 and p95 are nearest-rank percentiles over the runs; no
  confidence interval was computed.
- Lists downloaded with curl from their catalog addresses on 2026-12-08 23:10 UTC:

| File | Bytes | SHA-256 |
|---|---|---|
| easylist.txt | 2149883 | a1a7fc17ca35693bb6a07eec600eb2a1a2dd5bc626b9d362eafa293fa205c25f |
| easyprivacy.txt | 1528036 | 8b66de086b93e96ecff8b27bcfef1e37a399dc2f40e090463534255f507b2244 |
| filters.txt (uBlock filters) | 455220 | a501346d547805d83a456ab18a3f16dd209500cd707507e10e7af3d4458f836d |
| quick-fixes.txt (uBlock Quick fixes) | 78031 | 4d0341a314d0eacb07bbb4c145a858ecda8b34726d6c03bf1d9679441d098f15 |
| easylistgermany.txt | 283210 | 71a9b62f73d134233577439e31e1515bc23a183cf8d39a4b029dca927da5ee8a |
| liste_fr.txt | 442879 | f4c59b87001f36ed649df04f186ee0a615f6b5334f34fb870f53fd71031d0369 |
| easylistspanish.txt | 128859 | 53702c88b64e8fc351d0c1d6b319d4fcf7804de12ab5db12b90c32ce749c2580 |
| easylistitaly.txt | 190554 | 4afc0d0a8aff3582a6d67cb4e4c637a9f4ea41ab1282875d59ef5c8db5c219ce |
| easylistdutch.txt | 69559 | 8ada0a8d6b59a8892e2b126139e6a0522198ac3f335547413fa7e3844b70a336 |

Sets: `default` is EasyList and EasyPrivacy (the ad lists on by default; the phishing
list is compiled in an engine of its own and was never cached); `default+scriptlets`
adds uBlock Origin's two lists, which turning scriptlets on turns on;
`all-ad-lists` is every ad list of the catalog.

## Environment

| | |
|---|---|
| Kernel | 7.3.7-2-cachyos |
| Distribution | Arch Linux |
| CPU | AMD Ryzen AI 7 350 w/ Radeon 860M (16 logical CPUs) |
| RAM | 30 GiB |
| GPU | NVIDIA GeForce RTX 5060 Max-Q (unused here) |
| Swap | zram0, 15.2 GiB (12.6 GiB in use) |
| zram algorithm | zstd (read after the run) |
| zswap | off; MGLRU `0x0007` |
| CPU governor | performance |
| Power | on AC |
| Toolchain | rustc 1.99.1 |
| Chromium / CEF | not involved: only the `adblock` crate runs |
| Commit | 61ac51aa (the compile path is unchanged by the commit that adds this run, except for the permission's condition) |
| Load | load average 39.0 before and 42.4 after the runs: other builds were compiling on all cores. The figures are an upper bound for an idle machine. |

## Results

| Build | Set | List bytes | Engine bytes | Compile p50 ms | p95 | min | max | Deserialize p50 ms | p95 |
|---|---|---|---|---|---|---|---|---|---|
| release | default | 3677919 | 6241789 | 130.2 | 134.3 | 126.5 | 135.0 | 1.7 | 3.2 |
| release | default+scriptlets | 4211170 | 6647973 | 138.6 | 149.8 | 131.1 | 157.7 | 1.9 | 2.1 |
| release | all-ad-lists | 5326231 | 8038069 | 174.1 | 180.8 | 167.5 | 186.0 | 2.3 | 2.8 |
| debug | default | 3677919 | 6241789 | 572.0 | 601.8 | 555.2 | 601.8 | 8.9 | 14.9 |
| debug | default+scriptlets | 4211170 | 6647973 | 595.1 | 694.6 | 585.0 | 694.6 | 9.1 | 9.8 |
| debug | all-ad-lists | 5326231 | 8038069 | 726.6 | 735.7 | 715.8 | 735.7 | 12.8 | 13.4 |

Compiling the default lists costs about 130 ms in a release build where loading the
cache cost about 2 ms; with every ad list, under 190 ms. The browser compiles on its
`filter-lists` worker thread, never the UI or IO thread; until the engine is installed
nothing is blocked, as before when the cache was missing. With scriptlets on, a start
compiles twice (once from the stored copies, once after uBlock Origin's lists are
downloaded again, ADR 0083): about 280 ms of one worker thread in release, an
estimate from the two measured compiles, not measured as such.

## Program

```rust
//! Times what the shield does with its filter lists at start: compiling them into an
//! engine as `security::shield::lists::compile_catalog` does (uBlock Origin's own lists
//! with the trusted-scriptlet permission bit), and deserializing a stored engine, which
//! is what the engine cache did instead.
use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::resources::PermissionMask;
use std::time::Instant;

fn compile(lists: &[(bool, String)]) -> Engine {
    let mut filters = FilterSet::new(false);
    for (trusted, text) in lists {
        let permissions = if *trusted { PermissionMask::from_bits(1) } else { PermissionMask::default() };
        filters.add_filter_list(text.clone(), ParseOptions { permissions, ..ParseOptions::default() });
    }
    Engine::new_with_filter_set(filters)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("lists directory"));
    let runs: usize = args.next().expect("runs").parse().expect("a number");
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).expect(name);
    let sets: [(&str, Vec<(bool, &str)>); 3] = [
        ("default", vec![(false, "easylist.txt"), (false, "easyprivacy.txt")]),
        ("default+scriptlets", vec![(false, "easylist.txt"), (false, "easyprivacy.txt"), (true, "filters.txt"), (true, "quick-fixes.txt")]),
        ("all-ad-lists", vec![(false, "easylist.txt"), (false, "easyprivacy.txt"), (true, "filters.txt"), (true, "quick-fixes.txt"),
            (false, "easylistgermany.txt"), (false, "liste_fr.txt"), (false, "easylistspanish.txt"), (false, "easylistitaly.txt"), (false, "easylistdutch.txt")]),
    ];
    for (set, names) in sets {
        let lists: Vec<(bool, String)> = names.iter().map(|(t, n)| (*t, read(n))).collect();
        let bytes: usize = lists.iter().map(|(_, t)| t.len()).sum();
        let engine = compile(&lists); // warm-up, not counted
        let serialized = engine.serialize();
        drop(engine);
        let mut compile_ms = Vec::new();
        let mut deserialize_ms = Vec::new();
        for _ in 0..runs {
            let start = Instant::now();
            let engine = compile(&lists);
            compile_ms.push(start.elapsed().as_secs_f64() * 1000.0);
            drop(engine);
            let start = Instant::now();
            let mut engine = Engine::default();
            engine.deserialize(&serialized).expect("deserialize");
            deserialize_ms.push(start.elapsed().as_secs_f64() * 1000.0);
            drop(engine);
        }
        let fmt = |v: &[f64]| v.iter().map(|x| format!("{x:.2}")).collect::<Vec<_>>().join(",");
        println!(
            "{{\"profile\":\"{profile}\",\"set\":\"{set}\",\"lists\":{:?},\"listBytes\":{bytes},\"engineBytes\":{},\"compileMs\":[{}],\"deserializeMs\":[{}]}}",
            names.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
            serialized.len(),
            fmt(&compile_ms),
            fmt(&deserialize_ms)
        );
    }
}
```

`Cargo.toml`:

```toml
[package]
name = "shield-bench"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
adblock = { version = "=0.13.6", default-features = false, features = ["embedded-domain-resolver", "full-regex-handling", "css-validation"] }

[profile.dev]
# As the workspace's [profile.dev.package.adblock]; the rest of the dependencies stay
# unoptimized, as in the browser's debug build.
[profile.dev.package.adblock]
opt-level = 3
debug-assertions = false
overflow-checks = false

[workspace]
```
