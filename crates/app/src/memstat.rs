//! Measures the memory used by the browser and all of its child processes.
//!
//! The figure is the sum of PSS (proportional set size) over the browser process and
//! its descendants, read from `/proc`. PSS splits shared pages between the processes
//! that map them, so the sum does not double-count shared libraries. Reading
//! `smaps_rollup` walks page tables, so sampling runs on its own thread.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Latest measurement in bytes; 0 until the first sample or when sampling is unsupported.
pub type Sample = Arc<AtomicU64>;

/// Starts a background thread that measures the browser's memory every `interval`.
#[cfg(target_os = "linux")]
pub fn spawn_sampler(interval: Duration) -> Result<Sample, String> {
    let sample: Sample = Arc::new(AtomicU64::new(0));
    let writer = sample.clone();
    let root = std::process::id();
    std::thread::Builder::new()
        .name("memory-sampler".to_string())
        .spawn(move || {
            loop {
                match tree_pss(root) {
                    Ok(bytes) => writer.store(bytes, Ordering::Relaxed),
                    Err(e) => eprintln!("warning: memory sampling failed: {e}"),
                }
                std::thread::sleep(interval);
            }
        })
        .map_err(|e| format!("cannot start the memory sampler: {e}"))?;
    Ok(sample)
}

#[cfg(not(target_os = "linux"))]
pub fn spawn_sampler(_interval: Duration) -> Result<Sample, String> {
    Err(format!(
        "memory sampling is not supported on {}",
        std::env::consts::OS
    ))
}

/// Sums PSS over `root` and all of its descendants.
#[cfg(target_os = "linux")]
fn tree_pss(root: u32) -> std::io::Result<u64> {
    let mut parents = HashMap::new();
    for entry in std::fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        // Processes can exit between listing and reading; skip them.
        if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status"))
            && let Some(ppid) = parse_ppid(&status)
        {
            parents.insert(pid, ppid);
        }
    }
    let mut total = 0;
    for pid in descendants(root, &parents) {
        if let Ok(rollup) = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) {
            total += parse_pss(&rollup).unwrap_or(0);
        }
    }
    Ok(total)
}

/// `root` plus every process whose ancestor chain reaches `root`.
fn descendants(root: u32, parents: &HashMap<u32, u32>) -> Vec<u32> {
    let mut out = vec![root];
    for &pid in parents.keys() {
        let mut current = pid;
        // Bounded walk: a pid table snapshot can contain stale cycles in theory.
        for _ in 0..64 {
            match parents.get(&current) {
                Some(&parent) if parent == root => {
                    out.push(pid);
                    break;
                }
                Some(&parent) if parent > 1 => current = parent,
                _ => break,
            }
        }
    }
    out
}

fn parse_ppid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("PPid:"))
        .and_then(|v| v.trim().parse().ok())
}

/// The `Pss:` line of `smaps_rollup`, in bytes.
fn parse_pss(rollup: &str) -> Option<u64> {
    let kib: u64 = rollup
        .lines()
        .find_map(|l| l.strip_prefix("Pss:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kib * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ppid() {
        assert_eq!(parse_ppid("Name:\tbrowser\nPid:\t42\nPPid:\t7\n"), Some(7));
        assert_eq!(parse_ppid("Name:\tx\n"), None);
    }

    #[test]
    fn parses_pss_not_pss_anon() {
        let rollup = "Rss:  2000 kB\nPss_Anon:  10 kB\nPss:  1500 kB\nPss_File: 5 kB\n";
        assert_eq!(parse_pss(rollup), Some(1500 * 1024));
    }

    #[test]
    fn finds_all_descendants() {
        // 10 is the root; 11 and 12 are children; 13 is a grandchild; 20 is unrelated.
        let parents = HashMap::from([(11, 10), (12, 10), (13, 12), (20, 1), (10, 1)]);
        let mut found = descendants(10, &parents);
        found.sort();
        assert_eq!(found, vec![10, 11, 12, 13]);
    }

    #[test]
    fn stale_cycles_terminate() {
        let parents = HashMap::from([(5, 6), (6, 5)]);
        assert_eq!(descendants(10, &parents), vec![10]);
    }
}
