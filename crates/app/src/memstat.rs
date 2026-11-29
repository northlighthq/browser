//! Measures the memory used by the browser and its child processes, and compresses
//! cold memory into zram.
//!
//! **Measurement.** The governed figure is `Pss_Anon + Pss_Shmem` summed over the
//! browser process and its descendants, plus their swapped-out memory (`SwapPss`)
//! divided by the zram compression ratio, because compressed pages still occupy RAM in
//! the zram pool. PSS splits shared pages between the processes that map them, so
//! nothing is counted twice. File-backed pages (the mapped CEF library and resources)
//! are left out: they are clean page cache the kernel can drop at any time.
//!
//! **Reclaim.** `memory.reclaim` asks the kernel to reclaim memory from a cgroup. The
//! kernel's LRU (MGLRU where enabled) picks the coldest pages first, which are the
//! pages of frozen tabs that nothing has touched since they were frozen. It is used
//! only on cgroups that contain nothing but browser processes, for anonymous memory
//! only where the kernel supports it (`swappiness=max`, Linux 6.16+), and only when all
//! swap is zram, so page contents never reach a disk. `memory.reclaim` needs Linux 5.19.
//!
//! Reading `smaps_rollup` walks page tables and writing `memory.reclaim` blocks, so
//! both run on a dedicated thread.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

/// `EAGAIN`: `memory.reclaim` reclaimed less than requested.
const EAGAIN: i32 = 11;
/// `EINVAL`: kernels before 6.16 do not accept the `swappiness=` argument.
const EINVAL: i32 = 22;

/// Shared view of the latest measurement.
#[derive(Debug, Default)]
struct Stats {
    /// Governed memory in bytes; 0 until the first sample.
    governed: AtomicU64,
    /// Whether compressing memory into zram is possible on this system.
    reclaim_available: AtomicBool,
}

/// Handle to the memory thread.
#[derive(Clone)]
pub struct Monitor {
    stats: Arc<Stats>,
    requests: Sender<u64>,
}

impl Monitor {
    /// Asks the memory thread to compress up to `bytes` of cold browser memory.
    /// Returns immediately; the effect shows up in later samples.
    pub fn request_reclaim(&self, bytes: u64) {
        if self.requests.send(bytes).is_err() {
            eprintln!("error: the memory thread has stopped");
        }
    }

    /// Latest governed memory in bytes, or `None` before the first sample.
    pub fn governed(&self) -> Option<u64> {
        Some(self.stats.governed.load(Ordering::Relaxed)).filter(|&b| b > 0)
    }

    pub fn reclaim_available(&self) -> bool {
        self.stats.reclaim_available.load(Ordering::Relaxed)
    }
}

/// Starts the memory thread: samples every `interval` and serves reclaim requests.
#[cfg(target_os = "linux")]
pub fn spawn(interval: Duration) -> Result<Monitor, String> {
    let stats = Arc::new(Stats::default());
    let (requests, receiver) = mpsc::channel();
    match zram_ratio() {
        Ok(_) => stats.reclaim_available.store(true, Ordering::Relaxed),
        Err(reason) => eprintln!("warning: memory compression is disabled: {reason}"),
    }
    let shared = stats.clone();
    let root = std::process::id();
    std::thread::Builder::new()
        .name("memory".to_string())
        .spawn(move || run(root, interval, &shared, &receiver))
        .map_err(|e| format!("cannot start the memory thread: {e}"))?;
    Ok(Monitor { stats, requests })
}

#[cfg(not(target_os = "linux"))]
pub fn spawn(_interval: Duration) -> Result<Monitor, String> {
    Err(format!(
        "memory measurement is not supported on {}",
        std::env::consts::OS
    ))
}

