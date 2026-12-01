# lookup-kdf-2026-12-01

Cost of one lookup-key derivation (`vault::LookupKey::derive`: Argon2id v1.3, 48-byte
output) for the default lookup parameters and heavier sets within the accepted bounds.
It decides the parameters of the saved logins' user-name hints, which are derived when
a login field is focused while the saved passwords are locked
(`docs/adr/0027-locked-saves-and-user-name-hints.md`). Not a browser memory run, so
`tools/bench/memory.mjs` and its `run.json` do not apply; `runs.jsonl` holds one JSON
object per parameter set.

## How it was measured

- Command: `cargo run -p vault --example lookup_cost -- 50`
  (`crates/vault/examples/lookup_cost.rs`), debug profile. `argon2` and `blake2` are
  built with `opt-level = 3` and without debug assertions in every profile (workspace
  `Cargo.toml`), so the timed code is optimized.
- 50 derivations per set, each over a different input (`main|https://site-<i>.example`)
  and the same salt, after one warm-up derivation that is not counted. Each derivation
  allocates and zeroes its own working memory, as in the browser.
- Times: wall clock (`Instant`) around each derivation. p50 and p95 are nearest-rank
  percentiles over the 50 sorted times; no confidence interval was computed.
- Single-threaded (p = 1), so the 16 logical CPUs matter only through contention.

## Environment

| | |
|---|---|
| Kernel | 7.1.9-arch1-2 |
| Distribution | Arch Linux |
| CPU | AMD Ryzen AI 7 350 w/ Radeon 860M (16 logical CPUs) |
| RAM | 30 GiB |
| GPU | NVIDIA GeForce RTX 5060 Max-Q (unused here) |
| Swap | zram0, 15.2 GiB (3.1 GiB in use) |
| zswap | off; MGLRU `0x0007` |
| CPU governor | performance |
| Power | on AC |
| Toolchain | rustc 1.99.1 |
| Commit | 2aa95d1 (vault) plus the example as committed with this run |
| Load | load average 2.3 to 3.2 during the run (other programs of the user were running) |

## Results

| m (MiB) | t | p | p50 ms | p95 ms | min ms | max ms |
|---|---|---|---|---|---|---|
| 32 | 6 | 1 | 74.93 | 81.63 | 69.80 | 82.99 |
| 32 | 8 | 1 | 99.21 | 106.23 | 95.09 | 111.40 |
| 48 | 6 | 1 | 118.66 | 159.47 | 109.28 | 167.03 |
| 64 | 6 | 1 | 153.01 | 159.81 | 149.89 | 164.50 |

The defaults (`vault::LOOKUP_PARAMS`: 32 MiB, t = 6, p = 1) are the only set here inside
the 50 to 100 ms a lookup on focusing a field may cost at both percentiles. Sets below
the defaults are refused by the vault (the defaults are also the floor) and cannot be
measured with this tool.
