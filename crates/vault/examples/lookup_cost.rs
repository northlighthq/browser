//! Measures how long one lookup-key derivation (`vault::LookupKey::derive`, Argon2id)
//! takes for the default parameters and a few heavier sets within the accepted bounds
//! (anything below the defaults is refused), so the parameters are chosen from numbers
//! rather than guesses.
//!
//! Usage: `cargo run -p vault --example lookup_cost -- [runs]` (default 30 runs per
//! set). Prints one JSON object per parameter set: the costs, the run count, and the
//! minimum, median, 95th percentile and maximum in milliseconds (nearest-rank
//! percentiles over the sorted runs). One warm-up derivation per set is not counted.
//! `argon2` and `blake2` are built with `opt-level = 3` in every profile (see the
//! workspace `Cargo.toml`), so a debug build measures optimized Argon2 code.

use std::time::Instant;

use vault::{KdfParams, LookupKey};

fn main() {
    let runs: usize = match std::env::args().nth(1).map(|a| a.parse()) {
        None => 30,
        Some(Ok(n)) if n > 0 => n,
        Some(_) => {
            eprintln!("error: the run count must be a positive integer");
            std::process::exit(2);
        }
    };
    let sets = [
        (32 * 1024, 6),
        (32 * 1024, 8),
        (48 * 1024, 6),
        (64 * 1024, 6),
    ];
    let salt = [7u8; 32];
    for (m_cost_kib, t_cost) in sets {
        let params = KdfParams {
            m_cost_kib,
            t_cost,
            p_cost: 1,
        };
        let derive = |i: usize| {
            let input = format!("main|https://site-{i}.example");
            if let Err(e) = LookupKey::derive(&params, &salt, input.as_bytes()) {
                eprintln!("error: cannot derive a lookup key with {params:?}: {e}");
                std::process::exit(1);
            }
        };
        derive(usize::MAX);
        let mut ms: Vec<f64> = (0..runs)
            .map(|i| {
                let start = Instant::now();
                derive(i);
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        let rank = |p: f64| ms[((p * runs as f64).ceil() as usize).clamp(1, runs) - 1];
        println!(
            "{{\"m_cost_kib\":{m_cost_kib},\"t_cost\":{t_cost},\"p_cost\":1,\"runs\":{runs},\
             \"min_ms\":{:.2},\"p50_ms\":{:.2},\"p95_ms\":{:.2},\"max_ms\":{:.2}}}",
            ms[0],
            rank(0.5),
            rank(0.95),
            ms[runs - 1]
        );
    }
}