#[cfg(target_os = "linux")]
fn run(root: u32, interval: Duration, stats: &Stats, requests: &Receiver<u64>) {
    let mut pids = Vec::new();
    loop {
        match sample(root) {
            Ok(sample) => {
                let ratio = if stats.reclaim_available.load(Ordering::Relaxed) {
                    zram_ratio().unwrap_or(1.0)
                } else {
                    1.0
                };
                let governed = sample.resident + (sample.swapped as f64 / ratio) as u64;
                stats.governed.store(governed, Ordering::Relaxed);
                pids = sample.pids;
            }
            Err(e) => eprintln!("warning: memory sampling failed: {e}"),
        }
        match requests.recv_timeout(interval) {
            Ok(bytes) => {
                if let Err(e) = reclaim(&pids, bytes) {
                    eprintln!("warning: memory compression failed: {e}");
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

struct Sample {
    /// `Pss_Anon + Pss_Shmem`, bytes.
    resident: u64,
    /// `SwapPss`, bytes.
    swapped: u64,
    pids: Vec<u32>,
}

#[cfg(target_os = "linux")]
fn sample(root: u32) -> std::io::Result<Sample> {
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
    let pids = descendants(root, &parents);
    let (mut resident, mut swapped) = (0, 0);
    for pid in &pids {
        if let Ok(rollup) = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) {
            resident += parse_kib(&rollup, "Pss_Anon:").unwrap_or(0)
                + parse_kib(&rollup, "Pss_Shmem:").unwrap_or(0);
            swapped += parse_kib(&rollup, "SwapPss:").unwrap_or(0);
        }
    }
    Ok(Sample {
        resident,
        swapped,
        pids,
    })
}

/// Reclaims up to `bytes` of anonymous memory from the cgroups that hold only browser
/// processes, split in proportion to their anonymous memory.
#[cfg(target_os = "linux")]
fn reclaim(pids: &[u32], bytes: u64) -> Result<(), String> {
    let ours: HashSet<u32> = pids.iter().copied().collect();
    let mut groups: Vec<(PathBuf, u64)> = Vec::new();
    for dir in cgroups_of(pids) {
        let procs = std::fs::read_to_string(dir.join("cgroup.procs"))
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        if !exclusive(&procs, &ours) {
            continue;
        }
        let stat = std::fs::read_to_string(dir.join("memory.stat"))
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        if let Some(anon) = parse_stat(&stat, "anon") {
            groups.push((dir, anon));
        }
    }
    let total: u64 = groups.iter().map(|(_, anon)| anon).sum();
    if total == 0 {
        return Err("no cgroup contains only browser processes".to_string());
    }
    for (dir, anon) in groups {
        let share = (u128::from(bytes) * u128::from(anon) / u128::from(total)) as u64;
        if share < 1024 * 1024 {
            continue;
        }
        let file = dir.join("memory.reclaim");
        // Anonymous memory only where supported (Linux 6.16+); older kernels reclaim
        // file cache as well, which is less effective but harmless.
        let mut result = std::fs::write(&file, format!("{share} swappiness=max"));
        if result
            .as_ref()
            .is_err_and(|e| e.raw_os_error() == Some(EINVAL))
        {
            result = std::fs::write(&file, share.to_string());
        }
        match result {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(EAGAIN) => {}
            Err(e) => return Err(format!("cannot write {}: {e}", file.display())),
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn cgroups_of(pids: &[u32]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = pids
        .iter()
        .filter_map(|pid| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok())
        .filter_map(|c| parse_cgroup_path(&c))
        .map(|p| PathBuf::from("/sys/fs/cgroup").join(p.trim_start_matches('/')))
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Compression ratio of the zram swap devices, or why compression is unavailable.
#[cfg(target_os = "linux")]
fn zram_ratio() -> Result<f64, String> {
    let swaps = std::fs::read_to_string("/proc/swaps")
        .map_err(|e| format!("cannot read /proc/swaps: {e}"))?;
    let (mut original, mut used) = (0u64, 0u64);
    for device in zram_devices(&swaps)? {
        let stat = std::fs::read_to_string(format!("/sys/block/{device}/mm_stat"))
            .map_err(|e| format!("cannot read zram statistics for {device}: {e}"))?;
        let fields: Vec<u64> = stat
            .split_whitespace()
            .filter_map(|f| f.parse().ok())
            .collect();
        original += fields.first().copied().unwrap_or(0);
        used += fields.get(2).copied().unwrap_or(0);
    }
    // Before anything is compressed, assume a conservative 2:1.
    Ok(if used == 0 {
        2.0
    } else {
        (original as f64 / used as f64).max(1.0)
    })
}

/// Names of the active swap devices if they are all zram; an error otherwise.
fn zram_devices(swaps: &str) -> Result<Vec<String>, String> {
    let devices: Vec<&str> = swaps
        .lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    if devices.is_empty() {
        return Err("no swap is configured".to_string());
    }
    devices
        .iter()
        .map(|d| {
            d.strip_prefix("/dev/")
                .filter(|n| n.starts_with("zram"))
                .map(str::to_string)
                .ok_or_else(|| {
                    format!("swap on {d} is not zram, and page contents must not reach a disk")
                })
        })
        .collect()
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

/// Whether every process listed in `cgroup.procs` is one of ours.
fn exclusive(procs: &str, ours: &HashSet<u32>) -> bool {
    let mut any = false;
    for pid in procs.lines().filter_map(|l| l.trim().parse::<u32>().ok()) {
        if !ours.contains(&pid) {
            return false;
        }
        any = true;
    }
    any
}

/// The cgroup v2 path from `/proc/<pid>/cgroup` (`0::/path`).
fn parse_cgroup_path(cgroup: &str) -> Option<String> {
    cgroup
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(str::to_string)
}

fn parse_ppid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("PPid:"))
        .and_then(|v| v.trim().parse().ok())
}

/// The value of a `smaps_rollup` line such as `Pss_Anon:`, in bytes.
fn parse_kib(rollup: &str, field: &str) -> Option<u64> {
    let kib: u64 = rollup
        .lines()
        .find_map(|l| l.strip_prefix(field))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kib * 1024)
}

/// A `memory.stat` entry, in bytes.
fn parse_stat(stat: &str, key: &str) -> Option<u64> {
    stat.lines().find_map(|l| {
        let (k, v) = l.split_once(' ')?;
        (k == key).then(|| v.trim().parse().ok()).flatten()
    })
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
    fn parses_named_fields_only() {
        let rollup = "Rss:  2000 kB\nPss:  1500 kB\nPss_Anon:  10 kB\nPss_File: 5 kB\nPss_Shmem: 7 kB\nSwapPss: 3 kB\n";
        assert_eq!(parse_kib(rollup, "Pss_Anon:"), Some(10 * 1024));
        assert_eq!(parse_kib(rollup, "Pss_Shmem:"), Some(7 * 1024));
        assert_eq!(parse_kib(rollup, "Pss:"), Some(1500 * 1024));
        assert_eq!(parse_kib(rollup, "SwapPss:"), Some(3 * 1024));
        assert_eq!(parse_kib(rollup, "Swap:"), None);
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

    #[test]
    fn exclusive_cgroups_contain_only_our_processes() {
        let ours = HashSet::from([10, 11, 12]);
        assert!(exclusive("10\n11\n", &ours));
        assert!(
            !exclusive("10\n99\n", &ours),
            "a foreign process makes it shared"
        );
        assert!(
            !exclusive("", &ours),
            "an empty cgroup has nothing to reclaim"
        );
    }

    #[test]
    fn parses_cgroup_v2_path() {
        assert_eq!(
            parse_cgroup_path("0::/user.slice/app.slice/x.scope\n").as_deref(),
            Some("/user.slice/app.slice/x.scope")
        );
        assert_eq!(parse_cgroup_path("1:name=systemd:/x\n"), None);
    }

    #[test]
    fn parses_memory_stat() {
        let stat = "anon 1048576\nfile 2048\nanon_thp 0\n";
        assert_eq!(parse_stat(stat, "anon"), Some(1048576));
        assert_eq!(parse_stat(stat, "anon_thp"), Some(0));
        assert_eq!(parse_stat(stat, "shmem"), None);
    }

    #[test]
    fn only_zram_swap_enables_compression() {
        let zram = "Filename Type Size Used Priority\n/dev/zram0 partition 100 0 100\n";
        assert_eq!(zram_devices(zram), Ok(vec!["zram0".to_string()]));
        let mixed = "Filename Type Size Used Priority\n/dev/zram0 partition 1 0 100\n/swapfile file 1 0 -2\n";
        assert!(
            zram_devices(mixed).is_err(),
            "any disk swap disables compression"
        );
        let none = "Filename Type Size Used Priority\n";
        assert!(zram_devices(none).is_err());
    }
}
